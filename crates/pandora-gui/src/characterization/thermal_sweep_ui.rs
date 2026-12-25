//! **Thermal Sweep & TC Characterization** workspace for **Pandora Parametric Analyzer (Pandora-PPA)**.
//!
//! Provides host-calculated software-slope temperature sweeps for Keithley 2510 TEC,
//! Arroyo 5300 TEC, and Fluke 1529 Chub-E4 thermometers, selectable reference temperature
//! sensor (including Ambient THP), real-time `tckit`-style TC & hysteresis plotting,
//! `teckit`-compatible `.dsv` export, and vector PDF report generation.

use crate::characterization::multi_vi::compute_auto_bounds;
use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{Legend, Line, LineStyle, PlotPoint, PlotPoints, Points, Text};
use pandora_core::thermal_sweep::{
    analyze_thermal_sweep, export_thermal_dsv, spawn_thermal_sweep_worker,
    write_thermal_tc_pdf_report, ThermalDurationUnit, ThermalLiveSyncSnapshot, ThermalSlopeShape,
    ThermalSweepChannels, ThermalSweepCommand, ThermalSweepConfig, ThermalSweepEvent,
    ThermalSweepSample, ThermalTcAnalysis,
};
use pandora_instruments::thermal::{
    Arroyo5300ControlMode, Arroyo5300FanMode, Arroyo5300HeatCoolMode, Arroyo5300SensorType,
    Keithley2510ControlMode, Keithley2510Excitation, Keithley2510OutputOffMode,
    Keithley2510ResistanceRange, Keithley2510Transducer, TecControllerKind, ThermalReferenceSensor,
    ThermometerCalModel, ThermometerSensorType,
};
use pandora_transport::{resolve_app_path, EndpointConfig, LxiTerminator};
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ThermalUiTab {
    #[default]
    ProfileAndCharts,
    TecController,
    ThermometersAndRef,
}

impl ThermalUiTab {
    const ALL: [Self; 3] = [
        Self::ProfileAndCharts,
        Self::TecController,
        Self::ThermometersAndRef,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::ProfileAndCharts => "Profile & Live Charts",
            Self::TecController => "TEC Controller Setup",
            Self::ThermometersAndRef => "Thermometers & Reference",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThermalEndpointMode {
    Simulated,
    Vxi11,
    Visa,
    PrologixEth,
    LxiRaw,
}

impl ThermalEndpointMode {
    const ALL: [Self; 5] = [
        Self::Simulated,
        Self::Vxi11,
        Self::Visa,
        Self::PrologixEth,
        Self::LxiRaw,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Simulated => "Simulated Chamber",
            Self::Vxi11 => "VXI-11 LAN Gateway",
            Self::Visa => "Host VISA",
            Self::PrologixEth => "Prologix Ethernet",
            Self::LxiRaw => "LXI Raw TCP",
        }
    }
}

/// Interactive UI state for a `Thermal Control A` or `Thermal Control B` workspace inside `Pandora-PPA`.
pub struct ThermalSweepUiState {
    pub id_salt: String,
    pub config: ThermalSweepConfig,
    pub samples: Vec<ThermalSweepSample>,
    pub analysis: Option<ThermalTcAnalysis>,
    pub running: bool,
    pub status: String,
    pub last_error: Option<String>,
    pub last_export_msg: Option<String>,
    /// Live hardware-measured capture period `dt(s)` between sample #2 and #3 in time-unit modes.
    pub measured_dt_s: Option<f64>,
    /// Dynamically computed total sample count from `total_duration_s / measured_dt_s`.
    pub dynamic_total_samples: Option<usize>,
    active_tab: ThermalUiTab,
    selected_f1529_ch_cfg: usize,
    tec_ep_mode: ThermalEndpointMode,
    tec_host: String,
    tec_pad: u8,
    tec_port: u16,
    tec_visa: String,
    f1529_ep_mode: ThermalEndpointMode,
    f1529_host: String,
    f1529_pad: u8,
    f1529_visa: String,
    channels: ThermalSweepChannels,
}

impl ThermalSweepUiState {
    pub fn new() -> Self {
        Self::new_instance("thermal_a", ThermalSweepConfig::default())
    }

    pub fn new_channel_b() -> Self {
        Self::new_instance("thermal_b", ThermalSweepConfig::default_channel_b())
    }

    pub fn new_instance(id_salt: &str, config: ThermalSweepConfig) -> Self {
        let tec_pad = config.controller.default_gpib_pad();
        let f1529_pad = if id_salt == "thermal_b" { 18 } else { 17 };
        let title = config.channel_name.clone();
        Self {
            id_salt: id_salt.to_string(),
            config,
            samples: Vec::new(),
            analysis: None,
            running: false,
            status: format!(
                "{title} STANDBY — Activate checkbox, then use main header Run / Stop."
            ),
            last_error: None,
            last_export_msg: None,
            measured_dt_s: None,
            dynamic_total_samples: None,
            active_tab: ThermalUiTab::ProfileAndCharts,
            selected_f1529_ch_cfg: 0,
            tec_ep_mode: ThermalEndpointMode::Simulated,
            tec_host: "192.0.2.25".to_string(),
            tec_pad,
            tec_port: 5025,
            tec_visa: format!("GPIB0::{tec_pad}::INSTR"),
            f1529_ep_mode: ThermalEndpointMode::Simulated,
            f1529_host: "192.0.2.25".to_string(),
            f1529_pad,
            f1529_visa: format!("GPIB0::{f1529_pad}::INSTR"),
            channels: spawn_thermal_sweep_worker(),
        }
    }

    /// Returns the live telemetry snapshot for coherent parallel logging in VI-Tracer & Datalogger.
    pub fn live_sync_snapshot(&self) -> ThermalLiveSyncSnapshot {
        let last = self.samples.last();
        ThermalLiveSyncSnapshot {
            active: self.config.active,
            running: self.running,
            channel_label: self.config.channel_name.clone(),
            sv_temp_c: last
                .map(|s| s.sv_temp_c)
                .or_else(|| self.config.active.then_some(self.config.profile.sv_start_c)),
            pv_temp_c: last.map(|s| s.pv_temp_c),
            ref_temp_c: last.map(|s| s.temperature_for(self.config.reference_sensor)),
            tec_current_a: last.map(|s| s.tec_current_a),
            phase: last.map(|s| s.phase),
        }
    }

    /// Starts the thermal controller worker if activated and not already running.
    pub fn start_if_active_and_idle(&mut self) {
        if self.config.active && !self.running {
            self.start_sweep();
        }
    }

    pub fn start_sweep(&mut self) {
        self.sync_endpoints_into_config();
        self.samples.clear();
        self.analysis = None;
        self.last_error = None;
        self.last_export_msg = None;
        self.measured_dt_s = None;
        self.dynamic_total_samples = None;
        self.running = true;
        let _ = self
            .channels
            .cmd_tx
            .send(ThermalSweepCommand::StartSweep(Box::new(
                self.config.clone(),
            )));
    }

    pub fn recompute_analysis(&mut self) {
        self.analysis = analyze_thermal_sweep(
            &self.samples,
            self.config.reference_sensor,
            self.config.t_ref_c,
            self.config.enable_detrending,
        );
    }

    pub fn emergency_off(&mut self) {
        self.channels.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.channels.cmd_tx.send(ThermalSweepCommand::EmergencyOff);
        self.running = false;
    }

