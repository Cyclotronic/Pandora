//! Built-in Model Context Protocol (MCP) JSON-RPC 2.0 server for Pandora metrology tools.
//!
//! Lives in `pandora-core` so every standalone Pandora executable (`Pandora-57xx`,
//! `Pandora-Datron`, `Pandora-3458A`, and future skins) automatically exposes identical,
//! `WriteGate`-enforced MCP capabilities over both stdio (`--mcp`) and HTTP (`POST /mcp`).

use crate::cal72_monitor::{
    analyze_slot_with_limit, Cal72MonitorConfig, Cal72PollMode, Cal72Sample, Cal72SlotAnalysis,
};
use crate::protocol::{
    CalibratorFamily, EngineChannels, EngineCommand, EngineEvent, GateDecision, LogLevel,
    OperatorGate, RangePointResult, RunConfiguration,
};
use crate::CalibrationPhase;
use chrono::{DateTime, Utc};
use pandora_instruments::{
    CalibratorLiveState, Fluke5790ALiveState, GpibScanHit, HardwareStateCertainty,
    Meter3458ALiveState,
};
use pandora_transport::{
    default_lxi_raw_port, BusEvent, DiscoveredResource, EndpointConfig, LxiTerminator,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Snapshot of one `3458A` stability slot exposed through MCP.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpCal72SlotSnapshot {
    pub slot_id: String,
    pub label: String,
    pub enabled: bool,
    pub endpoint: EndpointConfig,
    pub sample_count: usize,
    pub latest_sample: Option<Cal72Sample>,
    pub analysis: Cal72SlotAnalysis,
}

/// Synchronizes live state between an external host snapshot (such as `SharedWebSnapshot`
/// in a running desktop GUI or web daemon) and [`McpTrackedState`] without consuming
/// `channels.event_rx` away from the host loop.
pub trait McpStateSync: Send + Sync {
    fn pull_into(&self, state: &mut McpTrackedState);
    fn push_from(&self, state: &McpTrackedState);
}

/// Self-contained state tracker paired with `EngineChannels` for standalone `--mcp` execution
/// (or backed by [`McpStateSync`] when serving `POST /mcp` inside a live GUI / web daemon).
pub struct McpEngineSession {
    pub tool_name: String,
    pub tool_version: String,
    pub channels: EngineChannels,
    pub state: Mutex<McpTrackedState>,
    pub external_sync: Option<Arc<dyn McpStateSync>>,
}

/// Maximum allowed MCP stdin/stdio JSON-RPC frame size (4 MiB).
/// Prevents unbounded allocations or OOM panics on malformed `Content-Length` headers.
pub const MAX_MCP_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_MCP_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_MCP_HEADERS: usize = 32;
const MAX_MCP_RETAINED_BUS_EVENTS: usize = 8_192;
const MAX_MCP_RETAINED_ACTIVITY_LOG: usize = 4_096;

#[derive(Debug, Clone)]
pub struct McpTrackedState {
    pub run_config: RunConfiguration,
    pub calibrator_state: Option<CalibratorLiveState>,
    pub meter_state: Option<Meter3458ALiveState>,
    pub meter_5790a_state: Option<Fluke5790ALiveState>,
    pub phase_status: (Option<CalibrationPhase>, String, f32, bool),
    pub pending_gate: Option<(u64, OperatorGate)>,
    pub completed_results: Vec<RangePointResult>,
    pub resolved_plans: Vec<crate::resolved_plan::ResolvedTestPlan>,
    pub activity_log: VecDeque<(DateTime<Utc>, LogLevel, String)>,
    pub bus_events: VecDeque<BusEvent>,
    pub discovered_visa: Vec<DiscoveredResource>,
    pub gpib_scan_hits: Vec<GpibScanHit>,
    pub precheck_summary: Option<(bool, Vec<String>)>,
    pub last_manual_reply: Option<Result<String, String>>,
    pub next_manual_request_id: u64,
    pub manual_replies: std::collections::HashMap<u64, Result<String, String>>,
    pub cal72_config: Cal72MonitorConfig,
    pub cal72_active: bool,
    pub cal72_status_text: String,
    pub cal72_slots: Vec<McpCal72SlotSnapshot>,
    /// Incremental sync cursors used by `McpStateSync::pull_into` to avoid O(N) full-history
    /// clones of `completed_results`, `activity_log`, and `bus_events` on every poll/status read.
    pub sync_completed_results_epoch: u64,
    pub sync_activity_log_seq: u64,
    pub sync_bus_events_seq: u64,
}

impl McpTrackedState {
    pub fn new(default_family: CalibratorFamily, start_in_sim: bool) -> Self {
        let cal_ep = match (default_family.is_datron(), start_in_sim) {
            (true, true) => EndpointConfig::Simulated {
                profile: "4808".to_string(),
                pad: 16,
            },
            (true, false) => EndpointConfig::default_datron_visa(),
            (false, true) => EndpointConfig::Simulated {
                profile: "fluke5720a".to_string(),
                pad: 4,
            },
            (false, false) => EndpointConfig::Visa {
                resource: "GPIB0::4::INSTR".to_string(),
            },
        };
        let meter_ep = if start_in_sim {
            EndpointConfig::Simulated {
                profile: "hp3458a_ref".to_string(),
                pad: 22,
            }
        } else {
            EndpointConfig::default_meter_3458a_visa()
        };
        let run_config = RunConfiguration {
            calibrator_family: default_family,
            calibrator_endpoint: cal_ep,
            meter_endpoint: meter_ep,
            auto_confirm_gates_in_sim: start_in_sim,
            sim_fast_settle: start_in_sim,
            ..RunConfiguration::default()
        };
        let cal72_config = Cal72MonitorConfig::new_with_mode(start_in_sim);
        let lim = cal72_config.drift_limit_ppm_per_day;
        let cal72_slots = cal72_config
            .slots
            .iter()
            .map(|s| McpCal72SlotSnapshot {
                slot_id: s.slot_id.clone(),
                label: s.label.clone(),
                enabled: s.enabled,
                endpoint: s.endpoint.clone(),
                sample_count: 0,
                latest_sample: None,
                analysis: analyze_slot_with_limit(&s.slot_id, &[], lim),
            })
            .collect();

        Self {
            run_config,
            calibrator_state: None,
            meter_state: None,
            meter_5790a_state: None,
            phase_status: (None, "Idle".to_string(), 0.0, false),
            pending_gate: None,
            completed_results: Vec::new(),
            resolved_plans: Vec::new(),
            activity_log: VecDeque::new(),
            bus_events: VecDeque::new(),
            discovered_visa: Vec::new(),
            gpib_scan_hits: Vec::new(),
            precheck_summary: None,
            last_manual_reply: None,
            next_manual_request_id: 1,
            manual_replies: std::collections::HashMap::new(),
            cal72_config,
            cal72_active: false,
            cal72_status_text: "Idle".to_string(),
            cal72_slots,
            sync_completed_results_epoch: 0,
            sync_activity_log_seq: 0,
            sync_bus_events_seq: 0,
        }
    }

    pub fn apply_event(&mut self, ev: EngineEvent) {
        match ev {
            EngineEvent::VisaResourcesDiscovered(Ok(list)) => {
                self.discovered_visa = list;
            }
            EngineEvent::Bus(b) => {
                self.bus_events.push_front(b);
                while self.bus_events.len() > MAX_MCP_RETAINED_BUS_EVENTS {
                    self.bus_events.pop_back();
                }
            }
            EngineEvent::Log {
                timestamp,
                level,
                message,
            } => {
                self.activity_log.push_front((timestamp, level, message));
                while self.activity_log.len() > MAX_MCP_RETAINED_ACTIVITY_LOG {
                    self.activity_log.pop_back();
                }
            }
            EngineEvent::CalibratorState(s) => self.calibrator_state = Some(s),
            EngineEvent::MeterState(s) => self.meter_state = Some(s),
            EngineEvent::Meter5790AState(s) => self.meter_5790a_state = Some(s),
            EngineEvent::InstrumentStateUnknown { target, reason } => {
                if target == "calibrator" || target == "all" {
                    if let Some(ref mut c) = self.calibrator_state {
                        c.state_certainty = HardwareStateCertainty::Unknown {
                            reason: reason.clone(),
                        };
                    }
                }
                if target == "meter_3458a" || target == "all" {
                    if let Some(ref mut m) = self.meter_state {
                        m.state_certainty = HardwareStateCertainty::Unknown {
                            reason: reason.clone(),
                        };
                    }
                }
                if target == "meter_5790a" || target == "all" {
                    if let Some(ref mut f) = self.meter_5790a_state {
                        f.state_certainty = HardwareStateCertainty::Unknown { reason };
                    }
                }
            }
            EngineEvent::BenchDisconnected => {
                if let Some(ref mut c) = self.calibrator_state {
                    c.state_certainty = HardwareStateCertainty::LocalControlUnknown;
                }
                if let Some(ref mut m) = self.meter_state {
                    m.state_certainty = HardwareStateCertainty::LocalControlUnknown;
                }
                if let Some(ref mut f) = self.meter_5790a_state {
                    f.state_certainty = HardwareStateCertainty::LocalControlUnknown;
                }
                self.phase_status = (None, "Disconnected (Local)".to_string(), 0.0, false);
            }
            EngineEvent::PhaseStatus {
                phase,
                step_title,
                progress_0_to_1,
                running,
            } => {
                self.phase_status = (phase, step_title, progress_0_to_1, running);
            }
            EngineEvent::GatePending { gate_id, gate, .. } => {
                self.pending_gate = Some((gate_id, gate));
            }
            EngineEvent::RunPlanResolved(plan) => {
                self.resolved_plans.retain(|p| p.run_id != plan.run_id);
                self.resolved_plans.push(plan);
            }
            EngineEvent::PointCompleted(mut pt) => {
                pt.index = self.completed_results.len();
                self.completed_results.push(pt);
            }
            EngineEvent::CampaignFinished { summary, .. } => {
                self.pending_gate = None;
                self.phase_status = (None, summary, 1.0, false);
            }
            EngineEvent::CampaignAborted { reason, .. } => {
                self.pending_gate = None;
                self.phase_status = (None, format!("ABORTED: {reason}"), 0.0, false);
            }
            EngineEvent::ManualQueryReply {
                request_id, reply, ..
            } => {
                if request_id != 0 {
                    if self.manual_replies.len() >= 128 {
                        self.manual_replies.clear();
                    }
                    self.manual_replies.insert(request_id, reply.clone());
                }
                self.last_manual_reply = Some(reply);
            }
            EngineEvent::PrecheckCompleted { ok, summary_lines } => {
                self.precheck_summary = Some((ok, summary_lines));
            }
            EngineEvent::GpibScanCompleted { hits, .. } => {
                self.gpib_scan_hits = hits;
            }
            EngineEvent::Cal72Status {
                active,
                status_text,
                ..
            } => {
                self.cal72_active = active;
                self.cal72_status_text = status_text;
            }
            EngineEvent::Cal72SlotUpdated {
                slot_id,
                samples,
                analysis,
                ..
            } => {
                if let Some(slot) = self.cal72_slots.iter_mut().find(|s| s.slot_id == slot_id) {
                    slot.sample_count = analysis.sample_count.max(samples.len());
                    slot.latest_sample = samples.last().cloned();
                    slot.analysis = analysis;
                }
            }
            _ => {}
        }
    }
}

impl McpEngineSession {
    pub fn spawn_standalone(
        tool_name: impl Into<String>,
        tool_version: impl Into<String>,
        default_family: CalibratorFamily,
        start_in_sim: bool,
    ) -> Arc<Self> {
        let channels = crate::spawn_engine();
        Self::with_channels(
            tool_name,
            tool_version,
            channels,
            default_family,
            start_in_sim,
        )
    }

    pub fn with_channels(
        tool_name: impl Into<String>,
        tool_version: impl Into<String>,
        channels: EngineChannels,
        default_family: CalibratorFamily,
        start_in_sim: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            tool_name: tool_name.into(),
            tool_version: tool_version.into(),
            channels,
            state: Mutex::new(McpTrackedState::new(default_family, start_in_sim)),
            external_sync: None,
        })
    }

    pub fn with_external_sync(
        tool_name: impl Into<String>,
        tool_version: impl Into<String>,
        channels: EngineChannels,
        default_family: CalibratorFamily,
        sync: Arc<dyn McpStateSync>,
    ) -> Arc<Self> {
        let mut init_state = McpTrackedState::new(default_family, false);
        sync.pull_into(&mut init_state);
        Arc::new(Self {
            tool_name: tool_name.into(),
            tool_version: tool_version.into(),
            channels,
            state: Mutex::new(init_state),
            external_sync: Some(sync),
        })
    }

    fn push_external_if_any(&self, state: &McpTrackedState) {
        if let Some(ref sync) = self.external_sync {
            sync.push_from(state);
        }
    }

    /// Pumps all currently queued `EngineEvent`s into `state` (or pulls from `external_sync`).
    pub fn drain_events(&self) {
        if let Some(ref sync) = self.external_sync {
            if let Ok(mut g) = self.state.lock() {
                sync.pull_into(&mut g);
            }
            return;
        }
        while let Ok(ev) = self.channels.event_rx.try_recv() {
            if let Ok(mut g) = self.state.lock() {
                g.apply_event(ev);
            }
        }
    }

    /// Pumps `EngineEvent`s until `pred` returns `true` or `timeout` elapses.
    pub fn wait_until<F>(&self, timeout: Duration, mut pred: F) -> bool
    where
        F: FnMut(&McpTrackedState) -> bool,
    {
        let deadline = Instant::now() + timeout;
        loop {
            self.drain_events();
            if let Ok(g) = self.state.lock() {
                if pred(&g) {
                    return true;
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let wait = (deadline - now).min(Duration::from_millis(25));
            if self.external_sync.is_some() {
                std::thread::sleep(wait);
            } else if let Ok(Some(ev)) = self.channels.recv_event_timeout(wait) {
                if let Ok(mut g) = self.state.lock() {
                    g.apply_event(ev);
                }
            }
        }
    }

    /// Returns `true` when an MCP JSON-RPC method/tool call is strictly passive / read-only
    /// (or `pandora_emergency_standby` / `pandora_reset_all`) and does not mutate bench state.
    pub fn is_readonly_or_emergency_request(req: &Value) -> bool {
        let Some(method) = req.get("method").and_then(Value::as_str) else {
            return false;
        };
        match method {
            "initialize" | "ping" | "tools/list" | "resources/list" | "prompts/list" => true,
            m if m.starts_with("notifications/") => true,
            "tools/call" => {
                let tool = req
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                matches!(
                    tool,
                    "pandora_get_status"
                        | "pandora_get_bus_events"
                        | "pandora_get_results"
                        | "pandora_cal72_get_slots"
                        | "pandora_emergency_standby"
                        | "pandora_reset_all"
                )
            }
            _ => false,
        }
    }

    /// Returns `true` only for MCP protocol handshake/discovery methods and physical
    /// Emergency Standby (`pandora_emergency_standby` / `pandora_reset_all`).
    ///
    /// When a Web Control PIN is configured, all state-reading tools (`pandora_get_status`,
    /// `pandora_get_bus_events`, `pandora_get_results`, `pandora_cal72_get_slots`) and all
    /// mutating/control tools return `false` and require PIN authentication.
    pub fn is_handshake_or_emergency_request(req: &Value) -> bool {
        let Some(method) = req.get("method").and_then(Value::as_str) else {
            return false;
        };
        match method {
            "initialize" | "ping" | "tools/list" | "resources/list" | "prompts/list" => true,
            m if m.starts_with("notifications/") => true,
            "tools/call" => {
                let tool = req
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                matches!(tool, "pandora_emergency_standby" | "pandora_reset_all")
            }
            _ => false,
        }
    }

    /// Handles a single JSON-RPC 2.0 request object (`Some(Value)` for requests, `None` for notifications).
    pub fn handle_jsonrpc_value(&self, req: &Value) -> Option<Value> {
        self.drain_events();
        if !req.is_object() {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32600,
                    "message": "Invalid Request: expected JSON object"
                }
            }));
        }
        let id = req.get("id").cloned();
        let method = req
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();

        // JSON-RPC 2.0 notifications omit `id` and produce no response frame.
        id.as_ref()?;
        let req_id = id.unwrap_or(Value::Null);

        match method {
            "initialize" => {
                let client_proto = req
                    .get("params")
                    .and_then(|p| p.get("protocolVersion"))
                    .and_then(Value::as_str)
                    .unwrap_or(MCP_PROTOCOL_VERSION);
                let negotiated = match client_proto {
                    "2025-03-26" | "2024-11-05" => client_proto,
                    _ => MCP_PROTOCOL_VERSION,
                };
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": self.tool_name,
                            "version": self.tool_version
                        },
                        "instructions": "Pandora electrical metrology MCP server. Hardware state certainty is reported explicitly (`verified`, `unknown`, `local_control_unknown`); never assume unpolled values. All manual queries pass through WriteGateMode::ReadOnly, and NVRAM calibration writes remain locked."
                    }
                }))
            }
            "ping" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            })),
            "resources/list" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "resources": [] }
            })),
            "prompts/list" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "prompts": [] }
            })),
            "tools/list" => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "tools": mcp_tool_definitions() }
            })),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match self.execute_tool(name, &args) {
                    Ok(payload) => {
                        let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
                        Some(json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "content": [{ "type": "text", "text": text }],
                                "structuredContent": payload,
                                "isError": false
                            }
                        }))
                    }
                    Err(err_msg) => Some(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{ "type": "text", "text": err_msg }],
                            "isError": true
                        }
                    })),
                }
            }
            other => Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {other}")
                }
            })),
        }
    }

    fn execute_tool(&self, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "pandora_get_status" => {
                self.drain_events();
                let g = self.state.lock().map_err(|e| e.to_string())?;
                let recent_logs: Vec<Value> = g
                    .activity_log
                    .iter()
                    .take(25)
                    .map(|(ts, lvl, msg)| {
                        json!({
                            "timestamp_utc": ts.to_rfc3339(),
                            "level": format!("{lvl:?}"),
                            "message": msg,
                        })
                    })
                    .collect();
                Ok(json!({
                    "tool": self.tool_name,
                    "version": self.tool_version,
                    "calibrator_family": g.run_config.calibrator_family,
                    "calibrator_endpoint": g.run_config.calibrator_endpoint,
                    "reference_dmm_enabled": g.run_config.has_reference_dmm(),
                    "meter_endpoint": g.run_config.meter_endpoint,
                    "meter_5790a_endpoint": g.run_config.meter_5790a_endpoint,
                    "calibrator_state": g.calibrator_state,
                    "meter_3458a_state": g.meter_state,
                    "meter_5790a_state": g.meter_5790a_state,
                    "phase": {
                        "active_phase": g.phase_status.0,
                        "title": g.phase_status.1,
                        "progress_0_to_1": g.phase_status.2,
                        "running": g.phase_status.3,
                    },
                    "pending_operator_gate": g.pending_gate.as_ref().map(|(id, gate)| json!({
                        "gate_id": id,
                        "gate": gate,
                    })),
                    "completed_result_count": g.completed_results.len(),
                    "cal72_active": g.cal72_active,
                    "cal72_status_text": g.cal72_status_text,
                    "recent_logs": recent_logs,
                }))
            }
            "pandora_scan_visa" => {
                self.channels
                    .cmd_tx
                    .send(EngineCommand::ScanVisaResources)
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                let _ = self.wait_until(Duration::from_secs(5), |_| false);
                let g = self.state.lock().map_err(|e| e.to_string())?;
                Ok(json!({
                    "discovered_visa": g.discovered_visa,
                }))
            }
            "pandora_scan_gpib_bus" => {
                let start_pad = args
                    .get("start_pad")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, 30) as u8;
                let end_pad = args
                    .get("end_pad")
                    .and_then(Value::as_u64)
                    .unwrap_or(30)
                    .clamp(u64::from(start_pad), 30) as u8;
                let probe_idn = args
                    .get("probe_idn")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(600)
                    .clamp(150, 5000);
                let template_endpoint = if let Some(ep_obj) = args.get("template_endpoint") {
                    parse_endpoint_arg(ep_obj)?
                } else {
                    self.state
                        .lock()
                        .map_err(|e| e.to_string())?
                        .run_config
                        .meter_endpoint
                        .clone()
                };
                if let Ok(mut g) = self.state.lock() {
                    g.gpib_scan_hits.clear();
                    self.push_external_if_any(&g);
                }
                let before_logs = self.state.lock().map(|g| g.activity_log.len()).unwrap_or(0);
                self.channels
                    .cmd_tx
                    .send(EngineCommand::ScanGpibBus {
                        template_endpoint,
                        start_pad,
                        end_pad,
                        probe_idn,
                        timeout_ms,
                    })
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                let max_wait = Duration::from_millis(
                    u64::from(end_pad - start_pad + 1) * timeout_ms * 2 + 2_500,
                );
                let _ = self.wait_until(max_wait, |g| {
                    g.activity_log.len() > before_logs
                        && g.activity_log
                            .front()
                            .is_some_and(|(_, _, m)| m.contains("GPIB Bus Scan completed"))
                });
                let g = self.state.lock().map_err(|e| e.to_string())?;
                Ok(json!({ "hits": g.gpib_scan_hits }))
            }
            "pandora_configure_endpoint" => {
                let role = args
                    .get("role")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Missing required string `role` (`calibrator`, `meter_3458a`, or `meter_5790a`)".to_string())?;
                let ep = parse_endpoint_arg(args)?;
                let mut g = self.state.lock().map_err(|e| e.to_string())?;
                match role {
                    "calibrator" => {
                        if let Some(fam_s) = args.get("calibrator_family").and_then(Value::as_str) {
                            g.run_config.calibrator_family = match fam_s
                                .to_ascii_lowercase()
                                .as_str()
                            {
                                "fluke5700a" | "5700a" => CalibratorFamily::Fluke5700A,
                                "fluke5720a" | "5720a" => CalibratorFamily::Fluke5720A,
                                "fluke5730a" | "5730a" => CalibratorFamily::Fluke5730A,
                                "fluke5440b" | "fluke5440a" | "fluke5440" | "5440b" | "5440a"
                                | "5440" => CalibratorFamily::Fluke5440B,
                                "fluke5450a" | "5450a" => CalibratorFamily::Fluke5450A,
                                "datron4708" | "4708" => CalibratorFamily::Datron4708,
                                "datron4808" | "4808" => CalibratorFamily::Datron4808,
                                "datron4200a" | "datron4200" | "4200a" | "4200" => {
                                    CalibratorFamily::Datron4200A
                                }
                                other => {
                                    return Err(format!("Unsupported calibrator_family `{other}`"))
                                }
                            };
                        }
                        if let Some(tag) = args.get("user_tag").and_then(Value::as_str) {
                            g.run_config.user_tags.calibrator = tag.to_string();
                        }
                        g.run_config.calibrator_endpoint = ep.clone();
                        if let Some(ref mut c) = g.calibrator_state {
                            c.state_certainty = HardwareStateCertainty::Unknown {
                                reason: "Endpoint reconfigured via MCP — poll bench to verify"
                                    .into(),
                            };
                        }
                    }
                    "meter_3458a" => {
                        if let Some(en) = args.get("enabled").and_then(Value::as_bool) {
                            g.run_config.set_reference_dmm_enabled(en);
                        }
                        if let Some(tag) = args.get("user_tag").and_then(Value::as_str) {
                            g.run_config.user_tags.meter_3458a = tag.to_string();
                        }
                        g.run_config.meter_endpoint = ep.clone();
                        if let Some(ref mut m) = g.meter_state {
                            m.state_certainty = HardwareStateCertainty::Unknown {
                                reason: "Endpoint reconfigured via MCP — poll bench to verify"
                                    .into(),
                            };
                        }
                    }
                    "meter_5790a" => {
                        let en = args.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                        if let Some(tag) = args.get("user_tag").and_then(Value::as_str) {
                            g.run_config.user_tags.meter_5790a = tag.to_string();
                        }
                        g.run_config.meter_5790a_endpoint = en.then_some(ep.clone());
                        if let Some(ref mut f) = g.meter_5790a_state {
                            f.state_certainty = HardwareStateCertainty::Unknown {
                                reason: "Endpoint reconfigured via MCP — poll bench to verify"
                                    .into(),
                            };
                        }
                    }
                    other => {
                        return Err(format!(
                            "Invalid `role` `{other}` (expected `calibrator`, `meter_3458a`, or `meter_5790a`)"
                        ));
                    }
                }
                self.push_external_if_any(&g);
                Ok(json!({
                    "configured_role": role,
                    "endpoint": ep,
                    "calibrator_family": g.run_config.calibrator_family,
                    "reference_dmm_enabled": g.run_config.has_reference_dmm(),
                }))
            }
            "pandora_connect_and_poll" => {
                let cfg = {
                    let mut g = self.state.lock().map_err(|e| e.to_string())?;
                    g.phase_status = (None, "Connecting...".into(), 0.0, true);
                    self.push_external_if_any(&g);
                    g.run_config.clone()
                };
                let tmo = cfg.io_timeout() * 3 + Duration::from_secs(4);
                self.channels
                    .cmd_tx
                    .send(EngineCommand::ConnectAndPoll { config: cfg })
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                let _ = self.wait_until(tmo, |g| {
                    g.phase_status.1.starts_with("Connected")
                        || g.phase_status.1.starts_with("Connection Failed")
                });
                let g = self.state.lock().map_err(|e| e.to_string())?;
                Ok(json!({
                    "phase_title": g.phase_status.1,
                    "calibrator_state": g.calibrator_state,
                    "meter_3458a_state": g.meter_state,
                    "meter_5790a_state": g.meter_5790a_state,
                }))
            }
            "pandora_precheck_bench" => {
                let cfg = {
                    let mut g = self.state.lock().map_err(|e| e.to_string())?;
                    g.precheck_summary = None;
                    self.push_external_if_any(&g);
                    g.run_config.clone()
                };
                let tmo = cfg.io_timeout() * 3 + Duration::from_secs(4);
                self.channels
                    .cmd_tx
                    .send(EngineCommand::PrecheckBench { config: cfg })
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                let _ = self.wait_until(tmo, |g| g.precheck_summary.is_some());
                let g = self.state.lock().map_err(|e| e.to_string())?;
                let (ok, lines) = g.precheck_summary.clone().unwrap_or((false, Vec::new()));
                Ok(json!({
                    "ok": ok,
                    "summary_lines": lines,
                    "calibrator_state": g.calibrator_state,
                    "meter_3458a_state": g.meter_state,
                    "meter_5790a_state": g.meter_5790a_state,
                }))
            }
            "pandora_emergency_standby" | "pandora_reset_all" => {
                self.channels.trigger_emergency_standby();
                let _ = self.wait_until(Duration::from_millis(250), |_| false);
                Ok(json!({
                    "status": "RESET_ALL_TRIGGERED",
                    "detail": "Reset All executed — all active workers aborted, dialect-specific Standby/Clear/Reset issued, returned to Start/Idle."
                }))
            }
            "pandora_release_to_local" => {
                let cfg = self
                    .state
                    .lock()
                    .map_err(|e| e.to_string())?
                    .run_config
                    .clone();
                self.channels
                    .cmd_tx
                    .send(EngineCommand::DisconnectBench { config: cfg })
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                let _ = self.wait_until(Duration::from_secs(6), |g| {
                    g.phase_status.1.contains("Disconnected")
                });
                let g = self.state.lock().map_err(|e| e.to_string())?;
                Ok(json!({
                    "phase_title": g.phase_status.1,
                    "calibrator_state": g.calibrator_state,
                    "meter_3458a_state": g.meter_state,
                }))
            }
            "pandora_manual_readonly_query" => {
                let target = args
                    .get("target")
                    .and_then(Value::as_str)
                    .unwrap_or("meter_3458a");
                let query = args
                    .get("query")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Missing required string `query`".to_string())?
                    .trim()
                    .to_string();
                if query.is_empty() {
                    return Err("`query` must not be empty".to_string());
                }
                let (req_id, ep, label, is_3458a, tmo) = {
                    let mut g = self.state.lock().map_err(|e| e.to_string())?;
                    let req_id = g.next_manual_request_id.max(1);
                    g.next_manual_request_id = req_id.wrapping_add(1).max(1);
                    g.manual_replies.remove(&req_id);
                    g.last_manual_reply = None;
                    self.push_external_if_any(&g);
                    let tmo = g.run_config.io_timeout() + Duration::from_secs(3);
                    match target {
                        "calibrator" => (
                            req_id,
                            g.run_config.calibrator_endpoint.clone(),
                            g.run_config.calibrator_family.short_label().to_string(),
                            false,
                            tmo,
                        ),
                        "meter_3458a" => (
                            req_id,
                            g.run_config.meter_endpoint.clone(),
                            "HP 3458A".to_string(),
                            true,
                            tmo,
                        ),
                        "meter_5790a" => {
                            let ep =
                                g.run_config.meter_5790a_endpoint.clone().ok_or_else(|| {
                                    "Fluke 5790A endpoint is not enabled in run_config".to_string()
                                })?;
                            (req_id, ep, "Fluke 5790A".to_string(), false, tmo)
                        }
                        other => {
                            return Err(format!(
                                "Unsupported `target` `{other}` (expected `calibrator`, `meter_3458a`, or `meter_5790a`)"
                            ));
                        }
                    }
                };
                self.channels
                    .cmd_tx
                    .send(EngineCommand::ManualEndpointQuery {
                        request_id: req_id,
                        endpoint: ep,
                        label,
                        is_3458a,
                        query: query.clone(),
                    })
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                let _ = self.wait_until(tmo, |g| g.manual_replies.contains_key(&req_id));
                let reply = self
                    .state
                    .lock()
                    .map_err(|e| e.to_string())?
                    .manual_replies
                    .remove(&req_id);
                match reply {
                    Some(Ok(ans)) => Ok(json!({
                        "target": target,
                        "query": query,
                        "reply": ans,
                    })),
                    Some(Err(err)) => Err(format!("Query `{query}` on `{target}` failed: {err}")),
                    None => Err(format!(
                        "Query `{query}` on `{target}` timed out waiting for reply"
                    )),
                }
            }
            "pandora_get_bus_events" => {
                self.drain_events();
                let g = self.state.lock().map_err(|e| e.to_string())?;
                let limit = args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(|n| (n.max(1)) as usize)
                    .unwrap_or(50);
                let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                let events: Vec<&BusEvent> = g.bus_events.iter().skip(offset).take(limit).collect();
                Ok(json!({
                    "total": g.bus_events.len(),
                    "offset": offset,
                    "bus_events": events,
                }))
            }
            "pandora_start_verification" => {
                let mut cfg = {
                    let g = self.state.lock().map_err(|e| e.to_string())?;
                    if g.phase_status.3 {
                        return Err("A campaign or phase is already running".to_string());
                    }
                    g.run_config.clone()
                };
                // Safety: MCP verification tool strictly forces non-NVRAM-writing BasicCalibration!
                cfg.operation_mode = crate::OperationMode::BasicCalibration;
                cfg.perform_adjustment = false;
                cfg.adjustments_unlocked = false;
                if let Some(fns) = args.get("functions").and_then(Value::as_array) {
                    let parsed: Vec<String> = fns
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.trim().to_ascii_uppercase())
                        .filter(|s| {
                            matches!(s.as_str(), "DCV" | "ACV" | "OHM" | "OHM2W" | "DCI" | "ACI")
                        })
                        .collect();
                    if !parsed.is_empty() {
                        cfg.enabled_functions = parsed;
                    }
                }
                if let Some(nplc) = args.get("nplc").and_then(Value::as_f64) {
                    if nplc.is_finite() && nplc > 0.0 {
                        cfg.nplc = nplc.clamp(0.1, 1000.0);
                    }
                }
                if let Some(rpp) = args.get("readings_per_point").and_then(Value::as_u64) {
                    cfg.readings_per_point = (rpp as usize).clamp(1, 10_000);
                }
                let append = args.get("append").and_then(Value::as_bool).unwrap_or(false);
                if let Ok(mut g) = self.state.lock() {
                    if self.external_sync.is_none() && !append {
                        g.completed_results.clear();
                        g.resolved_plans.clear();
                    }
                    g.run_config = cfg.clone();
                }
                self.channels
                    .cmd_tx
                    .send(EngineCommand::StartCampaign {
                        config: cfg,
                        phases: vec![CalibrationPhase::PerformanceVerification],
                    })
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                let _ = self.wait_until(Duration::from_millis(350), |g| {
                    g.phase_status.3 || g.pending_gate.is_some()
                });
                let g = self.state.lock().map_err(|e| e.to_string())?;
                Ok(json!({
                    "started": true,
                    "phase_title": g.phase_status.1,
                    "running": g.phase_status.3,
                    "pending_operator_gate": g.pending_gate.as_ref().map(|(id, gate)| json!({
                        "gate_id": id,
                        "gate": gate,
                    })),
                }))
            }
            "pandora_resolve_operator_gate" => {
                let decision_str =
                    args.get("decision")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            "Missing `decision` (`proceed`, `confirm`, `acal`, `skip`, or `abort`)"
                                .to_string()
                        })?;
                let decision = match decision_str {
                    "proceed" | "confirm" => GateDecision::Proceed,
                    "acal" => GateDecision::RunAcalThenProceed,
                    "skip" | "skip_point" | "skip_step" => GateDecision::SkipStep,
                    "abort" => GateDecision::AbortToStandby,
                    other => return Err(format!("Invalid gate `decision` `{other}`")),
                };
                // A control call must name the gate it answers: an implicit "whatever is
                // pending" would let a late or replayed call resolve a newer gate.
                let id = args.get("gate_id").and_then(Value::as_u64).ok_or_else(|| {
                    "Missing `gate_id`: read it from `pandora_get_status` (pending operator gate) \
                     and pass it back"
                        .to_string()
                })?;
                self.drain_events();
                let gate_id = {
                    let mut g = self.state.lock().map_err(|e| e.to_string())?;
                    if let Some((pending_id, _)) = g.pending_gate {
                        if pending_id != id {
                            return Err(format!(
                                "Stale `gate_id` {id}: the pending operator gate is {pending_id}"
                            ));
                        }
                        g.pending_gate = None;
                    }
                    self.push_external_if_any(&g);
                    id
                };
                self.channels
                    .cmd_tx
                    .send(EngineCommand::ResolveGate { gate_id, decision })
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                Ok(json!({
                    "resolved_gate_id": gate_id,
                    "decision": decision_str,
                }))
            }
            "pandora_get_results" => {
                self.drain_events();
                let g = self.state.lock().map_err(|e| e.to_string())?;
                Ok(json!({
                    "count": g.completed_results.len(),
                    "results": g.completed_results,
                }))
            }
            "pandora_export_reports" => {
                self.drain_events();
                let (results, resolved_plans, cfg, cal_id, meter_id) = {
                    let g = self.state.lock().map_err(|e| e.to_string())?;
                    if g.completed_results.is_empty() {
                        return Err(
                            "No completed measurement points available to export".to_string()
                        );
                    }
                    let cal_id = g
                        .calibrator_state
                        .as_ref()
                        .map(|c| {
                            format!(
                                "{} SN {}",
                                crate::protocol::model_display_str(c.model),
                                c.serial
                            )
                        })
                        .unwrap_or_else(|| g.run_config.calibrator_family.label().to_string());
                    let meter_id = g
                        .meter_state
                        .as_ref()
                        .map(|m| m.id_string.clone())
                        .unwrap_or_else(|| "HP 3458A".to_string());
                    (
                        g.completed_results.clone(),
                        g.resolved_plans.clone(),
                        g.run_config.clone(),
                        cal_id,
                        meter_id,
                    )
                };
                let base_dir = pandora_transport::resolve_app_path(&cfg.output_dir);
                std::fs::create_dir_all(&base_dir)
                    .map_err(|e| format!("Failed creating {}: {e}", base_dir.display()))?;
                let canon_base =
                    std::fs::canonicalize(&base_dir).unwrap_or_else(|_| base_dir.clone());
                let out_dir = if let Some(req_dir) = args.get("output_dir").and_then(Value::as_str)
                {
                    let req_path = PathBuf::from(req_dir);
                    if req_path.is_absolute()
                        || req_path
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir))
                    {
                        return Err(format!(
                            "Refused `output_dir` `{req_dir}`: must be a relative subfolder inside the configured output directory (`{}`)",
                            base_dir.display()
                        ));
                    }
                    let joined = base_dir.join(&req_path);
                    std::fs::create_dir_all(&joined)
                        .map_err(|e| format!("Failed creating {}: {e}", joined.display()))?;
                    let canon_joined =
                        std::fs::canonicalize(&joined).unwrap_or_else(|_| joined.clone());
                    if !canon_joined.starts_with(&canon_base) {
                        return Err(format!(
                            "Refused `output_dir` `{req_dir}`: resolved path escapes configured output directory"
                        ));
                    }
                    joined
                } else {
                    base_dir
                };
                let stamp = Utc::now().format("%Y%m%d_%H%M%SZ");
                let pdf_path = out_dir.join(format!("pandora_mcp_certificate_{stamp}.pdf"));
                let csv_path = out_dir.join(format!("pandora_mcp_results_{stamp}.csv"));
                let json_path = out_dir.join(format!("pandora_mcp_results_{stamp}.json"));
                crate::report::export_results_csv(&results, &csv_path)
                    .map_err(|e| e.to_string())?;
                crate::report::export_results_json_with_plans(
                    &results,
                    &cfg,
                    &resolved_plans,
                    &json_path,
                )
                .map_err(|e| e.to_string())?;
                let written_pdfs = crate::report::generate_pdf_reports_for_session(
                    &results, &cfg, &cal_id, &meter_id, &pdf_path,
                )
                .map_err(|e| e.to_string())?;
                Ok(json!({
                    "csv_path": csv_path,
                    "json_path": json_path,
                    "pdf_paths": written_pdfs,
                }))
            }
            "pandora_cal72_poll_once" => {
                let mut cfg = self
                    .state
                    .lock()
                    .map_err(|e| e.to_string())?
                    .cal72_config
                    .clone();
                if let Some(mode_s) = args.get("poll_mode").and_then(Value::as_str) {
                    cfg.poll_mode = match mode_s {
                        "acal_dcv" => Cal72PollMode::AcalDcvAndQuery,
                        "acal_all" => Cal72PollMode::AcalAllAndQuery,
                        _ => Cal72PollMode::PassiveReadOnly,
                    };
                } else {
                    cfg.poll_mode = Cal72PollMode::PassiveReadOnly;
                }
                let prev_counts: Vec<usize> = self
                    .state
                    .lock()
                    .map(|g| g.cal72_slots.iter().map(|s| s.sample_count).collect())
                    .unwrap_or_default();
                self.channels
                    .cmd_tx
                    .send(EngineCommand::TriggerCal72PollNow { config: cfg })
                    .map_err(|e| format!("Engine channel closed: {e}"))?;
                let _ = self.wait_until(Duration::from_secs(20), |g| {
                    g.cal72_slots
                        .iter()
                        .zip(prev_counts.iter())
                        .any(|(s, &old)| s.sample_count > old)
                        || g.cal72_status_text.starts_with("ABORTED")
                });
                let g = self.state.lock().map_err(|e| e.to_string())?;
                Ok(json!({
                    "status_text": g.cal72_status_text,
                    "slots": g.cal72_slots,
                }))
            }
            "pandora_cal72_get_slots" => {
                self.drain_events();
                let g = self.state.lock().map_err(|e| e.to_string())?;
                Ok(json!({
                    "active": g.cal72_active,
                    "status_text": g.cal72_status_text,
                    "slots": g.cal72_slots,
                }))
            }
            other => Err(format!("Unknown MCP tool `{other}`")),
        }
    }
}

