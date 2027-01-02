//! Standalone **Pandora Parametric Analyzer (PPA)** application (`VI-Tracer` & Delta-Mode).
//!
//! Follows the Pandora independent-application architecture (`DESIGN.md`):
//! - Own executable (`Pandora-PPA`), independent settings (`Pandora-PPA.local.json`)
//! - Non-blocking background `ViTracerWorker` thread with `AtomicBool` emergency stop
//! - Explicit `HardwareStateCertainty`, compliance envelopes, HV > 100 V interlock, safe output-off
//! - Interactive Multi-VI Curve Tracer plots, Virtual Channel Mapping & Rewiring, Delta-Mode
//!   external nanovoltmeter support, GPIB Bus Scanner & Manual I/O console, CSV/JSON/PDF/Excel
//!   export, and rich Markdown offline per-family reference documentation.

pub mod markdown_view;
pub mod multi_vi;
pub mod ppa_cli_tui;
pub mod ppa_datalogger_ui;
pub use pandora_web::ppa_web;
pub mod thermal_sweep_ui;
pub mod wiring_diagram;

use crate::characterization::multi_vi::{
    draw_multi_vi_workspace, ViDisplayLayout, ViMultiDisplayConfig,
};
use crate::theme::{self, Palette, ThemeMode};
use crate::updater::{
    UpdateAvailability, UpdateUiState, APP_GIT_HASH, APP_VERSION_TAG, PPA_BIN_NAME,
    RELEASES_WEB_URL,
};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use pandora_core::vi_tracer::{
    export_family_csv, extract_vi_parameters, spawn_vi_tracer_worker, ManualBusOpKind,
    PpaFaultEntry, PpaHardwareParamConfig, PpaInstrumentRole, PpaServiceProcedure,
    PpaServiceResult, SweepScale, ViCurveFamily, ViCurveTrace, ViSamplePoint, ViTestTopology,
    ViTracerChannels, ViTracerCommand, ViTracerConfig, ViTracerEvent, MAX_PPA_INSTRUMENTS,
};
use pandora_instruments::scanner::GpibScanHit;
use pandora_instruments::smu::sim_dut::{evaluate_sim_dut, SimDutProfile};
use pandora_instruments::smu::{
    DeltaDetectorKind, Hp4142ModuleKind, Keithley2400Model, Keithley2400UnitConfig,
    Keithley2450CommandSet, Keithley2450FilterType, Keithley2450Model, Keithley2450OffMode,
    Keithley2450Terminals, Keithley2600Model, Keithley2600NodeConfig, Keithley6430Option,
    KeithleyElectrometerModel, SmuFamily, SmuInterlockState, SmuSenseMode, SmuSourceMode,
};
use pandora_instruments::HardwareStateCertainty;
use pandora_reporting::{export_family_pdf, export_family_xlsx};
use pandora_transport::{
    default_lxi_raw_port, default_lxi_vxi11_device, resolve_app_path, BusEvent, EndpointConfig,
    LxiTerminator,
};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharWorkspace {
    HardwareSetup,
    ViTracer,
    Datalogger,
    ThermalControlA,
    ThermalControlB,
    ChannelMapping,
    WiringConnections,
    DataTable,
    Service,
    IoStreamLog,
    ReferenceDocs,
}

