//! Headless Web UI server and interactive CLI-TUI runner for **Pandora-Gateway**.
//!
//! - `--tui`: Interactive headless terminal UI using `pandora-tui` (works over SSH / Raspberry Pi).
//! - `--headless`: Embedded HTTP status & control server (default `127.0.0.1:6382`) enforcing
//!   `WriteIdempotencyGuard` (`X-Pandora-Request-Id`) so browser reconnects or retried HTTP
//!   requests can never replay instrument writes.

use crate::updater::{APP_GIT_HASH, APP_VERSION_TAG, GATEWAY_BIN_NAME};
use pandora_core::gateway::{
    export_journal_json, record_health_sample, save_gateway_config, spawn_gateway_worker,
    GatewayCommand, GatewayCommandTx, GatewayConnectionOverview, GatewayEvent, GatewayJournalEntry,
    GatewayProfileConfig, GatewayWorkbenchConfig, GpibAddress, GpibBusSnapshot,
    HealthHistorySample, InstrumentIoOp, IoTermination, WriteIdempotencyGuard,
    MAX_GATEWAY_JOURNAL_ENTRIES,
};
use pandora_core::LogLevel;
use pandora_datavisualization::Cell;
use pandora_transport::{E5810AHealthSnapshot, GatewayProfileKind};
use pandora_tui::{
    is_interactive_tty, map_key_event, poll_key_event, render_app_frame, ConfigField,
    ConfigFormEvent, HardwareBadgeKind, HeaderStatus, LogEntryView, ReadoutCard, ReadoutRole,
    SparklineSeries, TerminalSession, TuiAction, TuiFrameModel, TuiPalette, TuiShellState, TuiTab,
    TuiTableColumn, TuiTableModel,
};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Default embedded web UI bind address for `Pandora-Gateway --headless`.
pub const DEFAULT_GATEWAY_WEB_BIND: &str = "0.0.0.0:6382";

/// Shared state mirrored for the headless Web UI and TUI.
pub struct SharedGatewayState {
    pub overview: GatewayConnectionOverview,
    pub bus: GpibBusSnapshot,
    pub last_health: Option<E5810AHealthSnapshot>,
    pub health_history: Vec<HealthHistorySample>,
    pub journal: VecDeque<GatewayJournalEntry>,
    pub idempotency: WriteIdempotencyGuard,
    pub active_profile: GatewayProfileConfig,
}

impl SharedGatewayState {
    pub fn new(profile: GatewayProfileConfig) -> Self {
        Self {
            overview: GatewayConnectionOverview {
                simulated: profile.simulated,
                profile_kind: profile.profile_kind,
                host: profile.host.clone(),
                gpib_interface: profile.gpib_interface.clone(),
                serial_interface: profile.serial_interface.clone(),
                status_message: "Idle".to_string(),
                ..GatewayConnectionOverview::default()
            },
            bus: GpibBusSnapshot::default(),
            last_health: None,
            health_history: Vec::new(),
            journal: VecDeque::new(),
            idempotency: WriteIdempotencyGuard::new(128),
            active_profile: profile,
        }
    }

    pub fn apply_event(&mut self, evt: GatewayEvent) {
        match evt {
            GatewayEvent::OverviewUpdated(ov) => self.overview = ov,
            GatewayEvent::BusStatusUpdated(bus) => self.bus = bus,
            GatewayEvent::HealthUpdated(snap) => {
                record_health_sample(
                    &mut self.health_history,
                    &snap,
                    self.active_profile.health_poll_interval_s,
                );
                self.last_health = Some(snap);
            }
            GatewayEvent::JournalEntry(entry) => {
                self.journal.push_back(entry);
                while self.journal.len() > MAX_GATEWAY_JOURNAL_ENTRIES {
                    self.journal.pop_front();
                }
            }
            _ => {}
        }
    }
}