fn parse_endpoint_arg(v: &Value) -> Result<EndpointConfig, String> {
    let backend = v.get("backend").and_then(Value::as_str).ok_or_else(|| {
        "Missing `backend` (`visa`, `prologix_tcp`, `prologix_usb`, `vxi11`, `lxi_raw`, `lxi_vxi11`, or `simulated`)"
            .to_string()
    })?;
    match backend {
        "visa" => {
            let resource = v
                .get("resource")
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing `resource` for `visa` backend (e.g. `GPIB0::22::INSTR`)".to_string())?;
            Ok(EndpointConfig::Visa {
                resource: resource.trim().to_string(),
            })
        }
        "prologix_tcp" => {
            let host = v
                .get("host")
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing `host` for `prologix_tcp` backend".to_string())?;
            let port_u64 = v.get("port").and_then(Value::as_u64).unwrap_or(1234);
            let port = u16::try_from(port_u64)
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| {
                    format!("Invalid TCP `port` `{port_u64}` (expected 1..=65535)")
                })?;
            let pad_u64 = v.get("pad").and_then(Value::as_u64).unwrap_or(22);
            let pad = u8::try_from(pad_u64)
                .ok()
                .filter(|&p| p <= 30)
                .ok_or_else(|| format!("Invalid GPIB `pad` `{pad_u64}` (expected 0..=30)"))?;
            let sad = match v.get("sad").and_then(Value::as_u64) {
                Some(s) => {
                    let s_u8 = u8::try_from(s)
                        .ok()
                        .filter(|&val| val <= 30 || (96..=126).contains(&val))
                        .ok_or_else(|| {
                            format!("Invalid GPIB `sad` `{s}` (expected 0..=30 or 96..=126)")
                        })?;
                    Some(s_u8)
                }
                None => None,
            };
            Ok(EndpointConfig::PrologixEthernet {
                host: host.trim().to_string(),
                port,
                pad,
                sad,
            })
        }
        "prologix_usb" => {
            let port_name = v
                .get("port_name")
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing `port_name` for `prologix_usb` backend".to_string())?;
            let baud_u64 = v.get("baud_rate").and_then(Value::as_u64).unwrap_or(115_200);
            let baud_rate = u32::try_from(baud_u64)
                .ok()
                .filter(|&b| b > 0)
                .ok_or_else(|| {
                    format!("Invalid `baud_rate` `{baud_u64}` (expected 1..={})", u32::MAX)
                })?;
            let pad_u64 = v.get("pad").and_then(Value::as_u64).unwrap_or(22);
            let pad = u8::try_from(pad_u64)
                .ok()
                .filter(|&p| p <= 30)
                .ok_or_else(|| format!("Invalid GPIB `pad` `{pad_u64}` (expected 0..=30)"))?;
            Ok(EndpointConfig::PrologixUsb {
                port_name: port_name.trim().to_string(),
                baud_rate,
                pad,
                sad: None,
            })
        }
        "vxi11" => {
            let host = v
                .get("host")
                .and_then(Value::as_str)
                .ok_or_else(|| "Missing `host` for `vxi11` backend".to_string())?;
            let interface = v
                .get("interface")
                .and_then(Value::as_str)
                .unwrap_or("gpib0");
            let raw_pad = v.get("pad").and_then(Value::as_u64).unwrap_or(22);
            let pad = u8::try_from(raw_pad)
                .ok()
                .filter(|&p| p <= 30)
                .ok_or_else(|| format!("Invalid GPIB `pad` `{raw_pad}` (expected 0..=30)"))?;
            let sad = match v.get("sad") {
                None | Some(Value::Null) => None,
                Some(val) => {
                    let raw_sad = val
                        .as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or_else(|| format!("Invalid GPIB `sad` `{val}` (expected 0..=30 or 96..=126)"))?;
                    let (_, norm_sad) = pandora_transport::validate_gpib_address(pad, Some(raw_sad))
                        .map_err(|e| e.to_string())?;
                    norm_sad
                }
            };
            Ok(EndpointConfig::Vxi11Lan {
                host: host.trim().to_string(),
                interface: interface.trim().to_string(),
                pad,
                sad,
            })
        }
        "lxi_raw" | "lxi-raw" => {
            let host = v
                .get("host")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .ok_or_else(|| "Missing `host` for `lxi_raw` backend".to_string())?;
            let port_u64 = v
                .get("port")
                .and_then(Value::as_u64)
                .unwrap_or(u64::from(default_lxi_raw_port()));
            let port = u16::try_from(port_u64)
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| {
                    format!("Invalid TCP `port` `{port_u64}` (expected 1..=65535)")
                })?;
            let terminator = match v.get("terminator").and_then(Value::as_str) {
                None => LxiTerminator::Lf,
                Some(t) => match t.trim().to_ascii_lowercase().as_str() {
                    "lf" | "\\n" => LxiTerminator::Lf,
                    "crlf" | "cr_lf" | "\\r\\n" => LxiTerminator::CrLf,
                    other => {
                        return Err(format!(
                            "Invalid `terminator` `{other}` (expected `lf` or `crlf`)"
                        ))
                    }
                },
            };
            Ok(EndpointConfig::LxiRaw {
                host: host.to_string(),
                port,
                terminator,
            })
        }
        "lxi_vxi11" | "lxi-vxi11" => {
            let host = v
                .get("host")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .ok_or_else(|| "Missing `host` for `lxi_vxi11` backend".to_string())?;
            let device = v
                .get("device")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .unwrap_or("inst0");
            Ok(EndpointConfig::LxiVxi11 {
                host: host.to_string(),
                device: device.to_string(),
            })
        }
        "simulated" => {
            let profile = v
                .get("profile")
                .and_then(Value::as_str)
                .unwrap_or("hp3458a_ref");
            let pad = v.get("pad").and_then(Value::as_u64).unwrap_or(22).clamp(0, 30) as u8;
            Ok(EndpointConfig::Simulated {
                profile: profile.trim().to_string(),
                pad,
            })
        }
        other => Err(format!(
            "Unknown `backend` `{other}` (expected `visa`, `prologix_tcp`, `prologix_usb`, `vxi11`, `lxi_raw`, `lxi_vxi11`, or `simulated`)"
        )),
    }
}

pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "pandora_get_status",
            "description": "Returns live bench status, configured endpoints, exact instrument state certainty (`verified`, `unknown`, `local_control_unknown`), active phase progress, pending operator safety gates, and recent logs.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "pandora_scan_visa",
            "description": "Scans the host VISA runtime (`visa64.dll` / `libvisa`) for attached GPIB/USB/LAN instruments.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "pandora_scan_gpib_bus",
            "description": "Non-invasively scans GPIB primary addresses (`start_pad..=end_pad`) in ReadOnly mode (safe cold-3458A LF `ID?` probe first, optional `*IDN?` on non-3458A pads).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "start_pad": { "type": "integer", "minimum": 1, "maximum": 30 },
                    "end_pad": { "type": "integer", "minimum": 1, "maximum": 30 },
                    "probe_idn": { "type": "boolean" },
                    "timeout_ms": { "type": "integer", "minimum": 150, "maximum": 5000 },
                    "template_endpoint": { "type": "object" }
                }
            }
        }),
        json!({
            "name": "pandora_configure_endpoint",
            "description": "Configures the transport endpoint (`visa`, `prologix_tcp`, `prologix_usb`, `vxi11`, `lxi_raw`, `lxi_vxi11`, `simulated`) for `calibrator`, `meter_3458a`, or `meter_5790a`.",
            "inputSchema": {
                "type": "object",
                "required": ["role", "backend"],
                "properties": {
                    "role": { "type": "string", "enum": ["calibrator", "meter_3458a", "meter_5790a"] },
                    "backend": { "type": "string", "enum": ["visa", "prologix_tcp", "prologix_usb", "vxi11", "lxi_raw", "lxi_vxi11", "simulated"] },
                    "resource": { "type": "string" },
                    "host": { "type": "string" },
                    "port": { "type": "integer" },
                    "terminator": { "type": "string", "enum": ["lf", "crlf"] },
                    "device": { "type": "string" },
                    "port_name": { "type": "string" },
                    "baud_rate": { "type": "integer" },
                    "interface": { "type": "string" },
                    "profile": { "type": "string" },
                    "pad": { "type": "integer", "minimum": 0, "maximum": 30 },
                    "enabled": { "type": "boolean" },
                    "calibrator_family": { "type": "string" },
                    "user_tag": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "pandora_connect_and_poll",
            "description": "Executes a ReadOnly Connect & Poll across configured instruments, verifying hardware identity, firmware, temperature, function, range, and NPLC.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "pandora_precheck_bench",
            "description": "Runs a ReadOnly handshake and bus latency pre-check across configured instruments, including 3458A Front/Rear switch verification.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "pandora_emergency_standby",
            "description": "Reset All (legacy alias): hard-aborts all active hardware workers, issues dialect-specific Standby/Clear/Reset across connected instruments, and returns the app to Start/Idle with zero subsequent bus traffic.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "pandora_reset_all",
            "description": "Reset All: hard-aborts all active hardware workers, discards queued commands, issues dialect-specific Standby/Clear/Reset across connected instruments, and returns the app to Start/Idle with zero subsequent bus traffic.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "pandora_release_to_local",
            "description": "Places calibrator in STANDBY, restores 3458A free-run (`TARM AUTO`), parks 5790A at 1000 V, and sends IEEE-488 GTL to unlock front panels.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "pandora_manual_readonly_query",
            "description": "Executes a single WriteGateMode::ReadOnly-enforced query (`ID?`, `TEMP?`, `CAL? 72`, `*IDN?`, `OUT?`, `V3=`, etc.). State-mutating and NVRAM-writing commands are refused.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "target": { "type": "string", "enum": ["calibrator", "meter_3458a", "meter_5790a"] },
                    "query": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "pandora_get_bus_events",
            "description": "Returns recent timestamped IEEE-488 bus frames (`Tx`, `Rx`, `Spoll`, `Clear`, `Local`, `GateRefused`, `Error`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1 },
                    "offset": { "type": "integer", "minimum": 0 }
                }
            }
        }),
        json!({
            "name": "pandora_start_verification",
            "description": "Starts a non-NVRAM-writing Performance Verification sweep (`BasicCalibration`) across selected functions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "functions": { "type": "array", "items": { "type": "string" } },
                    "nplc": { "type": "number" },
                    "readings_per_point": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "pandora_resolve_operator_gate",
            "description": "Resolves a pending operator safety/wiring gate (`confirm`, `skip_point`, `skip_wiring_group`, or `abort`).",
            "inputSchema": {
                "type": "object",
                "required": ["gate_id", "decision"],
                "properties": {
                    "gate_id": { "type": "integer", "description": "Id of the pending operator gate, as reported by pandora_get_status" },
                    "decision": { "type": "string", "enum": ["proceed", "confirm", "acal", "skip", "abort"] }
                }
            }
        }),
        json!({
            "name": "pandora_get_results",
            "description": "Returns completed measurement point results with mean, ppm deviation, expanded GUM k=2 uncertainty, TUR, and grade.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "pandora_export_reports",
            "description": "Exports completed verification results to PDF calibration certificate, CSV, and JSON files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output_dir": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "pandora_cal72_poll_once",
            "description": "Triggers one multi-meter HP 3458A `CAL? 72` / `TEMP?` stability poll (`passive` ReadOnly by default, or `acal_dcv` / `acal_all`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "poll_mode": { "type": "string", "enum": ["passive", "acal_dcv", "acal_all"] }
                }
            }
        }),
        json!({
            "name": "pandora_cal72_get_slots",
            "description": "Returns current HP 3458A stability slots, sample counts, ppm/day drift slopes, and Service Note 18A `U180` health verdicts.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
    ]
}

