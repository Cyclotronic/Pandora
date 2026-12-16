//! Standalone `Pandora - Characterization` application (first function: `VI-Tracer`).
//!
//! Follows the Pandora independent-application architecture (`DESIGN.md`):
//! - Own executable (`Pandora-Characterization`), independent settings (`Pandora-Characterization.local.json`)
//! - Non-blocking background `ViTracerWorker` thread with `AtomicBool` emergency stop
//! - Explicit `HardwareStateCertainty`, compliance envelopes, HV > 100 V interlock, safe output-off
//! - Interactive XY Curve Tracer plot, test-specific visual wiring diagrams, uncapped I/O log,
//!   CSV/JSON export, and embedded offline per-family reference documentation.

pub mod multi_vi;
pub mod wiring_diagram;

use crate::characterization::multi_vi::{
    draw_multi_vi_workspace, ViDisplayLayout, ViMultiDisplayConfig,
};
use crate::theme::{self, Palette, ThemeMode};
use crate::updater::APP_VERSION_TAG;
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use pandora_core::vi_tracer::{
    export_family_csv, extract_vi_parameters, spawn_vi_tracer_worker, SweepScale, ViCurveFamily,
    ViCurveTrace, ViSamplePoint, ViTestTopology, ViTracerChannels, ViTracerCommand, ViTracerConfig,
    ViTracerEvent,
};
use pandora_instruments::smu::sim_dut::{evaluate_sim_dut, SimDutProfile};
use pandora_instruments::smu::{
    Hp4142ModuleKind, SmuFamily, SmuInterlockState, SmuSenseMode, SmuSourceMode,
};
use pandora_instruments::HardwareStateCertainty;
use pandora_transport::{resolve_app_path, BusEvent, EndpointConfig};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharWorkspace {
    ViTracer,
    InstrumentModules,
    WiringConnections,
    DataTable,
    IoStreamLog,
    ReferenceDocs,
}

impl CharWorkspace {
    pub const ALL: [Self; 6] = [
        Self::ViTracer,
        Self::InstrumentModules,
        Self::WiringConnections,
        Self::DataTable,
        Self::IoStreamLog,
        Self::ReferenceDocs,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ViTracer => "VI-Tracer",
            Self::InstrumentModules => "Instrument & Modules",
            Self::WiringConnections => "Wiring & Connections",
            Self::DataTable => "Data Table & Export",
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
}

/// Main `eframe` application state for `Pandora - Characterization`.
pub struct CharacterizationApp {
    pub config: ViTracerConfig,
    pub workspace: CharWorkspace,
    pub show_panels: bool,
    pub theme_mode: ThemeMode,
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
    pub bus_events: Vec<BusEvent>,
    pub bus_filter: String,
    pub doc_family: SmuFamily,
    pub doc_tab: DocTab,
    pub about_modal_open: bool,
    // Endpoint editing buffers
    endpoint_kind: EndpointKindUi,
    visa_resource: String,
    lan_host: String,
    lan_port: u16,
    lan_intf: String,
    usb_port: String,
    gpib_pad: u8,
    channels: ViTracerChannels,
}

impl CharacterizationApp {
    pub fn new(smoke: bool) -> Self {
        let mut config = Self::load_local_config().unwrap_or_default();
        if smoke {
            config = ViTracerConfig::preset_for(
                SmuFamily::Keithley2602,
                ViTestTopology::ThreeTerminalBjtOutput,
            );
        }
        let channels = spawn_vi_tracer_worker();
        let mut app = Self {
            doc_family: config.family,
            endpoint_kind: EndpointKindUi::Simulated,
            visa_resource: config.family.default_visa_resource().to_string(),
            lan_host: "192.0.2.26".to_string(),
            lan_port: 1234,
            lan_intf: "gpib0".to_string(),
            usb_port: "COM4".to_string(),
            gpib_pad: config.family.default_gpib_pad(),
            config,
            workspace: CharWorkspace::ViTracer,
            show_panels: true,
            theme_mode: ThemeMode::Dark,
            style_dirty: true,
            running: false,
            state_certainty: HardwareStateCertainty::Verified,
            last_idn: "Not queried yet (Simulated ready)".to_string(),
            status_banner:
                "STANDBY — Select instrument, verify wiring & compliance, then Run Sweep."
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
            bus_events: Vec::new(),
            bus_filter: String::new(),
            doc_tab: DocTab::Operation,
            about_modal_open: false,
            channels,
        };
        app.sync_endpoint_buffers_from_config();
        app
    }

    fn store_path() -> PathBuf {
        resolve_app_path(std::path::Path::new("Pandora-Characterization.local.json"))
    }