/// Starts the embedded HTTP Web UI server for `Pandora-Gateway --headless`.
///
/// Mutating `POST /api/io/query` requests MUST include a unique `X-Pandora-Request-Id` header;
/// duplicate or missing tokens are rejected with `409 Conflict` so browser reconnects or
/// retried HTTP requests never replay instrument writes.
pub fn run_gateway_headless_web(
    config: GatewayWorkbenchConfig,
    bind_addr: &str,
) -> Result<(), String> {
    let profile = config.active_profile().clone();
    let channels = spawn_gateway_worker();
    let _ = channels.tx.send(GatewayCommand::Connect(profile.clone()));
    let shared = Arc::new(Mutex::new(SharedGatewayState::new(profile)));

    let shared_drain = Arc::clone(&shared);
    let evt_rx = channels.rx;
    thread::spawn(move || {
        while let Ok(evt) = evt_rx.recv() {
            if let Ok(mut st) = shared_drain.lock() {
                st.apply_event(evt);
            }
        }
    });

    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| format!("Failed to bind Pandora-Gateway Web UI on {bind_addr}: {e}"))?;
    let actual_addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| bind_addr.to_string());
    println!(
        "{GATEWAY_BIN_NAME} {APP_VERSION_TAG} ({APP_GIT_HASH}) headless Web UI listening on {}",
        crate::service_manager::format_reachable_web_url(&actual_addr)
    );
    println!("Press Ctrl+C to stop.");

    for stream in listener.incoming().flatten() {
        let shared_req = Arc::clone(&shared);
        let cmd_tx = channels.tx.clone();
        thread::spawn(move || handle_http_connection(stream, shared_req, cmd_tx));
    }
    Ok(())
}

fn handle_http_connection(
    mut stream: std::net::TcpStream,
    shared: Arc<Mutex<SharedGatewayState>>,
    cmd_tx: GatewayCommandTx,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return;
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let first = req.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    let mut request_id = String::new();
    for line in req.lines().skip(1) {
        if line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("X-Pandora-Request-Id") {
                request_id = v.trim().to_string();
            }
        }
    }

    let (status, content_type, body): (&str, &str, Vec<u8>) = match (method, path) {
        ("GET", "/") => (
            "200 OK",
            "text/html; charset=utf-8",
            render_gateway_web_html(&shared).into_bytes(),
        ),
        ("GET", "/favicon.ico") => ("200 OK", "image/x-icon", crate::branding::ICON_ICO.to_vec()),
        ("GET", "/assets/icon.svg") => (
            "200 OK",
            "image/svg+xml",
            crate::branding::ICON_SVG.to_vec(),
        ),
        ("GET", "/assets/icon.png") => ("200 OK", "image/png", crate::branding::ICON_PNG.to_vec()),
        ("GET", "/assets/logo-dark.svg") => (
            "200 OK",
            "image/svg+xml",
            crate::branding::HORIZONTAL_DARK_SVG.to_vec(),
        ),
        ("GET", "/api/status") => {
            let json = shared
                .lock()
                .ok()
                .and_then(|st| serde_json::to_string_pretty(&st.overview).ok())
                .unwrap_or_else(|| "{}".into());
            ("200 OK", "application/json", json.into_bytes())
        }
        ("GET", "/api/journal") => {
            let json = shared
                .lock()
                .ok()
                .and_then(|st| {
                    let entries: Vec<_> = st.journal.iter().cloned().collect();
                    export_journal_json(&entries, &st.overview.host, false).ok()
                })
                .unwrap_or_else(|| "[]".into());
            ("200 OK", "application/json", json.into_bytes())
        }
        ("POST", "/api/poll-health") => {
            let _ = cmd_tx.send(GatewayCommand::PollHealth);
            (
                "202 Accepted",
                "application/json",
                b"{\"ok\":true,\"queued\":\"poll_health\"}".to_vec(),
            )
        }
        ("POST", "/api/io/query") => {
            let check = shared
                .lock()
                .map_err(|_| "State lock poisoned".to_string())
                .and_then(|mut st| st.idempotency.check_and_record(&request_id));
            match check {
                Ok(()) => {
                    let _ = cmd_tx.send(GatewayCommand::InstrumentIo {
                        address: GpibAddress { pad: 5, sad: None },
                        op: InstrumentIoOp::Query {
                            payload: b"*IDN?".to_vec(),
                            termination: IoTermination::Lf,
                            max_bytes: 1024,
                        },
                        timeout_ms: 3000,
                    });
                    (
                        "202 Accepted",
                        "application/json",
                        b"{\"ok\":true,\"queued\":\"io_query\"}".to_vec(),
                    )
                }
                Err(msg) => (
                    "409 Conflict",
                    "application/json",
                    format!("{{\"ok\":false,\"error\":{:?}}}", msg).into_bytes(),
                ),
            }
        }
        _ => (
            "404 Not Found",
            "application/json",
            b"{\"error\":\"not_found\"}".to_vec(),
        ),
    };

    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&body);
}