#[derive(Debug)]
enum McpFrameRead {
    Eof,
    Frame(Value, bool),
    BadFrame {
        use_content_length: bool,
        message: String,
    },
}

/// Reads a single `\n`-terminated byte line without allocating more than `max_bytes`.
/// Returns `Ok(None)` on clean EOF, or `Ok(Some((bytes, truncated)))`.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<(Vec<u8>, bool)>> {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut saw_any = false;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            if !saw_any {
                return Ok(None);
            }
            return Ok(Some((out, truncated)));
        }
        saw_any = true;
        let (chunk, found_nl, consume_n) = match buf.iter().position(|&b| b == b'\n') {
            Some(pos) => (&buf[..=pos], true, pos + 1),
            None => (buf, false, buf.len()),
        };
        if !truncated {
            if out.len().saturating_add(chunk.len()) <= max_bytes {
                out.extend_from_slice(chunk);
            } else {
                truncated = true;
                out.clear();
            }
        }
        reader.consume(consume_n);
        if found_nl {
            return Ok(Some((out, truncated)));
        }
    }
}

fn consume_remaining_headers<R: BufRead>(reader: &mut R) -> std::io::Result<()> {
    for _ in 0..MAX_MCP_HEADERS {
        // Peek before consuming: if a malformed `Content-Length:` line was not followed by a
        // blank separator line and the next bytes already start a JSON object, leave it intact.
        let peek = reader.fill_buf()?;
        if peek.is_empty() {
            break;
        }
        if let Some(&first_non_ws) = peek.iter().find(|b| !matches!(b, b' ' | b'\t')) {
            if first_non_ws == b'{' {
                break;
            }
        }
        let Some((hdr, _)) = read_bounded_line(reader, MAX_MCP_HEADER_LINE_BYTES)? else {
            break;
        };
        if hdr.iter().all(|b| b.is_ascii_whitespace()) {
            break;
        }
    }
    Ok(())
}