    fn load_local_config() -> Option<ViTracerConfig> {
        let text = std::fs::read_to_string(Self::store_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn save_local_config(&self) {
        if let Ok(json) = serde_json::to_string_pretty(&self.config) {
            let _ = std::fs::write(Self::store_path(), json);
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

    fn drain_events(&mut self) {
        while let Ok(ev) = self.channels.ev_rx.try_recv() {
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
                    self.last_idn = idn;
                    if let Some(slots) = hp4142_slots {
                        self.config.hp4142_slots = slots;
                    }
                    self.status_banner = "Instrument identity verified.".to_string();
                }
                ViTracerEvent::HardwareState(cert) => {
                    self.state_certainty = cert;
                }
                ViTracerEvent::Bus(ev) => {
                    self.bus_events.push(ev);
                }
                ViTracerEvent::StatusMessage(msg) => {
                    self.status_banner = msg;
                }
                ViTracerEvent::Error(err) => {
                    self.running = false;
                    self.last_error = Some(err.clone());
                    self.status_banner = format!("FAULT: {err}");
                }
            }
        }
    }

    pub fn update_ui(&mut self, ctx: &egui::Context) {
        self.drain_events();
        if self.style_dirty {
            theme::apply_theme(ctx, self.theme_mode, 1.0);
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
                        RichText::new(format!("Characterization — VI-Tracer ({APP_VERSION_TAG})"))
                            .size(13.5)
                            .color(pal.text_secondary),
                    );
                    ui.separator();

                    let issues = self.config.validate();
                    let has_errors = issues.iter().any(|i| i.is_error);

                    let run_btn = egui::Button::new(
                        RichText::new(if self.running {
                            "⏳ Sweeping..."
                        } else {
                            "▶ Run Sweep"
                        })
                        .strong()
                        .color(Color32::WHITE),
                    )
                    .fill(if self.running || has_errors {
                        pal.border
                    } else {
                        Color32::from_rgb(16, 128, 96)
                    });
                    if ui
                        .add_enabled(!self.running && !has_errors, run_btn)
                        .clicked()
                    {
                        self.save_local_config();
                        let _ = self
                            .channels
                            .cmd_tx
                            .send(ViTracerCommand::RunSweep(self.config.clone()));
                    }

                    if ui
                        .add_enabled(self.running, egui::Button::new("⏹ Stop"))
                        .clicked()
                    {
                        self.channels.emergency_stop.store(true, Ordering::SeqCst);
                        let _ = self.channels.cmd_tx.send(ViTracerCommand::StopSweep);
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
                            "Reset All: abort sweep, force all SMU outputs OFF, send dialect-specific GPIB Clear/Reset, and return to Start/Idle",
                        )
                        .clicked()
                        || esc_pressed
                    {
                        self.channels.emergency_stop.store(true, Ordering::SeqCst);
                        self.running = false;
                        let _ = self
                            .channels
                            .cmd_tx
                            .send(ViTracerCommand::EmergencyOutputsOff(
                                self.config.family,
                                self.config.endpoint.clone(),
                            ));
                    }

                    ui.separator();
                    if ui
                        .checkbox(&mut self.config.allow_hv_above_100v, "HV >100V Unlock")
                        .changed()
                    {
                        self.save_local_config();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("ℹ About").clicked() {
                            self.about_modal_open = !self.about_modal_open;
                        }
                        let next_label = if self.theme_mode == ThemeMode::Dark {
                            "☀ Light"
                        } else {
                            "🌙 Dark"
                        };
                        if ui.button(next_label).clicked() {
                            self.theme_mode = match self.theme_mode {
                                ThemeMode::Dark => ThemeMode::Light,
                                ThemeMode::Light => ThemeMode::Dark,
                            };
                            self.style_dirty = true;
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

        // 2. Matched Live Readout Deck
        egui::TopBottomPanel::top("char_readout_deck")
            .frame(
                egui::Frame::new()
                    .fill(pal.readout_bg)
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show(ctx, |ui| {
                ui.columns(3, |cols| {
                    // Card 1: Primary Channel Readout
                    cols[0].group(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "PRIMARY CH{} ({})",
                                    self.config.primary.channel_id,
                                    self.config.family.short_label()
                                ))
                                .strong()
                                .size(11.5)
                                .color(pal.text_muted),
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
                                RichText::new("— V   |   — A  (No sweep yet)")
                                    .monospace()
                                    .size(15.0)
                                    .color(pal.text_muted),
                            );
                        }
                    });

                    // Card 2: Secondary Step Channel / Topology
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

                    // Card 3: Endpoint & Safety Status
                    cols[2].group(|ui| {
                        ui.label(
                            RichText::new(format!("LINK: {}", self.config.endpoint.bus_summary()))
                                .strong()
                                .size(11.5)
                                .color(pal.text_muted),
                        );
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
                        if ui
                            .selectable_label(selected, RichText::new(ws.label()).size(13.5))
                            .clicked()
                        {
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
                        if ui.small_button(topo.label()).clicked() {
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
                CharWorkspace::ViTracer => self.draw_vi_tracer_workspace(ui, ctx, &pal),
                CharWorkspace::InstrumentModules => self.draw_instrument_workspace(ui, &pal),
                CharWorkspace::WiringConnections => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        wiring_diagram::draw_wiring_workspace(ui, &self.config, &pal);
                    });
                }
                CharWorkspace::DataTable => self.draw_data_table_workspace(ui, &pal),
                CharWorkspace::IoStreamLog => self.draw_io_log_workspace(ui, &pal),
                CharWorkspace::ReferenceDocs => self.draw_reference_docs_workspace(ui, &pal),
            });

        if self.about_modal_open {
            let mut open = self.about_modal_open;
            egui::Window::new("About Pandora - Characterization")
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(540.0)
                .show(ctx, |ui| {
                    ui.heading("Credits & Acknowledgements");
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
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("Pandora - Characterization {APP_VERSION_TAG} (MIT License)")).color(pal.text_muted));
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

        // Compact sweep & step configuration bar
        egui::CollapsingHeader::new(RichText::new("Sweep & Compliance Setup").strong())
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Topology:");
                    egui::ComboBox::from_id_salt("vi_topo_combo")
                        .selected_text(self.config.topology.label())
                        .show_ui(ui, |ui| {
                            for t in ViTestTopology::ALL {
                                if ui
                                    .selectable_value(&mut self.config.topology, t, t.label())
                                    .changed()
                                {
                                    let fam = self.config.family;
                                    let ep = self.config.endpoint.clone();
                                    let slots = self.config.hp4142_slots.clone();
                                    self.config = ViTracerConfig::preset_for(fam, t);
                                    self.config.endpoint = ep;
                                    self.config.hp4142_slots = slots;
                                    self.save_local_config();
                                }
                            }
                        });

                    if matches!(self.config.endpoint, EndpointConfig::Simulated { .. }) {
                        ui.label("Sim DUT:");
                        egui::ComboBox::from_id_salt("vi_sim_dut_combo")
                            .selected_text(self.config.sim_dut.label())
                            .show_ui(ui, |ui| {
                                for d in SimDutProfile::ALL {
                                    ui.selectable_value(&mut self.config.sim_dut, d, d.label());
                                }
                            });
                    }

                    ui.label("Scale:");
                    egui::ComboBox::from_id_salt("vi_scale_combo")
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
                    egui::ComboBox::from_id_salt("vi_sense_combo")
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
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Instrument & Modular Slot Manager");
            ui.add_space(6.0);

            egui::Frame::group(ui.style())
                .fill(pal.card_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Target SMU Family:").strong());
                        for fam in SmuFamily::ALL {
                            if ui
                                .selectable_label(self.config.family == fam, fam.short_label())
                                .clicked()
                            {
                                let topo = self.config.topology;
                                self.config = ViTracerConfig::preset_for(fam, topo);
                                self.doc_family = fam;
                                self.visa_resource = fam.default_visa_resource().to_string();
                                self.gpib_pad = fam.default_gpib_pad();
                                self.sync_endpoint_buffers_from_config();
                                self.save_local_config();
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Transport:");
                        egui::ComboBox::from_id_salt("char_ep_kind")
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
                        egui::ComboBox::from_id_salt("char_interlock_combo")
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
                                    egui::ComboBox::from_id_salt(format!("hp4142_slot_{i}"))
                                        .selected_text(slot.label())
                                        .show_ui(ui, |ui| {
                                            for m in Hp4142ModuleKind::ALL_PLUGINS {
                                                ui.selectable_value(slot, m, m.label());
                                            }
                                        });
                                    ui.label(format!("{} slot(s)", slot.slot_width()));
                                    ui.end_row();
                                }
                            });
                    });
            }

            // Channel capabilities & SOA table
            ui.add_space(10.0);
            ui.label(
                RichText::new("Active Channels & Compliance Envelopes")
                    .strong()
                    .color(pal.text_primary),
            );
            let channels = self.config.active_channels();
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
        });
    }