impl CharWorkspace {
    pub const ALL: [Self; 11] = [
        Self::HardwareSetup,
        Self::ViTracer,
        Self::Datalogger,
        Self::ThermalControlA,
        Self::ThermalControlB,
        Self::ChannelMapping,
        Self::WiringConnections,
        Self::DataTable,
        Self::Service,
        Self::IoStreamLog,
        Self::ReferenceDocs,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::HardwareSetup => "Hardware Setup",
            Self::ViTracer => "VI-Tracer",
            Self::Datalogger => "Datalogger",
            Self::ThermalControlA => "Thermal Control A",
            Self::ThermalControlB => "Thermal Control B",
            Self::ChannelMapping => "Channel Mapping & Rewiring",
            Self::WiringConnections => "Wiring & Connections",
            Self::DataTable => "Data Table & Export",
            Self::Service => "Service & Diagnostics",
            Self::IoStreamLog => "I/O Stream Log",
            Self::ReferenceDocs => "Reference Docs",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocTab {
    Operation,
    Communication,
    Service,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndpointKindUi {
    Simulated,
    Visa,
    Vxi11,
    PrologixEth,
    PrologixUsb,
    LxiRaw,
    LxiVxi11,
}

/// Main `eframe` application state for `Pandora - Characterization`.
pub struct CharacterizationApp {
    pub config: ViTracerConfig,
    /// Per-SMU-family saved configurations so each SMU is treated as an independent instrument
    /// and switching away from (e.g.) HP 4142B and back restores all slot/endpoint/HV settings.
    pub per_smu_configs: Vec<(SmuFamily, ViTracerConfig)>,
    pub workspace: CharWorkspace,
    pub show_panels: bool,
    pub theme_mode: ThemeMode,
    pub ui_zoom: f32,
    pub button_affordance: theme::ButtonAffordanceStyle,
    pub zoom_controller: theme::UiZoomController,
    pub fullscreen_mode: bool,
    pub options_drawer_open: bool,
    pub style_dirty: bool,
    pub running: bool,
    pub state_certainty: HardwareStateCertainty,
    pub last_idn: String,
    pub status_banner: String,
    pub last_error: Option<String>,
    pub active_family: Option<ViCurveFamily>,
    pub live_traces: Vec<ViCurveTrace>,
    pub reference_traces: Vec<ViCurveTrace>,
    pub multi_vi: ViMultiDisplayConfig,
    pub last_sample: Option<ViSamplePoint>,
    pub log_y_axis: bool,
    pub show_compliance_markers: bool,
    pub selected_trace_filter: Option<usize>,
    pub bus_events: std::collections::VecDeque<BusEvent>,
    pub bus_filter: String,
    pub fault_history: Vec<PpaFaultEntry>,
    pub service_history: Vec<PpaServiceResult>,
    pub add_inst_family: SmuFamily,
    pub add_inst_role: PpaInstrumentRole,
    pub add_dmm_kind: DeltaDetectorKind,
    pub doc_family: SmuFamily,
    pub doc_tab: DocTab,
    pub about_modal_open: bool,
    pub lab_config_ui: crate::panels::lab_config::LabConfigUiState,
    pub thermal_control_a: thermal_sweep_ui::ThermalSweepUiState,
    pub thermal_control_b: thermal_sweep_ui::ThermalSweepUiState,
    pub datalogger_ui: ppa_datalogger_ui::PpaDataloggerUiState,
    pub thermal_sync: pandora_core::ppa_datalogger::SharedThermalSync,
    /// Result of the operator-initiated "Check for Updates" query (never run automatically).
    pub update_check_state: Arc<Mutex<UpdateUiState>>,
    // Endpoint editing buffers
    endpoint_kind: EndpointKindUi,
    visa_resource: String,
    lan_host: String,
    lan_port: u16,
    lan_intf: String,
    usb_port: String,
    gpib_pad: u8,
    lxi_port: u16,
    lxi_terminator: LxiTerminator,
    lxi_device: String,
    // Delta-mode external detector endpoint buffers
    det_endpoint_kind: EndpointKindUi,
    det_visa_resource: String,
    det_lan_host: String,
    det_lan_port: u16,
    det_usb_port: String,
    det_gpib_pad: u8,
    det_lxi_port: u16,
    det_lxi_terminator: LxiTerminator,
    det_lxi_device: String,
    // I/O Stream Log subtab, GPIB Bus Scanner & Manual I/O Console
    io_subtab: usize,
    scan_start_pad: u8,
    scan_end_pad: u8,
    scan_probe_scpi: bool,
    scan_running: bool,
    scan_progress_pad: u8,
    scan_hits: Vec<GpibScanHit>,
    manual_target_idx: usize,
    manual_cmd_input: String,
    manual_timeout_ms: u64,
    manual_last_reply: Option<(bool, String)>,
    channels: ViTracerChannels,
}

impl CharacterizationApp {
    pub fn new(smoke: bool) -> Self {
        let mut config = Self::load_local_config().unwrap_or_default();
        if smoke {
            config = ViTracerConfig::preset_for(
                SmuFamily::Keithley2600Series,
                ViTestTopology::ThreeTerminalBjtOutput,
            );
        }
        config.ensure_default_instrument();
        config.sync_selected_to_primary();
        let initial_zoom = config.ui_zoom.clamp(0.75, 2.25);
        let initial_theme = if config.dark_theme {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        let channels = spawn_vi_tracer_worker();
        let thermal_sync = pandora_core::ppa_datalogger::SharedThermalSync::default();
        let mut app = Self {
            doc_family: config.family,
            endpoint_kind: EndpointKindUi::Simulated,
            visa_resource: config.family.default_visa_resource().to_string(),
            lan_host: "192.0.2.26".to_string(),
            lan_port: 1234,
            lan_intf: "gpib0".to_string(),
            usb_port: "COM4".to_string(),
            gpib_pad: config.family.default_gpib_pad(),
            lxi_port: default_lxi_raw_port(),
            lxi_terminator: LxiTerminator::Lf,
            lxi_device: default_lxi_vxi11_device(),
            det_endpoint_kind: EndpointKindUi::Simulated,
            det_visa_resource: "GPIB0::7::INSTR".to_string(),
            det_lan_host: "192.0.2.26".to_string(),
            det_lan_port: 1234,
            det_usb_port: "COM4".to_string(),
            det_gpib_pad: config.delta_mode.detector.default_gpib_pad(),
            det_lxi_port: default_lxi_raw_port(),
            det_lxi_terminator: LxiTerminator::Lf,
            det_lxi_device: default_lxi_vxi11_device(),
            io_subtab: 0,
            scan_start_pad: 1,
            scan_end_pad: 30,
            scan_probe_scpi: true,
            scan_running: false,
            scan_progress_pad: 0,
            scan_hits: Vec::new(),
            manual_target_idx: 0,
            manual_cmd_input: "*IDN?".to_string(),
            manual_timeout_ms: 3000,
            manual_last_reply: None,
            per_smu_configs: vec![(config.family, config.clone())],
            config,
            workspace: CharWorkspace::ViTracer,
            show_panels: true,
            theme_mode: initial_theme,
            ui_zoom: initial_zoom,
            button_affordance: theme::ButtonAffordanceStyle::default(),
            zoom_controller: theme::UiZoomController::default(),
            fullscreen_mode: false,
            options_drawer_open: false,
            style_dirty: true,
            running: false,
            state_certainty: HardwareStateCertainty::Verified,
            last_idn: "Not queried yet (Simulated ready)".to_string(),
            status_banner:
                "STANDBY — Select instrument, verify channel mapping & compliance, then Run Sweep."
                    .to_string(),
            last_error: None,
            active_family: None,
            live_traces: Vec::new(),
            reference_traces: Vec::new(),
            multi_vi: ViMultiDisplayConfig::default(),
            last_sample: None,
            log_y_axis: false,
            show_compliance_markers: true,
            selected_trace_filter: None,
            bus_events: std::collections::VecDeque::new(),
            bus_filter: String::new(),
            fault_history: Vec::new(),
            service_history: Vec::new(),
            add_inst_family: SmuFamily::Keithley2400,
            add_inst_role: PpaInstrumentRole::SecondaryStep,
            add_dmm_kind: DeltaDetectorKind::KeithleyDmm6500,
            doc_tab: DocTab::Operation,
            about_modal_open: false,
            lab_config_ui: crate::panels::lab_config::LabConfigUiState::default(),
            thermal_control_a: thermal_sweep_ui::ThermalSweepUiState::new(),
            thermal_control_b: thermal_sweep_ui::ThermalSweepUiState::new_channel_b(),
            datalogger_ui: ppa_datalogger_ui::PpaDataloggerUiState::new(thermal_sync.clone()),
            thermal_sync,
            update_check_state: Arc::new(Mutex::new(UpdateUiState::Idle)),
            channels,
        };
        app.sync_endpoint_buffers_from_config();
        app.multi_vi.sync_with_instrument(&app.config);
        app
    }

    fn store_path() -> PathBuf {
        resolve_app_path(std::path::Path::new("Pandora-PPA.local.json"))
    }

    fn load_local_config() -> Option<ViTracerConfig> {
        let primary = Self::store_path();
        if let Ok(text) = std::fs::read_to_string(&primary) {
            if let Some(cfg) = Self::parse_config_text(&text) {
                return Some(cfg);
            }
        }
        // Migrate legacy Pandora-Characterization.local.json if present
        let legacy = resolve_app_path(std::path::Path::new("Pandora-Characterization.local.json"));
        let text = std::fs::read_to_string(legacy).ok()?;
        Self::parse_config_text(&text)
    }

    /// Reads the saved setup: an older layout is upgraded in memory; a newer one is refused (and
    /// reported), so the setup falls back to the defaults rather than a half-read file.
    fn parse_config_text(text: &str) -> Option<ViTracerConfig> {
        let raw: serde_json::Value = serde_json::from_str(text).ok()?;
        match pandora_core::record_upgrade::upgrade_ppa_settings_value(raw) {
            Ok((v, _)) => serde_json::from_value(v).ok(),
            Err(e) => {
                eprintln!("Pandora-PPA.local.json: not loaded: {e}");
                None
            }
        }
    }

    fn save_local_config(&self) {
        let mut snap = self.config.clone();
        snap.ui_zoom = self.ui_zoom.clamp(0.75, 2.25);
        snap.dark_theme = self.theme_mode == ThemeMode::Dark;
        snap.sync_primary_to_selected();
        let path = Self::store_path();
        match serde_json::to_string_pretty(&snap) {
            Ok(json) => {
                let tmp = path.with_extension("json.tmp");
                let res = std::fs::write(&tmp, &json)
                    .and_then(|()| std::fs::rename(&tmp, &path))
                    .or_else(|_| {
                        let _ = std::fs::remove_file(&tmp);
                        std::fs::write(&path, &json)
                    });
                if let Err(e) = res {
                    eprintln!(
                        "Pandora-PPA.local.json: failed to save {}: {e}",
                        path.display()
                    );
                }
            }
            Err(e) => {
                eprintln!("Pandora-PPA.local.json: serialization failed: {e}");
            }
        }
    }

    pub fn set_fullscreen(&mut self, ctx: &egui::Context, enabled: bool) {
        self.fullscreen_mode = enabled;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(enabled));
    }

    pub fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        let next = !self.fullscreen_mode;
        self.set_fullscreen(ctx, next);
    }

    pub fn select_instrument(&mut self, idx: usize) {
        self.config.ensure_default_instrument();
        if idx < self.config.instruments.len() {
            self.config.sync_primary_to_selected();
            self.config.selected_instrument_idx = idx;
            self.config.sync_selected_to_primary();
            self.doc_family = self.config.family;
            if let Some(inst) = self.config.instruments.get(idx) {
                if let Some(idn) = &inst.last_idn {
                    self.last_idn = idn.clone();
                } else {
                    self.last_idn = format!("Not queried yet ({})", inst.endpoint.bus_summary());
                }
            }
            self.sync_endpoint_buffers_from_config();
            self.multi_vi.sync_with_instrument(&self.config);
            self.save_local_config();
        }
    }

    fn dispatch_service_procedure(&mut self, inst_idx: usize, procedure: PpaServiceProcedure) {
        self.config.ensure_default_instrument();
        if let Some(inst) = self.config.instruments.get(inst_idx) {
            let _ = self
                .channels
                .cmd_tx
                .send(ViTracerCommand::RunServiceProcedure {
                    instrument_id: inst.id,
                    instrument_label: inst.alias.clone(),
                    family: inst.family,
                    endpoint: inst.endpoint.clone(),
                    procedure,
                });
            self.status_banner = format!("Running {} on {}...", procedure.label(), inst.alias);
        }
    }

    fn sync_endpoint_buffers_from_config(&mut self) {
        match &self.config.endpoint {
            EndpointConfig::Simulated { pad, .. } => {
                self.endpoint_kind = EndpointKindUi::Simulated;
                self.gpib_pad = *pad;
            }
            EndpointConfig::Visa { resource } => {
                self.endpoint_kind = EndpointKindUi::Visa;
                self.visa_resource = resource.clone();
            }
            EndpointConfig::Vxi11Lan {
                host,
                interface,
                pad,
                ..
            } => {
                self.endpoint_kind = EndpointKindUi::Vxi11;
                self.lan_host = host.clone();
                self.lan_intf = interface.clone();
                self.gpib_pad = *pad;
            }
            EndpointConfig::PrologixEthernet {
                host, port, pad, ..
            } => {
                self.endpoint_kind = EndpointKindUi::PrologixEth;
                self.lan_host = host.clone();
                self.lan_port = *port;
                self.gpib_pad = *pad;
            }
            EndpointConfig::PrologixUsb { port_name, pad, .. } => {
                self.endpoint_kind = EndpointKindUi::PrologixUsb;
                self.usb_port = port_name.clone();
                self.gpib_pad = *pad;
            }
            EndpointConfig::LxiRaw {
                host,
                port,
                terminator,
            } => {
                self.endpoint_kind = EndpointKindUi::LxiRaw;
                self.lan_host = host.clone();
                self.lxi_port = *port;
                self.lxi_terminator = *terminator;
            }
            EndpointConfig::LxiVxi11 { host, device } => {
                self.endpoint_kind = EndpointKindUi::LxiVxi11;
                self.lan_host = host.clone();
                self.lxi_device = device.clone();
            }
        }
    }

    fn apply_endpoint_buffers_to_config(&mut self) {
        self.config.endpoint = match self.endpoint_kind {
            EndpointKindUi::Simulated => EndpointConfig::Simulated {
                profile: self.config.family.short_label().to_string(),
                pad: self.gpib_pad,
            },
            EndpointKindUi::Visa => EndpointConfig::Visa {
                resource: self.visa_resource.trim().to_string(),
            },
            EndpointKindUi::Vxi11 => EndpointConfig::Vxi11Lan {
                host: self.lan_host.trim().to_string(),
                interface: self.lan_intf.trim().to_string(),
                pad: self.gpib_pad,
                sad: None,
            },
            EndpointKindUi::PrologixEth => EndpointConfig::PrologixEthernet {
                host: self.lan_host.trim().to_string(),
                port: self.lan_port,
                pad: self.gpib_pad,
                sad: None,
            },
            EndpointKindUi::PrologixUsb => EndpointConfig::PrologixUsb {
                port_name: self.usb_port.trim().to_string(),
                baud_rate: 115_200,
                pad: self.gpib_pad,
                sad: None,
            },
            EndpointKindUi::LxiRaw => EndpointConfig::LxiRaw {
                host: self.lan_host.trim().to_string(),
                port: self.lxi_port.max(1),
                terminator: self.lxi_terminator,
            },
            EndpointKindUi::LxiVxi11 => {
                let dev = self.lxi_device.trim();
                EndpointConfig::LxiVxi11 {
                    host: self.lan_host.trim().to_string(),
                    device: if dev.is_empty() {
                        default_lxi_vxi11_device()
                    } else {
                        dev.to_string()
                    },
                }
            }
        };
        self.save_local_config();
    }

    /// Populates a deterministic simulated curve family immediately (used by `--smoke` and demo).
    pub fn seed_demo_sweep(&mut self) {
        let sweep_vals = self.config.primary_sweep_values();
        let step_vals = self.config.step_values();
        let mut traces = Vec::new();
        let mut seed = 0usize;
        for (t_idx, &sv) in step_vals.iter().enumerate() {
            let label = if self.config.secondary.enabled {
                let p = self.config.topology.step_param_name();
                if self.config.secondary.source_mode == SmuSourceMode::Current {
                    format!("{p} = {:.1} µA", sv * 1e6)
                } else {
                    format!("{p} = {:.2} V", sv)
                }
            } else {
                "Primary Sweep".to_string()
            };
            let mut pts = Vec::new();
            for (p_idx, &lvl) in sweep_vals.iter().enumerate() {
                let r = evaluate_sim_dut(
                    self.config.sim_dut,
                    self.config.primary.source_mode,
                    lvl,
                    self.config.primary.compliance_limit,
                    sv,
                    seed,
                );
                seed += 1;
                pts.push(ViSamplePoint {
                    run_id: 1,
                    trace_idx: t_idx,
                    point_idx: p_idx,
                    timestamp: r.timestamp,
                    step_value: sv,
                    v_forced: r.v_forced,
                    v_measured: r.v_measured,
                    i_measured: r.i_measured,
                    power_w: r.power_w,
                    compliance_hit: r.compliance_hit,
                    annotation: None,
                });
            }
            traces.push(ViCurveTrace {
                trace_idx: t_idx,
                step_value: sv,
                label,
                points: pts,
            });
        }
        self.last_sample = traces.last().and_then(|t| t.points.last()).cloned();
        let extracted = extract_vi_parameters(self.config.topology, &traces);
        self.live_traces = traces.clone();
        self.active_family = Some(ViCurveFamily {
            run_id: 1,
            started_at: chrono::Utc::now(),
            completed_at: Some(chrono::Utc::now()),
            family: self.config.family,
            topology: self.config.topology,
            simulated: true,
            traces,
            extracted,
        });
    }

    fn apply_detector_endpoint_buffers(&mut self) {
        self.config.delta_mode.detector_endpoint = match self.det_endpoint_kind {
            EndpointKindUi::Simulated => EndpointConfig::Simulated {
                profile: self.config.delta_mode.detector.short_label().to_string(),
                pad: self.det_gpib_pad,
            },
            EndpointKindUi::Visa => EndpointConfig::Visa {
                resource: self.det_visa_resource.trim().to_string(),
            },
            EndpointKindUi::Vxi11 => EndpointConfig::Vxi11Lan {
                host: self.det_lan_host.trim().to_string(),
                interface: "gpib0".to_string(),
                pad: self.det_gpib_pad,
                sad: None,
            },
            EndpointKindUi::PrologixEth => EndpointConfig::PrologixEthernet {
                host: self.det_lan_host.trim().to_string(),
                port: self.det_lan_port,
                pad: self.det_gpib_pad,
                sad: None,
            },
            EndpointKindUi::PrologixUsb => EndpointConfig::PrologixUsb {
                port_name: self.det_usb_port.trim().to_string(),
                baud_rate: 115_200,
                pad: self.det_gpib_pad,
                sad: None,
            },
            EndpointKindUi::LxiRaw => EndpointConfig::LxiRaw {
                host: self.det_lan_host.trim().to_string(),
                port: self.det_lxi_port.max(1),
                terminator: self.det_lxi_terminator,
            },
            EndpointKindUi::LxiVxi11 => {
                let dev = self.det_lxi_device.trim();
                EndpointConfig::LxiVxi11 {
                    host: self.det_lan_host.trim().to_string(),
                    device: if dev.is_empty() {
                        default_lxi_vxi11_device()
                    } else {
                        dev.to_string()
                    },
                }
            }
        };
        self.save_local_config();
    }

    fn clear_all_measurement_data(&mut self) {
        self.active_family = None;
        self.live_traces.clear();
        self.reference_traces.clear();
        self.last_sample = None;
        self.selected_trace_filter = None;
        self.status_banner = "Cleared all captured sweep data and reference traces.".to_string();
    }

    fn drain_events(&mut self) {
        let mut batch = Vec::new();
        while let Ok(ev) = self.channels.ev_rx.try_recv() {
            batch.push(ev);
        }
        for ev in batch {
            self.handle_event(ev);
        }
    }

    fn handle_event(&mut self, ev: ViTracerEvent) {
        match ev {
            ViTracerEvent::RunStarted { run_id, .. } => {
                self.running = true;
                self.last_error = None;
                self.live_traces.clear();
                self.status_banner = format!("SWEEPING (Run #{run_id})...");
            }
            ViTracerEvent::TraceStarted {
                trace_idx,
                step_value,
                label,
                ..
            } => {
                self.live_traces.push(ViCurveTrace {
                    trace_idx,
                    step_value,
                    label,
                    points: Vec::new(),
                });
            }
            ViTracerEvent::SampleMeasured(pt) => {
                if let Some(tr) = self.live_traces.get_mut(pt.trace_idx) {
                    tr.points.push(pt.clone());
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
                self.status_banner = if aborted {
                    format!("ABORTED (Run #{run_id}) — All SMU outputs OFF.")
                } else {
                    format!(
                        "COMPLETE (Run #{run_id}) — {} pts across {} trace(s); outputs OFF.",
                        family.extracted.total_points,
                        family.traces.len()
                    )
                };
                self.active_family = Some(family);
            }
            ViTracerEvent::IdentityResult { idn, hp4142_slots } => {
                if self.config.family == SmuFamily::Keithley2400 {
                    if let Some(m) = Keithley2400Model::detect_from_idn(&idn) {
                        if let Some(u) = self.config.k2400_series.units.first_mut() {
                            u.model = m;
                        }
                    }
                } else if self.config.family == SmuFamily::Keithley2600Series {
                    if let Some(m) = Keithley2600Model::detect_from_idn(&idn) {
                        if let Some(n) = self.config.k2600_series.nodes.first_mut() {
                            n.model = m;
                        }
                    }
                }
                self.last_idn = idn.clone();
                if let Some(inst) = self
                    .config
                    .instruments
                    .get_mut(self.config.selected_instrument_idx)
                {
                    inst.last_idn = Some(idn);
                }
                if let Some(slots) = hp4142_slots {
                    self.config.hp4142_slots = slots;
                }
                self.config.sync_primary_to_selected();
                self.multi_vi.sync_with_instrument(&self.config);
                self.status_banner = "Instrument identity verified.".to_string();
            }
            ViTracerEvent::ServiceResult(res) => {
                if res.procedure == PpaServiceProcedure::QueryIdentity && res.passed {
                    if let Some(inst) = self
                        .config
                        .instruments
                        .iter_mut()
                        .find(|i| i.id == res.instrument_id)
                    {
                        inst.last_idn = Some(res.raw_reply.clone());
                    }
                    if self
                        .config
                        .instruments
                        .get(self.config.selected_instrument_idx)
                        .is_some_and(|i| i.id == res.instrument_id)
                    {
                        self.last_idn = res.raw_reply.clone();
                    }
                }
                self.status_banner = format!("[{}] {}", res.instrument_label, res.summary);
                if !res.passed {
                    self.last_error = Some(res.summary.clone());
                }
                self.service_history.push(res);
            }
            ViTracerEvent::FaultRecorded(fault) => {
                self.last_error = Some(format!(
                    "[{}] {}: {}",
                    fault.instrument_label, fault.code, fault.message
                ));
                self.fault_history.push(fault);
            }
            ViTracerEvent::ManualBusResult {
                op,
                target,
                reply,
                elapsed_ms,
            } => match reply {
                Ok(txt) => {
                    self.manual_last_reply =
                        Some((true, format!("[{op} -> {target} in {elapsed_ms} ms] {txt}")));
                }
                Err(e) => {
                    self.manual_last_reply = Some((
                        false,
                        format!("[{op} -> {target} FAILED in {elapsed_ms} ms] {e}"),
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
                    format!("GPIB bus scan cancelled ({total_hits} instrument(s) found).")
                } else {
                    format!("GPIB bus scan complete — {total_hits} instrument(s) found.")
                };
            }
            ViTracerEvent::HardwareState(cert) => {
                self.state_certainty = cert;
            }
            ViTracerEvent::Bus(ev) => {
                self.bus_events.push_back(ev);
            }
            ViTracerEvent::StatusMessage(msg) => {
                pandora_transport::append_activity_log_entry(chrono::Utc::now(), "Info", &msg);
                self.status_banner = msg;
            }
            ViTracerEvent::Error(err) => {
                pandora_transport::append_activity_log_entry(chrono::Utc::now(), "Error", &err);
                self.running = false;
                self.last_error = Some(err.clone());
                self.status_banner = format!("FAULT: {err}");
                let (inst_id, inst_lbl) = self
                    .config
                    .instruments
                    .get(self.config.selected_instrument_idx)
                    .map(|i| (i.id, i.alias.clone()))
                    .unwrap_or_else(|| (1, self.config.active_instrument_summary()));
                self.fault_history.push(PpaFaultEntry {
                    timestamp: chrono::Utc::now(),
                    instrument_id: inst_id,
                    instrument_label: inst_lbl,
                    source: "Engine / Session".to_string(),
                    code: "ERR".to_string(),
                    message: err,
                });
            }
        }
    }

    pub fn update_ui(&mut self, ctx: &egui::Context) {
        self.config.ensure_default_instrument();
        self.drain_events();
        self.thermal_control_a.poll_events(ctx);
        self.thermal_control_b.poll_events(ctx);
        if let Ok(mut a) = self.thermal_sync.channel_a.lock() {
            *a = self.thermal_control_a.live_sync_snapshot();
        }
        if let Ok(mut b) = self.thermal_sync.channel_b.lock() {
            *b = self.thermal_control_b.live_sync_snapshot();
        }
        self.datalogger_ui.poll_events(ctx);

        // Global shortcuts matching 57xx / 3458A: smooth multitouch pinch & Ctrl+Wheel UI Scale, F11 Full-Screen, Ctrl+B Panels
        let (zoom_dirty, zoom_persist) = self.zoom_controller.update(ctx, &mut self.ui_zoom);
        if zoom_dirty {
            self.style_dirty = true;
        }
        if zoom_persist {
            self.save_local_config();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.toggle_fullscreen(ctx);
        }
        if !ctx.wants_keyboard_input()
            && ctx
                .input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::B))
        {
            self.show_panels = !self.show_panels;
        }

        if self.style_dirty {
            theme::apply_theme_with_options(
                ctx,
                self.theme_mode,
                self.ui_zoom,
                theme::DEFAULT_UI_FONT_SIZE,
                self.button_affordance,
            );
            self.style_dirty = false;
        }
        let pal = Palette::for_mode(self.theme_mode);

        // 1. Top Command Bar
        egui::TopBottomPanel::top("char_top_bar")
            .frame(
                egui::Frame::new()
                    .fill(pal.top_bar_bg)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .stroke(Stroke::new(1.0_f32, pal.top_bar_border)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(if self.show_panels {
                            "◀ Panels"
                        } else {
                            "▶ Panels"
                        })
                        .clicked()
                    {
                        self.show_panels = !self.show_panels;
                    }
                    ui.separator();
                    ui.label(RichText::new("Pandora").strong().size(16.0).color(pal.cyan));
                    ui.label(
                        RichText::new(format!("Parametric Analyzer (PPA) ({APP_VERSION_TAG})"))
                            .size(13.5)
                            .color(pal.text_secondary),
                    );
                    ui.separator();

                    let issues = self.config.validate();
                    let smu_will_run = self.config.smu_sweep_active && self.config.has_any_smu();
                    let has_errors = smu_will_run && issues.iter().any(|i| i.is_error);
                    let any_running = self.running
                        || self.datalogger_ui.running
                        || self.thermal_control_a.running
                        || self.thermal_control_b.running;
                    let any_active = smu_will_run
                        || self.config.datalogger_active
                        || self.thermal_control_a.config.active
                        || self.thermal_control_b.config.active;

                    let run_btn = egui::Button::new(
                        RichText::new(if any_running {
                            "⏳ Running..."
                        } else {
                            "▶ Run"
                        })
                        .strong()
                        .color(Color32::WHITE),
                    )
                    .fill(if any_running || has_errors || !any_active {
                        pal.border
                    } else {
                        Color32::from_rgb(16, 128, 96)
                    });
                    if ui
                        .add_enabled(!any_running && !has_errors && any_active, run_btn)
                        .on_hover_text(
                            "Unified Run: starts all activated subsystems (VI-Tracer SMU Sweep, Datalogger, Thermal Control A/B) together.",
                        )
                        .clicked()
                    {
                        self.save_local_config();
                        self.thermal_control_a.start_if_active_and_idle();
                        self.thermal_control_b.start_if_active_and_idle();
                        if self.config.datalogger_active {
                            self.datalogger_ui.start_logging(&self.config);
                        }
                        if smu_will_run {
                            let _ = self
                                .channels
                                .cmd_tx
                                .send(ViTracerCommand::RunSweep(Box::new(self.config.clone())));
                        }
                    }

                    if ui
                        .add_enabled(any_running, egui::Button::new("⏹ Stop"))
                        .on_hover_text(
                            "Unified Stop: cleanly stops VI-Tracer, Datalogger, and Thermal Control A/B.",
                        )
                        .clicked()
                    {
                        self.channels.emergency_stop.store(true, Ordering::SeqCst);
                        let _ = self.channels.cmd_tx.send(ViTracerCommand::StopSweep);
                        self.datalogger_ui.stop();
                        self.thermal_control_a.emergency_off();
                        self.thermal_control_b.emergency_off();
                    }

                    let emg_btn = egui::Button::new(
                        RichText::new("Reset All (Esc)")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.hv_danger);
                    let esc_pressed = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
                    if ui
                        .add(emg_btn)
                        .on_hover_text(
                            "Reset All: abort sweep, force all active SMU outputs OFF, send dialect-specific GPIB Clear/Reset, and return to Start/Idle",
                        )
                        .clicked()
                        || esc_pressed
                    {
                        self.channels.emergency_stop.store(true, Ordering::SeqCst);
                        self.running = false;
                        self.thermal_control_a.emergency_off();
        self.thermal_control_b.emergency_off();
        self.datalogger_ui.stop();
                        let targets: Vec<_> = self
                            .config
                            .active_instruments()
                            .into_iter()
                            .map(|(_, inst)| {
                                (
                                    inst.id,
                                    inst.alias.clone(),
                                    inst.family,
                                    inst.endpoint.clone(),
                                )
                            })
                            .collect();
                        if targets.len() > 1 {
                            let _ = self
                                .channels
                                .cmd_tx
                                .send(ViTracerCommand::EmergencyAllOutputsOff(targets));
                        } else {
                            let _ = self
                                .channels
                                .cmd_tx
                                .send(ViTracerCommand::EmergencyOutputsOff(
                                    self.config.family,
                                    self.config.endpoint.clone(),
                                ));
                        }
                    }

                    ui.separator();
                    if ui
                        .checkbox(&mut self.config.allow_hv_above_100v, "HV >100V Unlock")
                        .changed()
                    {
                        self.save_local_config();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let opt_btn = egui::Button::new(
                            RichText::new(if self.options_drawer_open {
                                "⚙ Options ✕"
                            } else {
                                "⚙ Options"
                            })
                            .strong(),
                        )
                        .fill(if self.options_drawer_open {
                            pal.accent
                        } else {
                            pal.card_alt_bg
                        });
                        if ui
                            .add(opt_btn)
                            .on_hover_text(
                                "Global Options: Theme, UI Scale (75–225%), Full-Screen, Config/Data Export & Import, Updates",
                            )
                            .clicked()
                        {
                            self.options_drawer_open = !self.options_drawer_open;
                        }
                        if ui
                            .button(if self.fullscreen_mode {
                                "🗗 Windowed"
                            } else {
                                "⛶ Full Screen"
                            })
                            .on_hover_text("Toggle Full-Screen window mode (F11)")
                            .clicked()
                        {
                            self.toggle_fullscreen(ctx);
                        }
                        if ui.button("ℹ About").clicked() {
                            self.about_modal_open = !self.about_modal_open;
                        }
                        if ui
                            .button(if self.lab_config_ui.open {
                                "Lab Config ✕"
                            } else {
                                "Lab Config"
                            })
                            .on_hover_text(
                                "Open Lab Configuration (Lab details, standardized T/RH/P sensors, optional location weather, and analysis/graph/report inclusion)",
                            )
                            .clicked()
                        {
                            self.lab_config_ui.open = !self.lab_config_ui.open;
                        }
                        let (badge_txt, badge_col) = match &self.state_certainty {
                            HardwareStateCertainty::Verified => {
                                if self.running {
                                    ("SWEEPING", pal.source_digits)
                                } else {
                                    ("STANDBY", pal.good)
                                }
                            }
                            HardwareStateCertainty::LocalControlUnknown => {
                                ("LOCAL (STATE UNKNOWN)", pal.source_digits)
                            }
                            HardwareStateCertainty::Unknown { .. } => ("STATE UNKNOWN", pal.fail),
                        };
                        ui.label(RichText::new(badge_txt).strong().color(badge_col));
                    });
                });
            });

        // 2. Matched Live Readout Deck & Multi-Instrument Status Tabs (up to 32 instruments)
        egui::TopBottomPanel::top("char_readout_deck")
            .frame(
                egui::Frame::new()
                    .fill(pal.readout_bg)
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show(ctx, |ui| {
                let total_inst = self.config.instruments.len();
                let active_inst = self.config.active_instruments().len();
                let mut switch_to_idx: Option<usize> = None;

                // Top instrument tabs strip (shown whenever multiple instruments are configured,
                // plus compact active-instrument summary badge matching 57xx status screen)
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "INSTRUMENTS: {active_inst} active / {total_inst} configured (max {MAX_PPA_INSTRUMENTS})"
                        ))
                        .strong()
                        .size(11.2)
                        .color(pal.text_muted),
                    );
                    if total_inst > 1 {
                        ui.separator();
                        egui::ScrollArea::horizontal()
                            .id_salt("ppa_top_instrument_tabs")
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for (idx, inst) in self.config.instruments.iter().enumerate() {
                                        let is_sel = idx == self.config.selected_instrument_idx;
                                        let dot = if inst.enabled { "●" } else { "○" };
                                        let dot_col = if !inst.enabled {
                                            pal.text_muted
                                        } else if self.running && is_sel {
                                            pal.source_digits
                                        } else {
                                            pal.good
                                        };
                                        let label = format!(
                                            "{dot} #{} {} [{}]",
                                            idx + 1,
                                            inst.alias,
                                            inst.role.short_badge()
                                        );
                                        let btn = egui::Button::new(
                                            RichText::new(label)
                                                .size(11.5)
                                                .strong()
                                                .color(if is_sel {
                                                    Color32::WHITE
                                                } else {
                                                    dot_col
                                                }),
                                        )
                                        .fill(if is_sel {
                                            pal.accent
                                        } else {
                                            pal.card_alt_bg
                                        })
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            if is_sel { pal.cyan } else { pal.border },
                                        ))
                                        .corner_radius(CornerRadius::same(4));
                                        if ui
                                            .add(btn)
                                            .on_hover_text(format!(
                                                "{} — {} ({})",
                                                inst.display_summary(),
                                                inst.role.label(),
                                                inst.endpoint.bus_summary()
                                            ))
                                            .clicked()
                                        {
                                            switch_to_idx = Some(idx);
                                        }
                                    }
                                });
                            });
                    }
                });
                if let Some(idx) = switch_to_idx {
                    self.select_instrument(idx);
                }
                ui.add_space(4.0);

                let sel_inst = self
                    .config
                    .instruments
                    .get(self.config.selected_instrument_idx);
                let sel_alias = sel_inst
                    .map(|i| format!("#{} {} [{}]", self.config.selected_instrument_idx + 1, i.alias, i.role.short_badge()))
                    .unwrap_or_else(|| self.config.active_instrument_summary());
                let sel_enabled = sel_inst.map(|i| i.enabled).unwrap_or(true);

                ui.columns(3, |cols| {
                    // Card 1: Selected Instrument Live Readout
                    cols[0].group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{sel_alias} • CH{} ({})",
                                    self.config.primary.channel_id,
                                    if sel_enabled { "ACTIVE" } else { "DISABLED" }
                                ))
                                .strong()
                                .size(11.5)
                                .color(if sel_enabled {
                                    pal.text_muted
                                } else {
                                    pal.weak
                                }),
                            );
                        });
                        if let Some(pt) = &self.last_sample {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{:+.4} V", pt.v_measured))
                                        .monospace()
                                        .strong()
                                        .size(18.0)
                                        .color(pal.source_digits),
                                );
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new(format_current(pt.i_measured))
                                        .monospace()
                                        .strong()
                                        .size(18.0)
                                        .color(pal.meter_digits),
                                );
                                if pt.compliance_hit {
                                    ui.label(
                                        RichText::new("COMPLIANCE").strong().color(pal.hv_danger),
                                    );
                                }
                            });
                        } else {
                            ui.label(
                                RichText::new("— V   |   — A  (Standby)")
                                    .monospace()
                                    .size(15.0)
                                    .color(pal.text_muted),
                            );
                        }
                    });

                    // Card 2: Experiment Topology & Active Channels
                    cols[1].group(|ui| {
                        ui.label(
                            RichText::new(format!("TOPOLOGY: {}", self.config.topology.label()))
                                .strong()
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                        if self.config.secondary.enabled {
                            ui.label(
                                RichText::new(format!(
                                    "STEP CH{}: {} × {} steps (start {:.3E})",
                                    self.config.secondary.channel_id,
                                    self.config.topology.step_param_name(),
                                    self.config.secondary.count,
                                    self.config.secondary.start
                                ))
                                .monospace()
                                .size(13.5)
                                .color(pal.cyan),
                            );
                        } else {
                            ui.label(
                                RichText::new(format!(
                                    "2-Terminal  •  {}  •  Guard: {}",
                                    self.config.primary.sense_mode.label(),
                                    if self.config.primary.guard_enabled {
                                        "ON"
                                    } else {
                                        "OFF"
                                    }
                                ))
                                .monospace()
                                .size(13.0)
                                .color(pal.text_secondary),
                            );
                        }
                    });

                    // Card 3: Endpoint, Fault Count & Safety Status
                    cols[2].group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("LINK: {}", self.config.endpoint.bus_summary()))
                                    .strong()
                                    .size(11.5)
                                    .color(pal.text_muted),
                            );
                            if !self.fault_history.is_empty() {
                                ui.label(
                                    RichText::new(format!("⚠ {} fault(s)", self.fault_history.len()))
                                        .strong()
                                        .size(11.2)
                                        .color(pal.fail),
                                );
                            }
                        });
                        ui.label(RichText::new(&self.status_banner).size(12.5).color(
                            if self.last_error.is_some() {
                                pal.fail
                            } else {
                                pal.text_primary
                            },
                        ));
                    });
                });
            });

        // 3. Left Workspace Rail (Single Panels Toggle, Unnumbered Peer Workspaces)
        if self.show_panels {
            egui::SidePanel::left("char_left_rail")
                .resizable(true)
                .default_width(210.0)
                .min_width(175.0)
                .frame(
                    egui::Frame::new()
                        .fill(pal.rail_bg)
                        .inner_margin(egui::Margin::same(10))
                        .stroke(Stroke::new(1.0_f32, pal.border)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("WORKSPACES")
                            .size(11.0)
                            .strong()
                            .color(pal.text_muted),
                    );
                    ui.add_space(6.0);
                    for ws in CharWorkspace::ALL {
                        let selected = self.workspace == ws;
                        let is_ws_active = match ws {
                            CharWorkspace::ViTracer => {
                                self.config.smu_sweep_active && self.config.has_any_smu()
                            }
                            CharWorkspace::Datalogger => self.config.datalogger_active,
                            CharWorkspace::ThermalControlA => self.thermal_control_a.config.active,
                            CharWorkspace::ThermalControlB => self.thermal_control_b.config.active,
                            _ => false,
                        };
                        let mut lbl = RichText::new(ws.label()).size(13.5);
                        if is_ws_active {
                            lbl = lbl.color(pal.pass).strong();
                        }
                        if ui.selectable_label(selected, lbl).clicked() {
                            self.workspace = ws;
                        }
                    }
                    ui.separator();
                    ui.label(
                        RichText::new("QUICK PRESETS")
                            .size(11.0)
                            .strong()
                            .color(pal.text_muted),
                    );
                    ui.add_space(4.0);
                    for topo in ViTestTopology::ALL {
                        if ui.button(topo.label()).clicked() {
                            let fam = self.config.family;
                            let ep = self.config.endpoint.clone();
                            let slots = self.config.hp4142_slots.clone();
                            self.config = ViTracerConfig::preset_for(fam, topo);
                            self.config.endpoint = ep;
                            self.config.hp4142_slots = slots;
                            self.save_local_config();
                        }
                    }
                });
        }

        // 4. Central Workspace
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(pal.app_bg)
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ctx, |ui| match self.workspace {
                CharWorkspace::HardwareSetup => self.draw_instrument_workspace(ui, &pal),
                CharWorkspace::ViTracer => self.draw_vi_tracer_workspace(ui, ctx, &pal),
                CharWorkspace::Datalogger => {
                    self.datalogger_ui.draw(ui, &mut self.config, &pal);
                }
                CharWorkspace::ThermalControlA => self.thermal_control_a.draw(ui, &pal),
                CharWorkspace::ThermalControlB => self.thermal_control_b.draw(ui, &pal),
                CharWorkspace::ChannelMapping => self.draw_channel_mapping_workspace(ui, &pal),
                CharWorkspace::WiringConnections => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        wiring_diagram::draw_wiring_workspace(
                            ui,
                            &self.config,
                            &self.thermal_control_a.config,
                            &self.thermal_control_b.config,
                            &pal,
                        );
                    });
                }
                CharWorkspace::DataTable => self.draw_data_table_workspace(ui, &pal),
                CharWorkspace::Service => self.draw_service_workspace(ui, &pal),
                CharWorkspace::IoStreamLog => self.draw_io_log_workspace(ui, &pal),
                CharWorkspace::ReferenceDocs => self.draw_reference_docs_workspace(ui, &pal),
            });

        // Slide-out Global Options & State Drawer (matching 57xx)
        self.draw_options_drawer(ctx, &pal);

        // Unified Lab Configuration Window (pandora-environmentals) + opt-in background weather
        self.lab_config_ui
            .tick_background_weather(&self.config.lab_config);
        if crate::panels::lab_config::show_lab_config_window(
            ctx,
            &mut self.config.lab_config,
            &mut self.lab_config_ui,
            &pal,
        ) {
            self.save_local_config();
        }

        if self.about_modal_open {
            let mut open = self.about_modal_open;
            egui::Window::new("About Pandora Parametric Analyzer (PPA)")
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(540.0)
                .show(ctx, |ui| {
                    ui.heading(RichText::new("Credits & Acknowledgements").color(pal.table_chart_title));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Special thanks to the awesome team at")
                                .strong()
                                .color(pal.text_primary),
                        );
                        if ui
                            .link(RichText::new("instock901.com").strong().color(pal.accent))
                            .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab("http://instock901.com/"));
                        }
                        ui.label(
                            RichText::new(
                                "and a huge shoutout to BCC — Pandora would not exist without them.",
                            )
                            .color(pal.text_primary),
                        );
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Technical references & metrology articles:")
                                .color(pal.text_secondary),
                        );
                        if ui
                            .link(RichText::new("xDevs.com").strong().color(pal.accent))
                            .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab("https://xdevs.com/"));
                        }
                        ui.label(
                            RichText::new(
                                "(published teardowns, calibration notes, and instrument documentation).",
                            )
                            .color(pal.text_secondary),
                        );
                    });
                    ui.add_space(8.0);
                    let upd_snapshot = self
                        .update_check_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Update Status:").strong());
                        let (text, color) = match &upd_snapshot {
                            UpdateUiState::Idle => ("NOT CHECKED".to_string(), pal.text_secondary),
                            UpdateUiState::Checking => ("CHECKING GITHUB…".to_string(), pal.accent),
                            UpdateUiState::Checked(rep) => match rep.availability {
                                UpdateAvailability::UpdateAvailable => {
                                    (format!("UPDATE AVAILABLE ({})", rep.latest_tag), pal.weak)
                                }
                                UpdateAvailability::UpToDate
                                | UpdateAvailability::AheadOfRelease => {
                                    (format!("UP TO DATE ({APP_VERSION_TAG})"), pal.good)
                                }
                            },
                            UpdateUiState::Failed { .. } => ("CHECK FAILED".to_string(), pal.fail),
                        };
                        ui.label(RichText::new(text).strong().color(color));
                    });
                    if let UpdateUiState::Failed { message, .. } = &upd_snapshot {
                        ui.label(RichText::new(message).size(11.5).color(pal.bad));
                    } else if let UpdateUiState::Checked(rep) = &upd_snapshot {
                        if rep.availability == UpdateAvailability::UpdateAvailable
                            && ui
                                .link(
                                    RichText::new(format!(
                                        "Open {} Release Page on GitHub ↗",
                                        rep.latest_tag
                                    ))
                                    .strong()
                                    .color(pal.accent),
                                )
                                .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(RELEASES_WEB_URL));
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        let is_checking = matches!(upd_snapshot, UpdateUiState::Checking);
                        if ui
                            .add_enabled(
                                !is_checking,
                                egui::Button::new(RichText::new("Check for Updates Now").strong()),
                            )
                            .clicked()
                        {
                            crate::updater::spawn_update_check_for_stem(
                                PPA_BIN_NAME,
                                Arc::clone(&self.update_check_state),
                                ctx.clone(),
                            );
                        }
                        ui.label(
                            RichText::new(format!("{PPA_BIN_NAME} {APP_VERSION_TAG} (git {APP_GIT_HASH})"))
                                .monospace()
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                    });
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("Pandora Parametric Analyzer (PPA) {APP_VERSION_TAG} (MIT License)")).color(pal.text_muted));
                        if ui
                            .link(RichText::new("https://github.com/Cyclotronic/Pandora").monospace())
                            .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab("https://github.com/Cyclotronic/Pandora"));
                        }
                    });
                });
            self.about_modal_open = open;
        }

        if self.running {
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
    }

    fn draw_vi_tracer_workspace(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        let issues = self.config.validate();
        if !issues.is_empty() {
            egui::Frame::group(ui.style())
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.0_f32, pal.source_digits))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    for issue in &issues {
                        let col = if issue.is_error {
                            pal.fail
                        } else {
                            pal.source_digits
                        };
                        let prefix = if issue.is_error {
                            "BLOCKED: "
                        } else {
                            "NOTE: "
                        };
                        ui.label(RichText::new(format!("{prefix}{}", issue.message)).color(col));
                    }
                });
            ui.add_space(6.0);
        }

        // Compact sweep & step configuration bar + Master SMU Sweep Active toggle
        egui::CollapsingHeader::new(RichText::new("Sweep & Compliance Setup").strong())
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let smu_act = self.config.smu_sweep_active;
                    if ui
                        .checkbox(
                            &mut self.config.smu_sweep_active,
                            RichText::new(if smu_act {
                                "● SMU Sweep ACTIVE"
                            } else {
                                "○ SMU Sweep Inactive"
                            })
                            .strong()
                            .color(if smu_act { pal.pass } else { pal.text_muted }),
                        )
                        .on_hover_text(
                            "Enable or deactivate SMU parametric sweeps independently of Datalogger and Thermal Control A/B.",
                        )
                        .changed()
                    {
                        self.save_local_config();
                    }
                    ui.separator();
                    ui.label("Topology:");
                    crate::theme::combo_box("vi_topo_combo")
                        .selected_text(self.config.topology.label())
                        .show_ui(ui, |ui| {
                            for t in ViTestTopology::ALL {
                                if ui
                                    .selectable_value(&mut self.config.topology, t, t.label())
                                    .changed()
                                {
                                    self.save_local_config();
                                }
                            }
                        });

                    if matches!(self.config.endpoint, EndpointConfig::Simulated { .. }) {
                        ui.label("Sim DUT:");
                        crate::theme::combo_box("vi_sim_dut_combo")
                            .selected_text(self.config.sim_dut.label())
                            .show_ui(ui, |ui| {
                                for d in SimDutProfile::ALL {
                                    ui.selectable_value(&mut self.config.sim_dut, d, d.label());
                                }
                            });
                    }

                    ui.label("Scale:");
                    crate::theme::combo_box("vi_scale_combo")
                        .selected_text(self.config.primary.scale.label())
                        .show_ui(ui, |ui| {
                            for s in SweepScale::ALL {
                                ui.selectable_value(&mut self.config.primary.scale, s, s.label());
                            }
                        });
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label("Start:");
                    ui.add(
                        egui::DragValue::new(&mut self.config.primary.start)
                            .speed(0.1)
                            .suffix(self.config.primary.source_mode.unit()),
                    );
                    ui.label("Stop:");
                    ui.add(
                        egui::DragValue::new(&mut self.config.primary.stop)
                            .speed(0.1)
                            .suffix(self.config.primary.source_mode.unit()),
                    );
                    ui.label("Points:");
                    ui.add(egui::DragValue::new(&mut self.config.primary.points).range(2..=1001));
                    ui.label("Compliance:");
                    ui.add(
                        egui::DragValue::new(&mut self.config.primary.compliance_limit)
                            .speed(0.001)
                            .range(1e-6..=1000.0)
                            .suffix(
                                if self.config.primary.source_mode == SmuSourceMode::Voltage {
                                    " A"
                                } else {
                                    " V"
                                },
                            ),
                    );
                    ui.label("NPLC:");
                    ui.add(
                        egui::DragValue::new(&mut self.config.primary.nplc)
                            .speed(0.05)
                            .range(0.001..=255.0),
                    );
                    crate::theme::combo_box("vi_sense_combo")
                        .selected_text(self.config.primary.sense_mode.label())
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.config.primary.sense_mode,
                                SmuSenseMode::TwoWire,
                                SmuSenseMode::TwoWire.label(),
                            );
                            ui.selectable_value(
                                &mut self.config.primary.sense_mode,
                                SmuSenseMode::FourWireKelvin,
                                SmuSenseMode::FourWireKelvin.label(),
                            );
                        });
                    ui.checkbox(&mut self.config.primary.guard_enabled, "Guard");
                    ui.separator();
                    crate::theme::show_samples_to_settle_controls(
                        ui,
                        &mut self.config.samples_to_settle,
                        !self.running,
                    );
                    if ui
                        .checkbox(&mut self.log_y_axis, "Log |I| Y-Axis")
                        .changed()
                    {
                        if let Some(p0) = self.multi_vi.panes.first_mut() {
                            p0.log_y = self.log_y_axis;
                        }
                    }
                    if ui
                        .checkbox(&mut self.show_compliance_markers, "Compliance Markers")
                        .changed()
                    {
                        for pane in &mut self.multi_vi.panes {
                            pane.show_compliance_markers = self.show_compliance_markers;
                        }
                    }
                });

                if self.config.topology.requires_step_channel() {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut self.config.secondary.enabled, "Secondary Step Channel");
                        ui.label(format!("{} Start:", self.config.topology.step_param_name()));
                        ui.add(
                            egui::DragValue::new(&mut self.config.secondary.start)
                                .speed(1e-5)
                                .max_decimals(6),
                        );
                        ui.label("Step:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.secondary.step)
                                .speed(1e-5)
                                .max_decimals(6),
                        );
                        ui.label("Traces:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.secondary.count).range(1..=15),
                        );
                        ui.label("Step Limit:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.secondary.compliance_limit)
                                .speed(0.01)
                                .range(1e-6..=200.0),
                        );
                    });
                }
            });

        ui.add_space(6.0);

        // Extracted parameter KPI strip
        if let Some(fam) = &self.active_family {
            ui.horizontal_wrapped(|ui| {
                for (k, v) in &fam.extracted.summary_items {
                    egui::Frame::group(ui.style())
                        .fill(pal.card_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .show(ui, |ui| {
                            ui.label(RichText::new(k).size(11.0).color(pal.text_muted));
                            ui.label(
                                RichText::new(v)
                                    .monospace()
                                    .strong()
                                    .size(14.0)
                                    .color(pal.cyan),
                            );
                        });
                }
            });
            ui.add_space(6.0);
        }

        // Configurable Single / Dual / Multi-VI (up to 8 concurrent panes) Plot Workspace
        draw_multi_vi_workspace(
            ctx,
            ui,
            pal,
            &self.config,
            &mut self.multi_vi,
            &self.live_traces,
            &mut self.reference_traces,
            self.running,
        );
    }

    fn draw_instrument_workspace(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        self.config.ensure_default_instrument();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading(
                RichText::new("Hardware Setup — Multi-Instrument Rack & Detectors")
                    .color(pal.table_chart_title),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("PPA Function Mode:").strong());
                for m in pandora_core::vi_tracer::PpaOperatingMode::ALL {
                    if ui
                        .selectable_value(&mut self.config.operating_mode, m, m.label())
                        .changed()
                    {
                        self.save_local_config();
                    }
                }
                ui.separator();
                crate::theme::combo_box("ppa_quick_add_dmm_kind")
                    .selected_text(self.add_dmm_kind.short_label())
                    .width(165.0)
                    .show_ui(ui, |ui| {
                        for dmm in DeltaDetectorKind::ALL {
                            ui.selectable_value(&mut self.add_dmm_kind, dmm, dmm.label());
                        }
                    });
                if ui
                    .add_enabled(
                        self.config.instruments.len() < MAX_PPA_INSTRUMENTS,
                        egui::Button::new(RichText::new("+ Add DMM Detector").strong()),
                    )
                    .clicked()
                {
                    let count = self.config.instruments.len();
                    let pad = ((self.add_dmm_kind.default_gpib_pad() as usize + count) % 30)
                        .max(1) as u8;
                    let ep = EndpointConfig::Simulated {
                        profile: self.add_dmm_kind.short_label().to_string(),
                        pad,
                    };
                    if let Ok(new_idx) = self.config.add_instrument_instance(
                        SmuFamily::ExternalDmm,
                        PpaInstrumentRole::ExternalDetector,
                        ep,
                        Some(format!("DMM-{} ({})", count + 1, self.add_dmm_kind.short_label())),
                    ) {
                        if let Some(inst) = self.config.instruments.get_mut(new_idx) {
                            inst.detector_kind = self.add_dmm_kind;
                        }
                        self.select_instrument(new_idx);
                        self.status_banner = format!(
                            "Added DMM detector {} to Hardware Setup.",
                            self.add_dmm_kind.short_label()
                        );
                    }
                }
                if ui
                    .button("0-SMU Detector-Only Setup")
                    .on_hover_text(
                        "Configure PPA without any SMU (for manual or non-remote excitation sources + Datalogger mode)",
                    )
                    .clicked()
                {
                    self.config = ViTracerConfig::zero_smu_dmm_preset(self.add_dmm_kind);
                    self.sync_endpoint_buffers_from_config();
                    self.save_local_config();
                    self.workspace = CharWorkspace::Datalogger;
                    self.status_banner = format!(
                        "Loaded 0-SMU Detector-Only setup ({}).",
                        self.add_dmm_kind.short_label()
                    );
                }
            });
            ui.add_space(6.0);

            // Multi-Instrument Instance Manager (up to 32 independent instruments: same model on
            // different buses or different drivers/models altogether)
            egui::Frame::group(ui.style())
                .fill(pal.card_bg)
                .stroke(Stroke::new(1.0_f32, pal.cyan))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    let count = self.config.instruments.len();
                    let active_count = self.config.active_instruments().len();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Multi-Instrument Experiment Rack ({active_count} active / {count} configured, max {MAX_PPA_INSTRUMENTS})"
                            ))
                            .strong()
                            .color(pal.cyan),
                        );
                        ui.separator();
                        crate::theme::combo_box("ppa_add_inst_family")
                            .selected_text(self.add_inst_family.short_label())
                            .width(175.0)
                            .show_ui(ui, |ui| {
                                for fam in SmuFamily::ALL {
                                    ui.selectable_value(
                                        &mut self.add_inst_family,
                                        fam,
                                        fam.short_label(),
                                    );
                                }
                            });
                        crate::theme::combo_box("ppa_add_inst_role")
                            .selected_text(self.add_inst_role.label())
                            .width(165.0)
                            .show_ui(ui, |ui| {
                                for role in PpaInstrumentRole::ALL {
                                    ui.selectable_value(
                                        &mut self.add_inst_role,
                                        role,
                                        role.label(),
                                    );
                                }
                            });
                        let can_add = count < MAX_PPA_INSTRUMENTS;
                        if ui
                            .add_enabled(
                                can_add,
                                egui::Button::new(RichText::new("+ Add Instrument").strong()),
                            )
                            .on_hover_text(if can_add {
                                "Add another independent instrument instance (same model on a different bus or a different driver/model)"
                            } else {
                                "Maximum of 32 configured instruments reached"
                            })
                            .clicked()
                        {
                            let next_pad =
                                ((self.add_inst_family.default_gpib_pad() as usize + count) % 30)
                                    .max(1) as u8;
                            let ep = EndpointConfig::Simulated {
                                profile: self.add_inst_family.short_label().to_string(),
                                pad: next_pad,
                            };
                            match self.config.add_instrument_instance(
                                self.add_inst_family,
                                self.add_inst_role,
                                ep,
                                None,
                            ) {
                                Ok(new_idx) => {
                                    self.select_instrument(new_idx);
                                    self.status_banner = format!(
                                        "Added instrument #{} ({}) to experiment rack.",
                                        new_idx + 1,
                                        self.add_inst_family.short_label()
                                    );
                                }
                                Err(e) => {
                                    self.last_error = Some(e);
                                }
                            }
                        }
                    });
                    ui.add_space(4.0);

                    let mut select_idx: Option<usize> = None;
                    let mut remove_idx: Option<usize> = None;
                    let mut rack_changed = false;
                    let can_remove = self.config.instruments.len() > 1;
                    let selected_now = self.config.selected_instrument_idx;

                    crate::theme::show_bidirectional_grid(
                        ui,
                        "ppa_multi_inst_rack_scroll",
                        24.0,
                        90.0,
                        Some(210.0),
                        |ui| {
                            egui::Grid::new("ppa_multi_inst_rack_grid")
                                .num_columns(7)
                                .striped(true)
                                .show(ui, |ui| {
                                    for h in [
                                        "#",
                                        "Active",
                                        "Alias",
                                        "Driver / Family",
                                        "Role",
                                        "Interface / Bus",
                                        "Actions",
                                    ] {
                                        ui.label(RichText::new(h).strong().color(pal.text_muted));
                                    }
                                    ui.end_row();
                                    for (idx, inst) in
                                        self.config.instruments.iter_mut().enumerate()
                                    {
                                        let is_sel = idx == selected_now;
                                        ui.label(
                                            RichText::new(format!(
                                                "{}#{}",
                                                if is_sel { "▶ " } else { "" },
                                                idx + 1
                                            ))
                                            .strong()
                                            .color(if is_sel {
                                                pal.cyan
                                            } else {
                                                pal.text_primary
                                            }),
                                        );
                                        if ui.checkbox(&mut inst.enabled, "").changed() {
                                            rack_changed = true;
                                        }
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(&mut inst.alias)
                                                    .desired_width(150.0),
                                            )
                                            .changed()
                                        {
                                            rack_changed = true;
                                        }
                                        ui.label(inst.display_summary());
                                        crate::theme::combo_box(format!(
                                            "ppa_inst_role_{}",
                                            inst.id
                                        ))
                                        .selected_text(inst.role.short_badge())
                                        .width(96.0)
                                        .show_ui(ui, |ui| {
                                            for role in PpaInstrumentRole::ALL {
                                                if ui
                                                    .selectable_value(
                                                        &mut inst.role,
                                                        role,
                                                        role.label(),
                                                    )
                                                    .changed()
                                                {
                                                    rack_changed = true;
                                                }
                                            }
                                        });
                                        ui.label(
                                            RichText::new(inst.endpoint.bus_summary())
                                                .monospace()
                                                .size(11.5),
                                        );
                                        ui.horizontal(|ui| {
                                            if ui
                                                .selectable_label(
                                                    is_sel,
                                                    if is_sel { "Editing" } else { "Select" },
                                                )
                                                .clicked()
                                            {
                                                select_idx = Some(idx);
                                            }
                                            if can_remove && ui.button("Remove").clicked() {
                                                remove_idx = Some(idx);
                                            }
                                        });
                                        ui.end_row();
                                    }
                                });
                        },
                    );
                    if let Some(idx) = select_idx {
                        self.select_instrument(idx);
                    }
                    if let Some(idx) = remove_idx {
                        if let Err(e) = self.config.remove_instrument_instance(idx) {
                            self.last_error = Some(e);
                        } else {
                            self.sync_endpoint_buffers_from_config();
                            self.multi_vi.sync_with_instrument(&self.config);
                            self.save_local_config();
                        }
                    } else if rack_changed {
                        self.save_local_config();
                    }
                });
            ui.add_space(8.0);

            let editing_label = self
                .config
                .instruments
                .get(self.config.selected_instrument_idx)
                .map(|i| {
                    format!(
                        "Selected Instrument #{} — {} ({})",
                        self.config.selected_instrument_idx + 1,
                        i.alias,
                        i.role.label()
                    )
                })
                .unwrap_or_else(|| "Selected Instrument".to_string());

            egui::Frame::group(ui.style())
                .fill(pal.card_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.label(RichText::new(editing_label).strong().color(pal.text_primary));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Target SMU Family:").strong());
                        for fam in SmuFamily::ALL {
                            if ui
                                .selectable_label(self.config.family == fam, fam.short_label())
                                .clicked()
                                && self.config.family != fam
                            {
                                self.config.family = fam;
                                if let Some(inst) = self
                                    .config
                                    .instruments
                                    .get_mut(self.config.selected_instrument_idx)
                                {
                                    inst.family = fam;
                                }
                                self.doc_family = fam;
                                self.sync_endpoint_buffers_from_config();
                                self.multi_vi.sync_with_instrument(&self.config);
                                self.save_local_config();
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Transport:");
                        crate::theme::combo_box("char_ep_kind")
                            .selected_text(format!("{:?}", self.endpoint_kind))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.endpoint_kind,
                                    EndpointKindUi::Simulated,
                                    "Simulated Bench (Offline)",
                                );
                                ui.selectable_value(
                                    &mut self.endpoint_kind,
                                    EndpointKindUi::Visa,
                                    "Host VISA (GPIB / USBTMC / TCPIP)",
                                );
                                ui.selectable_value(
                                    &mut self.endpoint_kind,
                                    EndpointKindUi::Vxi11,
                                    "VXI-11 LAN Gateway",
                                );
                                ui.selectable_value(
                                    &mut self.endpoint_kind,
                                    EndpointKindUi::PrologixEth,
                                    "Prologix GPIB-ETHERNET",
                                );
                                ui.selectable_value(
                                    &mut self.endpoint_kind,
                                    EndpointKindUi::PrologixUsb,
                                    "Prologix GPIB-USB",
                                );
                                ui.selectable_value(
                                    &mut self.endpoint_kind,
                                    EndpointKindUi::LxiRaw,
                                    "LXI Raw TCP (5025)",
                                );
                                ui.selectable_value(
                                    &mut self.endpoint_kind,
                                    EndpointKindUi::LxiVxi11,
                                    "LXI VXI-11 Direct (inst0)",
                                );
                            });

                        match self.endpoint_kind {
                            EndpointKindUi::Simulated => {
                                ui.label("Sim PAD:");
                                ui.add(egui::DragValue::new(&mut self.gpib_pad).range(1..=30));
                            }
                            EndpointKindUi::Visa => {
                                ui.label("VISA Resource:");
                                ui.text_edit_singleline(&mut self.visa_resource);
                            }
                            EndpointKindUi::Vxi11 => {
                                ui.label("Host:");
                                ui.text_edit_singleline(&mut self.lan_host);
                                ui.label("PAD:");
                                ui.add(egui::DragValue::new(&mut self.gpib_pad).range(1..=30));
                            }
                            EndpointKindUi::PrologixEth => {
                                ui.label("Host:");
                                ui.text_edit_singleline(&mut self.lan_host);
                                ui.label("Port:");
                                ui.add(egui::DragValue::new(&mut self.lan_port));
                                ui.label("PAD:");
                                ui.add(egui::DragValue::new(&mut self.gpib_pad).range(1..=30));
                            }
                            EndpointKindUi::PrologixUsb => {
                                ui.label("Serial Port:");
                                ui.text_edit_singleline(&mut self.usb_port);
                                ui.label("PAD:");
                                ui.add(egui::DragValue::new(&mut self.gpib_pad).range(1..=30));
                            }
                            EndpointKindUi::LxiRaw => {
                                ui.label("Host:");
                                ui.text_edit_singleline(&mut self.lan_host);
                                ui.label("Port:");
                                ui.add(egui::DragValue::new(&mut self.lxi_port).range(1..=65535));
                                ui.label("Terminator:");
                                crate::theme::combo_box("char_lxi_term")
                                    .selected_text(self.lxi_terminator.short_label())
                                    .show_ui(ui, |ui| {
                                        for term in LxiTerminator::ALL {
                                            ui.selectable_value(
                                                &mut self.lxi_terminator,
                                                term,
                                                term.display_label(),
                                            );
                                        }
                                    });
                            }
                            EndpointKindUi::LxiVxi11 => {
                                ui.label("Host:");
                                ui.text_edit_singleline(&mut self.lan_host);
                                ui.label("Device:");
                                ui.text_edit_singleline(&mut self.lxi_device);
                            }
                        }

                        if ui.button("Apply Link").clicked() {
                            self.apply_endpoint_buffers_to_config();
                        }
                        if ui.button("Identify (*IDN?)").clicked() {
                            self.apply_endpoint_buffers_to_config();
                            let _ = self.channels.cmd_tx.send(ViTracerCommand::QueryIdentity(
                                self.config.family,
                                self.config.endpoint.clone(),
                            ));
                        }
                    });
                    ui.label(
                        RichText::new(format!("IDN: {}", self.last_idn))
                            .monospace()
                            .color(pal.text_secondary),
                    );
                    ui.horizontal(|ui| {
                        ui.label("Hardware Safety Interlock:");
                        crate::theme::combo_box("char_interlock_combo")
                            .selected_text(self.config.interlock_state.label())
                            .show_ui(ui, |ui| {
                                for st in [
                                    SmuInterlockState::ClosedReady,
                                    SmuInterlockState::OpenTripped,
                                    SmuInterlockState::NotApplicable,
                                    SmuInterlockState::Unknown,
                                ] {
                                    ui.selectable_value(
                                        &mut self.config.interlock_state,
                                        st,
                                        st.label(),
                                    );
                                }
                            });
                    });
                });

            // Native Keithley 2450 / 2460 / 2470 Touch SourceMeter Series (SCPI & TSP/Lua)
            if self.config.family == SmuFamily::Keithley2450Series {
                ui.add_space(10.0);
                egui::Frame::group(ui.style())
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.0_f32, pal.cyan))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Keithley 2450 / 2460 / 2470 Touch SourceMeter — Native SCPI & TSP (Lua) Configuration",
                            )
                            .strong()
                            .color(pal.cyan),
                        );
                        let mut changed = false;
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Model:");
                            crate::theme::combo_box("k2450_model_sel")
                                .selected_text(self.config.k2450_config.model.label())
                                .show_ui(ui, |ui| {
                                    for m in Keithley2450Model::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.k2450_config.model,
                                                m,
                                                m.label(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label("Command Set:");
                            crate::theme::combo_box("k2450_cmd_set_sel")
                                .selected_text(self.config.k2450_config.command_set.label())
                                .show_ui(ui, |ui| {
                                    for cs in Keithley2450CommandSet::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.k2450_config.command_set,
                                                cs,
                                                cs.label(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label("Terminals:");
                            crate::theme::combo_box("k2450_term_sel")
                                .selected_text(self.config.k2450_config.terminals.label())
                                .show_ui(ui, |ui| {
                                    for t in Keithley2450Terminals::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.k2450_config.terminals,
                                                t,
                                                t.label(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label("Output Off-Mode:");
                            crate::theme::combo_box("k2450_offmode_sel")
                                .selected_text(self.config.k2450_config.off_mode.label())
                                .show_ui(ui, |ui| {
                                    for om in Keithley2450OffMode::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.k2450_config.off_mode,
                                                om,
                                                om.label(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        ui.horizontal_wrapped(|ui| {
                            let v_ranges = self.config.k2450_config.model.voltage_ranges();
                            let i_ranges = self.config.k2450_config.model.current_ranges();
                            ui.label("Fixed Source Range [V]:");
                            let src_lbl = self
                                .config
                                .k2450_config
                                .source_range
                                .map(|r| format!("{r} V"))
                                .unwrap_or_else(|| "Auto".into());
                            crate::theme::combo_box("k2450_src_rng_sel")
                                .selected_text(src_lbl)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.k2450_config.source_range,
                                            None,
                                            "Auto",
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    for &r in v_ranges {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.k2450_config.source_range,
                                                Some(r),
                                                format!("{r} V"),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label("Fixed Measure Range [A]:");
                            let meas_lbl = self
                                .config
                                .k2450_config
                                .measure_range
                                .map(|r| format!("{r:.1e} A"))
                                .unwrap_or_else(|| "Auto".into());
                            crate::theme::combo_box("k2450_meas_rng_sel")
                                .selected_text(meas_lbl)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.k2450_config.measure_range,
                                            None,
                                            "Auto",
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    for &r in i_ranges {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.k2450_config.measure_range,
                                                Some(r),
                                                format!("{r:.1e} A"),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            if ui
                                .checkbox(
                                    &mut self.config.k2450_config.source_readback,
                                    "Source Readback",
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            if ui
                                .checkbox(&mut self.config.k2450_config.auto_zero, "Auto-Zero")
                                .changed()
                            {
                                changed = true;
                            }
                            if ui
                                .checkbox(
                                    &mut self.config.k2450_config.filter_enabled,
                                    "Avg Filter",
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            if self.config.k2450_config.filter_enabled {
                                crate::theme::combo_box("k2450_flt_type")
                                    .selected_text(self.config.k2450_config.filter_type.label())
                                    .show_ui(ui, |ui| {
                                        for ft in Keithley2450FilterType::ALL {
                                            if ui
                                                .selectable_value(
                                                    &mut self.config.k2450_config.filter_type,
                                                    ft,
                                                    ft.label(),
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                                if ui
                                    .add(
                                        egui::DragValue::new(
                                            &mut self.config.k2450_config.filter_count,
                                        )
                                        .range(1..=100),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                        });
                        if changed {
                            self.config.sync_primary_to_selected();
                            self.multi_vi.sync_with_instrument(&self.config);
                            self.save_local_config();
                        }
                    });
            }

            // Explicit Manual-Verified Instrument Parameters Panel (Item 17 — No Auto-Defaults)
            if let Some(inst) = self
                .config
                .instruments
                .get_mut(self.config.selected_instrument_idx)
            {
                ui.add_space(8.0);
                egui::Frame::group(ui.style())
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border_strong))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Manual-Verified Hardware Parameters — {} (Explicitly Programmed on Init)",
                                inst.alias
                            ))
                            .strong()
                            .color(pal.table_chart_title),
                        );
                        let mut hw_changed = false;
                        ui.horizontal_wrapped(|ui| {
                            if !inst.family.is_smu() {
                                ui.label("Function:");
                                crate::theme::combo_box(format!("hw_fn_{}", inst.id))
                                    .selected_text(inst.datalog_function.label())
                                    .show_ui(ui, |ui| {
                                        for &f in pandora_core::datalogger::DatalogFunction::ALL {
                                            if ui
                                                .selectable_value(
                                                    &mut inst.datalog_function,
                                                    f,
                                                    f.label(),
                                                )
                                                .changed()
                                            {
                                                hw_changed = true;
                                            }
                                        }
                                    });
                                let v_rngs =
                                    PpaHardwareParamConfig::dmm_voltage_ranges(inst.detector_kind);
                                let rng_lbl = inst
                                    .hw_params
                                    .fixed_measure_range
                                    .map(|r| format!("{r}"))
                                    .unwrap_or_else(|| "Auto".into());
                                ui.label("Fixed Range:");
                                crate::theme::combo_box(format!("hw_mrng_{}", inst.id))
                                    .selected_text(rng_lbl)
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_value(
                                                &mut inst.hw_params.fixed_measure_range,
                                                None,
                                                "Auto",
                                            )
                                            .changed()
                                        {
                                            inst.datalog_range = None;
                                            hw_changed = true;
                                        }
                                        for &r in v_rngs {
                                            if ui
                                                .selectable_value(
                                                    &mut inst.hw_params.fixed_measure_range,
                                                    Some(r),
                                                    format!("{r}"),
                                                )
                                                .changed()
                                            {
                                                inst.datalog_range = Some(r);
                                                hw_changed = true;
                                            }
                                        }
                                    });
                                let nplcs =
                                    PpaHardwareParamConfig::dmm_nplc_steps(inst.detector_kind);
                                ui.label("NPLC:");
                                crate::theme::combo_box(format!("hw_nplc_{}", inst.id))
                                    .selected_text(format!("{}", inst.hw_params.nplc))
                                    .show_ui(ui, |ui| {
                                        for &n in nplcs {
                                            if ui
                                                .selectable_value(
                                                    &mut inst.hw_params.nplc,
                                                    n,
                                                    format!("{n} NPLC"),
                                                )
                                                .changed()
                                            {
                                                inst.datalog_nplc = n;
                                                hw_changed = true;
                                            }
                                        }
                                    });
                            } else {
                                let nplcs = PpaHardwareParamConfig::smu_nplc_steps(inst.family);
                                ui.label("NPLC:");
                                crate::theme::combo_box(format!("hw_smu_nplc_{}", inst.id))
                                    .selected_text(format!("{}", inst.hw_params.nplc))
                                    .show_ui(ui, |ui| {
                                        for &n in nplcs {
                                            if ui
                                                .selectable_value(
                                                    &mut inst.hw_params.nplc,
                                                    n,
                                                    format!("{n} NPLC"),
                                                )
                                                .changed()
                                            {
                                                hw_changed = true;
                                            }
                                        }
                                    });
                            }
                            if ui
                                .checkbox(&mut inst.hw_params.auto_zero, "Auto-Zero")
                                .changed()
                            {
                                hw_changed = true;
                            }
                            if ui
                                .checkbox(&mut inst.hw_params.offset_comp, "Offset Comp (Ω)")
                                .changed()
                            {
                                hw_changed = true;
                            }
                            if ui
                                .checkbox(
                                    &mut inst.hw_params.high_input_impedance,
                                    "Hi-Z Input (>10 GΩ)",
                                )
                                .changed()
                            {
                                hw_changed = true;
                            }
                            if ui
                                .checkbox(&mut inst.hw_params.rear_terminals, "Rear Terminals")
                                .changed()
                            {
                                hw_changed = true;
                            }
                            if ui
                                .checkbox(&mut inst.hw_params.four_wire_sense, "4W Kelvin Sense")
                                .changed()
                            {
                                hw_changed = true;
                            }
                            if ui
                                .checkbox(&mut inst.hw_params.guard_enabled, "Guard")
                                .changed()
                            {
                                hw_changed = true;
                            }
                            if ui
                                .checkbox(&mut inst.hw_params.filter_enabled, "Digital Filter")
                                .changed()
                            {
                                hw_changed = true;
                            }
                            if inst.hw_params.filter_enabled {
                                ui.label("N:");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut inst.hw_params.filter_count)
                                            .range(1..=100),
                                    )
                                    .changed()
                                {
                                    hw_changed = true;
                                }
                            }
                        });
                        if hw_changed {
                            self.config.primary.nplc = inst.hw_params.nplc;
                            self.config.primary.guard_enabled = inst.hw_params.guard_enabled;
                            self.config.primary.sense_mode = if inst.hw_params.four_wire_sense {
                                SmuSenseMode::FourWireKelvin
                            } else {
                                SmuSenseMode::TwoWire
                            };
                        }
                    });
            }

            // Keithley 2400 Series multi-model & multi-instrument stack configurator
            if self.config.family == SmuFamily::Keithley2400 {
                ui.add_space(10.0);
                egui::Frame::group(ui.style())
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.0_f32, pal.cyan))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(
                                    "Keithley 2400 Series — Multi-Instrument & Model Configuration",
                                )
                                .strong()
                                .color(pal.cyan),
                            );
                            if self.config.k2400_series.units.len() < 4
                                && ui.button("+ Add 2400-Series Unit").clicked()
                            {
                                let next_idx = (self.config.k2400_series.units.len() + 1) as u8;
                                self.config.k2400_series.units.push(Keithley2400UnitConfig {
                                    unit_index: next_idx,
                                    model: Keithley2400Model::K2400,
                                    gpib_pad: 23 + next_idx,
                                });
                                self.multi_vi.sync_with_instrument(&self.config);
                                self.save_local_config();
                            }
                        });
                        let mut remove_idx: Option<usize> = None;
                        let mut changed = false;
                        egui::Grid::new("k2400_units_grid")
                            .num_columns(4)
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label(RichText::new("Channel").strong());
                                ui.label(RichText::new("Model").strong());
                                ui.label(RichText::new("GPIB PAD").strong());
                                ui.label("");
                                ui.end_row();
                                let can_remove = self.config.k2400_series.units.len() > 1;
                                for (i, unit) in
                                    self.config.k2400_series.units.iter_mut().enumerate()
                                {
                                    ui.label(format!("CH{} (Unit {})", i + 1, i + 1));
                                    crate::theme::combo_box(format!("k2400_model_{i}"))
                                        .selected_text(unit.model.label())
                                        .show_ui(ui, |ui| {
                                            for m in Keithley2400Model::ALL {
                                                if ui
                                                    .selectable_value(
                                                        &mut unit.model,
                                                        m,
                                                        m.label(),
                                                    )
                                                    .changed()
                                                {
                                                    changed = true;
                                                }
                                            }
                                        });
                                    if ui
                                        .add(egui::DragValue::new(&mut unit.gpib_pad).range(1..=30))
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    if can_remove && ui.button("Remove").clicked() {
                                        remove_idx = Some(i);
                                    } else {
                                        ui.label("");
                                    }
                                    ui.end_row();
                                }
                            });
                        if let Some(idx) = remove_idx {
                            self.config.k2400_series.units.remove(idx);
                            changed = true;
                        }
                        if changed {
                            self.multi_vi.sync_with_instrument(&self.config);
                            self.save_local_config();
                        }
                    });
            }

            // Keithley 2600 Series multi-model (1-Ch & 2-Ch) & TSP-Link multi-node configurator
            if self.config.family == SmuFamily::Keithley2600Series {
                ui.add_space(10.0);
                egui::Frame::group(ui.style())
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.0_f32, pal.cyan))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(
                                    "Keithley 2600 Series — 1-Ch / 2-Ch Models & TSP-Link Multi-Instrument Nodes",
                                )
                                .strong()
                                .color(pal.cyan),
                            );
                            if self.config.k2600_series.nodes.len() < 4
                                && ui.button("+ Add 2600-Series Node").clicked()
                            {
                                let next_node = (self.config.k2600_series.nodes.len() + 1) as u8;
                                self.config.k2600_series.nodes.push(Keithley2600NodeConfig {
                                    node_id: next_node,
                                    model: Keithley2600Model::K2602AB,
                                    gpib_pad: 25 + next_node,
                                });
                                self.multi_vi.sync_with_instrument(&self.config);
                                self.save_local_config();
                            }
                        });
                        let mut remove_idx: Option<usize> = None;
                        let mut changed = false;
                        egui::Grid::new("k2600_nodes_grid")
                            .num_columns(5)
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label(RichText::new("TSP Node").strong());
                                ui.label(RichText::new("Model").strong());
                                ui.label(RichText::new("Channels").strong());
                                ui.label(RichText::new("GPIB PAD").strong());
                                ui.label("");
                                ui.end_row();
                                let can_remove = self.config.k2600_series.nodes.len() > 1;
                                for (i, node) in
                                    self.config.k2600_series.nodes.iter_mut().enumerate()
                                {
                                    ui.label(format!("node[{}]", node.node_id));
                                    crate::theme::combo_box(format!("k2600_model_{i}"))
                                        .selected_text(node.model.label())
                                        .show_ui(ui, |ui| {
                                            for m in Keithley2600Model::ALL {
                                                if ui
                                                    .selectable_value(
                                                        &mut node.model,
                                                        m,
                                                        m.label(),
                                                    )
                                                    .changed()
                                                {
                                                    changed = true;
                                                }
                                            }
                                        });
                                    ui.label(if node.model.channel_count() == 2 {
                                        "2-Ch (smua + smub)"
                                    } else {
                                        "1-Ch (smua)"
                                    });
                                    if ui
                                        .add(egui::DragValue::new(&mut node.gpib_pad).range(1..=30))
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    if can_remove && ui.button("Remove").clicked() {
                                        remove_idx = Some(i);
                                    } else {
                                        ui.label("");
                                    }
                                    ui.end_row();
                                }
                            });
                        if let Some(idx) = remove_idx {
                            self.config.k2600_series.nodes.remove(idx);
                            changed = true;
                        }
                        if changed {
                            self.multi_vi.sync_with_instrument(&self.config);
                            self.save_local_config();
                        }
                    });
            }

            // Keithley 6430 Mainframe-Only vs Mainframe + Remote PreAmp selector
            if self.config.family == SmuFamily::Keithley6430 {
                ui.add_space(10.0);
                egui::Frame::group(ui.style())
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.0_f32, pal.cyan))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Keithley 6430 Sub-Femtoamp Configuration")
                                .strong()
                                .color(pal.cyan),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for opt in Keithley6430Option::ALL {
                                if ui
                                    .selectable_value(
                                        &mut self.config.k6430_option,
                                        opt,
                                        opt.label(),
                                    )
                                    .changed()
                                {
                                    self.multi_vi.sync_with_instrument(&self.config);
                                    self.save_local_config();
                                }
                            }
                        });
                    });
            }

            // Keithley Electrometers (6517/A/B, 6485, 6487, 487) model selector
            if self.config.family == SmuFamily::KeithleyElectrometer {
                ui.add_space(10.0);
                egui::Frame::group(ui.style())
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.0_f32, pal.cyan))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Keithley Electrometer / Picoammeter Model (6517 / 6485 / 6487 / 487)",
                            )
                            .strong()
                            .color(pal.cyan),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for m in KeithleyElectrometerModel::ALL {
                                if ui
                                    .selectable_value(
                                        &mut self.config.electrometer_model,
                                        m,
                                        m.label(),
                                    )
                                    .changed()
                                {
                                    self.multi_vi.sync_with_instrument(&self.config);
                                    self.save_local_config();
                                }
                            }
                        });
                    });
            }

            // HP 4142B 8-slot modular plug-in configurator
            if self.config.family == SmuFamily::Hp4142B {
                ui.add_space(10.0);
                egui::Frame::group(ui.style())
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.0_f32, pal.cyan))
                    .corner_radius(CornerRadius::same(6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "HP / Agilent 4142B — 8-Slot Plug-In Module Configuration",
                            )
                            .strong()
                            .color(pal.cyan),
                        );
                        let mut slot_changed = false;
                        egui::Grid::new("hp4142_slot_grid")
                            .num_columns(3)
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label(RichText::new("Slot").strong());
                                ui.label(RichText::new("Installed Module").strong());
                                ui.label(RichText::new("Width").strong());
                                ui.end_row();
                                for (i, slot) in
                                    self.config.hp4142_slots.slots.iter_mut().enumerate()
                                {
                                    ui.label(format!("Slot {}", i + 1));
                                    crate::theme::combo_box(format!("hp4142_slot_{i}"))
                                        .selected_text(slot.label())
                                        .show_ui(ui, |ui| {
                                            for m in Hp4142ModuleKind::ALL_PLUGINS {
                                                if ui
                                                    .selectable_value(slot, m, m.label())
                                                    .changed()
                                                {
                                                    slot_changed = true;
                                                }
                                            }
                                        });
                                    ui.label(format!("{} slot(s)", slot.slot_width()));
                                    ui.end_row();
                                }
                            });
                        if slot_changed {
                            self.multi_vi.sync_with_instrument(&self.config);
                            self.save_local_config();
                        }
                    });
            }

            // Delta-Mode External Detector Configuration (universal across all supported sources)
            ui.add_space(10.0);
            egui::Frame::group(ui.style())
                .fill(pal.card_bg)
                .stroke(Stroke::new(
                    1.0_f32,
                    if self.config.delta_mode.enabled {
                        pal.source_digits
                    } else {
                        pal.border
                    },
                ))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(
                            &mut self.config.delta_mode.enabled,
                            RichText::new("Delta-Mode Low-Resistance Configuration (Any Source + External Detector)")
                                .strong()
                                .color(pal.source_digits),
                        );
                    });
                    if self.config.delta_mode.enabled {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("External Detector:");
                            crate::theme::combo_box("delta_det_kind")
                                .selected_text(self.config.delta_mode.detector.label())
                                .show_ui(ui, |ui| {
                                    for d in DeltaDetectorKind::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.delta_mode.detector,
                                                d,
                                                d.label(),
                                            )
                                            .changed()
                                        {
                                            self.apply_detector_endpoint_buffers();
                                        }
                                    }
                                });
                            ui.label("Ch:");
                            ui.add(
                                egui::DragValue::new(&mut self.config.delta_mode.detector_channel)
                                    .range(1..=2),
                            );
                            ui.label("NPLC:");
                            ui.add(
                                egui::DragValue::new(&mut self.config.delta_mode.detector_nplc)
                                    .speed(0.1)
                                    .range(0.01..=50.0),
                            );
                            ui.label("Delay [ms]:");
                            ui.add(
                                egui::DragValue::new(&mut self.config.delta_mode.source_delay_ms)
                                    .range(0..=5000),
                            );
                            ui.checkbox(
                                &mut self.config.delta_mode.cancel_thermal_emf,
                                "3-Pt Thermal EMF + Drift Cancel",
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Detector Link:");
                            crate::theme::combo_box("delta_det_ep_kind")
                                .selected_text(format!("{:?}", self.det_endpoint_kind))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.det_endpoint_kind,
                                        EndpointKindUi::Simulated,
                                        "Simulated",
                                    );
                                    ui.selectable_value(
                                        &mut self.det_endpoint_kind,
                                        EndpointKindUi::Visa,
                                        "Host VISA",
                                    );
                                    ui.selectable_value(
                                        &mut self.det_endpoint_kind,
                                        EndpointKindUi::Vxi11,
                                        "VXI-11 LAN",
                                    );
                                    ui.selectable_value(
                                        &mut self.det_endpoint_kind,
                                        EndpointKindUi::PrologixEth,
                                        "Prologix Ethernet",
                                    );
                                    ui.selectable_value(
                                        &mut self.det_endpoint_kind,
                                        EndpointKindUi::PrologixUsb,
                                        "Prologix USB",
                                    );
                                    ui.selectable_value(
                                        &mut self.det_endpoint_kind,
                                        EndpointKindUi::LxiRaw,
                                        "LXI Raw TCP",
                                    );
                                    ui.selectable_value(
                                        &mut self.det_endpoint_kind,
                                        EndpointKindUi::LxiVxi11,
                                        "LXI VXI-11",
                                    );
                                });
                            match self.det_endpoint_kind {
                                EndpointKindUi::Simulated => {
                                    ui.label("PAD:");
                                    ui.add(
                                        egui::DragValue::new(&mut self.det_gpib_pad).range(1..=30),
                                    );
                                }
                                EndpointKindUi::Visa => {
                                    ui.text_edit_singleline(&mut self.det_visa_resource);
                                }
                                EndpointKindUi::Vxi11 | EndpointKindUi::PrologixEth => {
                                    ui.label("Host:");
                                    ui.text_edit_singleline(&mut self.det_lan_host);
                                    ui.label("PAD:");
                                    ui.add(
                                        egui::DragValue::new(&mut self.det_gpib_pad).range(1..=30),
                                    );
                                }
                                EndpointKindUi::PrologixUsb => {
                                    ui.label("Port:");
                                    ui.text_edit_singleline(&mut self.det_usb_port);
                                    ui.label("PAD:");
                                    ui.add(
                                        egui::DragValue::new(&mut self.det_gpib_pad).range(1..=30),
                                    );
                                }
                                EndpointKindUi::LxiRaw => {
                                    ui.label("Host:");
                                    ui.text_edit_singleline(&mut self.det_lan_host);
                                    ui.label("Port:");
                                    ui.add(
                                        egui::DragValue::new(&mut self.det_lxi_port)
                                            .range(1..=65535),
                                    );
                                    crate::theme::combo_box("char_det_lxi_term")
                                        .selected_text(self.det_lxi_terminator.short_label())
                                        .show_ui(ui, |ui| {
                                            for term in LxiTerminator::ALL {
                                                ui.selectable_value(
                                                    &mut self.det_lxi_terminator,
                                                    term,
                                                    term.short_label(),
                                                );
                                            }
                                        });
                                }
                                EndpointKindUi::LxiVxi11 => {
                                    ui.label("Host:");
                                    ui.text_edit_singleline(&mut self.det_lan_host);
                                    ui.label("Device:");
                                    ui.text_edit_singleline(&mut self.det_lxi_device);
                                }
                            }
                            if ui.button("Apply Detector Link").clicked() {
                                self.apply_detector_endpoint_buffers();
                            }
                        });
                    }
                });

            // Channel capabilities & SOA table
            ui.add_space(10.0);
            ui.label(
                RichText::new("Active Channels & Compliance Envelopes")
                    .strong()
                    .color(pal.text_primary),
            );
            let channels = self.config.active_channels();
            crate::theme::show_bidirectional_grid(
                ui,
                "smu_envelope_2d_scroll",
                24.0,
                80.0,
                Some(260.0),
                |ui| {
                    egui::Grid::new("smu_envelope_grid")
                        .num_columns(8)
                        .striped(true)
                        .show(ui, |ui| {
                            for h in [
                                "Ch",
                                "Label",
                                "Max V",
                                "Max I",
                                "Power SOA",
                                "Min I Res",
                                "4W / Guard / Triax",
                                "Pulse / Interlock",
                            ] {
                                ui.label(RichText::new(h).strong().color(pal.text_muted));
                            }
                            ui.end_row();
                            for ch in &channels {
                                let e = &ch.envelope;
                                ui.label(format!("CH{}", ch.channel_id));
                                ui.label(&ch.label);
                                ui.label(format!("±{:.1} V", e.max_voltage_v));
                                ui.label(format!("±{:.3} A", e.max_current_a));
                                ui.label(format!("{:.1} W", e.max_power_w));
                                ui.label(format!("{:.0E} A", e.min_current_resolution_a));
                                ui.label(format!(
                                    "{} / {} / {}",
                                    if e.supports_4w_kelvin { "4W" } else { "2W" },
                                    if e.supports_guard { "Guard" } else { "—" },
                                    if e.supports_triax { "Triax" } else { "Std" },
                                ));
                                ui.label(format!(
                                    "{} / {}",
                                    if e.supports_pulse { "Pulse" } else { "DC" },
                                    e.hv_interlock_threshold_v
                                        .map(|v| format!(">{v:.0}V ILK"))
                                        .unwrap_or_else(|| "None".to_string())
                                ));
                                ui.end_row();
                            }
                        });
                },
            );
        });
    }

    fn draw_channel_mapping_workspace(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading(
            RichText::new("Virtual Channel Mapping & Slot Rewiring")
                .color(pal.table_chart_title),
        );
                ui.add_space(12.0);
                ui.label(
                    RichText::new(format!(
                        "{}  •  {}",
                        self.config.active_instrument_summary(),
                        self.config.topology.label()
                    ))
                    .color(pal.cyan)
                    .strong(),
                );
            });
            ui.label(
                RichText::new(
                    "Assign any physical instrument slot, SMU channel, or stacked unit to each functional test role so PPA matches your existing bench wiring.",
                )
                .color(pal.text_secondary),
            );
            ui.add_space(8.0);

            let channels = self.config.active_channels();
            let ch_label = |id: u8| -> String {
                channels
                    .iter()
                    .find(|c| c.channel_id == id)
                    .map(|c| format!("CH{} — {}", c.channel_id, c.label))
                    .unwrap_or_else(|| format!("CH{id} (Uninstalled)"))
            };

            let mut changed = false;
            egui::Frame::group(ui.style())
                .fill(pal.card_bg)
                .stroke(Stroke::new(1.0_f32, pal.cyan))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Functional Test Role Assignments")
                            .strong()
                            .color(pal.cyan),
                    );
                    ui.add_space(4.0);
                    egui::Grid::new("virtual_role_map_grid")
                        .num_columns(3)
                        .striped(true)
                        .spacing([16.0, 6.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Functional Role").strong());
                            ui.label(RichText::new("Assigned Physical Slot / Channel").strong());
                            ui.label(RichText::new("DUT Terminal").strong());
                            ui.end_row();

                            // 1. Primary Force/Sweep Channel
                            ui.label(RichText::new("Primary Sweep / Force").strong());
                            crate::theme::combo_box("map_primary_ch")
                                .selected_text(ch_label(self.config.primary.channel_id))
                                .show_ui(ui, |ui| {
                                    for ch in &channels {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.primary.channel_id,
                                                ch.channel_id,
                                                format!("CH{} — {}", ch.channel_id, ch.label),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label(match self.config.topology {
                                ViTestTopology::ThreeTerminalBjtOutput => "Collector (C)",
                                ViTestTopology::ThreeTerminalMosfetOutput
                                | ViTestTopology::ThreeTerminalJfetOutput => "Drain (D)",
                                ViTestTopology::DeltaModeLowResistance => "Current Force I+ / I−",
                                _ => "DUT HI (+)",
                            });
                            ui.end_row();

                            // 2. Secondary Step/Bias Channel
                            ui.label(RichText::new("Secondary Step / Bias").strong());
                            crate::theme::combo_box("map_secondary_ch")
                                .selected_text(ch_label(self.config.secondary.channel_id))
                                .show_ui(ui, |ui| {
                                    for ch in &channels {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.secondary.channel_id,
                                                ch.channel_id,
                                                format!("CH{} — {}", ch.channel_id, ch.label),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label(match self.config.topology {
                                ViTestTopology::ThreeTerminalBjtOutput => "Base (B) — Stepped Ib",
                                ViTestTopology::ThreeTerminalMosfetOutput
                                | ViTestTopology::ThreeTerminalJfetOutput => {
                                    "Gate (G) — Stepped Vgs"
                                }
                                _ => "Optional Aux Bias",
                            });
                            ui.end_row();

                            // 3. Common / Return Channel
                            ui.label(RichText::new("Common / Return (LO / GNDU)").strong());
                            let ret_text = self
                                .config
                                .channel_map
                                .common_return_channel
                                .map(ch_label)
                                .unwrap_or_else(|| "Chassis LO / GNDU (Default)".to_string());
                            crate::theme::combo_box("map_common_ch")
                                .selected_text(ret_text)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.channel_map.common_return_channel,
                                            None,
                                            "Chassis LO / GNDU (Default)",
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    for ch in &channels {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.channel_map.common_return_channel,
                                                Some(ch.channel_id),
                                                format!("CH{} — {}", ch.channel_id, ch.label),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label("Emitter / Source / Cathode (−)");
                            ui.end_row();

                            // 4. Sense / Voltage Monitor Channel
                            ui.label(RichText::new("Voltage Sense / VMU Monitor").strong());
                            let sens_text = self
                                .config
                                .channel_map
                                .sense_monitor_channel
                                .map(ch_label)
                                .unwrap_or_else(|| {
                                    if self.config.delta_mode.enabled {
                                        format!(
                                            "External: {}",
                                            self.config.delta_mode.detector.short_label()
                                        )
                                    } else {
                                        "Internal Primary Sense (Default)".to_string()
                                    }
                                });
                            crate::theme::combo_box("map_sense_ch")
                                .selected_text(sens_text)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_value(
                                            &mut self.config.channel_map.sense_monitor_channel,
                                            None,
                                            "Internal Primary Sense / External Detector",
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    for ch in &channels {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.channel_map.sense_monitor_channel,
                                                Some(ch.channel_id),
                                                format!("CH{} — {}", ch.channel_id, ch.label),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label("Kelvin Sense HI/LO");
                            ui.end_row();
                        });

                    ui.add_space(6.0);
                    if ui.button("Reset Mapping to Instrument Defaults").clicked() {
                        self.config.primary.channel_id =
                            channels.first().map(|c| c.channel_id).unwrap_or(1);
                        self.config.secondary.channel_id = channels
                            .get(1)
                            .map(|c| c.channel_id)
                            .unwrap_or(self.config.primary.channel_id);
                        self.config.channel_map = Default::default();
                        changed = true;
                    }
                });

            ui.add_space(10.0);
            ui.label(
                RichText::new("Physical Slot / Channel Inventory & Custom Bench Labels")
                    .strong()
                    .color(pal.text_primary),
            );
            egui::Grid::new("physical_slot_notes_grid")
                .num_columns(4)
                .striped(true)
                .spacing([12.0, 5.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Physical Ch").strong().color(pal.text_muted));
                    ui.label(RichText::new("Module / Unit").strong().color(pal.text_muted));
                    ui.label(RichText::new("Active Role").strong().color(pal.text_muted));
                    ui.label(RichText::new("Custom Wire / Fixture Label").strong().color(pal.text_muted));
                    ui.end_row();
                    for ch in &channels {
                        let role = if ch.channel_id == self.config.primary.channel_id {
                            "Primary Sweep"
                        } else if self.config.secondary.enabled
                            && ch.channel_id == self.config.secondary.channel_id
                        {
                            "Secondary Step"
                        } else if self.config.channel_map.common_return_channel
                            == Some(ch.channel_id)
                        {
                            "Common / Return"
                        } else if self.config.channel_map.sense_monitor_channel
                            == Some(ch.channel_id)
                        {
                            "Sense / Monitor"
                        } else {
                            "Idle"
                        };
                        ui.label(format!("CH{}", ch.channel_id));
                        ui.label(&ch.module_label);
                        ui.label(RichText::new(role).strong().color(if role == "Idle" {
                            pal.text_muted
                        } else {
                            pal.cyan
                        }));
                        let mut note = self
                            .config
                            .channel_map
                            .custom_terminal_notes
                            .get(&ch.channel_id)
                            .cloned()
                            .unwrap_or_default();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut note)
                                    .desired_width(220.0)
                                    .hint_text("e.g. Probe Pin 3 / Triax Red"),
                            )
                            .changed()
                        {
                            if note.trim().is_empty() {
                                self.config
                                    .channel_map
                                    .custom_terminal_notes
                                    .remove(&ch.channel_id);
                            } else {
                                self.config
                                    .channel_map
                                    .custom_terminal_notes
                                    .insert(ch.channel_id, note);
                            }
                            changed = true;
                        }
                        ui.end_row();
                    }
                });

            if changed {
                self.multi_vi.sync_with_instrument(&self.config);
                self.save_local_config();
            }
        });
    }

    fn draw_data_table_workspace(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(
                RichText::new("Measurement Data Table & Export").color(pal.table_chart_title),
            );
            ui.add_space(10.0);
            if let Some(fam) = &self.active_family {
                if ui.button("📋 Copy CSV").clicked() {
                    ui.ctx().copy_text(export_family_csv(fam));
                    self.status_banner = "Copied full-precision CSV to clipboard.".to_string();
                }
                if ui.button("💾 Save CSV").clicked() {
                    let path = resolve_app_path(std::path::Path::new(&format!(
                        "ppa_run_{}.csv",
                        fam.run_id
                    )));
                    if std::fs::write(&path, export_family_csv(fam)).is_ok() {
                        self.status_banner = format!("Saved CSV to {}", path.display());
                    }
                }
                if ui.button("💾 Save JSON").clicked() {
                    let path = resolve_app_path(std::path::Path::new(&format!(
                        "ppa_run_{}.json",
                        fam.run_id
                    )));
                    if let Ok(j) = serde_json::to_string_pretty(fam) {
                        if std::fs::write(&path, j).is_ok() {
                            self.status_banner = format!("Saved JSON to {}", path.display());
                        }
                    }
                }
            }
            if ui
                .button("📂 Import JSON")
                .on_hover_text("Import a previously saved Pandora-PPA sweep family (.json) file")
                .clicked()
            {
                let out_dir = resolve_app_path(std::path::Path::new("."));
                if let crate::file_dialog::DialogOutcome::Selected(path) =
                    crate::file_dialog::pick_open_dataset_json(Some(&out_dir))
                {
                    match std::fs::read_to_string(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|txt| {
                            serde_json::from_str::<ViCurveFamily>(&txt).map_err(|e| e.to_string())
                        }) {
                        Ok(imported) => {
                            let n_tr = imported.traces.len();
                            let n_pts = imported.extracted.total_points;
                            self.live_traces = imported.traces.clone();
                            self.active_family = Some(imported);
                            self.status_banner = format!(
                                "Imported JSON sweep ({n_tr} trace(s), {n_pts} pts) <- {}",
                                path.display()
                            );
                        }
                        Err(e) => {
                            self.last_error = Some(format!("JSON import failed: {e}"));
                        }
                    }
                }
            }
            if let Some(fam) = &self.active_family {
                if ui
                    .button("Export RAW data")
                    .on_hover_text(
                        "Export ALL captured raw sweep samples across all traces to a portable .raw.json file",
                    )
                    .clicked()
                {
                    let def_name = format!("ppa_raw_run_{}.raw.json", fam.run_id);
                    let out_dir = resolve_app_path(std::path::Path::new("."));
                    let chosen = match crate::file_dialog::pick_save_dataset_json(
                        Some(&out_dir),
                        &def_name,
                    ) {
                        crate::file_dialog::DialogOutcome::Selected(p) => Some(p),
                        crate::file_dialog::DialogOutcome::FallbackModalNeeded => {
                            Some(out_dir.join(&def_name))
                        }
                        crate::file_dialog::DialogOutcome::Cancelled => None,
                    };
                    if let Some(path) = chosen {
                        let raw_file = pandora_core::PandoraRawDataFile::new(
                            "Pandora-PPA",
                            pandora_core::PandoraRawDataPayload::ViTracer {
                                sweeps: self.live_traces.clone(),
                            },
                        );
                        let n_raw = raw_file.total_raw_samples;
                        match pandora_core::save_raw_data_file(&path, &raw_file) {
                            Ok(written) => {
                                self.status_banner = format!(
                                    "Exported RAW data ({} trace(s), {n_raw} samples) -> {}",
                                    self.live_traces.len(),
                                    written.display()
                                );
                            }
                            Err(e) => {
                                self.last_error = Some(format!("RAW data export failed: {e}"));
                            }
                        }
                    }
                }
                if ui
                    .button("Import RAW data")
                    .on_hover_text(
                        "Import a Pandora-PPA .raw.json file containing all captured raw sweep points",
                    )
                    .clicked()
                {
                    let out_dir = resolve_app_path(std::path::Path::new("."));
                    if let crate::file_dialog::DialogOutcome::Selected(path) =
                        crate::file_dialog::pick_open_dataset_json(Some(&out_dir))
                    {
                        match pandora_core::load_raw_data_file(&path) {
                            Ok(raw_file) => match raw_file.payload {
                                pandora_core::PandoraRawDataPayload::ViTracer { sweeps } => {
                                    let n_traces = sweeps.len();
                                    let n_raw = raw_file.total_raw_samples;
                                    self.live_traces = sweeps;
                                    self.status_banner = format!(
                                        "Imported RAW data ({n_traces} trace(s), {n_raw} samples) <- {}",
                                        path.display()
                                    );
                                }
                                _ => {
                                    self.last_error = Some(
                                        "Selected RAW file is not a Pandora-PPA V-I Tracer dataset."
                                            .to_string(),
                                    );
                                }
                            },
                            Err(e) => {
                                self.last_error = Some(format!("RAW data import failed: {e}"));
                            }
                        }
                    }
                }
                if ui.button("📄 Export PDF").clicked() {
                    let path = resolve_app_path(std::path::Path::new(&format!(
                        "ppa_report_run_{}.pdf",
                        fam.run_id
                    )));
                    match export_family_pdf(fam, &self.config, &path) {
                        Ok(()) => {
                            self.status_banner =
                                format!("Exported PDF report to {}", path.display());
                        }
                        Err(e) => {
                            self.last_error = Some(format!("PDF export failed: {e}"));
                        }
                    }
                }
                if ui.button("📊 Export Excel (.xlsx)").clicked() {
                    let path = resolve_app_path(std::path::Path::new(&format!(
                        "ppa_data_run_{}.xlsx",
                        fam.run_id
                    )));
                    match export_family_xlsx(fam, &self.config, &path) {
                        Ok(()) => {
                            self.status_banner =
                                format!("Exported Excel workbook to {}", path.display());
                        }
                        Err(e) => {
                            self.last_error = Some(format!("Excel export failed: {e}"));
                        }
                    }
                }
            }
            if (!self.live_traces.is_empty()
                || self.active_family.is_some()
                || !self.reference_traces.is_empty())
                && ui
                    .button(RichText::new("🗑 Clear All Data").color(pal.hv_danger))
                    .clicked()
            {
                self.clear_all_measurement_data();
            }
        });
        ui.add_space(6.0);

        if self.live_traces.is_empty() {
            ui.label("No sweep data captured yet. Run a sweep from the VI-Tracer workspace.");
            return;
        }

        ui.horizontal_wrapped(|ui| {
            ui.label("Trace Filter:");
            if ui
                .selectable_label(self.selected_trace_filter.is_none(), "All Traces")
                .clicked()
            {
                self.selected_trace_filter = None;
            }
            for tr in &self.live_traces {
                if ui
                    .selectable_label(self.selected_trace_filter == Some(tr.trace_idx), &tr.label)
                    .clicked()
                {
                    self.selected_trace_filter = Some(tr.trace_idx);
                }
            }
        });
        ui.add_space(4.0);

        let mut updated_ann: Option<(usize, usize, Option<String>)> = None;
        crate::theme::show_bidirectional_grid(
            ui,
            "vi_data_table_2d_scroll",
            24.0,
            80.0,
            None,
            |ui| {
                egui::Grid::new("vi_data_table_grid")
                    .num_columns(8)
                    .striped(true)
                    .show(ui, |ui| {
                        for h in [
                            "Trace",
                            "Pt #",
                            "V Forced [V]",
                            "V Measured [V]",
                            "I Measured [A]",
                            "Power [mW]",
                            "Status",
                            "Annotation",
                        ] {
                            ui.label(RichText::new(h).strong().color(pal.text_muted));
                        }
                        ui.end_row();
                        for tr in &mut self.live_traces {
                            if self
                                .selected_trace_filter
                                .is_some_and(|sel| sel != tr.trace_idx)
                            {
                                continue;
                            }
                            let tr_label = tr.label.clone();
                            let tr_idx = tr.trace_idx;
                            for p in &mut tr.points {
                                ui.label(&tr_label);
                                ui.label(format!("{}", p.point_idx + 1));
                                ui.label(RichText::new(format!("{:+.6}", p.v_forced)).monospace());
                                ui.label(
                                    RichText::new(format!("{:+.6}", p.v_measured)).monospace(),
                                );
                                ui.label(
                                    RichText::new(format!("{:+.6E}", p.i_measured)).monospace(),
                                );
                                ui.label(
                                    RichText::new(format!("{:.4}", p.power_w * 1e3)).monospace(),
                                );
                                if p.compliance_hit {
                                    ui.label(
                                        RichText::new("COMPLIANCE").strong().color(pal.hv_danger),
                                    );
                                } else {
                                    ui.label(RichText::new("OK").color(pal.good));
                                }
                                let mut buf = p.annotation.clone().unwrap_or_default();
                                let te = ui.add(
                                    egui::TextEdit::singleline(&mut buf)
                                        .desired_width(160.0)
                                        .hint_text("Add note…"),
                                );
                                if te.changed() {
                                    let trimmed = buf.trim();
                                    let new_ann =
                                        (!trimmed.is_empty()).then(|| trimmed.to_string());
                                    p.annotation = new_ann.clone();
                                    updated_ann = Some((tr_idx, p.point_idx, new_ann));
                                }
                                ui.end_row();
                            }
                        }
                    });
            },
        );
        if let Some((t_idx, p_idx, new_ann)) = updated_ann {
            if let Some(fam) = self.active_family.as_mut() {
                if let Some(tr) = fam.traces.get_mut(t_idx) {
                    if let Some(pt) = tr.points.get_mut(p_idx) {
                        pt.annotation = new_ann;
                    }
                }
            }
        }
    }

    fn draw_io_log_workspace(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ppa_lock_seq_id = egui::Id::new("ppa_io_stream_scroll_lock_max_seq");
        let ppa_reset_scroll_id = egui::Id::new("ppa_io_stream_reset_scroll");
        ui.heading(
            RichText::new("I/O Stream Log, GPIB Bus Scanner & Manual Console")
                .color(pal.table_chart_title),
        );
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut self.io_subtab,
                0,
                format!(
                    "Live I/O Stream ({})",
                    crate::formatting::format_count_eng(self.bus_events.len())
                ),
            )
            .on_hover_text(format!(
                "{} total I/O stream entries (uncapped)",
                self.bus_events.len()
            ));
            ui.selectable_value(
                &mut self.io_subtab,
                1,
                format!("GPIB Bus Scanner ({})", self.scan_hits.len()),
            );
            ui.selectable_value(
                &mut self.io_subtab,
                2,
                format!("Fault History Log ({})", self.fault_history.len()),
            );
            ui.separator();
            if ui.button("Save Debug Log (.log)").clicked() {
                let path = resolve_app_path(std::path::Path::new("ppa_io_debug.log"));
                let mut text = format!(
                    "Pandora Parametric Analyzer (PPA) {APP_VERSION_TAG} I/O Log\nInstrument: {}\nEndpoint: {}\n\n",
                    self.config.active_instrument_summary(),
                    self.config.endpoint.bus_summary()
                );
                for ev in &self.bus_events {
                    text.push_str(&format!(
                        "#{} {} [{}] {:?} {}\n",
                        ev.seq,
                        ev.timestamp.to_rfc3339(),
                        ev.target,
                        ev.direction,
                        ev.payload
                    ));
                }
                if std::fs::write(&path, text).is_ok() {
                    self.status_banner = format!("Saved I/O debug log to {}", path.display());
                }
            }
            if ui.button("Clear Interface (DCL)").clicked() {
                let _ = self.channels.cmd_tx.send(ViTracerCommand::ManualBusOp {
                    target_label: self.config.active_instrument_summary(),
                    endpoint: self.config.endpoint.clone(),
                    op: ManualBusOpKind::Clear,
                    command: String::new(),
                    timeout_ms: self.manual_timeout_ms,
                });
            }
            if self.io_subtab == 0 {
                ui.label("Filter:");
                ui.text_edit_singleline(&mut self.bus_filter);
                if ui.button("Clear Log").clicked() {
                    self.bus_events.clear();
                    ui.ctx().data_mut(|d| {
                        d.remove::<u64>(ppa_lock_seq_id);
                        d.insert_temp(ppa_reset_scroll_id, true);
                    });
                }
            }
        });
        ui.add_space(6.0);

        let console_h = 128.0_f32;
        let top_h = (ui.available_height() - console_h - 10.0).max(160.0);

        ui.allocate_ui(egui::vec2(ui.available_width(), top_h), |ui| {
            if self.io_subtab == 0 {
                let mut locked_max_seq: Option<u64> = ui.ctx().data(|d| d.get_temp(ppa_lock_seq_id));
                if self.bus_events.is_empty() {
                    locked_max_seq = None;
                    ui.ctx().data_mut(|d| d.remove::<u64>(ppa_lock_seq_id));
                }
                let pending_new_cnt = locked_max_seq.map_or(0, |max_s| {
                    self.bus_events.iter().filter(|ev| ev.seq > max_s).count()
                });
                if locked_max_seq.is_some() {
                    ui.horizontal_wrapped(|ui| {
                        crate::theme::draw_pill(
                            ui,
                            &format!("SCROLL LOCKED (+{pending_new_cnt} new)"),
                            Color32::WHITE,
                            pal.weak,
                        );
                        if ui.button("Jump to Latest (Resume Autoscroll)").clicked() {
                            locked_max_seq = None;
                            ui.ctx().data_mut(|d| {
                                d.remove::<u64>(ppa_lock_seq_id);
                                d.insert_temp(ppa_reset_scroll_id, true);
                            });
                        }
                        ui.label(
                            RichText::new(
                                "Scroll locked at your position while live capture continues. Scroll to bottom or click Clear Log to resume autoscroll.",
                            )
                            .size(11.5)
                            .color(pal.text_secondary),
                        );
                    });
                    ui.add_space(4.0);
                }

                let did_reset_scroll = ui.ctx().data_mut(|d| {
                    let v = d.get_temp::<bool>(ppa_reset_scroll_id).unwrap_or(false);
                    if v {
                        d.remove::<bool>(ppa_reset_scroll_id);
                    }
                    v
                });

                let q = self.bus_filter.trim().to_ascii_lowercase();
                let matching: Vec<&BusEvent> = self
                    .bus_events
                    .iter()
                    .filter(|ev| match locked_max_seq {
                        Some(max_s) => ev.seq <= max_s,
                        None => true,
                    })
                    .filter(|ev| {
                        q.is_empty()
                            || ev.payload.to_ascii_lowercase().contains(&q)
                            || ev.target.to_ascii_lowercase().contains(&q)
                    })
                    .collect();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Seq").strong().color(pal.text_muted));
                    ui.add_space(28.0);
                    ui.label(RichText::new("UTC Time").strong().color(pal.text_muted));
                    ui.add_space(42.0);
                    ui.label(RichText::new("Target").strong().color(pal.text_muted));
                    ui.add_space(90.0);
                    ui.label(RichText::new("Dir").strong().color(pal.text_muted));
                    ui.add_space(28.0);
                    ui.label(RichText::new("Payload").strong().color(pal.text_muted));
                });
                ui.separator();
                let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
                let io_max_h = crate::theme::bounded_table_scroll_height(ui, 24.0, 80.0, None);
                let io_avail_w = ui.available_width();
                let mut io_scroll = egui::ScrollArea::both()
                    .id_salt("ppa_io_stream_2d_scroll")
                    .drag_to_scroll(false)
                    .auto_shrink([false, false])
                    .max_height(io_max_h)
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .stick_to_bottom(locked_max_seq.is_none());
                if did_reset_scroll {
                    io_scroll = io_scroll.vertical_scroll_offset(f32::MAX);
                }
                if io_avail_w.is_finite() && io_avail_w > 1.0 {
                    io_scroll = io_scroll.max_width(io_avail_w);
                }
                let ppa_sel_all_id = egui::Id::new("ppa_io_stream_select_all");
                let mut ppa_all_selected: bool =
                    ui.ctx().data(|d| d.get_temp(ppa_sel_all_id).unwrap_or(false));
                if matching.is_empty() {
                    ppa_all_selected = false;
                }
                let other_editing = ui.ctx().wants_keyboard_input();
                if !other_editing && !matching.is_empty() {
                    if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) {
                        ppa_all_selected = true;
                        ui.input_mut(|i| {
                            i.events.retain(|e| {
                                !matches!(
                                    e,
                                    egui::Event::Key {
                                        key: egui::Key::A,
                                        pressed: true,
                                        modifiers,
                                        ..
                                    } if modifiers.command
                                )
                            });
                        });
                    } else if ppa_all_selected && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        ppa_all_selected = false;
                    } else if ppa_all_selected
                        && ui.input(|i| {
                            i.events.iter().any(|e| matches!(e, egui::Event::Copy))
                                || (i.modifiers.command && i.key_pressed(egui::Key::C))
                        })
                    {
                        let mut tsv = String::from("Seq\tUTC Time\tTarget\tDir\tPayload\n");
                        for ev in &matching {
                            tsv.push_str(&format!(
                                "#{}\t{}\t{}\t{:?}\t{}\n",
                                ev.seq,
                                ev.timestamp.format("%H:%M:%S%.3f"),
                                ev.target,
                                ev.direction,
                                ev.payload
                            ));
                        }
                        ui.ctx().copy_text(tsv);
                    }
                }
                let scroll_out = io_scroll.show_rows(ui, row_h, matching.len(), |ui, row_range| {
                    for idx in row_range {
                        if let Some(ev) = matching.get(idx) {
                            let row_resp = ui
                                .horizontal(|ui| {
                                    ui.label(RichText::new(format!("#{:<5}", ev.seq)).monospace());
                                    ui.label(
                                        RichText::new(
                                            ev.timestamp.format("%H:%M:%S%.3f").to_string(),
                                        )
                                        .monospace(),
                                    );
                                    ui.label(RichText::new(&ev.target).monospace());
                                    ui.label(
                                        RichText::new(format!("{:?}", ev.direction)).monospace(),
                                    );
                                    ui.label(RichText::new(&ev.payload).monospace());
                                })
                                .response;
                            if ppa_all_selected {
                                ui.painter().rect_filled(
                                    row_resp.rect,
                                    0.0,
                                    Color32::from_rgba_unmultiplied(65, 130, 225, 40),
                                );
                            }
                            let row_interact =
                                row_resp.interact(egui::Sense::click());
                            if row_interact.clicked() && ppa_all_selected {
                                ppa_all_selected = false;
                            }
                            row_interact.context_menu(|ui| {
                                if ui.button("Select All  (Ctrl+A)").clicked() {
                                    ppa_all_selected = true;
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Copy as text").clicked() {
                                    let mut tsv = String::new();
                                    if ppa_all_selected {
                                        tsv.push_str("Seq\tUTC Time\tTarget\tDir\tPayload\n");
                                        for item in &matching {
                                            tsv.push_str(&format!(
                                                "#{}\t{}\t{}\t{:?}\t{}\n",
                                                item.seq,
                                                item.timestamp.format("%H:%M:%S%.3f"),
                                                item.target,
                                                item.direction,
                                                item.payload
                                            ));
                                        }
                                    } else {
                                        tsv.push_str(&format!(
                                            "#{}\t{}\t{}\t{:?}\t{}",
                                            ev.seq,
                                            ev.timestamp.format("%H:%M:%S%.3f"),
                                            ev.target,
                                            ev.direction,
                                            ev.payload
                                        ));
                                    }
                                    ui.ctx().copy_text(tsv);
                                    ui.close_menu();
                                }
                                if ui.button("Copy as CSV").clicked() {
                                    let esc = |s: &str| {
                                        if s.contains(',') || s.contains('"') || s.contains('\n') {
                                            format!("\"{}\"", s.replace('"', "\"\""))
                                        } else {
                                            s.to_string()
                                        }
                                    };
                                    let mut csv = String::new();
                                    if ppa_all_selected {
                                        csv.push_str("Seq,UTC Time,Target,Dir,Payload\n");
                                        for item in &matching {
                                            csv.push_str(&format!(
                                                "#{},{},{},{:?},{}\n",
                                                item.seq,
                                                item.timestamp.format("%H:%M:%S%.3f"),
                                                esc(&item.target),
                                                item.direction,
                                                esc(&item.payload)
                                            ));
                                        }
                                    } else {
                                        csv.push_str(&format!(
                                            "#{},{},{},{:?},{}",
                                            ev.seq,
                                            ev.timestamp.format("%H:%M:%S%.3f"),
                                            esc(&ev.target),
                                            ev.direction,
                                            esc(&ev.payload)
                                        ));
                                    }
                                    ui.ctx().copy_text(csv);
                                    ui.close_menu();
                                }
                            });
                        }
                    }
                });
                ui.ctx()
                    .data_mut(|d| d.insert_temp(ppa_sel_all_id, ppa_all_selected));
                if !did_reset_scroll && !matching.is_empty() {
                    let overflow_h = scroll_out.content_size.y - scroll_out.inner_rect.height();
                    if overflow_h > row_h * 0.5 {
                        let dist_from_bottom = overflow_h - scroll_out.state.offset.y;
                        if dist_from_bottom >= row_h * 0.5 {
                            if locked_max_seq.is_none() {
                                if let Some(last_ev) = self.bus_events.back() {
                                    ui.ctx()
                                        .data_mut(|d| d.insert_temp(ppa_lock_seq_id, last_ev.seq));
                                }
                            }
                        } else if locked_max_seq.is_some() {
                            ui.ctx().data_mut(|d| d.remove::<u64>(ppa_lock_seq_id));
                        }
                    }
                }
            } else if self.io_subtab == 1 {
                // GPIB Bus Scanner subtab
                ui.horizontal_wrapped(|ui| {
                    ui.label("Start PAD:");
                    ui.add(egui::DragValue::new(&mut self.scan_start_pad).range(1..=30));
                    ui.label("End PAD:");
                    ui.add(egui::DragValue::new(&mut self.scan_end_pad).range(1..=30));
                    ui.checkbox(&mut self.scan_probe_scpi, "Probe *IDN?");
                    if !self.scan_running {
                        if ui.button("🔍 Scan GPIB Bus").clicked() {
                            self.apply_endpoint_buffers_to_config();
                            self.scan_hits.clear();
                            self.scan_running = true;
                            self.scan_progress_pad = self.scan_start_pad;
                            let _ = self.channels.cmd_tx.send(ViTracerCommand::ScanGpibBus {
                                base_endpoint: self.config.endpoint.clone(),
                                start_pad: self.scan_start_pad,
                                end_pad: self.scan_end_pad,
                                probe_scpi_idn: self.scan_probe_scpi,
                            });
                        }
                    } else if ui.button("⏹ Cancel Scan").clicked() {
                        self.channels.scan_cancel.store(true, Ordering::SeqCst);
                        let _ = self.channels.cmd_tx.send(ViTracerCommand::CancelBusScan);
                    }
                    if self.scan_running {
                        ui.label(
                            RichText::new(format!(
                                "Scanning PAD {} / {}...",
                                self.scan_progress_pad, self.scan_end_pad
                            ))
                            .color(pal.source_digits),
                        );
                    }
                });
                ui.add_space(6.0);
                let mut assign_primary: Option<EndpointConfig> = None;
                let mut assign_detector: Option<EndpointConfig> = None;
                crate::theme::show_bidirectional_grid(
                    ui,
                    "ppa_scan_hits_2d_scroll",
                    24.0,
                    80.0,
                    None,
                    |ui| {
                        egui::Grid::new("ppa_scan_hits_grid")
                            .num_columns(5)
                            .striped(true)
                            .show(ui, |ui| {
                                for h in ["PAD", "Kind", "Identity (*IDN? / ID?)", "RTT", "Assign"]
                                {
                                    ui.label(RichText::new(h).strong().color(pal.text_muted));
                                }
                                ui.end_row();
                                for hit in &self.scan_hits {
                                    ui.label(RichText::new(format!("PAD {}", hit.pad)).monospace());
                                    ui.label(format!("{:?}", hit.kind));
                                    ui.label(RichText::new(&hit.id_string).monospace());
                                    ui.label(format!("{} ms", hit.response_ms));
                                    ui.horizontal(|ui| {
                                        if ui.button("Use as Primary").clicked() {
                                            assign_primary = Some(hit.endpoint.clone());
                                        }
                                        if ui.button("Use as Detector").clicked() {
                                            assign_detector = Some(hit.endpoint.clone());
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    },
                );
                if let Some(ep) = assign_primary {
                    self.config.endpoint = ep;
                    self.sync_endpoint_buffers_from_config();
                    self.save_local_config();
                    self.status_banner =
                        "Assigned scanned instrument as Primary Source.".to_string();
                }
                if let Some(ep) = assign_detector {
                    self.config.delta_mode.detector_endpoint = ep;
                    self.config.delta_mode.enabled = true;
                    self.save_local_config();
                    self.status_banner =
                        "Assigned scanned instrument as Delta-Mode Detector.".to_string();
                }
            } else {
                // Fault History Log subtab (matching 57xx Fault Queue / Fault History)
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("🔍 Query Active Instrument Error Queue")
                        .on_hover_text(
                            "Query the selected instrument's error/fault queue (:SYST:ERR? / ERR? / U1X)",
                        )
                        .clicked()
                    {
                        self.dispatch_service_procedure(
                            self.config.selected_instrument_idx,
                            PpaServiceProcedure::QueryErrorQueue,
                        );
                    }
                    if ui.button("💾 Export Fault Log (.csv)").clicked() {
                        let path = resolve_app_path(std::path::Path::new("ppa_fault_history.csv"));
                        let mut csv =
                            String::from("timestamp_utc,instrument_id,instrument,source,code,message\n");
                        for f in &self.fault_history {
                            let msg = f.message.replace('"', "\"\"");
                            csv.push_str(&format!(
                                "{},{},\"{}\",\"{}\",\"{}\",\"{}\"\n",
                                f.timestamp.to_rfc3339(),
                                f.instrument_id,
                                f.instrument_label.replace('"', "\"\""),
                                f.source.replace('"', "\"\""),
                                f.code.replace('"', "\"\""),
                                msg
                            ));
                        }
                        if std::fs::write(&path, csv).is_ok() {
                            self.status_banner = format!("Exported fault log to {}", path.display());
                        }
                    }
                    if !self.fault_history.is_empty() && ui.button("Clear Faults").clicked() {
                        self.fault_history.clear();
                        self.last_error = None;
                    }
                });
                ui.add_space(4.0);
                if self.fault_history.is_empty() {
                    ui.label(
                        RichText::new("No faults recorded in this session.")
                            .color(pal.good),
                    );
                } else {
                    crate::theme::show_bidirectional_grid(
                        ui,
                        "ppa_fault_history_scroll",
                        24.0,
                        80.0,
                        None,
                        |ui| {
                            egui::Grid::new("ppa_fault_history_grid")
                                .num_columns(5)
                                .striped(true)
                                .show(ui, |ui| {
                                    for h in ["UTC Time", "Instrument", "Source", "Code", "Message"]
                                    {
                                        ui.label(RichText::new(h).strong().color(pal.text_muted));
                                    }
                                    ui.end_row();
                                    for f in self.fault_history.iter().rev() {
                                        ui.label(
                                            RichText::new(
                                                f.timestamp.format("%Y-%m-%d %H:%M:%S").to_string(),
                                            )
                                            .monospace(),
                                        );
                                        ui.label(&f.instrument_label);
                                        ui.label(&f.source);
                                        ui.label(
                                            RichText::new(&f.code).strong().color(pal.fail),
                                        );
                                        ui.label(RichText::new(&f.message).color(pal.text_primary));
                                        ui.end_row();
                                    }
                                });
                        },
                    );
                }
            }
        });

        ui.add_space(6.0);

        // Persistent Manual Write / Read / Query Console (matching 57xx GpibMonitor)
        egui::Frame::group(ui.style())
            .fill(pal.card_bg)
            .stroke(Stroke::new(1.0_f32, pal.border_strong))
            .corner_radius(CornerRadius::same(6))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Manual GPIB Console")
                            .strong()
                            .color(pal.cyan),
                    );
                    ui.label("Target:");
                    let mut targets: Vec<(String, EndpointConfig)> = vec![(
                        format!("Primary: {}", self.config.active_instrument_summary()),
                        self.config.endpoint.clone(),
                    )];
                    if self.config.delta_mode.enabled {
                        targets.push((
                            format!(
                                "Detector: {}",
                                self.config.delta_mode.detector.short_label()
                            ),
                            self.config.delta_mode.detector_endpoint.clone(),
                        ));
                    }
                    for hit in &self.scan_hits {
                        targets.push((
                            format!("Scanned PAD {} ({})", hit.pad, hit.id_string),
                            hit.endpoint.clone(),
                        ));
                    }
                    if self.manual_target_idx >= targets.len() {
                        self.manual_target_idx = 0;
                    }
                    crate::theme::combo_box("ppa_manual_target")
                        .selected_text(&targets[self.manual_target_idx].0)
                        .show_ui(ui, |ui| {
                            for (idx, (lbl, _)) in targets.iter().enumerate() {
                                ui.selectable_value(&mut self.manual_target_idx, idx, lbl);
                            }
                        });
                    ui.label("Timeout [ms]:");
                    ui.add(egui::DragValue::new(&mut self.manual_timeout_ms).range(200..=30000));
                    for preset in [
                        "*IDN?",
                        ":SYST:ERR?",
                        "UNT?",
                        "U0X",
                        "print(localnode.model)",
                    ] {
                        if ui.button(preset).clicked() {
                            self.manual_cmd_input = preset.to_string();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Cmd:");
                    let te = ui.add(
                        egui::TextEdit::singleline(&mut self.manual_cmd_input)
                            .desired_width(340.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let (tgt_label, tgt_ep) = {
                        let mut targets: Vec<(String, EndpointConfig)> = vec![(
                            self.config.active_instrument_summary(),
                            self.config.endpoint.clone(),
                        )];
                        if self.config.delta_mode.enabled {
                            targets.push((
                                self.config.delta_mode.detector.short_label().to_string(),
                                self.config.delta_mode.detector_endpoint.clone(),
                            ));
                        }
                        for hit in &self.scan_hits {
                            targets.push((format!("PAD {}", hit.pad), hit.endpoint.clone()));
                        }
                        targets
                            .get(self.manual_target_idx)
                            .cloned()
                            .unwrap_or_else(|| {
                                (
                                    self.config.active_instrument_summary(),
                                    self.config.endpoint.clone(),
                                )
                            })
                    };
                    if ui.button("Query").clicked() || enter {
                        let _ = self.channels.cmd_tx.send(ViTracerCommand::ManualBusOp {
                            target_label: tgt_label.clone(),
                            endpoint: tgt_ep.clone(),
                            op: ManualBusOpKind::Query,
                            command: self.manual_cmd_input.clone(),
                            timeout_ms: self.manual_timeout_ms,
                        });
                    }
                    if ui
                        .button("Serial Poll")
                        .on_hover_text(
                            "Perform an IEEE-488 Serial Poll (SPOLL / Read Status Byte STB)",
                        )
                        .clicked()
                    {
                        let _ = self.channels.cmd_tx.send(ViTracerCommand::ManualBusOp {
                            target_label: tgt_label.clone(),
                            endpoint: tgt_ep.clone(),
                            op: ManualBusOpKind::SerialPoll,
                            command: String::new(),
                            timeout_ms: self.manual_timeout_ms,
                        });
                    }
                    if ui.button("Write").clicked() {
                        let _ = self.channels.cmd_tx.send(ViTracerCommand::ManualBusOp {
                            target_label: tgt_label.clone(),
                            endpoint: tgt_ep.clone(),
                            op: ManualBusOpKind::Write,
                            command: self.manual_cmd_input.clone(),
                            timeout_ms: self.manual_timeout_ms,
                        });
                    }
                    if ui.button("Read").clicked() {
                        let _ = self.channels.cmd_tx.send(ViTracerCommand::ManualBusOp {
                            target_label: tgt_label.clone(),
                            endpoint: tgt_ep.clone(),
                            op: ManualBusOpKind::Read,
                            command: String::new(),
                            timeout_ms: self.manual_timeout_ms,
                        });
                    }
                    if ui.button("Clear").clicked() {
                        let _ = self.channels.cmd_tx.send(ViTracerCommand::ManualBusOp {
                            target_label: tgt_label,
                            endpoint: tgt_ep,
                            op: ManualBusOpKind::Clear,
                            command: String::new(),
                            timeout_ms: self.manual_timeout_ms,
                        });
                    }
                });
                if let Some((ok, msg)) = &self.manual_last_reply {
                    ui.label(RichText::new(msg).monospace().size(11.8).color(if *ok {
                        pal.meter_digits
                    } else {
                        pal.fail
                    }));
                }
            });
    }

    fn draw_options_drawer(&mut self, ctx: &egui::Context, pal: &Palette) {
        if !self.options_drawer_open {
            return;
        }
        let mut close_drawer = false;
        egui::SidePanel::right("ppa_options_drawer")
            .resizable(true)
            .default_width(370.0)
            .width_range(310.0..=500.0)
            .frame(
                egui::Frame::NONE
                    .fill(pal.rail_bg)
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .stroke(Stroke::new(1.2_f32, pal.border_strong)),
            )
            .show(ctx, |ui| {
                ui.set_max_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Global Options & System State")
                                .size(15.0)
                                .strong()
                                .color(pal.text_primary),
                        );
                        ui.label(
                            RichText::new("Theme, UI Scale, Full-Screen, Export/Import & Updates")
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(RichText::new("Close ✕").strong()).clicked() {
                            close_drawer = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .id_salt("ppa_options_drawer_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Appearance & Layout card (matching 57xx OptionsDrawerPanel)
                        crate::theme::card_frame(pal).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Appearance, Scale & Window Mode")
                                    .size(13.5)
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.add_space(6.0);

                            // Theme segmented selector
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Color Theme:").strong());
                                let is_dark = self.theme_mode == ThemeMode::Dark;
                                if ui
                                    .selectable_label(is_dark, if is_dark { "● Dark" } else { "Dark" })
                                    .clicked()
                                    && !is_dark
                                {
                                    self.theme_mode = ThemeMode::Dark;
                                    self.style_dirty = true;
                                    self.save_local_config();
                                }
                                if ui
                                    .selectable_label(!is_dark, if !is_dark { "● Light" } else { "Light" })
                                    .clicked()
                                    && is_dark
                                {
                                    self.theme_mode = ThemeMode::Light;
                                    self.style_dirty = true;
                                    self.save_local_config();
                                }
                            });

                            ui.add_space(5.0);

                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Button Style:").strong());
                                for &style_opt in theme::ButtonAffordanceStyle::ALL {
                                    let active = self.button_affordance == style_opt;
                                    if ui
                                        .selectable_label(active, style_opt.label())
                                        .on_hover_text(
                                            "Configure how clickable buttons are visually distinguished from static labels",
                                        )
                                        .clicked()
                                    {
                                        self.button_affordance = style_opt;
                                        self.style_dirty = true;
                                    }
                                }
                            });

                            ui.add_space(6.0);

                            // UI Scale / Rescale row
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("UI Scale:").strong());
                                for &(z, lbl) in &[
                                    (0.85_f32, "85%"),
                                    (1.00_f32, "100%"),
                                    (1.15_f32, "115%"),
                                    (1.25_f32, "125%"),
                                    (1.50_f32, "150%"),
                                ] {
                                    let active = (self.ui_zoom - z).abs() < 0.03;
                                    if ui.selectable_label(active, lbl).clicked() {
                                        self.ui_zoom = z;
                                        self.style_dirty = true;
                                        self.save_local_config();
                                    }
                                }
                                let mut pct = self.ui_zoom * 100.0;
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut pct)
                                            .speed(1.0)
                                            .range(75.0..=225.0)
                                            .fixed_decimals(0)
                                            .suffix("%"),
                                    )
                                    .on_hover_text(
                                        "Tip: Hold Ctrl + Mouse Wheel anywhere to scale UI elements",
                                    )
                                    .changed()
                                {
                                    self.ui_zoom = (pct / 100.0).clamp(0.75, 2.25);
                                    self.style_dirty = true;
                                    self.save_local_config();
                                }
                            });

                            ui.add_space(5.0);

                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Button Style:").strong());
                                for &style_opt in theme::ButtonAffordanceStyle::ALL {
                                    let active = self.button_affordance == style_opt;
                                    if ui
                                        .selectable_label(active, style_opt.label())
                                        .on_hover_text(
                                            "Configure how clickable buttons are visually distinguished from static labels",
                                        )
                                        .clicked()
                                    {
                                        self.button_affordance = style_opt;
                                        self.style_dirty = true;
                                    }
                                }
                            });

                            ui.add_space(6.0);

                            // Window Mode row
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Window Mode:").strong());
                                if ui
                                    .selectable_label(!self.fullscreen_mode, "● Windowed")
                                    .clicked()
                                    && self.fullscreen_mode
                                {
                                    self.set_fullscreen(ctx, false);
                                }
                                if ui
                                    .selectable_label(
                                        self.fullscreen_mode,
                                        "● Full Screen (F11)",
                                    )
                                    .clicked()
                                    && !self.fullscreen_mode
                                {
                                    self.set_fullscreen(ctx, true);
                                }
                            });

                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Left Navigation:").strong());
                                if ui
                                    .selectable_label(self.show_panels, "● Shown")
                                    .clicked()
                                {
                                    self.show_panels = true;
                                }
                                if ui
                                    .selectable_label(!self.show_panels, "○ Hidden (Ctrl+B)")
                                    .clicked()
                                {
                                    self.show_panels = false;
                                }
                            });
                        });

                        ui.add_space(10.0);

                        // Configuration & Data Export / Import card
                        crate::theme::card_frame(pal).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Config, Data & PDF Report Export / Import")
                                    .size(13.5)
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("💾 Export Config (.json)").clicked() {
                                    let path = resolve_app_path(std::path::Path::new(
                                        "ppa_config_export.json",
                                    ));
                                    let mut snap = self.config.clone();
                                    snap.ui_zoom = self.ui_zoom;
                                    snap.dark_theme = self.theme_mode == ThemeMode::Dark;
                                    snap.sync_primary_to_selected();
                                    if let Ok(json) = serde_json::to_string_pretty(&snap) {
                                        if std::fs::write(&path, json).is_ok() {
                                            self.status_banner = format!(
                                                "Exported PPA config to {}",
                                                path.display()
                                            );
                                        }
                                    }
                                }
                                if ui.button("📂 Import Config (.json)").clicked() {
                                    let out_dir = resolve_app_path(std::path::Path::new("."));
                                    if let crate::file_dialog::DialogOutcome::Selected(path) =
                                        crate::file_dialog::pick_open_dataset_json(Some(&out_dir))
                                    {
                                        if let Ok(txt) = std::fs::read_to_string(&path) {
                                            if let Some(mut cfg) = Self::parse_config_text(&txt) {
                                                cfg.ensure_default_instrument();
                                                cfg.sync_selected_to_primary();
                                                self.ui_zoom = cfg.ui_zoom.clamp(0.75, 2.25);
                                                self.theme_mode = if cfg.dark_theme {
                                                    ThemeMode::Dark
                                                } else {
                                                    ThemeMode::Light
                                                };
                                                self.config = cfg;
                                                self.style_dirty = true;
                                                self.sync_endpoint_buffers_from_config();
                                                self.multi_vi.sync_with_instrument(&self.config);
                                                self.save_local_config();
                                                self.status_banner = format!(
                                                    "Imported PPA config from {}",
                                                    path.display()
                                                );
                                            } else {
                                                self.last_error = Some(
                                                    "Selected JSON is not a valid Pandora-PPA configuration."
                                                        .to_string(),
                                                );
                                            }
                                        }
                                    }
                                }
                            });
                            ui.add_space(4.0);
                            if let Some(fam) = &self.active_family {
                                ui.horizontal_wrapped(|ui| {
                                    if ui.button("📄 Export PDF Report").clicked() {
                                        let path = resolve_app_path(std::path::Path::new(
                                            &format!("ppa_report_run_{}.pdf", fam.run_id),
                                        ));
                                        match export_family_pdf(fam, &self.config, &path) {
                                            Ok(()) => {
                                                self.status_banner = format!(
                                                    "Exported PDF report to {}",
                                                    path.display()
                                                );
                                            }
                                            Err(e) => {
                                                self.last_error =
                                                    Some(format!("PDF export failed: {e}"));
                                            }
                                        }
                                    }
                                    if ui.button("💾 Save CSV").clicked() {
                                        let path = resolve_app_path(std::path::Path::new(
                                            &format!("ppa_run_{}.csv", fam.run_id),
                                        ));
                                        if std::fs::write(&path, export_family_csv(fam)).is_ok() {
                                            self.status_banner =
                                                format!("Saved CSV to {}", path.display());
                                        }
                                    }
                                });
                            } else {
                                ui.label(
                                    RichText::new(
                                        "Run or import a sweep to enable PDF & CSV report export.",
                                    )
                                    .size(11.5)
                                    .color(pal.text_muted),
                                );
                            }
                        });

                        ui.add_space(10.0);

                        // Updates & About card
                        crate::theme::card_frame(pal).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Updates & About")
                                    .size(13.5)
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Check for Updates").clicked() {
                                    crate::updater::spawn_update_check_for_stem(
                                        PPA_BIN_NAME,
                                        Arc::clone(&self.update_check_state),
                                        ctx.clone(),
                                    );
                                }
                                if ui.button("ℹ About Pandora-PPA").clicked() {
                                    self.about_modal_open = true;
                                }
                            });
                        });
                    });
            });

        if close_drawer {
            self.options_drawer_open = false;
        }
    }

    fn draw_service_workspace(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        self.config.ensure_default_instrument();
        ui.heading(
            RichText::new("Instrument Service & Diagnostics (Autozero, Self-Test, Error Queue)")
                .color(pal.table_chart_title),
        );
        ui.label(
            RichText::new(
                "Run dialect-aware service procedures on the selected instrument or across all active instruments in the experiment.",
            )
            .color(pal.text_muted),
        );
        ui.add_space(8.0);

        let sel_idx = self.config.selected_instrument_idx;
        let sel_summary = self
            .config
            .instruments
            .get(sel_idx)
            .map(|i| {
                format!(
                    "#{} {} — {} ({})",
                    sel_idx + 1,
                    i.alias,
                    i.display_summary(),
                    i.endpoint.bus_summary()
                )
            })
            .unwrap_or_else(|| self.config.active_instrument_summary());

        // Target instrument selector + single-instrument procedures
        egui::Frame::group(ui.style())
            .fill(pal.card_bg)
            .stroke(Stroke::new(1.0_f32, pal.cyan))
            .corner_radius(CornerRadius::same(6))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Target Instrument:").strong());
                    let mut next_idx = sel_idx;
                    crate::theme::combo_box("ppa_service_target_inst")
                        .selected_text(&sel_summary)
                        .width(420.0)
                        .show_ui(ui, |ui| {
                            for (idx, inst) in self.config.instruments.iter().enumerate() {
                                let lbl = format!(
                                    "#{} {} [{}] ({})",
                                    idx + 1,
                                    inst.alias,
                                    if inst.enabled { "Active" } else { "Disabled" },
                                    inst.endpoint.bus_summary()
                                );
                                ui.selectable_value(&mut next_idx, idx, lbl);
                            }
                        });
                    if next_idx != sel_idx {
                        self.select_instrument(next_idx);
                    }
                });
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    for proc_kind in PpaServiceProcedure::ALL {
                        let (wire_cmd, _, _) = proc_kind.wire_command(self.config.family);
                        if ui
                            .button(RichText::new(proc_kind.label()).strong())
                            .on_hover_text(format!(
                                "Send `{wire_cmd}` ({}) to selected instrument",
                                self.config.family.dialect().label()
                            ))
                            .clicked()
                        {
                            self.dispatch_service_procedure(
                                self.config.selected_instrument_idx,
                                proc_kind,
                            );
                        }
                    }
                });
            });

        ui.add_space(8.0);

        // Batch procedures across all active instruments
        let active_indices: Vec<usize> = self
            .config
            .instruments
            .iter()
            .enumerate()
            .filter(|(_, i)| i.enabled)
            .map(|(idx, _)| idx)
            .collect();
        egui::Frame::group(ui.style())
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(6))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Batch Across All Active Instruments ({}):",
                            active_indices.len()
                        ))
                        .strong()
                        .color(pal.text_primary),
                    );
                    if ui.button("Identify All Active").clicked() {
                        for &idx in &active_indices {
                            self.dispatch_service_procedure(
                                idx,
                                PpaServiceProcedure::QueryIdentity,
                            );
                        }
                    }
                    if ui.button("Autozero All Active").clicked() {
                        for &idx in &active_indices {
                            self.dispatch_service_procedure(idx, PpaServiceProcedure::AutozeroOnce);
                        }
                    }
                    if ui.button("Self-Test All Active").clicked() {
                        for &idx in &active_indices {
                            self.dispatch_service_procedure(idx, PpaServiceProcedure::SelfTest);
                        }
                    }
                    if ui.button("Query All Error Queues").clicked() {
                        for &idx in &active_indices {
                            self.dispatch_service_procedure(
                                idx,
                                PpaServiceProcedure::QueryErrorQueue,
                            );
                        }
                    }
                });
            });

        ui.add_space(8.0);

        // Service Procedure History Table
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "Service Procedure History ({})",
                    self.service_history.len()
                ))
                .strong()
                .color(pal.table_chart_title),
            );
            if !self.service_history.is_empty() {
                if ui.button("💾 Export Service Log (.csv)").clicked() {
                    let path = resolve_app_path(std::path::Path::new("ppa_service_history.csv"));
                    let mut csv = String::from(
                        "timestamp_utc,instrument_id,instrument,procedure,passed,elapsed_ms,raw_reply\n",
                    );
                    for s in &self.service_history {
                        csv.push_str(&format!(
                            "{},{},\"{}\",\"{}\",{},{},\"{}\"\n",
                            s.timestamp.to_rfc3339(),
                            s.instrument_id,
                            s.instrument_label.replace('"', "\"\""),
                            s.procedure.label(),
                            s.passed,
                            s.elapsed_ms,
                            s.raw_reply.replace('"', "\"\"")
                        ));
                    }
                    if std::fs::write(&path, csv).is_ok() {
                        self.status_banner =
                            format!("Exported service history to {}", path.display());
                    }
                }
                if ui.button("Clear History").clicked() {
                    self.service_history.clear();
                }
            }
        });
        ui.add_space(4.0);

        if self.service_history.is_empty() {
            ui.label(
                RichText::new("No service procedures executed yet in this session.")
                    .color(pal.text_muted),
            );
        } else {
            crate::theme::show_bidirectional_grid(
                ui,
                "ppa_service_history_scroll",
                24.0,
                120.0,
                None,
                |ui| {
                    egui::Grid::new("ppa_service_history_grid")
                        .num_columns(6)
                        .striped(true)
                        .show(ui, |ui| {
                            for h in [
                                "UTC Time",
                                "Instrument",
                                "Procedure",
                                "Result",
                                "RTT",
                                "Reply / Details",
                            ] {
                                ui.label(RichText::new(h).strong().color(pal.text_muted));
                            }
                            ui.end_row();
                            for item in self.service_history.iter().rev() {
                                ui.label(
                                    RichText::new(
                                        item.timestamp.format("%Y-%m-%d %H:%M:%S").to_string(),
                                    )
                                    .monospace(),
                                );
                                ui.label(&item.instrument_label);
                                ui.label(item.procedure.label());
                                if item.passed {
                                    ui.label(RichText::new("PASS").strong().color(pal.good));
                                } else {
                                    ui.label(RichText::new("FAIL").strong().color(pal.fail));
                                }
                                ui.label(format!("{} ms", item.elapsed_ms));
                                ui.label(RichText::new(&item.raw_reply).monospace());
                                ui.end_row();
                            }
                        });
                },
            );
        }
    }

    fn draw_reference_docs_workspace(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.heading(
            RichText::new("Offline Instrument Reference Documentation")
                .color(pal.table_chart_title),
        );
        ui.label(
            RichText::new(
                "Embedded per-family operation, communication, and service guides (zero HTTP listener, zero instrument traffic).",
            )
            .color(pal.text_muted),
        );
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            for fam in SmuFamily::ALL {
                if ui
                    .selectable_label(self.doc_family == fam, fam.short_label())
                    .clicked()
                {
                    self.doc_family = fam;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.doc_tab, DocTab::Operation, "Operation");
            ui.selectable_value(&mut self.doc_tab, DocTab::Communication, "Communication");
            ui.selectable_value(&mut self.doc_tab, DocTab::Service, "Service & Diagnostics");
        });
        ui.separator();

        let docs = self.doc_family.reference_docs();
        let body = match self.doc_tab {
            DocTab::Operation => docs.operation_md,
            DocTab::Communication => docs.communication_md,
            DocTab::Service => docs.service_md,
        };
        egui::ScrollArea::vertical().show(ui, |ui| {
            markdown_view::render_markdown(ui, body, pal);
        });
    }
}