fn render_gateway_web_html(shared: &Arc<Mutex<SharedGatewayState>>) -> String {
    let (host, profile, sim, status, fw, srq, ndac, ren, cic) = shared
        .lock()
        .map(|st| {
            (
                st.overview.host.clone(),
                st.overview.profile_kind.display_name().to_string(),
                st.overview.simulated,
                st.overview.status_message.clone(),
                st.overview.firmware_revision.clone(),
                st.bus.srq,
                st.bus.ndac,
                st.bus.ren,
                st.bus.cic,
            )
        })
        .unwrap_or_else(|_| {
            (
                "192.0.2.10".into(),
                GatewayProfileKind::AgilentE5810A.display_name().into(),
                true,
                "Unavailable".into(),
                String::new(),
                false,
                false,
                false,
                false,
            )
        });
    let sim_badge = if sim {
        "<span style='background:#b45309;color:#fff;padding:2px 8px;border-radius:4px'>SIMULATED</span>"
    } else {
        "<span style='background:#15803d;color:#fff;padding:2px 8px;border-radius:4px'>LIVE HARDWARE</span>"
    };
    format!(
        "<!doctype html><html><head><meta charset='utf-8'>\
        <link rel='icon' type='image/svg+xml' href='/assets/icon.svg'>\
        <link rel='icon' href='/favicon.ico'>\
        <title>Pandora Gateway Workbench</title>\
        <style>body{{font-family:system-ui,sans-serif;background:#0f172a;color:#e2e8f0;margin:24px}}\
        .hdr{{display:flex;align-items:center;gap:12px;flex-wrap:wrap;margin-bottom:16px}}\
        .card{{background:#1e293b;border:1px solid #334155;border-radius:8px;padding:16px;margin-bottom:16px}}\
        code{{background:#0f172a;padding:2px 6px;border-radius:4px}}</style></head><body>\
        <div class='hdr'><img src='/assets/logo-dark.svg' alt='Pandora' style='height:28px;width:auto' />\
        <h1 style='margin:0'>Gateway Workbench {APP_VERSION_TAG} {sim_badge}</h1></div>\
        <div class='card'><h3>Connection Overview</h3>\
        <p><b>Profile:</b> {profile}</p><p><b>Host:</b> <code>{host}</code> (UPnP not required)</p>\
        <p><b>Firmware:</b> <code>{fw}</code></p><p><b>Status:</b> {status}</p></div>\
        <div class='card'><h3>GPIB Bus Lines</h3>\
        <p>SRQ={srq} | NDAC={ndac} | REN={ren} | CIC={cic}</p></div>\
        <div class='card'><h3>Endpoints</h3>\
        <p><code>GET /api/status</code> | <code>GET /api/journal</code> | <code>POST /api/poll-health</code> | <code>POST /api/io/query</code> (requires unique <code>X-Pandora-Request-Id</code>)</p></div>\
        </body></html>"
    )
}

