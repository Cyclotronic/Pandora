//! Standalone **Pandora Gateway Workbench** (`Pandora-Gateway`) application.
//!
//! Provides an extensible multi-gateway workbench with initial full support for the
//! **Agilent / Keysight E5810A** LAN-to-GPIB/RS-232 gateway across 8 operator workspaces:
//! 1. **Connect & Overview** (direct IP/portmapper without UPnP, named profiles, capability provenance)
//! 2. **Instruments** (PAD/SAD selector, explicit NDAC listener discovery, documented ID commands)
//! 3. **I/O Console** (text/binary write/read/query, hex + decoded view, STB/Trigger/Clear/Lock/Abort)
//! 4. **GPIB Bus** (Bus Status LEDs, typed VXI-11.2 interface ops with bus-wide warnings, SRQ monitor)
//! 5. **E5810A Advanced** (opt-in VXI-11 introspection + isolated SICL-LAN ppoll, LLO, T1 timing)
//! 6. **Serial Terminal** (E5810A SICL-LAN `COM1` / `COM1,488` I/O, baud/parity/flow, modem lines, BREAK)
//! 7. **Gateway Health & Config** (non-mutating HTTP/XML polling/graphing with gaps, config diff & Save/Reboot)
//! 8. **Records & Diagnostics** (transfer/capability journal, JSON/CSV/Markdown export with redaction)

pub mod gateway_headless;

use crate::theme::{self, ThemeMode};
use crate::updater::{APP_GIT_HASH, APP_VERSION_TAG, GATEWAY_BIN_NAME};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{Line, Plot, PlotPoints, Points};
use pandora_core::gateway::{
    capability_evidence_label, export_journal_csv, export_journal_json, export_workbench_report_md,
    load_gateway_config, parse_hex_input, record_health_sample, save_gateway_config,
    spawn_gateway_worker, DiscoveredGpibDevice, E5810AAdvancedState, GatewayChannels,
    GatewayCommand, GatewayConnectionOverview, GatewayErrorCategory, GatewayEvent,
    GatewayJournalEntry, GatewayProfileConfig, GatewayWorkbenchConfig, GpibAddress,
    GpibBusSnapshot, GpibInterfaceOp, HealthHistorySample, InstrumentIoOp, IoTermination,
    IoTransferResult, SerialTerminalState, MAX_GATEWAY_JOURNAL_ENTRIES,
};
use pandora_transport::{
    CapabilityEvidence, E5810AConfigAction, E5810AHealthSnapshot, E5810ALanConfig,
    GatewayProfileKind,
};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayWorkspace {
    ConnectOverview,
    Instruments,
    IoConsole,
    GpibBus,
    E5810AAdvanced,
    SerialTerminal,
    HealthConfig,
    RecordsDiagnostics,
}

impl GatewayWorkspace {
    pub const ALL: [Self; 8] = [
        Self::ConnectOverview,
        Self::Instruments,
        Self::IoConsole,
        Self::GpibBus,
        Self::E5810AAdvanced,
        Self::SerialTerminal,
        Self::HealthConfig,
        Self::RecordsDiagnostics,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ConnectOverview => "1. Connect & Overview",
            Self::Instruments => "2. Instruments",
            Self::IoConsole => "3. I/O Console",
            Self::GpibBus => "4. GPIB Bus",
            Self::E5810AAdvanced => "5. E5810A Advanced",
            Self::SerialTerminal => "6. Serial Terminal",
            Self::HealthConfig => "7. Health & Config",
            Self::RecordsDiagnostics => "8. Records & Diagnostics",
        }
    }
}

pub fn gateway_window_title() -> String {
    format!("Pandora - Gateway Workbench {}", APP_VERSION_TAG)
}

/// Prints CLI usage help for `Pandora-Gateway`.
pub fn print_gateway_help() {
    println!("{}", gateway_window_title());
    println!("{}", crate::CLI_CREDITS_LINE);
    println!();
    println!("USAGE:");
    println!("  {GATEWAY_BIN_NAME} [OPTIONS]");
    println!();
    println!("MODES:");
    println!("  --gui (default)          Launch desktop GUI");
    println!("  --tui                    Launch interactive headless CLI-TUI");
    println!(
        "  --headless [ADDR:PORT]   Run headless HTTP Web UI (default {})",
        gateway_headless::DEFAULT_GATEWAY_WEB_BIND
    );
    println!("  --smoke                  Run headless UI & simulator verification self-test");
    println!();
    println!("OPTIONS:");
    println!("  --host <IP_OR_HOST>      Override active profile gateway host/IP");
    println!("  --sim                    Force simulator mode");
    println!("  --live                   Force live hardware mode");
    println!("  -V, --version            Print version and git commit");
    println!("  -h, --help               Print this help summary");
}