impl eframe::App for CharacterizationApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update_ui(ctx);
    }
}

fn format_current(i_a: f64) -> String {
    let a = i_a.abs();
    if a >= 1.0 {
        format!("{:+.4} A", i_a)
    } else if a >= 1e-3 {
        format!("{:+.3} mA", i_a * 1e3)
    } else if a >= 1e-6 {
        format!("{:+.3} µA", i_a * 1e6)
    } else if a >= 1e-9 {
        format!("{:+.3} nA", i_a * 1e9)
    } else {
        format!("{:+.3} pA", i_a * 1e12)
    }
}

/// Headless UI smoke check verifying all workspaces and Dark/Light themes render cleanly.
pub fn run_characterization_smoke() {
    let mut app = CharacterizationApp::new(true);
    app.seed_demo_sweep();
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        app.theme_mode = mode;
        app.style_dirty = true;
        for ws in CharWorkspace::ALL {
            app.workspace = ws;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    app.update_ui(ctx);
                },
            );
            if ws == CharWorkspace::ViTracer {
                let h = ctx
                    .data(|d| d.get_temp::<f32>(egui::Id::new("vi_tracer_plot_height")))
                    .expect("VI-Tracer XY plot must render");
                assert!(h >= 150.0, "VI-Tracer XY plot collapsed: height={h}");
            }
        }
    }

    // Verify Dual and 8-pane Multi-VI Grid layouts render cleanly without collapse
    app.workspace = CharWorkspace::ViTracer;
    app.theme_mode = ThemeMode::Dark;
    app.style_dirty = true;
    for (layout, count) in [
        (ViDisplayLayout::DualSideBySide, 2usize),
        (ViDisplayLayout::DualStacked, 2usize),
        (ViDisplayLayout::MultiGrid, 8usize),
    ] {
        app.multi_vi.layout = layout;
        app.multi_vi.multi_pane_count = count;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                app.update_ui(ctx);
            },
        );
        let vis = ctx
            .data(|d| d.get_temp::<usize>(egui::Id::new("vi_tracer_visible_panes")))
            .expect("Multi-VI visible pane count must be recorded");
        assert_eq!(vis, count, "Unexpected visible pane count for {layout:?}");
        let max_right = ctx
            .data(|d| d.get_temp::<f32>(egui::Id::new("vi_tracer_plot_max_right")))
            .expect("Multi-VI max right coordinate must be recorded");
        assert!(
            max_right <= screen.right() + 4.0,
            "VI-Tracer plot overflowed right edge for {layout:?}: max_right={max_right}, screen_right={}",
            screen.right()
        );
    }
}