fn strip_ascii_prefix<'a>(bytes: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    if bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&bytes[prefix.len()..])
    } else {
        None
    }
}

fn trim_ascii_bytes(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map(|i| i + 1)
        .unwrap_or(start);
    &bytes[start..end]
}

fn find_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

fn read_content_length_frame<R: BufRead>(
    reader: &mut R,
    rest_bytes: &[u8],
) -> std::io::Result<McpFrameRead> {
    let len_res = std::str::from_utf8(trim_ascii_bytes(rest_bytes))
        .map_err(|e| e.to_string())
        .and_then(|s| s.parse::<usize>().map_err(|e| e.to_string()));
    // Always consume remaining header lines up to the blank line so stream framing stays aligned.
    consume_remaining_headers(reader)?;
    let len = match len_res {
        Ok(n) => n,
        Err(e) => {
            return Ok(McpFrameRead::BadFrame {
                use_content_length: true,
                message: format!("Invalid Content-Length: {e}"),
            });
        }
    };
    if len > MAX_MCP_FRAME_BYTES {
        return Ok(McpFrameRead::BadFrame {
            use_content_length: true,
            message: format!(
                "Content-Length {len} exceeds maximum allowed frame size ({MAX_MCP_FRAME_BYTES} bytes)"
            ),
        });
    }
    let mut body = Vec::with_capacity(len.min(65_536));
    let mut limited = reader.take(len as u64);
    limited.read_to_end(&mut body)?;
    if body.len() < len {
        return Ok(McpFrameRead::BadFrame {
            use_content_length: true,
            message: format!(
                "Truncated Content-Length frame: expected {len} bytes, got {}",
                body.len()
            ),
        });
    }
    match serde_json::from_slice::<Value>(&body) {
        Ok(val) => Ok(McpFrameRead::Frame(val, true)),
        Err(e) => Ok(McpFrameRead::BadFrame {
            use_content_length: true,
            message: format!("Invalid JSON: {e}"),
        }),
    }
}