fn build_gateway_config_fields(profile: &GatewayProfileConfig) -> Vec<ConfigField> {
    let kind_idx = GatewayProfileKind::ALL
        .iter()
        .position(|k| *k == profile.profile_kind)
        .unwrap_or(0);
    vec![
        ConfigField::section("Gateway Connection Profile"),
        ConfigField::text(
            "gw.name",
            "Profile Name",
            profile.name.clone(),
            "Human-readable profile label",
        ),
        ConfigField::choice(
            "gw.kind",
            "Gateway Kind",
            kind_idx,
            GatewayProfileKind::ALL
                .iter()
                .map(|k| k.display_name().to_string())
                .collect(),
            "Select VXI-11 / Agilent E5810A gateway profile type",
        ),
        ConfigField::toggle(
            "gw.simulated",
            "Simulated Mode",
            profile.simulated,
            "Run against simulated E5810A gateway instead of live hardware",
        ),
        ConfigField::text(
            "gw.host",
            "Gateway Host / IP",
            profile.host.clone(),
            "IPv4 address or hostname of GPIB LAN gateway",
        ),
        ConfigField::number(
            "gw.http_port",
            "HTTP Status Port",
            profile.http_port as f64,
            "",
            1.0,
            65535.0,
            1.0,
            0,
            "HTTP port for read-only E5810A health/XML status",
        ),
        ConfigField::text(
            "gw.gpib_intf",
            "GPIB Interface",
            profile.gpib_interface.clone(),
            "VXI-11 GPIB interface name (default gpib0)",
        ),
        ConfigField::text(
            "gw.serial_intf",
            "Serial Interface",
            profile.serial_interface.clone(),
            "Serial port name (e.g. COM1)",
        ),
        ConfigField::number(
            "gw.timeout_ms",
            "I/O Timeout",
            profile.timeout_ms as f64,
            "ms",
            250.0,
            60000.0,
            500.0,
            0,
            "Per-operation gateway timeout in milliseconds",
        ),
        ConfigField::toggle(
            "gw.e5810a_ext",
            "E5810A Extensions",
            profile.opt_in_e5810a_extensions,
            "Enable opt-in Agilent E5810A HTTP/XML diagnostics",
        ),
        ConfigField::toggle(
            "gw.sicl_lan",
            "SICL-LAN Enabled",
            profile.opt_in_sicl_lan,
            "Enable opt-in SICL-LAN extension layer",
        ),
        ConfigField::number(
            "gw.poll_s",
            "Health Poll Interval",
            profile.health_poll_interval_s as f64,
            "s",
            1.0,
            3600.0,
            5.0,
            0,
            "Seconds between gateway health polls",
        ),
        ConfigField::section("Actions"),
        ConfigField::action(
            "action.reconnect",
            "Apply & Reconnect",
            "Reconnect Gateway",
            "Reconnect gateway worker using updated profile settings",
        ),
        ConfigField::action(
            "action.save",
            "Persist Configuration",
            "Save Gateway Config (Ctrl+S)",
            "Save gateway profiles to local JSON config file",
        ),
    ]
}