    pub fn read_from_instrument(&mut self) {
        self.sync_endpoints_into_config();
        self.last_error = None;
        self.status = format!(
            "Reading live configuration from {}...",
            self.config.controller.short_label()
        );
        let _ = self
            .channels
            .cmd_tx
            .send(ThermalSweepCommand::ReadInstrumentConfig(Box::new(
                self.config.clone(),
            )));
    }

    pub fn poll_events(&mut self, ctx: &egui::Context) {
        let mut updated = false;
        while let Ok(evt) = self.channels.evt_rx.try_recv() {
            match evt {
                ThermalSweepEvent::Status(msg) => {
                    self.status = msg;
                }
                ThermalSweepEvent::Sample(s) => {
                    self.samples.push(s);
                    updated = true;
                }
                ThermalSweepEvent::MeasuredDt {
                    dt_s,
                    total_samples,
                } => {
                    self.measured_dt_s = Some(dt_s);
                    self.dynamic_total_samples = Some(total_samples);
                }
                ThermalSweepEvent::InstrumentConfigRead {
                    k2510,
                    arroyo,
                    fluke1529,
                    summary,
                } => {
                    if let Some(kc) = k2510 {
                        self.config.keithley2510_transducer = kc.transducer;
                        self.config.pid = kc.pid;
                        self.config.limits = kc.limits;
                        self.config.keithley2510_config = kc;
                    }
                    if let Some(ac) = arroyo {
                        self.config.arroyo_sensor = ac.sensor;
                        self.config.pid = ac.pid;
                        self.config.limits = ac.limits;
                        self.config.arroyo_config = ac;
                    }
                    if let Some(fc) = fluke1529 {
                        self.config.fluke1529_sampling = fc;
                    }
                    self.status = summary;
                }
                ThermalSweepEvent::Finished {
                    total_samples,
                    aborted,
                } => {
                    self.running = false;
                    self.status = if aborted {
                        format!("Thermal sweep stopped ({total_samples} points captured; TEC output OFF).")
                    } else {
                        format!("Thermal sweep complete ({total_samples} points captured; TEC output OFF).")
                    };
                    updated = true;
                }
                ThermalSweepEvent::Error(err) => {
                    self.running = false;
                    self.last_error = Some(err.clone());
                    self.status = format!("ERROR: {err}");
                }
            }
        }
        if updated {
            self.recompute_analysis();
        }
        if self.running {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
    }

    fn sync_endpoints_into_config(&mut self) {
        self.config.tec_endpoint = match self.tec_ep_mode {
            ThermalEndpointMode::Simulated => EndpointConfig::Simulated {
                profile: match self.config.controller {
                    TecControllerKind::Keithley2510 => "keithley2510".into(),
                    TecControllerKind::Arroyo5300 => "arroyo5300".into(),
                },
                pad: self.tec_pad,
            },
            ThermalEndpointMode::Vxi11 => EndpointConfig::Vxi11Lan {
                host: self.tec_host.trim().to_string(),
                interface: "gpib0".to_string(),
                pad: self.tec_pad,
                sad: None,
            },
            ThermalEndpointMode::Visa => EndpointConfig::Visa {
                resource: self.tec_visa.trim().to_string(),
            },
            ThermalEndpointMode::PrologixEth => EndpointConfig::PrologixEthernet {
                host: self.tec_host.trim().to_string(),
                port: 1234,
                pad: self.tec_pad,
                sad: None,
            },
            ThermalEndpointMode::LxiRaw => EndpointConfig::LxiRaw {
                host: self.tec_host.trim().to_string(),
                port: self.tec_port,
                terminator: LxiTerminator::Lf,
            },
        };
        self.config.fluke1529_endpoint = match self.f1529_ep_mode {
            ThermalEndpointMode::Simulated => EndpointConfig::Simulated {
                profile: "fluke1529".into(),
                pad: self.f1529_pad,
            },
            ThermalEndpointMode::Vxi11 => EndpointConfig::Vxi11Lan {
                host: self.f1529_host.trim().to_string(),
                interface: "gpib0".to_string(),
                pad: self.f1529_pad,
                sad: None,
            },
            ThermalEndpointMode::Visa => EndpointConfig::Visa {
                resource: self.f1529_visa.trim().to_string(),
            },
            ThermalEndpointMode::PrologixEth => EndpointConfig::PrologixEthernet {
                host: self.f1529_host.trim().to_string(),
                port: 1234,
                pad: self.f1529_pad,
                sad: None,
            },
            ThermalEndpointMode::LxiRaw => EndpointConfig::LxiRaw {
                host: self.f1529_host.trim().to_string(),
                port: 5025,
                terminator: LxiTerminator::Lf,
            },
        };
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        theme::begin_plot_safe_scroll_area(ui).show(ui, |ui| {
            // Header + Master Active Toggle + Emergency Safety Off (always enabled)
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{} — Sweep & TC Control", self.config.channel_name))
                        .strong()
                        .size(16.0)
                        .color(pal.table_chart_title),
                );
                ui.separator();

                let is_active = self.config.active;
                let active_color = if is_active {
                    pal.pass
                } else {
                    pal.text_muted
                };
                if ui
                    .checkbox(
                        &mut self.config.active,
                        RichText::new(if is_active {
                            "● ACTIVE (Parallel Sync ON)"
                        } else {
                            "○ Inactive (Standby — Controls Grayed Out)"
                        })
                        .strong()
                        .color(active_color),
                    )
                    .on_hover_text(
                        "When activated, this thermal controller runs coherently in parallel with VI-Tracer sweeps and Datalogger sampling. When inactive, all controls are grayed out while preserving settings.",
                    )
                    .changed()
                    && !self.config.active
                    && self.running
                {
                    self.emergency_off();
                }

                ui.separator();

                let off_btn = egui::Button::new(
                    RichText::new("TEC Output OFF")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.hv_danger);
                if ui.add(off_btn).clicked() {
                    self.emergency_off();
                }

                ui.label(
                    RichText::new("(Start / Stop via main header Run / Stop)")
                        .size(11.0)
                        .color(pal.text_muted),
                );
            });

            // All controls below are grayed out when this Thermal Control page is inactive (state preserved!)
            ui.add_enabled_ui(self.config.active, |ui| {
            // Sub-tab navigation + quick actions bar
            ui.horizontal_wrapped(|ui| {
                for tab in ThermalUiTab::ALL {
                    ui.selectable_value(&mut self.active_tab, tab, RichText::new(tab.label()).strong());
                }
                ui.separator();
                if ui
                    .add_enabled(
                        !self.running,
                        egui::Button::new("Read from Instrument"),
                    )
                    .on_hover_text(
                        "Query live transducer, PID, safety limits, and Fluke 1529 settings from connected hardware (ReadOnly).",
                    )
                    .clicked()
                {
                    self.read_from_instrument();
                }
                let has_data = !self.samples.is_empty();
                if ui
                    .add_enabled(has_data, egui::Button::new("Export DSV (.dsv)"))
                    .clicked()
                {
                    let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
                    let path = resolve_app_path(std::path::Path::new(&format!(
                        "reports/thermal_sweep_{ts}.dsv"
                    )));
                    match export_thermal_dsv(&self.samples, &self.config, &path) {
                        Ok(()) => {
                            self.last_export_msg = Some(format!("DSV saved: {}", path.display()));
                        }
                        Err(e) => {
                            self.last_error = Some(format!("DSV export failed: {e}"));
                        }
                    }
                }
                if ui
                    .add_enabled(
                        self.analysis.is_some(),
                        egui::Button::new("Export TC PDF Report"),
                    )
                    .clicked()
                {
                    if let Some(ref tc) = self.analysis {
                        let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
                        let path = resolve_app_path(std::path::Path::new(&format!(
                            "reports/thermal_tc_report_{ts}.pdf"
                        )));
                        match write_thermal_tc_pdf_report(&self.samples, tc, &self.config, &path) {
                            Ok(()) => {
                                self.last_export_msg =
                                    Some(format!("TC PDF saved: {}", path.display()));
                            }
                            Err(e) => {
                                self.last_error = Some(format!("PDF export failed: {e}"));
                            }
                        }
                    }
                }
            });

            ui.label(
                RichText::new(&self.status)
                    .size(12.0)
                    .color(if self.last_error.is_some() {
                        pal.fail
                    } else {
                        pal.text_secondary
                    }),
            );
            if let Some(ref msg) = self.last_export_msg {
                ui.label(RichText::new(msg).size(12.0).color(pal.pass));
            }
            ui.add_space(6.0);

            if self.active_tab == ThermalUiTab::TecController {
            // Clean 2-column TEC Controller Setup Tab (Controller + Link/Mode/Limits on left, Sensor/Cal on right)
            ui.columns(2, |cols| {
                // Column 1: TEC Controller & Hardware Safety Limits
                cols[0].group(|ui| {
                    ui.label(
                        RichText::new("1. TEC / Airbath Controller")
                            .strong()
                            .color(pal.cyan),
                    );
                    egui::ComboBox::from_id_salt(format!("{}_tec_kind", self.id_salt))
                        .selected_text(self.config.controller.short_label())
                        .show_ui(ui, |ui| {
                            for kind in TecControllerKind::ALL {
                                if ui
                                    .selectable_value(
                                        &mut self.config.controller,
                                        kind,
                                        kind.label(),
                                    )
                                    .changed()
                                {
                                    self.tec_pad = kind.default_gpib_pad();
                                }
                            }
                        });
                    egui::ComboBox::from_id_salt(format!("{}_tec_ep", self.id_salt))
                        .selected_text(self.tec_ep_mode.label())
                        .show_ui(ui, |ui| {
                            for m in ThermalEndpointMode::ALL {
                                ui.selectable_value(&mut self.tec_ep_mode, m, m.label());
                            }
                        });
                    match self.tec_ep_mode {
                        ThermalEndpointMode::Simulated => {
                            ui.horizontal(|ui| {
                                ui.label("Sim speedup:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.sim_speedup)
                                        .range(1.0..=10000.0)
                                        .suffix("x"),
                                );
                            });
                        }
                        ThermalEndpointMode::Visa => {
                            ui.horizontal(|ui| {
                                ui.label("VISA:");
                                ui.text_edit_singleline(&mut self.tec_visa);
                            });
                        }
                        ThermalEndpointMode::Vxi11 | ThermalEndpointMode::PrologixEth => {
                            ui.horizontal(|ui| {
                                ui.label("Host:");
                                ui.text_edit_singleline(&mut self.tec_host);
                                ui.label("PAD:");
                                ui.add(egui::DragValue::new(&mut self.tec_pad).range(0..=30));
                            });
                        }
                        ThermalEndpointMode::LxiRaw => {
                            ui.horizontal(|ui| {
                                ui.label("Host:");
                                ui.text_edit_singleline(&mut self.tec_host);
                                ui.label("Port:");
                                ui.add(egui::DragValue::new(&mut self.tec_port).range(1..=65535));
                            });
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("PID & Safety Limits").strong().size(11.5));
                    ui.horizontal(|ui| {
                        ui.label("Kp:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.pid.kp)
                                .range(0.0..=5000.0)
                                .speed(1.0),
                        );
                        ui.label("Ki:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.pid.ki)
                                .range(0.0..=100.0)
                                .speed(0.01),
                        );
                        ui.label("Kd:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.pid.kd)
                                .range(0.0..=100.0)
                                .speed(0.01),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("T_lo:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.limits.temp_low_c)
                                .range(-40.0..=100.0)
                                .suffix(" °C"),
                        );
                        ui.label("T_hi:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.limits.temp_high_c)
                                .range(0.0..=150.0)
                                .suffix(" °C"),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("I_max:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.limits.curr_limit_a)
                                .range(0.1..=10.0)
                                .speed(0.05)
                                .suffix(" A"),
                        );
                        ui.label("V_max:");
                        ui.add(
                            egui::DragValue::new(&mut self.config.limits.volt_limit_v)
                                .range(0.5..=24.0)
                                .speed(0.1)
                                .suffix(" V"),
                        );
                    });
                    ui.separator();
                    // Documented controller-specific operating mode & hardware options
                    match self.config.controller {
                        TecControllerKind::Keithley2510 => {
                            ui.label(
                                RichText::new("Keithley 2510 / 2510-AT Mode & Measurement Options")
                                    .strong()
                                    .size(11.5)
                                    .color(pal.cyan),
                            );
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Control Mode:");
                                egui::ComboBox::from_id_salt(format!("{}_k2510_cmode", self.id_salt))
                                    .selected_text(self.config.keithley2510_config.control_mode.label())
                                    .show_ui(ui, |ui| {
                                        for m in Keithley2510ControlMode::ALL {
                                            ui.selectable_value(
                                                &mut self.config.keithley2510_config.control_mode,
                                                m,
                                                m.label(),
                                            );
                                        }
                                    });
                                ui.label("Output-Off:");
                                egui::ComboBox::from_id_salt(format!("{}_k2510_omode", self.id_salt))
                                    .selected_text(
                                        self.config.keithley2510_config.output_off_mode.label(),
                                    )
                                    .show_ui(ui, |ui| {
                                        for m in Keithley2510OutputOffMode::ALL {
                                            ui.selectable_value(
                                                &mut self.config.keithley2510_config.output_off_mode,
                                                m,
                                                m.label(),
                                            );
                                        }
                                    });
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("NPLC:");
                                egui::ComboBox::from_id_salt(format!("{}_k2510_nplc", self.id_salt))
                                    .selected_text(format!(
                                        "{} NPLC",
                                        self.config.keithley2510_config.nplc
                                    ))
                                    .width(88.0)
                                    .show_ui(ui, |ui| {
                                        for &n in &[0.01_f64, 0.1, 1.0, 5.0, 10.0] {
                                            ui.selectable_value(
                                                &mut self.config.keithley2510_config.nplc,
                                                n,
                                                format!("{n} NPLC"),
                                            );
                                        }
                                    });
                                ui.label("Cable R:");
                                ui.add(
                                    egui::DragValue::new(
                                        &mut self.config.keithley2510_config.cable_resistance_ohms,
                                    )
                                    .range(0.0..=10.0)
                                    .speed(0.01)
                                    .suffix(" Ω"),
                                );
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(
                                    &mut self.config.keithley2510_config.open_lead_detect,
                                    "Open-Lead Detect",
                                );
                                ui.checkbox(
                                    &mut self.config.keithley2510_config.auto_zero,
                                    "Auto-Zero",
                                );
                                ui.checkbox(
                                    &mut self.config.keithley2510_config.line_sync,
                                    "Line Sync",
                                );
                                ui.checkbox(
                                    &mut self.config.keithley2510_config.filter_enabled,
                                    "Avg Filter",
                                );
                                if self.config.keithley2510_config.filter_enabled {
                                    ui.label("N:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.keithley2510_config.filter_count,
                                        )
                                        .range(1..=100),
                                    );
                                }
                            });
                        }
                        TecControllerKind::Arroyo5300 => {
                            ui.label(
                                RichText::new("Arroyo 5300 Series Mode, Fan & Tolerance Options")
                                    .strong()
                                    .size(11.5)
                                    .color(pal.cyan),
                            );
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Control Mode:");
                                egui::ComboBox::from_id_salt(format!("{}_arr_cmode", self.id_salt))
                                    .selected_text(self.config.arroyo_config.control_mode.label())
                                    .show_ui(ui, |ui| {
                                        for m in Arroyo5300ControlMode::ALL {
                                            ui.selectable_value(
                                                &mut self.config.arroyo_config.control_mode,
                                                m,
                                                m.label(),
                                            );
                                        }
                                    });
                                ui.label("Heat/Cool:");
                                egui::ComboBox::from_id_salt(format!("{}_arr_hc", self.id_salt))
                                    .selected_text(self.config.arroyo_config.heat_cool_mode.label())
                                    .show_ui(ui, |ui| {
                                        for m in Arroyo5300HeatCoolMode::ALL {
                                            ui.selectable_value(
                                                &mut self.config.arroyo_config.heat_cool_mode,
                                                m,
                                                m.label(),
                                            );
                                        }
                                    });
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Fan:");
                                egui::ComboBox::from_id_salt(format!("{}_arr_fan", self.id_salt))
                                    .selected_text(self.config.arroyo_config.fan_mode.label())
                                    .width(96.0)
                                    .show_ui(ui, |ui| {
                                        for m in Arroyo5300FanMode::ALL {
                                            ui.selectable_value(
                                                &mut self.config.arroyo_config.fan_mode,
                                                m,
                                                m.label(),
                                            );
                                        }
                                    });
                                if self.config.arroyo_config.fan_mode == Arroyo5300FanMode::On {
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.arroyo_config.fan_speed_pct,
                                        )
                                        .range(1..=100)
                                        .suffix("%"),
                                    );
                                }
                                ui.label("Tolerance: ±");
                                ui.add(
                                    egui::DragValue::new(
                                        &mut self.config.arroyo_config.tolerance_c,
                                    )
                                    .range(0.001..=10.0)
                                    .speed(0.005)
                                    .suffix(" °C"),
                                );
                                ui.label("for");
                                ui.add(
                                    egui::DragValue::new(
                                        &mut self.config.arroyo_config.tolerance_time_s,
                                    )
                                    .range(0.1..=3600.0)
                                    .speed(0.5)
                                    .suffix(" s"),
                                );
                            });
                        }
                    }
                });

                // Column 2 (TEC Controller Tab): TEC Temperature Sensor & Calibration
                cols[1].group(|ui| {
                    ui.label(
                        RichText::new("2. TEC Temperature Sensor & Calibration")
                            .strong()
                            .color(pal.cyan),
                    );
                    ui.add_space(4.0);
                    {
                        match self.config.controller {
                            TecControllerKind::Keithley2510 => {
                                let is_rtd = matches!(
                                    self.config.keithley2510_transducer,
                                    Keithley2510Transducer::Rtd { .. }
                                );
                                ui.horizontal(|ui| {
                                    ui.label("Type:");
                                    if ui.selectable_label(is_rtd, "RTD (PT100/1000)").clicked()
                                        && !is_rtd
                                    {
                                        self.config.keithley2510_transducer =
                                            Keithley2510Transducer::default();
                                    }
                                    if ui.selectable_label(!is_rtd, "Thermistor (NTC)").clicked()
                                        && is_rtd
                                    {
                                        self.config.keithley2510_transducer =
                                            Keithley2510Transducer::ysi44006_10k();
                                    }
                                });
                                match &mut self.config.keithley2510_transducer {
                                    Keithley2510Transducer::Rtd {
                                        range_ohms,
                                        current_a,
                                        alpha,
                                        beta,
                                        delta,
                                        four_wire,
                                    } => {
                                        ui.horizontal_wrapped(|ui| {
                                            let mut sel_rng =
                                                Keithley2510ResistanceRange::nearest(*range_ohms);
                                            ui.label("Range:");
                                            egui::ComboBox::from_id_salt(format!(
                                                "{}_k2510_rtd_rng",
                                                self.id_salt
                                            ))
                                            .selected_text(sel_rng.label())
                                            .show_ui(ui, |ui| {
                                                for r in Keithley2510ResistanceRange::RTD_RANGES {
                                                    if ui
                                                        .selectable_value(
                                                            &mut sel_rng,
                                                            r,
                                                            r.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        *range_ohms = r.ohms();
                                                    }
                                                }
                                            });
                                            let mut sel_i =
                                                Keithley2510Excitation::nearest(*current_a);
                                            ui.label("I_sens:");
                                            egui::ComboBox::from_id_salt(format!(
                                                "{}_k2510_rtd_curr",
                                                self.id_salt
                                            ))
                                            .selected_text(sel_i.label())
                                            .show_ui(ui, |ui| {
                                                for c in Keithley2510Excitation::RTD_CURRENTS {
                                                    if ui
                                                        .selectable_value(&mut sel_i, c, c.label())
                                                        .changed()
                                                    {
                                                        *current_a = c.amps();
                                                    }
                                                }
                                            });
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("α:");
                                            ui.add(
                                                egui::DragValue::new(alpha)
                                                    .speed(1e-5)
                                                    .fixed_decimals(5),
                                            );
                                            ui.label("β:");
                                            ui.add(
                                                egui::DragValue::new(beta)
                                                    .speed(1e-4)
                                                    .fixed_decimals(5),
                                            );
                                            ui.label("δ:");
                                            ui.add(
                                                egui::DragValue::new(delta)
                                                    .speed(1e-4)
                                                    .fixed_decimals(5),
                                            );
                                        });
                                        ui.checkbox(four_wire, "4-Wire Remote Sense");
                                    }
                                    Keithley2510Transducer::Thermistor {
                                        range_ohms,
                                        current_a,
                                        steinhart_a,
                                        steinhart_b,
                                        steinhart_c,
                                        four_wire,
                                    } => {
                                        ui.horizontal_wrapped(|ui| {
                                            let mut sel_rng =
                                                Keithley2510ResistanceRange::nearest(*range_ohms);
                                            ui.label("Range:");
                                            egui::ComboBox::from_id_salt(format!(
                                                "{}_k2510_th_rng",
                                                self.id_salt
                                            ))
                                            .selected_text(sel_rng.label())
                                            .show_ui(ui, |ui| {
                                                for r in Keithley2510ResistanceRange::THERM_RANGES {
                                                    if ui
                                                        .selectable_value(
                                                            &mut sel_rng,
                                                            r,
                                                            r.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        *range_ohms = r.ohms();
                                                    }
                                                }
                                            });
                                            let mut sel_i =
                                                Keithley2510Excitation::nearest(*current_a);
                                            ui.label("I_sens:");
                                            egui::ComboBox::from_id_salt(format!(
                                                "{}_k2510_th_curr",
                                                self.id_salt
                                            ))
                                            .selected_text(sel_i.label())
                                            .show_ui(ui, |ui| {
                                                for c in Keithley2510Excitation::THERM_CURRENTS {
                                                    if ui
                                                        .selectable_value(&mut sel_i, c, c.label())
                                                        .changed()
                                                    {
                                                        *current_a = c.amps();
                                                    }
                                                }
                                            });
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("A:");
                                            ui.add(
                                                egui::DragValue::new(steinhart_a)
                                                    .speed(1e-6)
                                                    .fixed_decimals(7),
                                            );
                                            ui.label("B:");
                                            ui.add(
                                                egui::DragValue::new(steinhart_b)
                                                    .speed(1e-7)
                                                    .fixed_decimals(7),
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("C:");
                                            ui.add(
                                                egui::DragValue::new(steinhart_c)
                                                    .speed(1e-9)
                                                    .fixed_decimals(9),
                                            );
                                            ui.checkbox(four_wire, "4-Wire");
                                        });
                                    }
                                }
                                ui.horizontal(|ui| {
                                    ui.label("Offset:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.keithley2510_config.sensor_cal_offset_c,
                                        )
                                        .speed(0.01)
                                        .suffix(" °C"),
                                    );
                                    ui.label("Gain:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.keithley2510_config.sensor_cal_gain,
                                        )
                                        .range(0.5..=2.0)
                                        .speed(0.001),
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("R_min:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.keithley2510_config.sensor_min_ohms,
                                        )
                                        .range(0.0..=1_000_000.0)
                                        .suffix(" Ω"),
                                    );
                                    ui.label("R_max:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.keithley2510_config.sensor_max_ohms,
                                        )
                                        .range(1.0..=10_000_000.0)
                                        .suffix(" Ω"),
                                    );
                                });
                            }
                            TecControllerKind::Arroyo5300 => {
                                egui::ComboBox::from_id_salt(format!(
                                    "{}_arroyo_sensor",
                                    self.id_salt
                                ))
                                .selected_text(self.config.arroyo_sensor.label())
                                .show_ui(ui, |ui| {
                                    for st in Arroyo5300SensorType::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut self.config.arroyo_sensor,
                                                st,
                                                st.label(),
                                            )
                                            .changed()
                                        {
                                            self.config.arroyo_config.sensor = st;
                                        }
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("I_sens:");
                                    let is_10ua =
                                        self.config.arroyo_config.sensor_current_ua <= 50.0;
                                    if ui.selectable_label(is_10ua, "10 µA").clicked() {
                                        self.config.arroyo_config.sensor_current_ua = 10.0;
                                    }
                                    if ui.selectable_label(!is_10ua, "100 µA").clicked() {
                                        self.config.arroyo_config.sensor_current_ua = 100.0;
                                    }
                                    ui.label("Offset:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.arroyo_config.cal_offset_c,
                                        )
                                        .speed(0.01)
                                        .suffix(" °C"),
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("A:");
                                    ui.add(
                                        egui::DragValue::new(&mut self.config.arroyo_config.cal_a)
                                            .speed(1e-6)
                                            .fixed_decimals(7),
                                    );
                                    ui.label("B:");
                                    ui.add(
                                        egui::DragValue::new(&mut self.config.arroyo_config.cal_b)
                                            .speed(1e-7)
                                            .fixed_decimals(7),
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("C:");
                                    ui.add(
                                        egui::DragValue::new(&mut self.config.arroyo_config.cal_c)
                                            .speed(1e-9)
                                            .fixed_decimals(9),
                                    );
                                    ui.label("Gain:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.arroyo_config.cal_gain,
                                        )
                                        .range(0.5..=2.0)
                                        .speed(0.001),
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Lim Lo:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.arroyo_config.sensor_min_limit,
                                        )
                                        .range(0.0..=1_000_000.0)
                                        .suffix(" Ω"),
                                    );
                                    ui.label("Hi:");
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut self.config.arroyo_config.sensor_max_limit,
                                        )
                                        .range(1.0..=10_000_000.0)
                                        .suffix(" Ω"),
                                    );
                                });
                            }
                        }
                    }
                });
            });
            } // end ThermalUiTab::TecController

            if self.active_tab == ThermalUiTab::ThermometersAndRef {
            // Clean 2-column Thermometers & Reference Sensor Tab
            ui.columns(2, |cols| {
                cols[0].group(|ui| {
                    ui.label(
                        RichText::new("1. Fluke 1529 Chub-E4 Reference Thermometer")
                            .strong()
                            .color(pal.cyan),
                    );
                    ui.checkbox(
                        &mut self.config.fluke1529_enabled,
                        "Fluke 1529 Chub-E4 Thermometer",
                    );
                    if self.config.fluke1529_enabled {
                        ui.horizontal(|ui| {
                            ui.label("Channels:");
                            for (ch, enabled) in
                                self.config.fluke1529_channels.iter_mut().enumerate()
                            {
                                if ui.checkbox(enabled, format!("CH{}", ch + 1)).changed() {
                                    self.config.fluke1529_channel_configs[ch].enabled = *enabled;
                                }
                            }
                        });
                        egui::ComboBox::from_id_salt(format!("{}_f1529_ep", self.id_salt))
                            .selected_text(self.f1529_ep_mode.label())
                            .show_ui(ui, |ui| {
                                for m in ThermalEndpointMode::ALL {
                                    ui.selectable_value(&mut self.f1529_ep_mode, m, m.label());
                                }
                            });
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Unit:");
                            for u in ['C', 'F', 'K'] {
                                ui.selectable_value(
                                    &mut self.config.fluke1529_sampling.unit,
                                    u,
                                    format!("°{u}"),
                                );
                            }
                            ui.checkbox(
                                &mut self.config.fluke1529_sampling.filter_enabled,
                                "Avg Filter",
                            );
                            if self.config.fluke1529_sampling.filter_enabled {
                                ui.label("N:");
                                ui.add(
                                    egui::DragValue::new(
                                        &mut self.config.fluke1529_sampling.filter_count,
                                    )
                                    .range(1..=100),
                                );
                            }
                        });
                        let allow_write_1529 = self.config.fluke1529_sampling.allow_write_probe_table;
                        ui.checkbox(
                            &mut self.config.fluke1529_sampling.allow_write_probe_table,
                            RichText::new("Allow Writing Probe Table to 1529 NVM (Opt-In)")
                                .size(11.0)
                                .color(if allow_write_1529 {
                                    pal.source_digits
                                } else {
                                    pal.text_muted
                                }),
                        )
                        .on_hover_text(
                            "Disabled by default to protect lab-calibrated probe tables stored in Fluke 1529 non-volatile memory.",
                        );
                        egui::CollapsingHeader::new(
                            RichText::new("Per-Channel Sensor & Cal Settings (CH1..CH4)")
                                .strong()
                                .size(11.5),
                        )
                        .id_salt(format!("{}_f1529_ch_cfg", self.id_salt))
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for ch in 0..4 {
                                    ui.selectable_value(
                                        &mut self.selected_f1529_ch_cfg,
                                        ch,
                                        format!("CH{}", ch + 1),
                                    );
                                }
                            });
                            let ch_idx = self.selected_f1529_ch_cfg.min(3);
                            let ch_cfg = &mut self.config.fluke1529_channel_configs[ch_idx];
                            ui.horizontal(|ui| {
                                ui.label("Label:");
                                ui.text_edit_singleline(&mut ch_cfg.label);
                            });
                            egui::ComboBox::from_id_salt(format!(
                                "{}_f1529_stype_{ch_idx}",
                                self.id_salt
                            ))
                            .selected_text(ch_cfg.sensor_type.label())
                            .show_ui(ui, |ui| {
                                for st in ThermometerSensorType::ALL {
                                    ui.selectable_value(&mut ch_cfg.sensor_type, st, st.label());
                                }
                            });
                            egui::ComboBox::from_id_salt(format!(
                                "{}_f1529_cmod_{ch_idx}",
                                self.id_salt
                            ))
                            .selected_text(ch_cfg.cal_model.label())
                            .show_ui(ui, |ui| {
                                for cm in ThermometerCalModel::ALL {
                                    ui.selectable_value(&mut ch_cfg.cal_model, cm, cm.label());
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("I_sens:");
                                ui.add(
                                    egui::DragValue::new(&mut ch_cfg.sensor_current_ma)
                                        .range(0.01..=10.0)
                                        .speed(0.05)
                                        .suffix(" mA"),
                                );
                                ui.label("R0:");
                                ui.add(
                                    egui::DragValue::new(&mut ch_cfg.r0_ohms)
                                        .range(1.0..=100_000.0)
                                        .speed(0.1)
                                        .suffix(" Ω"),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("a:");
                                ui.add(
                                    egui::DragValue::new(&mut ch_cfg.coeff_a)
                                        .speed(1e-5)
                                        .fixed_decimals(6),
                                );
                                ui.label("b:");
                                ui.add(
                                    egui::DragValue::new(&mut ch_cfg.coeff_b)
                                        .speed(1e-7)
                                        .fixed_decimals(7),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("c:");
                                ui.add(
                                    egui::DragValue::new(&mut ch_cfg.coeff_c)
                                        .speed(1e-8)
                                        .fixed_decimals(8),
                                );
                                ui.label("Off:");
                                ui.add(
                                    egui::DragValue::new(&mut ch_cfg.offset_c)
                                        .speed(0.005)
                                        .suffix(" °C"),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("Lim Lo:");
                                ui.add(
                                    egui::DragValue::new(&mut ch_cfg.low_limit_c)
                                        .range(-200.0..=200.0)
                                        .suffix(" °C"),
                                );
                                ui.label("Hi:");
                                ui.add(
                                    egui::DragValue::new(&mut ch_cfg.high_limit_c)
                                        .range(-100.0..=500.0)
                                        .suffix(" °C"),
                                );
                            });
                        });
                    }
                    ui.checkbox(
                        &mut self.config.ambient_thp_enabled,
                        "Log Ambient THP Sensor",
                    );
                });

                cols[1].group(|ui| {
                    ui.label(
                        RichText::new("2. Reference Sensor & TC Analysis Settings")
                            .strong()
                            .color(pal.cyan),
                    );
                    let mut tc_dirty = false;
                    egui::ComboBox::from_id_salt(format!("{}_ref_sensor", self.id_salt))
                        .selected_text(self.config.reference_sensor.label())
                        .show_ui(ui, |ui| {
                            for s in ThermalReferenceSensor::ALL {
                                if ui
                                    .selectable_value(
                                        &mut self.config.reference_sensor,
                                        s,
                                        s.label(),
                                    )
                                    .changed()
                                {
                                    tc_dirty = true;
                                }
                            }
                        });
                    ui.horizontal(|ui| {
                        ui.label("T_ref:");
                        if ui
                            .add(
                                egui::DragValue::new(&mut self.config.t_ref_c)
                                    .range(0.0..=100.0)
                                    .speed(0.1)
                                    .suffix(" °C"),
                            )
                            .changed()
                        {
                            tc_dirty = true;
                        }
                        if ui
                            .checkbox(&mut self.config.enable_detrending, "Linear Detrend")
                            .changed()
                        {
                            tc_dirty = true;
                        }
                    });
                    if tc_dirty {
                        self.recompute_analysis();
                    }
                    ui.horizontal(|ui| {
                        ui.label("DUT:");
                        ui.text_edit_singleline(&mut self.config.dut_name);
                    });
                });
            });
            } // end ThermalUiTab::ThermometersAndRef

            if self.active_tab == ThermalUiTab::ProfileAndCharts {
            // Profile & Live Charts Tab: Software-Slope Profile Card + KPI Strip + Dual Interactive Plots
            ui.group(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("3. Software-Slope Profile (Host Setpoints)")
                            .strong()
                            .color(pal.cyan),
                    );
                    ui.separator();
                    egui::ComboBox::from_id_salt(format!("{}_slope_shape", self.id_salt))
                        .selected_text(self.config.profile.shape.label())
                        .show_ui(ui, |ui| {
                            for sh in ThermalSlopeShape::ALL {
                                ui.selectable_value(&mut self.config.profile.shape, sh, sh.label());
                            }
                        });
                    ui.label("Duration Units:");
                    let mut chosen_unit = self.config.profile.duration_unit;
                    egui::ComboBox::from_id_salt(format!("{}_dur_unit", self.id_salt))
                        .selected_text(chosen_unit.label())
                        .show_ui(ui, |ui| {
                            for u in ThermalDurationUnit::ALL {
                                ui.selectable_value(&mut chosen_unit, u, u.label());
                            }
                        });
                    if chosen_unit != self.config.profile.duration_unit {
                        self.config.profile.convert_duration_unit(chosen_unit);
                    }
                    if self.config.profile.shape == ThermalSlopeShape::DoubleTrapezoid
                        && ui
                            .button("Load Default (Double Trapezoid)")
                            .on_hover_text(
                                "T1=T3=T5=+23°C, T2=+28°C, T4=+18°C, A=I=4h, B=D=F=H=8h, C=E=G=2h",
                            )
                            .clicked()
                    {
                        self.config.profile.load_double_trapezoid_default();
                    }
                });
                    let unit_sfx = self.config.profile.duration_unit.suffix();
                    let dur_max = match self.config.profile.duration_unit {
                        ThermalDurationUnit::Hours => 168.0,
                        ThermalDurationUnit::Minutes => 10_000.0,
                        ThermalDurationUnit::Seconds => 600_000.0,
                        ThermalDurationUnit::Samples => 500_000.0,
                    };
                    match self.config.profile.shape {
                        ThermalSlopeShape::StaticPoint => {
                            ui.horizontal(|ui| {
                                ui.label("Static T1:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.sv_start_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix(" °C"),
                                );
                                ui.label(format!("Hold ({unit_sfx}):"));
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_start_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.5),
                                );
                            });
                        }
                        ThermalSlopeShape::StepPoint => {
                            ui.horizontal(|ui| {
                                ui.label("T1:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.sv_start_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix(" °C"),
                                );
                                ui.label(format!("X ({unit_sfx}):"));
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_start_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.5),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("T2:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.peak_temp_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix(" °C"),
                                );
                                ui.label(format!("Y ({unit_sfx}):"));
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_hold_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.5),
                                );
                            });
                        }
                        ThermalSlopeShape::DoubleTrapezoid => {
                            ui.horizontal(|ui| {
                                ui.label("T1:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.sv_start_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix("°C"),
                                );
                                ui.label("T2:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.peak_temp_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix("°C"),
                                );
                                ui.label("T3:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.t3_base2_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix("°C"),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("T4:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.t4_peak2_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix("°C"),
                                );
                                ui.label("T5:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.t5_base3_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix("°C"),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label(format!("A({unit_sfx}):"));
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_start_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("B:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.slope_pos_h)
                                        .range(0.05..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("C:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_hold_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.1),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("D:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.slope_neg_h)
                                        .range(0.05..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("E:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.dt_hold_base2_e)
                                        .range(0.0..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("F:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.dt_ramp_up2_f)
                                        .range(0.05..=dur_max)
                                        .speed(0.1),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("G:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.dt_hold_peak2_g)
                                        .range(0.0..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("H:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.dt_ramp_down2_h)
                                        .range(0.05..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("I:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_end_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.1),
                                );
                            });
                        }
                        ThermalSlopeShape::SimpleRamp
                        | ThermalSlopeShape::LymexStep
                        | ThermalSlopeShape::XdevsCycle => {
                            ui.horizontal(|ui| {
                                ui.label("Start:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.sv_start_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix(" °C"),
                                );
                                ui.label("Peak:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.peak_temp_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix(" °C"),
                                );
                                ui.label("End:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.sv_end_c)
                                        .range(-30.0..=120.0)
                                        .speed(0.1)
                                        .suffix(" °C"),
                                );
                            });
                            if self.config.profile.shape == ThermalSlopeShape::XdevsCycle {
                                ui.horizontal(|ui| {
                                    ui.label("Min Temp:");
                                    ui.add(
                                        egui::DragValue::new(&mut self.config.profile.min_temp_c)
                                            .range(-30.0..=120.0)
                                            .speed(0.1)
                                            .suffix(" °C"),
                                    );
                                });
                            }
                            ui.horizontal(|ui| {
                                ui.label(format!("Start({unit_sfx}):"));
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_start_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("Ramp+:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.slope_pos_h)
                                        .range(0.05..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("Hold:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_hold_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.1),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("Ramp-:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.slope_neg_h)
                                        .range(0.05..=dur_max)
                                        .speed(0.1),
                                );
                                ui.label("End:");
                                ui.add(
                                    egui::DragValue::new(&mut self.config.profile.time_end_h)
                                        .range(0.0..=dur_max)
                                        .speed(0.1),
                                );
                            });
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        if self.config.profile.duration_unit.is_time_unit() {
                            let dt_lbl = match (self.measured_dt_s, self.dynamic_total_samples) {
                                (Some(dt), Some(pts)) => format!(
                                    "Sample dt(s): Auto = {dt:.3} s (measured #2→#3, {pts} dynamic samples)"
                                ),
                                _ => "Sample dt(s): Auto (measured between sample #2 & #3 at runtime)"
                                    .to_string(),
                            };
                            ui.label(RichText::new(dt_lbl).monospace().size(11.5).color(pal.cyan));
                        } else {
                            ui.label("Sample dt(s):");
                            ui.add(
                                egui::DragValue::new(&mut self.config.profile.sample_period_s)
                                    .range(0.5..=600.0)
                                    .speed(0.5),
                            );
                        }
                        ui.separator();
                        let rate_h = self.config.profile.nominal_ramp_rate_c_per_hour();
                        let pts_shown = self
                            .dynamic_total_samples
                            .unwrap_or_else(|| self.config.profile.total_points());
                        ui.label(
                            RichText::new(format!(
                                "Total: {:.2} h ({} pts)  |  Ramp: {:.3} °C/h ({:.4} °C/min)",
                                self.config.profile.total_duration_s() / 3600.0,
                                pts_shown,
                                rate_h,
                                rate_h / 60.0
                            ))
                            .monospace()
                            .size(11.0)
                            .color(pal.text_muted),
                        );
                    });
            });

            ui.add_space(6.0);

            // Live TC Analysis KPI Strip
            if let Some(ref tc) = self.analysis {
                ui.group(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("BOX TC: {:.4} ppm/°C", tc.box_tc_ppm_per_c))
                                .strong()
                                .monospace()
                                .color(pal.cyan),
                        );
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "LINEAR α₁: {:+.4} ppm/°C (R²={:.4})",
                                tc.linear_alpha_ppm_per_c, tc.linear_r2
                            ))
                            .monospace(),
                        );
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "QUAD α={:+.4} ppm/°C, β={:+.5} ppm/°C² (R²={:.4})",
                                tc.quad_alpha_ppm_per_c, tc.quad_beta_ppm_per_c2, tc.quad_r2
                            ))
                            .monospace(),
                        );
                        if let Some(t0) = tc.turnover_temp_c {
                            ui.separator();
                            ui.label(RichText::new(format!("T₀={t0:.2} °C")).monospace());
                        }
                        if let Some(h) = tc.hysteresis_mid_ppm {
                            ui.separator();
                            ui.label(RichText::new(format!("Hyst={h:+.4} ppm")).monospace());
                        }
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "Ref: {} ({:.2}..{:.2} °C)",
                                tc.reference_sensor.short_label(),
                                tc.t_min_c,
                                tc.t_max_c
                            ))
                            .monospace()
                            .color(pal.text_muted),
                        );
                    });
                });
                ui.add_space(4.0);
            }

            // Dual Real-Time Plots (Interactive Zoom/Pan/Autoscale + Reset Zoom): Time Series + TC Curve
            let ts_id = format!("{}_time_series_h", self.id_salt);
            let tc_id = format!("{}_tc_curve_h", self.id_salt);
            let ts_plot_id: &'static str = if self.id_salt == "thermal_b" {
                "thermal_b_time_series_plot"
            } else {
                "thermal_a_time_series_plot"
            };
            let tc_plot_id: &'static str = if self.id_salt == "thermal_b" {
                "thermal_b_tc_curve_plot"
            } else {
                "thermal_a_tc_curve_plot"
            };
            let ts_h = theme::resizable_chart_height(ui, &ts_id, 360.0, 180.0, 900.0);
            let tc_h = theme::resizable_chart_height(ui, &tc_id, 360.0, 180.0, 900.0);
            ui.columns(2, |cols| {
                // Plot 1: Time Series with Planned SV segment & vertex annotations
                cols[0].group(|ui| {
                    ui.label(
                        RichText::new("Time Series — Planned SV (Annotated), Measured Temperatures & DUT ppm")
                            .strong()
                            .size(12.5)
                            .color(pal.table_chart_title),
                    );
                    let preview = self.config.profile.preview_trajectory(120);
                    let annots = self.config.profile.annotated_segments();
                    let mut ts_all_pts: Vec<[f64; 2]> =
                        preview.iter().map(|&(h, t)| [h, t]).collect();
                    let pv_pts: Vec<[f64; 2]> = self
                        .samples
                        .iter()
                        .map(|s| [s.elapsed_s / 3600.0, s.pv_temp_c])
                        .collect();
                    let ref_pts: Vec<[f64; 2]> = self
                        .samples
                        .iter()
                        .map(|s| {
                            [
                                s.elapsed_s / 3600.0,
                                s.temperature_for(self.config.reference_sensor),
                            ]
                        })
                        .collect();
                    let dut_pts: Vec<[f64; 2]> = self
                        .samples
                        .iter()
                        .map(|s| [s.elapsed_s / 3600.0, s.dut_ppm])
                        .collect();
                    ts_all_pts.extend_from_slice(&pv_pts);
                    ts_all_pts.extend_from_slice(&ref_pts);
                    ts_all_pts.extend_from_slice(&dut_pts);
                    let (ts_x, ts_y) = compute_auto_bounds(&ts_all_pts, (0.0, 24.0), (15.0, 35.0));

                    let ts_resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                        theme::interactive_plot(ts_plot_id, 0)
                            .height(ts_h)
                            .legend(Legend::default())
                            .x_axis_label("Elapsed Time (hours)")
                            .y_axis_label("Temperature (°C) / DUT Deviation (ppm)")
                            .y_grid_spacer(theme::bounded_dynamic_y_grid_spacer(ts_h, None))
                            .y_axis_formatter(theme::bounded_dynamic_y_axis_formatter(None))
                            .show(ui, |plot_ui| {
                                theme::apply_time_plot_zoom_and_bounds(
                                    plot_ui, ts_plot_id, 0, ts_x, ts_y, None, None,
                                );
                                plot_ui.line(
                                    Line::new(PlotPoints::from_iter(
                                        preview.iter().map(|&(h, t)| [h, t]),
                                    ))
                                    .name("Planned SV (°C)")
                                    .style(LineStyle::dashed_dense())
                                    .color(Color32::from_rgb(120, 175, 255)),
                                );
                                let mut vertex_pts: Vec<[f64; 2]> = Vec::new();
                                for seg in &annots {
                                    vertex_pts.push([seg.t_start_h, seg.temp_start_c]);
                                    vertex_pts.push([seg.t_end_h, seg.temp_end_c]);
                                    let mid_x = 0.5 * (seg.t_start_h + seg.t_end_h);
                                    let mid_y = 0.5 * (seg.temp_start_c + seg.temp_end_c);
                                    plot_ui.text(
                                        Text::new(
                                            PlotPoint::new(mid_x, mid_y + 0.45),
                                            RichText::new(&seg.seg_label).size(10.0),
                                        )
                                        .color(Color32::from_rgb(170, 210, 255)),
                                    );
                                    if !seg.vertex_label.is_empty() {
                                        plot_ui.text(
                                            Text::new(
                                                PlotPoint::new(mid_x, seg.temp_start_c - 0.55),
                                                RichText::new(&seg.vertex_label)
                                                    .strong()
                                                    .size(10.5),
                                            )
                                            .color(Color32::from_rgb(255, 220, 120)),
                                        );
                                    }
                                }
                                if !vertex_pts.is_empty() {
                                    plot_ui.points(
                                        Points::new(PlotPoints::from(vertex_pts))
                                            .name("SV Vertices")
                                            .radius(3.8_f32)
                                            .color(Color32::from_rgb(255, 215, 90)),
                                    );
                                }
                                if !pv_pts.is_empty() {
                                    plot_ui.line(
                                        Line::new(PlotPoints::from(pv_pts))
                                            .name("TEC PV (°C)")
                                            .color(Color32::from_rgb(255, 165, 60)),
                                    );
                                    plot_ui.line(
                                        Line::new(PlotPoints::from(ref_pts))
                                            .name(format!(
                                                "Ref {} (°C)",
                                                self.config.reference_sensor.short_label()
                                            ))
                                            .color(Color32::from_rgb(90, 225, 150)),
                                    );
                                    plot_ui.line(
                                        Line::new(PlotPoints::from(dut_pts))
                                            .name("DUT (ppm)")
                                            .color(Color32::from_rgb(60, 215, 235)),
                                    );
                                }
                            })
                    });
                    theme::draw_plot_reset_zoom_button(ui, pal, &ts_resp.response, ts_plot_id, 0);
                    theme::resizable_chart_handle(ui, &ts_id, 360.0, 180.0, 900.0, pal);
                });

                // Plot 2: tckit-style TC Curve (DUT ppm vs Reference Temp + Quadratic Fit + Box)
                cols[1].group(|ui| {
                    ui.label(
                        RichText::new("TC & Hysteresis Curve (tckit style) — DUT ppm vs Ref Temp")
                            .strong()
                            .size(12.5)
                            .color(pal.table_chart_title),
                    );
                    let tc_all_pts: Vec<[f64; 2]> = self
                        .analysis
                        .as_ref()
                        .map(|tc| tc.points.iter().map(|&(t, y, _)| [t, y]).collect())
                        .unwrap_or_default();
                    let (tc_x, tc_y) = compute_auto_bounds(&tc_all_pts, (18.0, 28.0), (-5.0, 5.0));

                    let tc_resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                        theme::interactive_plot(tc_plot_id, 0)
                            .height(tc_h)
                            .legend(Legend::default())
                            .x_axis_label(format!(
                                "Reference Temperature — {} (°C)",
                                self.config.reference_sensor.short_label()
                            ))
                            .y_axis_label("DUT Deviation (ppm)")
                            .y_grid_spacer(theme::bounded_dynamic_y_grid_spacer(tc_h, None))
                            .y_axis_formatter(theme::bounded_dynamic_y_axis_formatter(None))
                            .show(ui, |plot_ui| {
                                theme::apply_plot_zoom_and_preset_bounds(
                                    plot_ui, tc_plot_id, 0, tc_x, tc_y, None, None,
                                );
                                if let Some(ref tc) = self.analysis {
                                    let up_pts: Vec<[f64; 2]> = tc
                                        .points
                                        .iter()
                                        .filter(|&&(_, _, ph)| ph.is_ramp_up())
                                        .map(|&(t, y, _)| [t, y])
                                        .collect();
                                    let dn_pts: Vec<[f64; 2]> = tc
                                        .points
                                        .iter()
                                        .filter(|&&(_, _, ph)| ph.is_ramp_down())
                                        .map(|&(t, y, _)| [t, y])
                                        .collect();
                                    let hold_pts: Vec<[f64; 2]> = tc
                                        .points
                                        .iter()
                                        .filter(|&&(_, _, ph)| {
                                            !ph.is_ramp_up() && !ph.is_ramp_down()
                                        })
                                        .map(|&(t, y, _)| [t, y])
                                        .collect();
                                    if !up_pts.is_empty() {
                                        plot_ui.points(
                                            Points::new(PlotPoints::from(up_pts))
                                                .name("Ramp Up")
                                                .radius(2.8_f32)
                                                .color(Color32::from_rgb(255, 130, 80)),
                                        );
                                    }
                                    if !dn_pts.is_empty() {
                                        plot_ui.points(
                                            Points::new(PlotPoints::from(dn_pts))
                                                .name("Ramp Down")
                                                .radius(2.8_f32)
                                                .color(Color32::from_rgb(80, 175, 255)),
                                        );
                                    }
                                    if !hold_pts.is_empty() {
                                        plot_ui.points(
                                            Points::new(PlotPoints::from(hold_pts))
                                                .name("Soak / Hold")
                                                .radius(2.4_f32)
                                                .color(Color32::from_rgb(160, 175, 195)),
                                        );
                                    }
                                    let box_rect = vec![
                                        [tc.t_min_c, tc.ppm_min],
                                        [tc.t_max_c, tc.ppm_min],
                                        [tc.t_max_c, tc.ppm_max],
                                        [tc.t_min_c, tc.ppm_max],
                                        [tc.t_min_c, tc.ppm_min],
                                    ];
                                    plot_ui.line(
                                        Line::new(PlotPoints::from(box_rect))
                                            .name("Box Method Envelope")
                                            .style(LineStyle::dashed_loose())
                                            .color(Color32::from_rgb(235, 185, 70)),
                                    );
                                    let q_pts: Vec<[f64; 2]> =
                                        tc.quad_curve.iter().map(|&(t, y)| [t, y]).collect();
                                    plot_ui.line(
                                        Line::new(PlotPoints::from(q_pts))
                                            .name("Quadratic Fit")
                                            .width(2.0_f32)
                                            .color(Color32::from_rgb(240, 80, 95)),
                                    );
                                    let l_pts: Vec<[f64; 2]> =
                                        tc.linear_curve.iter().map(|&(t, y)| [t, y]).collect();
                                    plot_ui.line(
                                        Line::new(PlotPoints::from(l_pts))
                                            .name("Linear Fit")
                                            .style(LineStyle::dotted_dense())
                                            .color(Color32::from_rgb(120, 230, 140)),
                                    );
                                }
                            })
                    });
                    theme::draw_plot_reset_zoom_button(ui, pal, &tc_resp.response, tc_plot_id, 0);
                    theme::resizable_chart_handle(ui, &tc_id, 360.0, 180.0, 900.0, pal);
                });
            });
            } // end ThermalUiTab::ProfileAndCharts
            }); // end add_enabled_ui(self.config.active)
        });
    }
}

impl Default for ThermalSweepUiState {
    fn default() -> Self {
        Self::new()
    }
}