fn read_mcp_frame_checked<R: BufRead>(reader: &mut R) -> std::io::Result<McpFrameRead> {
    loop {
        let Some((raw_line, truncated)) = read_bounded_line(reader, MAX_MCP_FRAME_BYTES)? else {
            return Ok(McpFrameRead::Eof);
        };
        if truncated {
            return Ok(McpFrameRead::BadFrame {
                use_content_length: false,
                message: format!(
                    "MCP frame exceeds maximum allowed size ({MAX_MCP_FRAME_BYTES} bytes)"
                ),
            });
        }
        let trimmed = trim_ascii_bytes(&raw_line);
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest_bytes) = strip_ascii_prefix(trimmed, b"content-length:") {
            return read_content_length_frame(reader, rest_bytes);
        }
        // Resynchronize after a rejected Content-Length header whose short body lacked a trailing
        // newline and therefore got concatenated with the next `Content-Length:` header line.
        if let Some(pos) = find_ascii_case_insensitive(trimmed, b"content-length:") {
            let rest_bytes = &trimmed[pos + b"content-length:".len()..];
            return read_content_length_frame(reader, rest_bytes);
        }
        return match serde_json::from_slice::<Value>(trimmed) {
            Ok(val) => Ok(McpFrameRead::Frame(val, false)),
            Err(e) => {
                // Also resynchronize if trailing unconsumed bytes from a prior bad frame were
                // concatenated onto a subsequent newline-delimited JSON-RPC request (regardless
                // of key order or whitespace inside the JSON object).
                for (pos, &b) in trimmed.iter().enumerate().skip(1) {
                    if b == b'{' {
                        if let Ok(val) = serde_json::from_slice::<Value>(&trimmed[pos..]) {
                            if val.is_object()
                                && (val.get("jsonrpc").is_some() || val.get("method").is_some())
                            {
                                return Ok(McpFrameRead::Frame(val, false));
                            }
                        }
                    }
                }
                Ok(McpFrameRead::BadFrame {
                    use_content_length: false,
                    message: format!("Invalid JSON: {e}"),
                })
            }
        };
    }
}