    fn draw_data_table_workspace(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            ui.heading("Measurement Data Table & Export");
            ui.add_space(12.0);
            if let Some(fam) = &self.active_family {
                if ui.button("📋 Copy CSV").clicked() {
                    ui.ctx().copy_text(export_family_csv(fam));
                    self.status_banner = "Copied full-precision CSV to clipboard.".to_string();
                }
                if ui.button("💾 Save CSV").clicked() {
                    let path = resolve_app_path(std::path::Path::new(&format!(
                        "vi_tracer_run_{}.csv",
                        fam.run_id
                    )));
                    if std::fs::write(&path, export_family_csv(fam)).is_ok() {
                        self.status_banner = format!("Saved CSV to {}", path.display());
                    }
                }
                if ui.button("💾 Save JSON").clicked() {
                    let path = resolve_app_path(std::path::Path::new(&format!(
                        "vi_tracer_run_{}.json",
                        fam.run_id
                    )));
                    if let Ok(j) = serde_json::to_string_pretty(fam) {
                        if std::fs::write(&path, j).is_ok() {
                            self.status_banner = format!("Saved JSON to {}", path.display());
                        }
                    }
                }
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
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("vi_data_table_grid")
                .num_columns(8)
                .striped(true)
                .show(ui, |ui| {
                    for h in [
                        "Trace",
                        "Pt #",
                        "V Forced (V)",
                        "V Measured (V)",
                        "I Measured (A)",
                        "Power (mW)",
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
                            ui.label(RichText::new(format!("{:+.6}", p.v_measured)).monospace());
                            ui.label(RichText::new(format!("{:+.6E}", p.i_measured)).monospace());
                            ui.label(RichText::new(format!("{:.4}", p.power_w * 1e3)).monospace());
                            if p.compliance_hit {
                                ui.label(RichText::new("COMPLIANCE").strong().color(pal.hv_danger));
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
                                let new_ann = (!trimmed.is_empty()).then(|| trimmed.to_string());
                                p.annotation = new_ann.clone();
                                updated_ann = Some((tr_idx, p.point_idx, new_ann));
                            }
                            ui.end_row();
                        }
                    }
                });
        });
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
        ui.horizontal(|ui| {
            ui.heading("Uncapped Bus I/O Stream Log");
            ui.add_space(12.0);
            ui.label(format!("{} events", self.bus_events.len()));
            ui.label("Filter:");
            ui.text_edit_singleline(&mut self.bus_filter);
            if ui.button("Clear View").clicked() {
                self.bus_events.clear();
            }
        });
        ui.add_space(6.0);
        let q = self.bus_filter.to_ascii_lowercase();
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .show(ui, |ui| {
                egui::Grid::new("char_io_log_grid")
                    .num_columns(4)
                    .striped(true)
                    .show(ui, |ui| {
                        for h in ["Seq", "UTC Time", "Dir", "Payload"] {
                            ui.label(RichText::new(h).strong().color(pal.text_muted));
                        }
                        ui.end_row();
                        for ev in &self.bus_events {
                            if !q.is_empty() && !ev.payload.to_ascii_lowercase().contains(&q) {
                                continue;
                            }
                            ui.label(RichText::new(format!("#{}", ev.seq)).monospace());
                            ui.label(
                                RichText::new(ev.timestamp.format("%H:%M:%S%.3f").to_string())
                                    .monospace(),
                            );
                            ui.label(RichText::new(format!("{:?}", ev.direction)).monospace());
                            ui.label(RichText::new(&ev.payload).monospace());
                            ui.end_row();
                        }
                    });
            });
    }

    fn draw_reference_docs_workspace(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.heading("Offline Instrument Reference Documentation");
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
            ui.label(RichText::new(body).monospace().size(12.5));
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
    }
}