/// Unified entrypoint for the `Pandora-Gateway` binary.
pub fn run_gateway_entrypoint() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    #[cfg(windows)]
    crate::ensure_windows_console_for_args(GATEWAY_BIN_NAME, &args);

    let mut mode = "gui";
    let mut web_bind = gateway_headless::DEFAULT_GATEWAY_WEB_BIND.to_string();
    let mut host_override: Option<String> = None;
    let mut sim_override: Option<bool> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_gateway_help();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("{GATEWAY_BIN_NAME} {APP_VERSION_TAG} ({APP_GIT_HASH})");
                return Ok(());
            }
            "--smoke" => mode = "smoke",
            "--tui" => mode = "tui",
            "--gui" => mode = "gui",
            "--headless" => {
                mode = "headless";
                if let Some(next) = args.get(i + 1) {
                    if !next.starts_with('-') {
                        web_bind = next.clone();
                        i += 1;
                    }
                }
            }
            "--sim" => sim_override = Some(true),
            "--live" => sim_override = Some(false),
            "--host" => {
                if let Some(h) = args.get(i + 1) {
                    host_override = Some(h.clone());
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    let mut config = load_gateway_config(None);
    if let Some(h) = host_override {
        config.active_profile_mut().host = h;
    }
    if let Some(s) = sim_override {
        config.active_profile_mut().simulated = s;
    }

    match mode {
        "smoke" => {
            run_gateway_smoke();
            Ok(())
        }
        "tui" => {
            if let Err(e) = gateway_headless::run_gateway_tui(config) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            Ok(())
        }
        "headless" => {
            if let Err(e) = gateway_headless::run_gateway_headless_web(config, &web_bind) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            Ok(())
        }
        _ => {
            #[cfg(windows)]
            if !crate::cli_args_need_console(&args) {
                crate::detach_owned_console_for_gui();
            }
            crate::ensure_desktop_display_or_exit(GATEWAY_BIN_NAME);

            let options = eframe::NativeOptions {
                viewport: crate::branding::with_window_icon(
                    egui::ViewportBuilder::default()
                        .with_title(gateway_window_title())
                        .with_inner_size([1360.0, 860.0])
                        .with_min_inner_size([960.0, 620.0]),
                ),
                ..Default::default()
            };
            let res = eframe::run_native(
                &gateway_window_title(),
                options,
                Box::new(move |cc| Ok(Box::new(GatewayWorkbenchApp::new(cc, config)))),
            );
            crate::finish_desktop_gui_run(GATEWAY_BIN_NAME, res)
        }
    }
}

/// Main `eframe` desktop GUI for **Pandora Gateway Workbench** (`Pandora-Gateway`).
pub struct GatewayWorkbenchApp {
    pub config: GatewayWorkbenchConfig,
    pub workspace: GatewayWorkspace,
    pub theme_mode: ThemeMode,
    pub button_affordance: theme::ButtonAffordanceStyle,
    pub channels: GatewayChannels,
    pub overview: GatewayConnectionOverview,
    pub discovered: Vec<DiscoveredGpibDevice>,
    pub scan_start_pad: u8,
    pub scan_end_pad: u8,
    pub scan_send_id_cmd: bool,
    pub scan_id_command: String,
    pub selected_pad: u8,
    pub selected_sad_enabled: bool,
    pub selected_sad: u8,
    pub io_input_text: String,
    pub io_hex_mode: bool,
    pub io_termination: IoTermination,
    pub io_timeout_ms: u64,
    pub io_history: VecDeque<IoTransferResult>,
    pub bus_status: GpibBusSnapshot,
    pub bus_use_packed_sel9: bool,
    pub bus_new_controller_addr: u8,
    pub bus_pass_control_pad: u8,
    pub bus_raw_cmd_hex: String,
    pub advanced: E5810AAdvancedState,
    pub adv_t1_input_ns: u16,
    pub adv_buf_size_input: u32,
    pub adv_transfer_hint_input: u32,
    pub serial: SerialTerminalState,
    pub serial_tx_input: String,
    pub serial_read_after_tx: bool,
    pub last_health: Option<E5810AHealthSnapshot>,
    pub health_history: Vec<HealthHistorySample>,
    pub auto_poll_health: bool,
    pub last_auto_poll: Instant,
    pub current_lan_config: E5810ALanConfig,
    pub proposed_lan_config: E5810ALanConfig,
    pub confirm_save_reboot: bool,
    pub config_apply_banner: Option<String>,
    pub journal: VecDeque<GatewayJournalEntry>,
    pub journal_filter: String,
    pub export_redact_identity: bool,
    pub export_status: Option<String>,
    pub status_notice: String,
}

impl GatewayWorkbenchApp {
    pub fn new(cc: &eframe::CreationContext<'_>, config: GatewayWorkbenchConfig) -> Self {
        let theme_mode = if config.dark_theme {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        theme::apply_theme(&cc.egui_ctx, theme_mode, config.ui_zoom);
        let mut app = Self::new_headless(config);
        app.theme_mode = theme_mode;
        app
    }

    /// Constructs the app without an `eframe::CreationContext` (used by `--smoke` and tests).
    pub fn new_headless(config: GatewayWorkbenchConfig) -> Self {
        let profile = config.active_profile().clone();
        let channels = spawn_gateway_worker();
        let _ = channels.tx.send(GatewayCommand::Connect(profile.clone()));
        Self {
            theme_mode: if config.dark_theme {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            button_affordance: theme::ButtonAffordanceStyle::default(),
            config,
            workspace: GatewayWorkspace::ConnectOverview,
            channels,
            overview: GatewayConnectionOverview {
                simulated: profile.simulated,
                profile_kind: profile.profile_kind,
                host: profile.host.clone(),
                gpib_interface: profile.gpib_interface.clone(),
                serial_interface: profile.serial_interface.clone(),
                status_message: "Connecting...".to_string(),
                ..GatewayConnectionOverview::default()
            },
            discovered: Vec::new(),
            scan_start_pad: 0,
            scan_end_pad: 30,
            scan_send_id_cmd: false,
            scan_id_command: "*IDN?".to_string(),
            selected_pad: 5,
            selected_sad_enabled: false,
            selected_sad: 96,
            io_input_text: "*IDN?".to_string(),
            io_hex_mode: false,
            io_termination: IoTermination::Lf,
            io_timeout_ms: profile.timeout_ms,
            io_history: VecDeque::new(),
            bus_status: GpibBusSnapshot::default(),
            bus_use_packed_sel9: profile.opt_in_e5810a_extensions,
            bus_new_controller_addr: 21,
            bus_pass_control_pad: 5,
            bus_raw_cmd_hex: "14".to_string(),
            advanced: E5810AAdvancedState::default(),
            adv_t1_input_ns: 500,
            adv_buf_size_input: 4096,
            adv_transfer_hint_input: 1,
            serial: SerialTerminalState::default(),
            serial_tx_input: "*IDN?\n".to_string(),
            serial_read_after_tx: true,
            last_health: None,
            health_history: Vec::new(),
            auto_poll_health: false,
            last_auto_poll: Instant::now(),
            current_lan_config: E5810ALanConfig::default(),
            proposed_lan_config: E5810ALanConfig::default(),
            confirm_save_reboot: false,
            config_apply_banner: None,
            journal: VecDeque::new(),
            journal_filter: String::new(),
            export_redact_identity: true,
            export_status: None,
            status_notice: String::new(),
        }
    }

    pub fn selected_address(&self) -> GpibAddress {
        GpibAddress {
            pad: self.selected_pad.min(30),
            sad: if self.selected_sad_enabled {
                Some(self.selected_sad.clamp(96, 126))
            } else {
                None
            },
        }
    }

    pub fn drain_events(&mut self) {
        while let Ok(evt) = self.channels.rx.try_recv() {
            match evt {
                GatewayEvent::OverviewUpdated(ov) => self.overview = ov,
                GatewayEvent::ListenersDiscovered(hits) => self.discovered = hits,
                GatewayEvent::IoCompleted(res) => {
                    self.io_history.push_front(res);
                    while self.io_history.len() > 200 {
                        self.io_history.pop_back();
                    }
                }
                GatewayEvent::BusStatusUpdated(bus) => self.bus_status = bus,
                GatewayEvent::AdvancedUpdated(adv) => self.advanced = adv,
                GatewayEvent::SerialUpdated(st) => self.serial = st,
                GatewayEvent::HealthUpdated(snap) => {
                    let poll_s = self.config.active_profile().health_poll_interval_s;
                    record_health_sample(&mut self.health_history, &snap, poll_s);
                    self.last_health = Some(snap);
                }
                GatewayEvent::RunningConfigLoaded(cfg) => {
                    self.current_lan_config = cfg.clone();
                    self.proposed_lan_config = cfg;
                }
                GatewayEvent::ConfigApplyResult(res) => {
                    self.confirm_save_reboot = false;
                    self.config_apply_banner = Some(match res {
                        Ok(msg) => msg,
                        Err(e) => format!("Error: {e}"),
                    });
                }
                GatewayEvent::JournalEntry(entry) => {
                    self.journal.push_back(entry);
                    while self.journal.len() > MAX_GATEWAY_JOURNAL_ENTRIES {
                        self.journal.pop_front();
                    }
                }
                GatewayEvent::StatusNotice(msg) => self.status_notice = msg,
            }
        }
    }

    pub fn render_ui(&mut self, ctx: &egui::Context) {
        self.drain_events();
        if self.auto_poll_health {
            let interval = self.config.active_profile().health_poll_interval_s.max(5) as u64;
            if self.last_auto_poll.elapsed() >= Duration::from_secs(interval) {
                self.last_auto_poll = Instant::now();
                let _ = self.channels.tx.send(GatewayCommand::PollHealth);
            }
        }

        let pal = theme::Palette::for_mode(self.theme_mode);

        egui::TopBottomPanel::top("gateway_top_bar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                crate::branding::show_horizontal_logo(ui, pal.is_dark, 20.0);
                ui.label(
                    RichText::new("Gateway Workbench")
                        .strong()
                        .size(15.0)
                        .color(pal.table_chart_title),
                );
                ui.label(RichText::new(APP_VERSION_TAG).weak());
                ui.separator();
                let (badge_txt, badge_bg) = if self.overview.simulated {
                    ("SIMULATED", Color32::from_rgb(180, 83, 9))
                } else if self.overview.connected {
                    ("LIVE HARDWARE", Color32::from_rgb(21, 128, 61))
                } else {
                    ("DISCONNECTED", Color32::from_rgb(127, 29, 29))
                };
                egui::Frame::NONE
                    .fill(badge_bg)
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.label(RichText::new(badge_txt).color(Color32::WHITE).strong());
                    });
                ui.label(format!(
                    "{} | {} | UPnP: Not Required",
                    self.overview.host,
                    self.overview.profile_kind.display_name()
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let theme_lbl = match self.theme_mode {
                        ThemeMode::Dark => "Light Theme",
                        ThemeMode::Light => "Dark Theme",
                    };
                    if ui.button(theme_lbl).clicked() {
                        self.theme_mode = match self.theme_mode {
                            ThemeMode::Dark => ThemeMode::Light,
                            ThemeMode::Light => ThemeMode::Dark,
                        };
                        self.config.dark_theme = matches!(self.theme_mode, ThemeMode::Dark);
                        theme::apply_theme_with_options(
                            ctx,
                            self.theme_mode,
                            self.config.ui_zoom,
                            self.button_affordance,
                        );
                    }
                    if ui
                        .button(format!("Buttons: {}", self.button_affordance.label()))
                        .on_hover_text(
                            "Cycle clickable button affordance style (Subtle Border / Tinted Text / Border + Tint)",
                        )
                        .clicked()
                    {
                        self.button_affordance = match self.button_affordance {
                            theme::ButtonAffordanceStyle::SubtleBorder => {
                                theme::ButtonAffordanceStyle::TintedLabel
                            }
                            theme::ButtonAffordanceStyle::TintedLabel => {
                                theme::ButtonAffordanceStyle::BorderAndTint
                            }
                            theme::ButtonAffordanceStyle::BorderAndTint => {
                                theme::ButtonAffordanceStyle::SubtleBorder
                            }
                        };
                        theme::apply_theme_with_options(
                            ctx,
                            self.theme_mode,
                            self.config.ui_zoom,
                            self.button_affordance,
                        );
                    }
                    if ui.button("Save Profiles").clicked() {
                        match save_gateway_config(&self.config, None) {
                            Ok(p) => {
                                self.status_notice = format!("Saved config to {}", p.display())
                            }
                            Err(e) => self.status_notice = format!("Save failed: {e}"),
                        }
                    }
                });
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                for ws in GatewayWorkspace::ALL {
                    let selected = self.workspace == ws;
                    if ui.selectable_label(selected, ws.label()).clicked() {
                        self.workspace = ws;
                    }
                }
            });
        });

        egui::TopBottomPanel::bottom("gateway_status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.overview.status_message);
                if !self.status_notice.is_empty() {
                    ui.separator();
                    ui.label(RichText::new(&self.status_notice).color(pal.table_chart_title));
                }
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.workspace {
                GatewayWorkspace::ConnectOverview => {
                    self.draw_connect_overview(ui, pal.table_chart_title)
                }
                GatewayWorkspace::Instruments => self.draw_instruments(ui, pal.table_chart_title),
                GatewayWorkspace::IoConsole => self.draw_io_console(ui, pal.table_chart_title),
                GatewayWorkspace::GpibBus => self.draw_gpib_bus(ui, pal.table_chart_title),
                GatewayWorkspace::E5810AAdvanced => {
                    self.draw_e5810a_advanced(ui, pal.table_chart_title)
                }
                GatewayWorkspace::SerialTerminal => {
                    self.draw_serial_terminal(ui, pal.table_chart_title)
                }
                GatewayWorkspace::HealthConfig => {
                    self.draw_health_config(ui, pal.table_chart_title)
                }
                GatewayWorkspace::RecordsDiagnostics => {
                    self.draw_records_diagnostics(ui, pal.table_chart_title)
                }
            });
        });
    }

    fn draw_connect_overview(&mut self, ui: &mut egui::Ui, title_color: Color32) {
        ui.label(
            RichText::new("Connect & Gateway Overview")
                .strong()
                .size(15.0)
                .color(title_color),
        );
        ui.label("Connects directly by IP/hostname via ONC-RPC portmapper (VXI-11 + optional SICL-LAN). UPnP discovery is never required.");
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label("Saved Profile:");
            egui::ComboBox::from_id_salt("gw_profile_combo")
                .selected_text(self.config.active_profile().name.clone())
                .show_ui(ui, |ui| {
                    for (idx, p) in self.config.profiles.iter().enumerate() {
                        ui.selectable_value(&mut self.config.active_profile_idx, idx, &p.name);
                    }
                });
            if ui.button("+ New Profile").clicked() {
                let n = self.config.profiles.len() + 1;
                self.config.profiles.push(GatewayProfileConfig {
                    name: format!("Gateway Profile {n}"),
                    ..GatewayProfileConfig::default()
                });
                self.config.active_profile_idx = self.config.profiles.len() - 1;
            }
        });

        let prof = self.config.active_profile_mut();
        egui::Grid::new("gw_connect_grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Profile Name:");
                ui.text_edit_singleline(&mut prof.name);
                ui.end_row();

                ui.label("Gateway Profile:");
                egui::ComboBox::from_id_salt("gw_kind_combo")
                    .selected_text(prof.profile_kind.display_name())
                    .show_ui(ui, |ui| {
                        for kind in GatewayProfileKind::ALL {
                            ui.selectable_value(&mut prof.profile_kind, kind, kind.display_name());
                        }
                    });
                ui.end_row();

                ui.label("Gateway IP / Host:");
                ui.text_edit_singleline(&mut prof.host);
                ui.end_row();

                ui.label("GPIB Interface / Serial Port:");
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut prof.gpib_interface);
                    ui.text_edit_singleline(&mut prof.serial_interface);
                });
                ui.end_row();

                ui.label("Mode & Opt-In Layers:");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut prof.simulated, "Simulator Mode");
                    ui.checkbox(
                        &mut prof.opt_in_e5810a_extensions,
                        "Opt-In E5810A VXI-11 Ext",
                    );
                    ui.checkbox(&mut prof.opt_in_sicl_lan, "Opt-In SICL-LAN (0x0607ac)");
                });
                ui.end_row();
            });

        let active_clone = self.config.active_profile().clone();
        ui.horizontal(|ui| {
            if ui.button("Connect / Resolve Portmapper").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::Connect(active_clone));
            }
            if ui.button("Disconnect").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::Disconnect);
            }
        });

        ui.add_space(10.0);
        ui.label(
            RichText::new("Gateway Capability Provenance")
                .strong()
                .size(14.0)
                .color(title_color),
        );
        egui::Grid::new("gw_cap_grid")
            .striped(true)
            .num_columns(4)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.strong("Capability ID");
                ui.strong("Name");
                ui.strong("Provenance");
                ui.strong("Notes");
                ui.end_row();
                for cap in self.config.active_profile().profile_kind.capabilities() {
                    ui.monospace(cap.id);
                    ui.label(cap.name);
                    let col = match cap.evidence {
                        CapabilityEvidence::StandardDefined
                        | CapabilityEvidence::HardwareVerified => Color32::from_rgb(34, 197, 94),
                        CapabilityEvidence::FirmwarePresent => Color32::from_rgb(56, 189, 248),
                        CapabilityEvidence::WrapperBlocked => Color32::from_rgb(245, 158, 11),
                        CapabilityEvidence::FailedOrDegraded => Color32::from_rgb(239, 68, 68),
                        CapabilityEvidence::Unknown => Color32::GRAY,
                    };
                    ui.label(
                        RichText::new(capability_evidence_label(cap.evidence))
                            .color(col)
                            .strong(),
                    );
                    ui.label(cap.notes);
                    ui.end_row();
                }
            });
    }

    fn draw_instruments(&mut self, ui: &mut egui::Ui, title_color: Color32) {
        ui.label(
            RichText::new("Instruments & Explicit NDAC Listener Discovery")
                .strong()
                .size(15.0)
                .color(title_color),
        );
        ui.label("Discovery is strictly operator-initiated (never automatic). Bus presence (NDAC) is reported separately from optional identification using your chosen command (e.g. *IDN? or ID?).");
        ui.add_space(6.0);

        ui.horizontal_wrapped(|ui| {
            ui.label("Scan PAD:");
            ui.add(egui::DragValue::new(&mut self.scan_start_pad).range(0..=30));
            ui.label("to");
            ui.add(egui::DragValue::new(&mut self.scan_end_pad).range(0..=30));
            ui.checkbox(&mut self.scan_send_id_cmd, "Also query ID:");
            ui.add_enabled(
                self.scan_send_id_cmd,
                egui::TextEdit::singleline(&mut self.scan_id_command).desired_width(110.0),
            );
            if ui.button("Run Explicit Discovery").clicked() {
                let id_cmd = if self.scan_send_id_cmd {
                    Some(self.scan_id_command.clone())
                } else {
                    None
                };
                let _ = self.channels.tx.send(GatewayCommand::DiscoverListeners {
                    start_pad: self.scan_start_pad,
                    end_pad: self.scan_end_pad,
                    id_command: id_cmd,
                });
            }
        });

        ui.add_space(8.0);
        egui::Grid::new("gw_disc_grid")
            .striped(true)
            .num_columns(5)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.strong("Address");
                ui.strong("NDAC Present");
                ui.strong("ID Cmd Used");
                ui.strong("Reply / Error");
                ui.strong("Action");
                ui.end_row();
                let mut open_pad: Option<u8> = None;
                for dev in &self.discovered {
                    ui.monospace(dev.address.display_label());
                    ui.label(if dev.ndac_present { "YES" } else { "NO" });
                    ui.monospace(dev.id_command_used.as_deref().unwrap_or("(presence only)"));
                    let detail = dev
                        .id_reply
                        .as_deref()
                        .or(dev.error.as_deref())
                        .unwrap_or("-");
                    ui.label(detail);
                    if ui.button("Open in I/O Console").clicked() {
                        open_pad = Some(dev.address.pad);
                    }
                    ui.end_row();
                }
                if let Some(p) = open_pad {
                    self.selected_pad = p;
                    self.workspace = GatewayWorkspace::IoConsole;
                }
            });
    }

    fn draw_io_console(&mut self, ui: &mut egui::Ui, title_color: Color32) {
        ui.label(
            RichText::new("Instrument I/O Console")
                .strong()
                .size(15.0)
                .color(title_color),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("PAD:");
            ui.add(egui::DragValue::new(&mut self.selected_pad).range(0..=30));
            ui.checkbox(&mut self.selected_sad_enabled, "SAD:");
            if self.selected_sad_enabled {
                ui.add(egui::DragValue::new(&mut self.selected_sad).range(96..=126));
            }
            ui.label("Termination:");
            egui::ComboBox::from_id_salt("io_term_combo")
                .selected_text(self.io_termination.label())
                .show_ui(ui, |ui| {
                    for t in [IoTermination::Lf, IoTermination::CrLf, IoTermination::None] {
                        ui.selectable_value(&mut self.io_termination, t, t.label());
                    }
                });
            ui.label("Timeout (ms):");
            ui.add(egui::DragValue::new(&mut self.io_timeout_ms).range(200..=30000));
            ui.checkbox(&mut self.io_hex_mode, "Hex Input");
        });

        ui.horizontal(|ui| {
            ui.label("Payload:");
            ui.add(egui::TextEdit::singleline(&mut self.io_input_text).desired_width(420.0));
        });

        let addr = self.selected_address();
        let timeout_ms = self.io_timeout_ms;
        let payload_res = if self.io_hex_mode {
            parse_hex_input(&self.io_input_text)
        } else {
            Ok(self.io_input_text.as_bytes().to_vec())
        };

        ui.horizontal_wrapped(|ui| {
            if ui.button("Query").clicked() {
                match &payload_res {
                    Ok(bytes) => {
                        let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                            address: addr,
                            op: InstrumentIoOp::Query {
                                payload: bytes.clone(),
                                termination: self.io_termination,
                                max_bytes: 4096,
                            },
                            timeout_ms,
                        });
                    }
                    Err(e) => self.status_notice = e.clone(),
                }
            }
            if ui.button("Write").clicked() {
                match &payload_res {
                    Ok(bytes) => {
                        let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                            address: addr,
                            op: InstrumentIoOp::Write {
                                payload: bytes.clone(),
                                termination: self.io_termination,
                            },
                            timeout_ms,
                        });
                    }
                    Err(e) => self.status_notice = e.clone(),
                }
            }
            if ui.button("Read").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::Read { max_bytes: 4096 },
                    timeout_ms,
                });
            }
            if ui.button("Read STB").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::ReadStb,
                    timeout_ms,
                });
            }
            if ui.button("Trigger").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::Trigger,
                    timeout_ms,
                });
            }
            if ui.button("Clear").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::Clear,
                    timeout_ms,
                });
            }
            if ui.button("Local (GTL)").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::Local,
                    timeout_ms,
                });
            }
            if ui.button("Remote").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::Remote,
                    timeout_ms,
                });
            }
            if ui.button("Lock").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::Lock { exclusive: true },
                    timeout_ms,
                });
            }
            if ui.button("Unlock").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::Unlock,
                    timeout_ms,
                });
            }
            if ui.button("Attempt Abort (Honest Fallback)").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InstrumentIo {
                    address: addr,
                    op: InstrumentIoOp::AttemptAbort,
                    timeout_ms,
                });
            }
        });

        ui.add_space(8.0);
        for res in self.io_history.iter().take(12) {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(format!(
                        "[{}] {} {}",
                        res.timestamp_utc.format("%H:%M:%S"),
                        res.address.display_label(),
                        res.operation
                    ));
                    ui.label(format!("{:.1} ms", res.duration_ms));
                    if res.partial_reply {
                        ui.label(
                            RichText::new("PARTIAL REPLY PRESERVED")
                                .color(Color32::from_rgb(245, 158, 11))
                                .strong(),
                        );
                    }
                    if res.error_category != GatewayErrorCategory::None {
                        ui.label(
                            RichText::new(format!("ERR [{:?}]", res.error_category))
                                .color(Color32::from_rgb(239, 68, 68))
                                .strong(),
                        );
                    }
                });
                if !res.decoded_text.is_empty() {
                    ui.monospace(format!("Text: {}", res.decoded_text));
                }
                ui.monospace(&res.hex_dump);
                if let Some(err) = &res.error_detail {
                    ui.label(RichText::new(err).color(Color32::from_rgb(239, 68, 68)));
                }
            });
        }
    }

    fn draw_gpib_bus(&mut self, ui: &mut egui::Ui, title_color: Color32) {
        ui.label(
            RichText::new("GPIB Bus Status & VXI-11.2 Interface Operations")
                .strong()
                .size(15.0)
                .color(title_color),
        );
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.bus_use_packed_sel9,
                "Use E5810A Packed Selector 9",
            );
            if ui.button("Read Bus Status").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::ReadBusStatus {
                    use_packed_selector9: self.bus_use_packed_sel9,
                });
            }
        });

        ui.horizontal_wrapped(|ui| {
            for (name, active) in [
                ("SRQ", self.bus_status.srq),
                ("NDAC", self.bus_status.ndac),
                ("REN", self.bus_status.ren),
                ("CIC", self.bus_status.cic),
                ("TALKER", self.bus_status.talker),
                ("LISTENER", self.bus_status.listener),
            ] {
                let bg = if active {
                    Color32::from_rgb(21, 128, 61)
                } else {
                    Color32::from_rgb(51, 65, 85)
                };
                egui::Frame::NONE
                    .fill(bg)
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.label(RichText::new(name).color(Color32::WHITE).strong());
                    });
            }
            ui.label(format!(
                "Controller Addr: {} | Source: {}",
                self.bus_status
                    .controller_addr
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "?".into()),
                self.bus_status.source
            ));
        });

        ui.add_space(8.0);
        ui.label(
            RichText::new("Warning: Interface operations below have bus-wide effects across all attached GPIB instruments.")
                .color(Color32::from_rgb(245, 158, 11)),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Pulse IFC (Interface Clear)").clicked() {
                let _ = self
                    .channels
                    .tx
                    .send(GatewayCommand::InterfaceOp(GpibInterfaceOp::PulseIfc));
            }
            if ui.button("REN ON").clicked() {
                let _ = self
                    .channels
                    .tx
                    .send(GatewayCommand::InterfaceOp(GpibInterfaceOp::SetRen(true)));
            }
            if ui.button("REN OFF").clicked() {
                let _ = self
                    .channels
                    .tx
                    .send(GatewayCommand::InterfaceOp(GpibInterfaceOp::SetRen(false)));
            }
            if ui.button("ATN ON").clicked() {
                let _ = self
                    .channels
                    .tx
                    .send(GatewayCommand::InterfaceOp(GpibInterfaceOp::SetAtn(true)));
            }
            if ui.button("ATN OFF").clicked() {
                let _ = self
                    .channels
                    .tx
                    .send(GatewayCommand::InterfaceOp(GpibInterfaceOp::SetAtn(false)));
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.label("Controller Bus Addr:");
            ui.add(egui::DragValue::new(&mut self.bus_new_controller_addr).range(0..=30));
            if ui.button("Set Bus Address").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InterfaceOp(
                    GpibInterfaceOp::SetBusAddress(self.bus_new_controller_addr),
                ));
            }
            ui.separator();
            ui.label("Pass Control PAD:");
            ui.add(egui::DragValue::new(&mut self.bus_pass_control_pad).range(0..=30));
            if ui.button("Pass Control").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::InterfaceOp(
                    GpibInterfaceOp::PassControl(self.bus_pass_control_pad),
                ));
            }
            ui.separator();
            ui.label("Raw Cmd Hex:");
            ui.add(egui::TextEdit::singleline(&mut self.bus_raw_cmd_hex).desired_width(50.0));
            if ui.button("Send Command Byte").clicked() {
                if let Ok(b) = u8::from_str_radix(self.bus_raw_cmd_hex.trim(), 16) {
                    let _ = self.channels.tx.send(GatewayCommand::InterfaceOp(
                        GpibInterfaceOp::SendCommandByte(b),
                    ));
                }
            }
        });
    }

    fn draw_e5810a_advanced(&mut self, ui: &mut egui::Ui, title_color: Color32) {
        ui.label(
            RichText::new("E5810A Advanced (Opt-In VXI-11 Extensions & Isolated SICL-LAN)")
                .strong()
                .size(15.0)
                .color(title_color),
        );
        if ui.button("Refresh E5810A Introspection").clicked() {
            let _ = self
                .channels
                .tx
                .send(GatewayCommand::RefreshE5810AAdvanced {
                    address: self.selected_address(),
                });
        }
        ui.add_space(6.0);
        egui::Grid::new("e5810a_adv_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.label("Session / Interface Type:");
                ui.monospace(format!(
                    "{} / {}",
                    self.advanced.session_type, self.advanced.interface_type
                ));
                ui.end_row();
                ui.label("Logical Unit / Driver Version:");
                ui.monospace(format!(
                    "LU {:?} | {}",
                    self.advanced.logical_unit, self.advanced.driver_version
                ));
                ui.end_row();
                ui.label("Packed Bus Status (Sel 9):");
                ui.monospace(
                    self.advanced
                        .packed_bus_status
                        .map(|v| format!("0x{v:04X}"))
                        .unwrap_or_else(|| "N/A".into()),
                );
                ui.end_row();
                ui.label("SICL-LAN Parallel Poll:");
                ui.horizontal(|ui| {
                    ui.monospace(
                        self.advanced
                            .parallel_poll_byte
                            .map(|b| format!("0x{b:02X}"))
                            .unwrap_or_else(|| "N/A".into()),
                    );
                    if ui.button("Run Parallel Poll").clicked() {
                        let _ = self.channels.tx.send(GatewayCommand::RunParallelPoll);
                    }
                    if ui.button("Toggle Local Lockout").clicked() {
                        let _ = self.channels.tx.send(GatewayCommand::SetLocalLockout(
                            !self.advanced.local_lockout_active,
                        ));
                    }
                });
                ui.end_row();
                ui.label("T1 Timing (350..=2400 ns):");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.adv_t1_input_ns).range(350..=2400));
                    if ui.button("Apply T1 Delay").clicked() {
                        let _ = self.channels.tx.send(GatewayCommand::SetE5810AT1Delay {
                            requested_ns: self.adv_t1_input_ns,
                        });
                    }
                    ui.monospace(format!(
                        "Requested: {} ns | Quantized Readback: {:?} ns (code {:?})",
                        self.advanced.t1_requested_ns,
                        self.advanced.t1_readback_ns,
                        self.advanced.t1_quantized_code
                    ));
                });
                ui.end_row();
                ui.label("GPIB Buffer Size / Transfer Hint:");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.adv_buf_size_input).range(256..=65536));
                    if ui.button("Set Buffer").clicked() {
                        let _ = self
                            .channels
                            .tx
                            .send(GatewayCommand::SetE5810AGpibBufferSize {
                                bytes: self.adv_buf_size_input,
                            });
                    }
                    ui.add(egui::DragValue::new(&mut self.adv_transfer_hint_input).range(0..=15));
                    if ui.button("Set Hint").clicked() {
                        let _ = self
                            .channels
                            .tx
                            .send(GatewayCommand::SetE5810ATransferHint {
                                hint: self.adv_transfer_hint_input,
                            });
                    }
                });
                ui.end_row();
            });
        ui.label(RichText::new(&self.advanced.last_note).weak());
    }

    fn draw_serial_terminal(&mut self, ui: &mut egui::Ui, title_color: Color32) {
        ui.label(
            RichText::new("Serial Terminal (E5810A SICL-LAN RS-232 COM1 / COM1,488)")
                .strong()
                .size(15.0)
                .color(title_color),
        );
        ui.label(&self.serial.last_status_note);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Refresh Status (Non-Mutating)").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::SerialRefreshStatus);
            }
            ui.label("Baud:");
            ui.add(egui::DragValue::new(&mut self.serial.baud).range(300..=115200));
            if ui.button("Apply Serial Config").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::SerialConfigure {
                    baud: self.serial.baud,
                    parity: self.serial.parity.clone(),
                    data_bits: self.serial.data_bits,
                    stop_bits: self.serial.stop_bits,
                    flow_control: self.serial.flow_control.clone(),
                });
            }
            if ui.checkbox(&mut self.serial.rts, "RTS").changed()
                || ui.checkbox(&mut self.serial.dtr, "DTR").changed()
            {
                let _ = self.channels.tx.send(GatewayCommand::SerialSetModem {
                    rts: self.serial.rts,
                    dtr: self.serial.dtr,
                });
            }
            if ui.button("Send BREAK").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::SerialSendBreak);
            }
        });
        ui.label(format!(
            "Modem Inputs: DCD={} DSR={} CTS={} RI={}",
            self.serial.dcd, self.serial.dsr, self.serial.cts, self.serial.ri
        ));
        ui.horizontal(|ui| {
            ui.label("TX:");
            ui.add(egui::TextEdit::singleline(&mut self.serial_tx_input).desired_width(360.0));
            ui.checkbox(&mut self.serial_read_after_tx, "Read Reply");
            if ui.button("Send").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::SerialWriteRead {
                    payload: self.serial_tx_input.as_bytes().to_vec(),
                    read_reply: self.serial_read_after_tx,
                });
            }
        });
        ui.separator();
        for line in self.serial.rx_log.iter().rev().take(20) {
            ui.monospace(line);
        }
    }

    fn draw_health_config(&mut self, ui: &mut egui::Ui, title_color: Color32) {
        ui.label(
            RichText::new("Gateway Health & Configuration (Non-Mutating HTTP/XML)")
                .strong()
                .size(15.0)
                .color(title_color),
        );
        ui.horizontal(|ui| {
            if ui.button("Poll Health Now (Read-Only)").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::PollHealth);
            }
            ui.checkbox(&mut self.auto_poll_health, "Auto-Poll");
            if ui.button("Fetch Running Config").clicked() {
                let _ = self.channels.tx.send(GatewayCommand::FetchRunningConfig);
            }
        });

        if let Some(h) = &self.last_health {
            ui.label(format!(
                "Model: {} | FW: {} | Temp: {:?} C | Uptime: {} | LAN: {}",
                h.model, h.firmware_revision, h.temperature_c, h.uptime_text, h.lan_speed
            ));
            ui.label(RichText::new(h.upnp_guidance()).color(Color32::from_rgb(56, 189, 248)));
        }

        if !self.health_history.is_empty() {
            ui.label(
                RichText::new("Gateway Temperature & Collection Gap Timeline")
                    .strong()
                    .color(title_color),
            );
            let pts: Vec<[f64; 2]> = self
                .health_history
                .iter()
                .filter_map(|s| s.temperature_c.map(|t| [s.elapsed_s, t]))
                .collect();
            let gap_pts: Vec<[f64; 2]> = self
                .health_history
                .iter()
                .filter(|s| s.gap_before)
                .filter_map(|s| s.temperature_c.map(|t| [s.elapsed_s, t]))
                .collect();
            let gw_h =
                crate::theme::resizable_chart_height(ui, "gateway_health_h", 170.0, 110.0, 600.0);
            Plot::new("gateway_health_plot")
                .height(gw_h)
                .x_axis_label("Elapsed Time [s]")
                .y_axis_label("Temperature [°C]")
                .show(ui, |plot_ui| {
                    crate::theme::apply_standalone_axis_locks(plot_ui, "gateway_health_plot");
                    plot_ui.line(Line::new(PlotPoints::from(pts)).name("Temperature (C)"));
                    if !gap_pts.is_empty() {
                        plot_ui.points(
                            Points::new(PlotPoints::from(gap_pts))
                                .name("Collection Gap")
                                .radius(5.0_f32)
                                .color(Color32::from_rgb(239, 68, 68)),
                        );
                    }
                });
            let gw_pal = crate::theme::Palette::for_mode(if ui.visuals().dark_mode {
                crate::theme::ThemeMode::Dark
            } else {
                crate::theme::ThemeMode::Light
            });
            crate::theme::resizable_chart_handle(
                ui,
                "gateway_health_h",
                170.0,
                110.0,
                600.0,
                &gw_pal,
            );
        }

        ui.separator();
        ui.label(
            RichText::new("Proposed Configuration & Diff (Complete Form Submission)")
                .strong()
                .color(title_color),
        );
        egui::Grid::new("gw_cfg_edit_grid")
            .num_columns(4)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.label("Hostname:");
                ui.text_edit_singleline(&mut self.proposed_lan_config.host_name);
                ui.label("IP Address:");
                ui.text_edit_singleline(&mut self.proposed_lan_config.ip_address);
                ui.end_row();
                ui.label("GPIB Name:");
                ui.text_edit_singleline(&mut self.proposed_lan_config.gpib_name);
                ui.label("GPIB Addr:");
                ui.add(egui::DragValue::new(&mut self.proposed_lan_config.gpib_addr).range(0..=30));
                ui.end_row();
                ui.label("UPnP Enabled:");
                ui.checkbox(&mut self.proposed_lan_config.upnp_enabled, "Enable UPnP");
                ui.label("Description:");
                ui.text_edit_singleline(&mut self.proposed_lan_config.description);
                ui.end_row();
            });

        let diffs = self.current_lan_config.diff(&self.proposed_lan_config);
        if diffs.is_empty() {
            ui.label("No pending configuration differences.");
        } else {
            egui::Grid::new("gw_cfg_diff_grid")
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    ui.strong("Field");
                    ui.strong("Current");
                    ui.strong("Proposed");
                    ui.strong("Persistence");
                    ui.end_row();
                    for d in &diffs {
                        ui.label(d.field_name);
                        ui.monospace(&d.current);
                        ui.monospace(&d.proposed);
                        ui.label(format!("{:?}", d.persistence));
                        ui.end_row();
                    }
                });
        }
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.confirm_save_reboot,
                "Confirm explicit Save / Reboot to /html/config_lan.html",
            );
            if ui
                .add_enabled(self.confirm_save_reboot, egui::Button::new("Save & Reboot"))
                .clicked()
            {
                let _ = self.channels.tx.send(GatewayCommand::ApplyLanConfig {
                    config: self.proposed_lan_config.clone(),
                    action: E5810AConfigAction::SaveAndReboot,
                    confirmed: true,
                });
            }
        });
        if let Some(msg) = &self.config_apply_banner {
            ui.label(msg);
        }
    }

    fn draw_records_diagnostics(&mut self, ui: &mut egui::Ui, title_color: Color32) {
        ui.label(
            RichText::new("Records & Diagnostics Journal")
                .strong()
                .size(15.0)
                .color(title_color),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Filter:");
            ui.text_edit_singleline(&mut self.journal_filter);
            ui.checkbox(&mut self.export_redact_identity, "Redact Gateway Identity");
            if ui.button("Export JSON").clicked() {
                let entries: Vec<_> = self.journal.iter().cloned().collect();
                match export_journal_json(
                    &entries,
                    &self.overview.host,
                    self.export_redact_identity,
                ) {
                    Ok(json) => {
                        let p = pandora_transport::resolve_app_path(std::path::Path::new(
                            "Pandora-Gateway-journal.json",
                        ));
                        self.export_status = Some(match std::fs::write(&p, json) {
                            Ok(()) => format!("Exported JSON to {}", p.display()),
                            Err(e) => format!("Export error: {e}"),
                        });
                    }
                    Err(e) => self.export_status = Some(e),
                }
            }
            if ui.button("Export CSV").clicked() {
                let entries: Vec<_> = self.journal.iter().cloned().collect();
                let csv =
                    export_journal_csv(&entries, &self.overview.host, self.export_redact_identity);
                let p = pandora_transport::resolve_app_path(std::path::Path::new(
                    "Pandora-Gateway-journal.csv",
                ));
                self.export_status = Some(match std::fs::write(&p, csv) {
                    Ok(()) => format!("Exported CSV to {}", p.display()),
                    Err(e) => format!("Export error: {e}"),
                });
            }
            if ui.button("Export Report (.md)").clicked() {
                let entries: Vec<_> = self.journal.iter().cloned().collect();
                let md = export_workbench_report_md(
                    &self.overview,
                    self.last_health.as_ref(),
                    self.config.active_profile().profile_kind.capabilities(),
                    &entries,
                    self.export_redact_identity,
                );
                let p = pandora_transport::resolve_app_path(std::path::Path::new(
                    "Pandora-Gateway-report.md",
                ));
                self.export_status = Some(match std::fs::write(&p, md) {
                    Ok(()) => format!("Exported report to {}", p.display()),
                    Err(e) => format!("Export error: {e}"),
                });
            }
        });
        if let Some(msg) = &self.export_status {
            ui.label(msg);
        }

        let needle = self.journal_filter.to_ascii_lowercase();
        egui::Grid::new("gw_journal_grid")
            .striped(true)
            .num_columns(5)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                ui.strong("#");
                ui.strong("UTC");
                ui.strong("Category");
                ui.strong("Target");
                ui.strong("Summary");
                ui.end_row();
                for e in self.journal.iter().rev().take(100) {
                    if !needle.is_empty()
                        && !e.summary.to_ascii_lowercase().contains(&needle)
                        && !e.category.to_ascii_lowercase().contains(&needle)
                    {
                        continue;
                    }
                    ui.monospace(e.seq.to_string());
                    ui.monospace(e.timestamp_utc.format("%H:%M:%S").to_string());
                    ui.label(&e.category);
                    ui.monospace(&e.target);
                    ui.label(&e.summary);
                    ui.end_row();
                }
            });
    }
}