/// Reads a single JSON-RPC message supporting BOTH MCP newline-delimited JSON and `Content-Length:` framing.
/// Returns `Ok(Some((value, use_content_length_framing)))`, `Ok(None)` on clean EOF.
pub fn read_mcp_frame<R: BufRead>(reader: &mut R) -> std::io::Result<Option<(Value, bool)>> {
    match read_mcp_frame_checked(reader)? {
        McpFrameRead::Eof => Ok(None),
        McpFrameRead::Frame(val, use_cl) => Ok(Some((val, use_cl))),
        McpFrameRead::BadFrame { message, .. } => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            message,
        )),
    }
}

pub fn write_mcp_frame<W: Write>(
    writer: &mut W,
    resp: &Value,
    use_content_length: bool,
) -> std::io::Result<()> {
    let serialized = serde_json::to_string(resp)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    if use_content_length {
        write!(
            writer,
            "Content-Length: {}\r\n\r\n{}",
            serialized.len(),
            serialized
        )?;
    } else {
        writeln!(writer, "{serialized}")?;
    }
    writer.flush()
}

/// Runs a synchronous stdio MCP loop against `handler(request_json) -> Option<response_json>`.
/// Malformed frames are rejected with JSON-RPC `-32700` Parse Error without terminating the session.
pub fn serve_mcp_stdio_with<R, W, F>(
    mut reader: R,
    mut writer: W,
    mut handler: F,
) -> std::io::Result<()>
where
    R: BufRead,
    W: Write,
    F: FnMut(&Value) -> Option<Value>,
{
    let mut last_wrote_content_length = false;
    loop {
        match read_mcp_frame_checked(&mut reader)? {
            McpFrameRead::Eof => break,
            McpFrameRead::BadFrame {
                use_content_length,
                message,
            } => {
                if last_wrote_content_length && !use_content_length {
                    writeln!(writer)?;
                }
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": message
                    }
                });
                write_mcp_frame(&mut writer, &err_resp, use_content_length)?;
                last_wrote_content_length = use_content_length;
            }
            McpFrameRead::Frame(req, use_cl) => {
                if let Some(resp) = handler(&req) {
                    if last_wrote_content_length && !use_cl {
                        writeln!(writer)?;
                    }
                    write_mcp_frame(&mut writer, &resp, use_cl)?;
                    last_wrote_content_length = use_cl;
                }
            }
        }
    }
    Ok(())
}