/// Runs the interactive headless CLI-TUI for `Pandora-Gateway --tui`.
pub fn run_gateway_tui(mut config: GatewayWorkbenchConfig) -> Result<(), String> {
    if !is_interactive_tty() {
        return Err(
            "Pandora-Gateway --tui requires an interactive terminal (TTY). Use --headless for background daemon mode."
                .into(),
        );
    }
    let profile = config.active_profile().clone();
    let channels = spawn_gateway_worker();
    let _ = channels.tx.send(GatewayCommand::Connect(profile.clone()));
    let mut state = SharedGatewayState::new(profile);
    let mut shell = TuiShellState::new();
    shell.last_feedback = "Ready ([r] Poll Health, [5] Config, [q] Quit)".to_string();
    let palette = TuiPalette::METRIC_DARK;
    let mut session = TerminalSession::enter().map_err(|e| e.to_string())?;
    let mut last_render = Instant::now() - Duration::from_secs(10);

    loop {
        let mut need_redraw = false;
        while let Ok(evt) = channels.rx.try_recv() {
            state.apply_event(evt);
            need_redraw = true;
        }

        match poll_key_event(Duration::from_millis(50)) {
            Ok(Some(key)) => {
                if shell.active_tab == TuiTab::Config && !shell.show_help {
                    let fields = build_gateway_config_fields(&state.active_profile);
                    let (consumed, ev) = shell.config_state.handle_key(key, &fields);
                    if let Some(cfg_ev) = ev {
                        match cfg_ev {
                            ConfigFormEvent::Action { id } => match id.as_str() {
                                "action.reconnect" => {
                                    let _ = channels.tx.send(GatewayCommand::Connect(
                                        state.active_profile.clone(),
                                    ));
                                    shell.config_state.status_msg =
                                        "Reconnecting gateway...".to_string();
                                    shell.last_feedback = shell.config_state.status_msg.clone();
                                }
                                "action.save" => {
                                    if let Some(p) =
                                        config.profiles.get_mut(config.active_profile_idx)
                                    {
                                        *p = state.active_profile.clone();
                                    }
                                    match save_gateway_config(&config, None) {
                                        Ok(path) => {
                                            shell.config_state.dirty = false;
                                            shell.config_state.status_msg =
                                                format!("Saved {}", path.display());
                                            shell.last_feedback =
                                                shell.config_state.status_msg.clone();
                                        }
                                        Err(e) => {
                                            shell.config_state.status_msg =
                                                format!("Save failed: {e}");
                                            shell.last_feedback =
                                                shell.config_state.status_msg.clone();
                                        }
                                    }
                                }
                                _ => {}
                            },
                            ConfigFormEvent::Toggle { id, value } => match id.as_str() {
                                "gw.simulated" => state.active_profile.simulated = value,
                                "gw.e5810a_ext" => {
                                    state.active_profile.opt_in_e5810a_extensions = value
                                }
                                "gw.sicl_lan" => state.active_profile.opt_in_sicl_lan = value,
                                _ => {}
                            },
                            ConfigFormEvent::Choice { id, index, .. } => {
                                if id == "gw.kind" {
                                    if let Some(&k) = GatewayProfileKind::ALL.get(index) {
                                        state.active_profile.profile_kind = k;
                                    }
                                }
                            }
                            ConfigFormEvent::Number { id, value } => match id.as_str() {
                                "gw.http_port" => {
                                    state.active_profile.http_port =
                                        value.round().clamp(1.0, 65535.0) as u16;
                                }
                                "gw.timeout_ms" => {
                                    state.active_profile.timeout_ms =
                                        value.round().clamp(250.0, 60000.0) as u64;
                                }
                                "gw.poll_s" => {
                                    state.active_profile.health_poll_interval_s =
                                        value.round().clamp(1.0, 3600.0) as u32;
                                }
                                _ => {}
                            },
                            ConfigFormEvent::Text { id, value } => match id.as_str() {
                                "gw.name" => state.active_profile.name = value,
                                "gw.host" => state.active_profile.host = value,
                                "gw.gpib_intf" => state.active_profile.gpib_interface = value,
                                "gw.serial_intf" => state.active_profile.serial_interface = value,
                                _ => {}
                            },
                        }
                    }
                    if consumed {
                        need_redraw = true;
                    } else {
                        let action = map_key_event(key);
                        if !shell.apply_action(action) {
                            match action {
                                TuiAction::Quit => break,
                                TuiAction::StartOrRun => {
                                    let _ = channels.tx.send(GatewayCommand::PollHealth);
                                    shell.last_feedback =
                                        "Polled non-mutating gateway health".to_string();
                                }
                                _ => {}
                            }
                        }
                        need_redraw = true;
                    }
                } else {
                    let action = map_key_event(key);
                    if !shell.apply_action(action) {
                        match action {
                            TuiAction::Quit => break,
                            TuiAction::StartOrRun => {
                                let _ = channels.tx.send(GatewayCommand::PollHealth);
                                shell.last_feedback =
                                    "Polled non-mutating gateway health".to_string();
                            }
                            _ => {}
                        }
                    }
                    need_redraw = true;
                }
            }
            Ok(None) => {}
            Err(_) => break,
        }

        if need_redraw || last_render.elapsed() >= Duration::from_millis(300) {
            last_render = Instant::now();
            let (badge, badge_lbl) = if state.overview.simulated {
                (HardwareBadgeKind::Standby, "SIMULATED".to_string())
            } else if state.overview.connected {
                (HardwareBadgeKind::Operate, "LIVE".to_string())
            } else {
                (HardwareBadgeKind::Unknown, "DISCONNECTED".to_string())
            };
            let mut header = HeaderStatus::new("Pandora-Gateway");
            header.hardware_badge = badge;
            header.hardware_state_label = badge_lbl.clone();

            let gw_card = ReadoutCard::new(ReadoutRole::Source, "Gateway Connection")
                .with_reading(
                    state.overview.host.clone(),
                    state.overview.gpib_interface.clone(),
                    format!("FW: {}", state.overview.firmware_revision),
                )
                .with_badge(badge, badge_lbl);
            let bus_card = ReadoutCard::new(ReadoutRole::Reference, "GPIB Bus Lines").with_reading(
                format!(
                    "SRQ:{} NDAC:{} REN:{} CIC:{}",
                    u8::from(state.bus.srq),
                    u8::from(state.bus.ndac),
                    u8::from(state.bus.ren),
                    u8::from(state.bus.cic)
                ),
                format!(
                    "Addr {}",
                    state
                        .bus
                        .controller_addr
                        .map(|a| a.to_string())
                        .unwrap_or_else(|| "?".into())
                ),
                state.bus.source.clone(),
            );
            let temp_card = ReadoutCard::new(ReadoutRole::Status, "Gateway Temperature")
                .with_reading(
                    state
                        .last_health
                        .as_ref()
                        .and_then(|h| h.temperature_c)
                        .map(|t| format!("{t:.1}"))
                        .unwrap_or_else(|| "--".into()),
                    "C",
                    "Read-only HTTP/XML health".to_string(),
                );

            let temp_vals: Vec<f64> = state
                .health_history
                .iter()
                .filter_map(|s| s.temperature_c)
                .collect();
            let sparklines = vec![SparklineSeries::new("Gateway Temp", "C", temp_vals)];

            let columns = vec![
                TuiTableColumn::new("Time", 10),
                TuiTableColumn::new("Category", 12),
                TuiTableColumn::new("Target", 18),
                TuiTableColumn::new("Summary", 42),
            ];
            let rows: Vec<Vec<Cell>> = state
                .journal
                .iter()
                .rev()
                .take(20)
                .map(|e| {
                    vec![
                        Cell::text(e.timestamp_utc.format("%H:%M:%S").to_string()),
                        Cell::text(&e.category),
                        Cell::text(&e.target),
                        Cell::text(&e.summary),
                    ]
                })
                .collect();
            let table = TuiTableModel::new("Gateway Journal", columns, rows);

            let logs: Vec<LogEntryView> = state
                .journal
                .iter()
                .rev()
                .take(10)
                .map(|e| {
                    LogEntryView::new(
                        e.timestamp_utc,
                        if e.error_detail.is_some() {
                            LogLevel::Error
                        } else {
                            LogLevel::Info
                        },
                        format!("[{}] {}", e.category, e.target),
                        &e.summary,
                    )
                })
                .collect();

            let model = TuiFrameModel {
                header,
                status_banner: state.overview.status_message.clone(),
                progress: None,
                readouts: vec![gw_card, bus_card, temp_card],
                sparklines,
                table,
                logs,
                config_fields: build_gateway_config_fields(&state.active_profile),
                extra_footer_hint: Some("[r] Poll Health  [q] Quit".to_string()),
            };
            session
                .terminal_mut()
                .draw(|frame| {
                    render_app_frame(frame, &model, &mut shell, palette);
                })
                .map_err(|e| format!("Gateway TUI draw failed: {e}"))?;
        }
    }
    let _ = session.leave();
    let _ = channels.tx.send(GatewayCommand::Shutdown);
    Ok(())
}