impl eframe::App for GatewayWorkbenchApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.render_ui(ctx);
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

/// Runs headless UI + simulator smoke verification for `Pandora-Gateway --smoke`.
pub fn run_gateway_smoke() {
    let ctx = egui::Context::default();
    theme::apply_theme(&ctx, ThemeMode::Dark, 1.0);
    let mut app = GatewayWorkbenchApp::new_headless(GatewayWorkbenchConfig::default());
    let _ = app.channels.tx.send(GatewayCommand::DiscoverListeners {
        start_pad: 0,
        end_pad: 30,
        id_command: Some("*IDN?".to_string()),
    });
    let _ = app.channels.tx.send(GatewayCommand::InstrumentIo {
        address: GpibAddress { pad: 5, sad: None },
        op: InstrumentIoOp::Query {
            payload: b"*IDN?".to_vec(),
            termination: IoTermination::Lf,
            max_bytes: 1024,
        },
        timeout_ms: 1000,
    });
    std::thread::sleep(Duration::from_millis(120));
    app.drain_events();

    for ws in GatewayWorkspace::ALL {
        app.workspace = ws;
        let _ = ctx.run(egui::RawInput::default(), |c| {
            app.render_ui(c);
        });
    }
    let _ = app.channels.tx.send(GatewayCommand::Shutdown);
    assert!(
        app.overview.connected && app.overview.simulated,
        "Gateway smoke test failed to connect simulator"
    );
    println!(
        "{GATEWAY_BIN_NAME} {APP_VERSION_TAG} --smoke OK ({} workspaces verified, {} journal entries)",
        GatewayWorkspace::ALL.len(),
        app.journal.len()
    );
}