/// Canonical window title and CLI banner for **Pandora Parametric Analyzer (PPA)**.
pub fn characterization_window_title() -> String {
    format!("Pandora Parametric Analyzer (PPA) {APP_VERSION_TAG}")
}

/// Entrypoint for the standalone `Pandora-PPA` binary.
pub fn run_characterization_entrypoint() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    #[cfg(windows)]
    crate::ensure_windows_console_for_args("Pandora-PPA", &args);

    if let Some(code) = crate::handle_upgrade_records_flag(&args) {
        std::process::exit(code);
    }

    let opts = match crate::cli::PpaCliArgs::parse_from(&args) {
        Ok(o) => o,
        Err(err) => {
            #[cfg(windows)]
            crate::ensure_windows_console_with_policy(
                "Pandora-PPA",
                crate::cli::WindowsConsolePolicy::AttachOrPreserveRedirected,
            );
            eprintln!("{err}");
            std::process::exit(2);
        }
    };

    if opts.common.show_help {
        ppa_cli_tui::print_ppa_help();
        return Ok(());
    }
    if opts.common.show_version {
        println!(
            "{} [Pandora-PPA] (git {}, {})",
            characterization_window_title(),
            crate::updater::APP_GIT_HASH,
            crate::updater::platform_label()
        );
        println!("{}", crate::CLI_CREDITS_LINE);
        return Ok(());
    }
    if opts.common.smoke {
        run_characterization_smoke();
        println!("{} — smoke check passed.", characterization_window_title());
        println!("{}", crate::CLI_CREDITS_LINE);
        return Ok(());
    }

    match ppa_cli_tui::handle_ppa_pin_cli(&opts) {
        Ok(true)
            if opts.action.is_none()
                && !opts.tui
                && !opts.common.headless
                && !opts.common.web_enabled =>
        {
            return Ok(());
        }
        Ok(_) => {}
        Err(err) => {
            eprintln!("PIN configuration error: {err}");
            std::process::exit(2);
        }
    }

    if let Some(action) = &opts.action {
        let code = ppa_cli_tui::run_ppa_cli_action(&opts, action);
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }

    if opts.tui {
        if let Err(err) = ppa_cli_tui::run_ppa_tui(&opts) {
            eprintln!("Pandora-PPA CLI-TUI error: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }

    if opts.common.headless {
        if let Err(err) = crate::cli::resolve_web_launch_policy(
            crate::cli::LaunchMode::Headless,
            &opts.common,
            None,
            &ppa_web::default_ppa_web_bind(),
        ) {
            eprintln!("Pandora-PPA CLI error: {err}");
            std::process::exit(2);
        }
        if let Err(err) = ppa_cli_tui::run_ppa_headless_daemon(&opts) {
            eprintln!("Pandora-PPA headless server error: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // Automatically and safely migrate any existing legacy/pre-pipe Pandora logs before starting
    // this session's new 100 MiB rotating flight and activity logs.
    let migration_report = pandora_core::log_migration::migrate_legacy_logs_in_dirs(&[
        std::path::PathBuf::from("diagnostics"),
        std::path::PathBuf::from("reports"),
    ]);

    // Start per-session 100 MiB rotating flight and activity logs next to the executable.
    let started = chrono::Utc::now();
    pandora_transport::BusMonitor::start_flight_log_session(
        std::path::Path::new("diagnostics"),
        "Pandora-PPA",
        started,
    );
    pandora_transport::start_activity_log_session(
        std::path::Path::new("diagnostics"),
        "Pandora-PPA",
        started,
    );

    if !migration_report.migrated.is_empty() {
        pandora_transport::append_activity_log_entry(
            chrono::Utc::now(),
            "Info",
            &format!(
                "Startup log migration converted {} legacy log file(s) to pipe-delimited (|) format (.pre-migration backups preserved).",
                migration_report.migrated.len()
            ),
        );
    }
    for (failed_path, reason) in migration_report.errors {
        let msg = format!(
            "Startup log migration failed for {}: {reason}",
            failed_path.display()
        );
        pandora_transport::report_storage_fault(
            &format!("Log migration {}", failed_path.display()),
            msg.clone(),
        );
        pandora_transport::append_activity_log_entry(chrono::Utc::now(), "Error", &msg);
    }

    // If `--web [ADDR:PORT]` was requested alongside the desktop GUI, host the embedded TCP Web UI.
    let (desktop_web_enabled, _) = match crate::cli::resolve_web_launch_policy(
        crate::cli::LaunchMode::Desktop,
        &opts.common,
        None,
        &ppa_web::default_ppa_web_bind(),
    ) {
        Ok(policy) => policy,
        Err(err) => {
            eprintln!("Pandora-PPA web launch policy error: {err}");
            std::process::exit(2);
        }
    };
    let _desktop_web_server = if desktop_web_enabled {
        let cfg_path = opts.effective_config_path();
        let mut cfg = ppa_web::load_ppa_config(opts.common.config_path.as_deref());
        opts.apply_overrides(&mut cfg);
        let (_, desktop_web_bind) = crate::cli::resolve_web_launch_policy(
            crate::cli::LaunchMode::Desktop,
            &opts.common,
            Some(&cfg.web_security.bind_addr),
            &ppa_web::default_ppa_web_bind(),
        )
        .expect("Desktop launch policy already validated");
        cfg.web_security.enabled = true;
        cfg.web_security.bind_addr = desktop_web_bind.clone();
        let rt = Arc::new(ppa_web::PpaRuntime::spawn(cfg, cfg_path));
        match ppa_web::PpaWebServer::start(rt, &desktop_web_bind) {
            Ok(srv) => {
                pandora_transport::append_activity_log_entry(
                    chrono::Utc::now(),
                    "Info",
                    &format!("Pandora-PPA Web UI listening on {}", srv.display_url()),
                );
                Some(srv)
            }
            Err(err) => {
                eprintln!("Pandora-PPA Web UI failed to start: {err}");
                None
            }
        }
    } else {
        None
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(characterization_window_title())
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1024.0, 680.0]),
        ..Default::default()
    };

    #[cfg(windows)]
    if !crate::cli_args_need_console(&args) {
        crate::detach_owned_console_for_gui();
    }
    crate::ensure_desktop_display_or_exit("Pandora-PPA");

    let res = eframe::run_native(
        "Pandora-PPA",
        native_options,
        Box::new(|_cc| Ok(Box::new(CharacterizationApp::new(false)))),
    );
    crate::finish_desktop_gui_run("Pandora-PPA", res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppa_retains_uncapped_bus_events() {
        let mut app = CharacterizationApp::new(true);
        let total = 5_500usize;
        for i in 0..total {
            app.handle_event(ViTracerEvent::Bus(BusEvent {
                seq: i as u64,
                timestamp: chrono::Utc::now(),
                backend: "sim".to_string(),
                target: "K2602".to_string(),
                direction: pandora_transport::BusDirection::Tx,
                payload: format!("*IDN? {i}"),
                eoi: true,
                stb: None,
                elapsed_us: 10,
            }));
        }
        assert_eq!(app.bus_events.len(), total);
        assert_eq!(app.bus_events.front().unwrap().seq, 0);
        assert_eq!(app.bus_events.back().unwrap().seq, (total - 1) as u64);
    }

    #[test]
    fn ppa_options_drawer_zoom_fullscreen_multi_instrument_tabs_and_service_render_cleanly() {
        let mut app = CharacterizationApp::new(true);
        app.seed_demo_sweep();
        // Add 3 additional instruments (same model on different bus + mixed models)
        app.config
            .add_instrument_instance(
                SmuFamily::Keithley2600Series,
                PpaInstrumentRole::SecondaryStep,
                EndpointConfig::Simulated {
                    profile: "Keithley 2600 Series".to_string(),
                    pad: 27,
                },
                Some("SMU-2 (K2600 Bus B)".to_string()),
            )
            .expect("add 2nd instrument");
        app.config
            .add_instrument_instance(
                SmuFamily::Hp4142B,
                PpaInstrumentRole::AuxBias,
                EndpointConfig::Simulated {
                    profile: "HP 4142B".to_string(),
                    pad: 17,
                },
                Some("SMU-3 (HP 4142B)".to_string()),
            )
            .expect("add 3rd instrument");
        app.select_instrument(1);
        assert_eq!(app.config.selected_instrument_idx, 1);

        // Record a fault and a service result
        app.handle_event(ViTracerEvent::FaultRecorded(PpaFaultEntry {
            timestamp: chrono::Utc::now(),
            instrument_id: 2,
            instrument_label: "SMU-2 (K2600 Bus B)".to_string(),
            source: "Error Queue".to_string(),
            code: "-113".to_string(),
            message: "Undefined header".to_string(),
        }));
        assert_eq!(app.fault_history.len(), 1);

        app.handle_event(ViTracerEvent::ServiceResult(PpaServiceResult {
            timestamp: chrono::Utc::now(),
            instrument_id: 2,
            instrument_label: "SMU-2 (K2600 Bus B)".to_string(),
            procedure: PpaServiceProcedure::AutozeroOnce,
            passed: true,
            summary: "Autozero Once completed".to_string(),
            raw_reply: "OK".to_string(),
            elapsed_ms: 12,
        }));
        assert_eq!(app.service_history.len(), 1);

        // Open Options drawer, apply 125% UI zoom, toggle F11 fullscreen, and render Service + Fault Log
        app.options_drawer_open = true;
        app.ui_zoom = 1.25;
        app.style_dirty = true;
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));

        // F11 toggles fullscreen
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::Key {
                    key: egui::Key::F11,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| {
                app.update_ui(ctx);
            },
        );
        assert!(app.fullscreen_mode, "F11 must enable fullscreen mode");

        // Render Service tab and Fault History Log subtab cleanly
        app.workspace = CharWorkspace::Service;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                app.update_ui(ctx);
            },
        );
        app.workspace = CharWorkspace::IoStreamLog;
        app.io_subtab = 2;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                app.update_ui(ctx);
            },
        );
    }
}