/// Runs `McpEngineSession` directly over `stdin`/`stdout`, placing instruments in safe standby on EOF.
pub fn run_standalone_mcp_stdio(session: &McpEngineSession) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let res = serve_mcp_stdio_with(stdin.lock(), stdout.lock(), |req| {
        session.handle_jsonrpc_value(req)
    });
    session.channels.trigger_emergency_standby();
    let _ = session.channels.cmd_tx.send(EngineCommand::Shutdown);
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn mcp_stdio_initialize_list_connect_readonly_gate_and_standby_succeed() {
        let sess = McpEngineSession::spawn_standalone(
            "Pandora-57xx",
            "0.6.5",
            CalibratorFamily::Fluke5720A,
            true,
        );

        let input_lines = [
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "test", "version": "1.0" } }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "pandora_connect_and_poll", "arguments": {} }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "pandora_manual_readonly_query", "arguments": { "target": "meter_3458a", "query": "TEMP?" } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "pandora_manual_readonly_query", "arguments": { "target": "calibrator", "query": "CAL_STORE" } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "pandora_release_to_local", "arguments": {} }
            }),
        ]
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .join("\n")
            + "\n";

        let mut out_buf = Vec::new();
        serve_mcp_stdio_with(Cursor::new(input_lines.into_bytes()), &mut out_buf, |req| {
            sess.handle_jsonrpc_value(req)
        })
        .unwrap();

        let out_str = String::from_utf8(out_buf).unwrap();
        let replies: Vec<Value> = out_str
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // 7 input messages minus 1 notification = 6 responses
        assert_eq!(replies.len(), 6);

        // 1. initialize
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "Pandora-57xx");
        // 2. tools/list
        let tools = replies[1]["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 14);
        // 3. pandora_connect_and_poll -> both Verified!
        let st_conn = &replies[2]["result"]["structuredContent"];
        assert_eq!(
            st_conn["calibrator_state"]["state_certainty"],
            json!("verified")
        );
        assert_eq!(
            st_conn["meter_3458a_state"]["state_certainty"],
            json!("verified")
        );
        // 4. ReadOnly TEMP? succeeds
        assert_eq!(replies[3]["result"]["isError"], json!(false));
        let temp_str = replies[3]["result"]["structuredContent"]["reply"]
            .as_str()
            .unwrap();
        assert!(temp_str.parse::<f64>().is_ok());

        // 5. WriteGate blocks CAL_STORE with isError = true!
        assert_eq!(replies[4]["result"]["isError"], json!(true));
        let gate_txt = replies[4]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(gate_txt.to_ascii_lowercase().contains("gate") || gate_txt.contains("CAL_STORE"));

        // 5b. WriteGate::ReadOnly blocks state-changing commands such as `OUT 10 V`, `OPER`, and 3458A `DCV 10`
        for (target, cmd) in [
            ("calibrator", "OUT 10 V"),
            ("calibrator", "OPER"),
            ("meter_3458a", "DCV 10"),
        ] {
            let r = sess
                .handle_jsonrpc_value(&json!({
                    "jsonrpc": "2.0",
                    "id": 99,
                    "method": "tools/call",
                    "params": {
                        "name": "pandora_manual_readonly_query",
                        "arguments": { "target": target, "query": cmd }
                    }
                }))
                .expect("JSON-RPC reply");
            assert_eq!(
                r["result"]["isError"],
                json!(true),
                "pandora_manual_readonly_query must refuse `{cmd}` on `{target}` under ReadOnly gate: {r}"
            );
        }

        // 6. Release to local marks LocalControlUnknown
        assert_eq!(
            replies[5]["result"]["structuredContent"]["meter_3458a_state"]["state_certainty"],
            json!("local_control_unknown")
        );

        let _ = sess.channels.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn mcp_content_length_framing_roundtrips_cleanly() {
        let sess = McpEngineSession::spawn_standalone(
            "Pandora-Datron",
            "0.6.5",
            CalibratorFamily::Datron4808,
            true,
        );
        let req_str = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": { "name": "pandora_precheck_bench", "arguments": {} }
        }))
        .unwrap();
        let framed = format!("Content-Length: {}\r\n\r\n{}", req_str.len(), req_str);
        let mut out_buf = Vec::new();
        serve_mcp_stdio_with(Cursor::new(framed.into_bytes()), &mut out_buf, |req| {
            sess.handle_jsonrpc_value(req)
        })
        .unwrap();
        let out_s = String::from_utf8(out_buf).unwrap();
        assert!(out_s.starts_with("Content-Length: "));
        let (_, json_body) = out_s.split_once("\r\n\r\n").unwrap();
        let parsed: Value = serde_json::from_str(json_body).unwrap();
        assert_eq!(parsed["id"], json!(99));
        assert_eq!(parsed["result"]["structuredContent"]["ok"], json!(true));
        let _ = sess.channels.cmd_tx.send(EngineCommand::Shutdown);
    }

    fn call_resolve_gate(sess: &McpEngineSession, args: Value) -> Value {
        sess.handle_jsonrpc_value(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "pandora_resolve_operator_gate", "arguments": args }
        }))
        .expect("tools/call always replies")
    }

    #[test]
    fn mcp_resolve_gate_requires_gate_id_and_rejects_a_stale_one() {
        let sess = McpEngineSession::spawn_standalone(
            "Pandora-57xx",
            "0.6.5",
            CalibratorFamily::Fluke5720A,
            false,
        );
        sess.state.lock().unwrap().pending_gate = Some((
            7,
            OperatorGate::ConfirmCalStore {
                shift_report: "DC10V +0.4 ppm".into(),
            },
        ));

        // No gate_id: refused even though exactly one gate is pending.
        let missing = call_resolve_gate(&sess, json!({ "decision": "proceed" }));
        assert_eq!(missing["result"]["isError"], json!(true));
        let text = missing["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("gate_id"), "{text}");
        assert!(sess.state.lock().unwrap().pending_gate.is_some());

        // A gate_id that is not the pending one: refused, pending gate untouched.
        let stale = call_resolve_gate(&sess, json!({ "gate_id": 6, "decision": "proceed" }));
        assert_eq!(stale["result"]["isError"], json!(true));
        assert!(sess.state.lock().unwrap().pending_gate.is_some());

        // The exact gate_id resolves it.
        let ok = call_resolve_gate(&sess, json!({ "gate_id": 7, "decision": "proceed" }));
        assert_ne!(ok["result"]["isError"], json!(true), "{ok}");
        assert!(sess.state.lock().unwrap().pending_gate.is_none());

        let _ = sess.channels.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn mcp_endpoint_bounds_and_export_path_confinement() {
        assert!(parse_endpoint_arg(&json!({
            "backend": "prologix_tcp",
            "host": "192.0.2.10",
            "port": 65536,
            "pad": 22
        }))
        .is_err());
        assert!(parse_endpoint_arg(&json!({
            "backend": "prologix_tcp",
            "host": "192.0.2.10",
            "port": 0,
            "pad": 22
        }))
        .is_err());
        assert!(parse_endpoint_arg(&json!({
            "backend": "prologix_tcp",
            "host": "192.0.2.10",
            "port": 1234,
            "pad": 31
        }))
        .is_err());
        assert!(parse_endpoint_arg(&json!({
            "backend": "prologix_tcp",
            "host": "192.0.2.10",
            "port": 1234,
            "pad": 22
        }))
        .is_ok());

        let sess = McpEngineSession::spawn_standalone(
            "Pandora-57xx",
            "0.6.52",
            CalibratorFamily::Fluke5720A,
            true,
        );
        let escape = sess.handle_jsonrpc_value(&json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "name": "pandora_export_reports",
                "arguments": { "output_dir": "../escape" }
            }
        }));
        assert_eq!(escape.unwrap()["result"]["isError"], json!(true));
        let _ = sess.channels.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn mcp_state_retains_uncapped_bus_events_and_activity_log() {
        let mut state = McpTrackedState::new(CalibratorFamily::Fluke5720A, true);
        for i in 0..600u64 {
            state.apply_event(EngineEvent::Bus(BusEvent {
                seq: i,
                timestamp: Utc::now(),
                backend: "sim".to_string(),
                target: "FL5720A".to_string(),
                direction: pandora_transport::BusDirection::Tx,
                payload: format!("*IDN? {i}"),
                eoi: true,
                stb: None,
                elapsed_us: 10,
            }));
            state.apply_event(EngineEvent::Log {
                timestamp: Utc::now(),
                level: LogLevel::Info,
                message: format!("Activity #{i}"),
            });
        }
        assert_eq!(state.bus_events.len(), 600);
        assert_eq!(state.activity_log.len(), 600);
        assert_eq!(state.bus_events.front().unwrap().seq, 599);
        assert_eq!(state.bus_events.back().unwrap().seq, 0);
        assert_eq!(state.activity_log.front().unwrap().2, "Activity #599");
        assert_eq!(state.activity_log.back().unwrap().2, "Activity #0");
    }

    #[test]
    fn mcp_stdio_rejects_oversized_deeply_nested_and_malformed_frames_and_keeps_serving() {
        let sess = McpEngineSession::spawn_standalone(
            "Pandora-57xx",
            "0.6.83",
            CalibratorFamily::Fluke5720A,
            true,
        );

        let mut input = Vec::new();
        // 1. 4 GB Content-Length with a short body (must not allocate 4 GB or hang)
        input.extend_from_slice(b"Content-Length: 4294967296\r\n\r\n");
        // 2. usize::MAX Content-Length (must not panic with capacity overflow)
        input.extend_from_slice(format!("Content-Length: {}\r\n\r\n", usize::MAX).as_bytes());
        // 3. Invalid non-numeric Content-Length
        input.extend_from_slice(b"Content-Length: not-a-number\r\n\r\n");
        // 4. 100,000 levels of JSON nesting (must not stack-overflow or exit)
        input.extend(std::iter::repeat_n(b'[', 100_000));
        input.extend(std::iter::repeat_n(b']', 100_000));
        input.push(b'\n');
        // 5. Invalid UTF-8 bytes
        input.extend_from_slice(&[0xff, 0xfe, 0xfd, b'\n']);
        // 6. Malformed JSON object
        input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":1,\n");
        // 7. Non-object JSON value
        input.extend_from_slice(b"12345\n");
        // 8. Valid ping request that MUST still be answered after all bad frames!
        input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":42,\"method\":\"ping\"}\n");

        let mut out_buf = Vec::new();
        serve_mcp_stdio_with(Cursor::new(input), &mut out_buf, |req| {
            sess.handle_jsonrpc_value(req)
        })
        .expect("serve_mcp_stdio_with must not fail on malformed frames");

        // Parse every response (both Content-Length framed and newline-delimited)
        let mut out_cursor = Cursor::new(out_buf);
        let mut responses = Vec::new();
        while let Some((val, _)) = read_mcp_frame(&mut out_cursor).unwrap() {
            responses.push(val);
        }
        // 7 bad/invalid frames -> 7 error responses, plus 1 valid ping response = 8 total
        assert_eq!(responses.len(), 8, "responses: {responses:?}");
        for err_r in &responses[..6] {
            assert_eq!(err_r["error"]["code"], json!(-32700), "{err_r}");
        }
        assert_eq!(
            responses[6]["error"]["code"],
            json!(-32600),
            "{}",
            responses[6]
        );
        assert_eq!(responses[7]["id"], json!(42), "{}", responses[7]);
        assert_eq!(responses[7]["result"], json!({}), "{}", responses[7]);

        let _ = sess.channels.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn mcp_stdio_resynchronizes_after_bad_content_length_with_short_body() {
        let sess = McpEngineSession::spawn_standalone(
            "Pandora-57xx",
            "0.6.119",
            CalibratorFamily::Fluke5720A,
            true,
        );

        let mk_framed = |id: u64| {
            let body = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}"#);
            format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
        };

        let mut input = Vec::new();
        // 1. 4 GB Content-Length followed by a short body WITHOUT a trailing newline,
        //    immediately followed by a valid Content-Length framed ping (#101).
        input.extend_from_slice(b"Content-Length: 4294967296\r\n\r\n{\"short\":true}");
        input.extend_from_slice(mk_framed(101).as_bytes());
        // 2. 2^64-1 Content-Length followed by short body + valid ping (#102).
        input.extend_from_slice(b"Content-Length: 18446744073709551615\r\n\r\nshort");
        input.extend_from_slice(mk_framed(102).as_bytes());
        // 3. Negative Content-Length followed by short body + valid ping (#103).
        input.extend_from_slice(b"Content-Length: -5\r\n\r\nshort_neg");
        input.extend_from_slice(mk_framed(103).as_bytes());

        let mut out_buf = Vec::new();
        serve_mcp_stdio_with(Cursor::new(input), &mut out_buf, |req| {
            sess.handle_jsonrpc_value(req)
        })
        .expect("serve_mcp_stdio_with must resync cleanly");

        let mut out_cursor = Cursor::new(out_buf);
        let mut responses = Vec::new();
        while let Some((val, _)) = read_mcp_frame(&mut out_cursor).unwrap() {
            responses.push(val);
        }
        let ids: Vec<u64> = responses
            .iter()
            .filter_map(|r| r.get("id").and_then(|v| v.as_u64()))
            .collect();
        assert_eq!(ids, vec![101, 102, 103], "responses: {responses:?}");

        let _ = sess.channels.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn mcp_stdio_ndjson_client_recovers_after_bad_content_length_frames() {
        let sess = McpEngineSession::spawn_standalone(
            "Pandora-57xx",
            "0.6.125",
            CalibratorFamily::Fluke5720A,
            true,
        );

        let mut input = Vec::new();
        // NDJSON client sends bad Content-Length frames with short bodies (no trailing newline),
        // followed by NDJSON requests including non-"jsonrpc"-first key order.
        input.extend_from_slice(b"Content-Length: 4294967296\r\n\r\n{\"short\":true}");
        input.extend_from_slice(b"{\"id\":201,\"jsonrpc\":\"2.0\",\"method\":\"ping\"}\n");
        input.extend_from_slice(b"Content-Length: 18446744073709551615\r\n\r\nshort");
        input.extend_from_slice(b"{\"jsonrpc\": \"2.0\", \"id\": 202, \"method\": \"ping\"}\n");
        input.extend_from_slice(b"Content-Length: -5\r\n\r\nshort_neg");
        input.extend_from_slice(b"{\"method\":\"ping\",\"id\":203,\"jsonrpc\":\"2.0\"}\n");

        let mut out_buf = Vec::new();
        serve_mcp_stdio_with(Cursor::new(input), &mut out_buf, |req| {
            sess.handle_jsonrpc_value(req)
        })
        .expect("serve_mcp_stdio_with must recover for NDJSON clients");

        // Verify a strict line-based (`readline()`) NDJSON client parses every ping reply cleanly!
        let out_str = String::from_utf8(out_buf).expect("valid utf-8 stdout");
        let parsed_ids: Vec<u64> = out_str
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .filter_map(|v| v.get("id").and_then(|id| id.as_u64()))
            .collect();
        assert_eq!(parsed_ids, vec![201, 202, 203], "stdout:\n{out_str}");

        let _ = sess.channels.cmd_tx.send(EngineCommand::Shutdown);
    }
}