/// Canonical window title and CLI banner for `Pandora - Characterization`.
pub fn characterization_window_title() -> String {
    format!("Pandora - Characterization {APP_VERSION_TAG}")
}

/// Entrypoint for the standalone `Pandora-Characterization` binary.
pub fn run_characterization_entrypoint() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if crate::cli_args_need_console(&args) {
        crate::attach_parent_console_if_unredirected();
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", characterization_window_title());
        println!("{}", crate::CLI_CREDITS_LINE);
        println!();
        println!("USAGE:");
        println!("  Pandora-Characterization [OPTIONS]");
        println!();
        println!("OPTIONS:");
        println!("  -h, --help      Print help information");
        println!("  -V, --version   Print version information");
        println!("  --smoke         Run headless UI smoke verification");
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!(
            "{} [Pandora-Characterization] (git {}, {})",
            characterization_window_title(),
            crate::updater::APP_GIT_HASH,
            crate::updater::platform_label()
        );
        println!("{}", crate::CLI_CREDITS_LINE);
        return Ok(());
    }
    if args.iter().any(|a| a == "--smoke") {
        run_characterization_smoke();
        println!("{} — smoke check passed.", characterization_window_title());
        println!("{}", crate::CLI_CREDITS_LINE);
        return Ok(());
    }

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(characterization_window_title())
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1024.0, 680.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Pandora-Characterization",
        native_options,
        Box::new(|_cc| Ok(Box::new(CharacterizationApp::new(false)))),
    )
}
