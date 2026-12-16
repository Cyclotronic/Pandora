//! Dedicated **Web Console & OS Service Manager** tab (`57xxCal` & `3458aStudy`).
//! Provides:
//! 1. Clickable live HTTP URLs (`http://127.0.0.1:6380` + auto-detected LAN IPv4 URL when bound to `0.0.0.0`),
//! 2. Intuitive Localhost vs All IPs (`0.0.0.0`) vs Custom Interface IP + Port (`6380` default) controls,
//! 3. Salted SHA-256 Control PIN management (`901` default, with `0901` also accepted),
//! 4. Native **Windows Service (`SCM`)** and **Linux `systemd` Service** installation, start/stop/restart/status
//!    controls, and 1-click `.service` / `.ps1` configuration generation.

use crate::app::Cal5700App;
use crate::service_manager::{
    control_os_service, generate_macos_launchd_plist, generate_systemd_unit,
    generate_windows_service_ps1, install_os_service, query_os_service_status,
    write_macos_launchd_plist_file, write_systemd_unit_file, write_windows_ps1_file,
    OsServiceAction, OsServiceAsyncResult, OsServiceState, ServiceInstallSpec,
};
use crate::theme::{card_frame, draw_pill, Palette};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use pandora_core::{LogLevel, DEFAULT_WEB_PIN, DEFAULT_WEB_PORT};
use std::path::PathBuf;

pub struct ServicePanel;

impl ServicePanel {
    pub fn build_service_spec(app: &Cal5700App) -> ServiceInstallSpec {
        let exe_path = std::env::current_exe().unwrap_or_else(|_| {
            if cfg!(windows) {
                PathBuf::from(format!("{}.exe", app.flavor.bin_name()))
            } else {
                PathBuf::from(format!("/usr/local/bin/{}", app.flavor.bin_name()))
            }
        });
        let wd = if app.service_working_dir_text.trim().is_empty() {
            exe_path
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        } else {
            PathBuf::from(app.service_working_dir_text.trim())
        };
        let cfg = if app.service_config_path_text.trim().is_empty() {
            app.profiles_path
                .clone()
                .unwrap_or_else(|| wd.join(app.flavor.default_store_filename()))
        } else {
            PathBuf::from(app.service_config_path_text.trim())
        };
        ServiceInstallSpec {
            flavor: app.flavor,
            exe_path,
            working_dir: wd,
            config_path: cfg,
            web_bind: app.service_web_bind_text.trim().to_string(),
            auto_start_on_boot: app.service_auto_start_boot,
            linux_user_mode: app.service_linux_user_mode,
            linux_run_as_user: app.service_linux_user_text.trim().to_string(),
        }
    }

    pub fn refresh_service_status_async(app: &mut Cal5700App, ctx: &egui::Context) {
        Self::run_service_action_async(app, ctx, OsServiceAction::QueryStatus);
    }

    pub fn run_service_action_async(
        app: &mut Cal5700App,
        ctx: &egui::Context,
        action: OsServiceAction,
    ) {
        if app.service_op_in_flight {
            return;
        }
        let spec = Self::build_service_spec(app);
        match action {
            OsServiceAction::Install => {
                let _ = app.export_config_bundle(&spec.config_path);
            }
            OsServiceAction::Start
                if app.web_running_bind().as_deref() == Some(app.service_web_bind_text.trim()) =>
            {
                app.stop_web_server();
            }
            _ => {}
        }

        let allow_elevate = app.service_allow_uac_elevation;
        let prev_state = app.service_cached_state.clone();
        app.service_op_in_flight = true;
        if matches!(action, OsServiceAction::QueryStatus) {
            app.service_cached_state = OsServiceState::Checking;
        }
        app.service_status_message = action.progress_label().to_string();

        let (tx, rx) = std::sync::mpsc::channel();
        app.service_op_rx = Some(rx);
        let ctx_clone = ctx.clone();

        std::thread::Builder::new()
            .name("os-service-worker".into())
            .spawn(move || {
                let result = match action {
                    OsServiceAction::QueryStatus => {
                        let (state, message) = query_os_service_status(&spec);
                        OsServiceAsyncResult {
                            state,
                            message,
                            log_entry: None,
                        }
                    }
                    OsServiceAction::Install => match install_os_service(&spec, allow_elevate) {
                        Ok(msg) => {
                            let (state, _) = query_os_service_status(&spec);
                            OsServiceAsyncResult {
                                state,
                                message: msg.clone(),
                                log_entry: Some((LogLevel::Success, msg)),
                            }
                        }
                        Err(err) => OsServiceAsyncResult {
                            state: prev_state,
                            message: err.clone(),
                            log_entry: Some((LogLevel::Error, err)),
                        },
                    },
                    OsServiceAction::Start
                    | OsServiceAction::Stop
                    | OsServiceAction::Restart
                    | OsServiceAction::Uninstall => {
                        let verb = action.control_verb().unwrap_or("status");
                        match control_os_service(&spec, verb, allow_elevate) {
                            Ok(msg) => {
                                let (state, status_msg) = query_os_service_status(&spec);
                                let lvl = if matches!(action, OsServiceAction::Start) {
                                    LogLevel::Success
                                } else {
                                    LogLevel::Info
                                };
                                let final_msg = if matches!(action, OsServiceAction::Uninstall) {
                                    msg.clone()
                                } else {
                                    status_msg
                                };
                                OsServiceAsyncResult {
                                    state,
                                    message: final_msg,
                                    log_entry: Some((lvl, msg)),
                                }
                            }
                            Err(err) => OsServiceAsyncResult {
                                state: prev_state,
                                message: err.clone(),
                                log_entry: Some((LogLevel::Error, err)),
                            },
                        }
                    }
                };
                let _ = tx.send(result);
                ctx_clone.request_repaint();
            })
            .ok();
    }

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        if !app.service_status_queried_once {
            app.service_status_queried_once = true;
            if app.screenshot_tour.is_none() {
                Self::refresh_service_status_async(app, ui.ctx());
            }
        }

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.heading(format!(
                            "{} — Web Access & Background OS Service",
                            app.flavor.bin_name()
                        ));
                        ui.label(
                            RichText::new(
                                "Configure the embedded HTTP/JSON web interface (default port 6380, PIN 901) and manage Windows Service, macOS LaunchAgent, or Linux systemd installation.",
                            )
                            .color(pal.text_secondary),
                        );
                    });
                });

                ui.add_space(10.0);
                Self::show_web_access_card(app, ui, pal);
                ui.add_space(12.0);
                Self::show_os_service_card(app, ui, pal);
            });
    }

    fn show_web_access_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            let running_bind = app.web_running_bind();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("1. Embedded Web Console & Network Binding")
                        .size(16.5)
                        .strong(),
                );
                if let Some(ref b) = running_bind {
                    draw_pill(ui, &format!("LISTENING ON {b}"), Color32::WHITE, pal.good);
                } else {
                    draw_pill(
                        ui,
                        "WEB SERVER STOPPED",
                        pal.text_secondary,
                        pal.card_alt_bg,
                    );
                }
            });

            ui.add_space(6.0);

            // Prominent Clickable Live URL Banner
            let (cfg_host, cfg_port) = app.web_security.host_and_port();
            let active_local_url = app.clickable_local_web_url();
            let active_lan_url = app.clickable_lan_web_url();

            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(
                    1.2_f32,
                    if running_bind.is_some() {
                        pal.good
                    } else {
                        pal.border
                    },
                ))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Web Console URL:").strong());
                        if ui
                            .link(
                                RichText::new(format!("{active_local_url} ↗"))
                                    .monospace()
                                    .size(14.5)
                                    .strong()
                                    .color(pal.accent_fg()),
                            )
                            .on_hover_text("Click to open the Web Console in your default browser")
                            .clicked()
                        {
                            if app.web_running_bind().is_none() {
                                app.start_or_restart_web_server();
                            }
                            let url = app.clickable_local_web_url();
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
                        }
                        if ui.small_button("Copy URL").clicked() {
                            ui.ctx().copy_text(active_local_url.clone());
                            app.config_status_banner =
                                Some(format!("Copied {active_local_url} to clipboard."));
                        }

                        if let Some(ref lan_u) = active_lan_url {
                            ui.separator();
                            ui.label(RichText::new("LAN URL:").strong());
                            if ui
                                .link(
                                    RichText::new(format!("{lan_u} ↗"))
                                        .monospace()
                                        .size(14.0)
                                        .strong()
                                        .color(pal.good),
                                )
                                .on_hover_text("Reachable from other devices on your network")
                                .clicked()
                            {
                                if app.web_running_bind().is_none() {
                                    app.start_or_restart_web_server();
                                }
                                ui.ctx().open_url(egui::OpenUrl::new_tab(lan_u));
                            }
                            if ui.small_button("Copy LAN URL").clicked() {
                                ui.ctx().copy_text(lan_u.clone());
                                app.config_status_banner =
                                    Some(format!("Copied {lan_u} to clipboard."));
                            }
                        }

                        ui.separator();
                        let help_url = format!("{active_local_url}/help");
                        if ui
                            .link(
                                RichText::new("Printable Help (/help) ↗")
                                    .monospace()
                                    .size(12.6),
                            )
                            .clicked()
                        {
                            if app.web_running_bind().is_none() {
                                app.start_or_restart_web_server();
                            }
                            let u = format!("{}/help", app.clickable_local_web_url());
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&u));
                        }
                        let _ = help_url;
                    });
                });

            ui.add_space(8.0);

            // Interface Binding Mode (Localhost vs All IPs vs Custom IP) + Port
            let mut mode_idx = if app.web_security.is_localhost() {
                0usize
            } else if app.web_security.is_all_interfaces() {
                1usize
            } else {
                2usize
            };
            let mut port_val = cfg_port;
            let mut custom_ip = if mode_idx == 2 {
                cfg_host.clone()
            } else {
                app.detected_lan_ip
                    .clone()
                    .unwrap_or_else(|| "192.0.2.100".to_string())
            };
            let mut addr_changed = false;

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Listen Interfaces:").strong());
                if ui
                    .selectable_label(mode_idx == 0, "Localhost Only (127.0.0.1)")
                    .on_hover_text("Accepts browser connections from this machine only")
                    .clicked()
                {
                    mode_idx = 0;
                    addr_changed = true;
                }
                if ui
                    .selectable_label(mode_idx == 1, "All IPs / Interfaces (0.0.0.0)")
                    .on_hover_text(
                        "Accepts browser connections on localhost and all LAN/Wi-Fi interfaces",
                    )
                    .clicked()
                {
                    mode_idx = 1;
                    addr_changed = true;
                }
                if ui
                    .selectable_label(mode_idx == 2, "Specific Interface IP")
                    .on_hover_text("Bind to one specific network adapter IPv4 address")
                    .clicked()
                {
                    mode_idx = 2;
                    addr_changed = true;
                }

                if mode_idx == 2
                    && ui
                        .add(
                            egui::TextEdit::singleline(&mut custom_ip)
                                .hint_text("192.0.2.50")
                                .desired_width(135.0),
                        )
                        .changed()
                {
                    addr_changed = true;
                }

                ui.separator();
                ui.label(RichText::new("TCP Port:").strong());
                if ui
                    .add(egui::DragValue::new(&mut port_val).range(1..=65535))
                    .changed()
                {
                    addr_changed = true;
                }
                if port_val != DEFAULT_WEB_PORT
                    && ui
                        .small_button(format!("Default ({DEFAULT_WEB_PORT})"))
                        .clicked()
                {
                    port_val = DEFAULT_WEB_PORT;
                    addr_changed = true;
                }
            });

            if addr_changed {
                let new_host = match mode_idx {
                    0 => "127.0.0.1",
                    1 => "0.0.0.0",
                    _ => custom_ip.trim(),
                };
                app.web_security.set_host_and_port(new_host, port_val);
                app.service_web_bind_text = app.web_security.bind_addr.clone();
            }

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(
                        &mut app.web_security.enabled,
                        "Auto-Start Web Server on Launch",
                    )
                    .changed()
                {
                    app.persist_local_state();
                }

                let apply_lbl = if running_bind.is_some() {
                    "Apply & Restart Web Server"
                } else {
                    "Start Web Server Now"
                };
                let start_btn =
                    egui::Button::new(RichText::new(apply_lbl).strong().color(Color32::WHITE))
                        .fill(pal.good);
                if ui.add(start_btn).clicked() {
                    app.web_security.enabled = true;
                    app.start_or_restart_web_server();
                    app.persist_local_state();
                }

                if running_bind.is_some() {
                    let stop_btn = egui::Button::new(
                        RichText::new("Stop Web Server")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.fail);
                    if ui.add(stop_btn).clicked() {
                        app.web_security.enabled = false;
                        app.stop_web_server();
                        app.persist_local_state();
                    }
                }

                if let Some(ref err) = app.web_last_error {
                    ui.label(RichText::new(err).color(pal.bad).size(12.2));
                }
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            // Control Unlock PIN Row (`901` default)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Web Control Unlock PIN:").strong());
                if app.web_security.is_using_default_pin() {
                    draw_pill(
                        ui,
                        &format!("DEFAULT PIN: {DEFAULT_WEB_PIN} (or 0901)"),
                        Color32::WHITE,
                        pal.pass,
                    );
                } else if app.web_security.has_pin() {
                    draw_pill(ui, "CUSTOM PIN (SHA-256)", Color32::WHITE, pal.good);
                } else {
                    draw_pill(
                        ui,
                        "NO PIN (OPEN CONTROL)",
                        Color32::from_rgb(20, 20, 20),
                        pal.weak,
                    );
                }

                ui.add(
                    egui::TextEdit::singleline(&mut app.config_new_pin_input)
                        .password(!app.config_reveal_pin_input)
                        .hint_text("New PIN (e.g. 901)...")
                        .desired_width(145.0),
                );
                ui.checkbox(&mut app.config_reveal_pin_input, "Show");

                let can_set_pin = !app.config_new_pin_input.trim().is_empty();
                if ui
                    .add_enabled(can_set_pin, egui::Button::new("Set PIN"))
                    .clicked()
                {
                    let p = app.config_new_pin_input.trim().to_string();
                    app.web_security.set_pin(&p);
                    app.config_new_pin_input.clear();
                    app.sync_shared_web_security();
                    app.persist_local_state();
                    app.config_status_banner =
                        Some("Updated salted SHA-256 Web Control PIN.".into());
                }
                if !app.web_security.is_using_default_pin()
                    && ui
                        .button(format!("Reset to Default ({DEFAULT_WEB_PIN})"))
                        .clicked()
                {
                    app.web_security.reset_default_pin();
                    app.sync_shared_web_security();
                    app.persist_local_state();
                    app.config_status_banner = Some(format!(
                        "Reset Web Control PIN to default ({DEFAULT_WEB_PIN})."
                    ));
                }
                if app.web_security.has_pin() && ui.button("Disable PIN").clicked() {
                    app.web_security.clear_pin();
                    app.sync_shared_web_security();
                    app.persist_local_state();
                    app.config_status_banner =
                        Some("Disabled Web Control PIN (browser control unlocked).".into());
                }
            });

            if let Some(ref banner) = app.config_status_banner {
                ui.add_space(4.0);
                ui.label(RichText::new(banner).color(pal.good).size(12.2).strong());
            }
        });
    }

    fn show_os_service_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            let (st_fg, st_bg) = match app.service_cached_state {
                OsServiceState::Checking => (Color32::WHITE, pal.accent),
                OsServiceState::Running => (Color32::WHITE, pal.good),
                OsServiceState::Stopped => (Color32::from_rgb(20, 20, 20), pal.weak),
                OsServiceState::NotInstalled => (pal.text_secondary, pal.card_alt_bg),
                OsServiceState::Unknown(_) => (Color32::WHITE, pal.fail),
            };

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("2. Background OS Service Manager (Windows Service & Linux systemd)")
                        .size(16.5)
                        .strong(),
                );
                let badge = if app.service_op_in_flight {
                    "CHECKING..."
                } else {
                    app.service_cached_state.badge_text()
                };
                draw_pill(ui, badge, st_fg, st_bg);
                if ui
                    .add_enabled(!app.service_op_in_flight, egui::Button::new("Refresh Status").small())
                    .clicked()
                {
                    Self::refresh_service_status_async(app, ui.ctx());
                }
                ui.label(
                    RichText::new(&app.service_status_message)
                        .size(12.2)
                        .color(pal.text_secondary),
                );
            });

            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Runs this binary in headless background service mode (--run-service on Windows SCM, --headless on macOS launchd and Linux systemd), serving the Web UI and executing scheduled 3458A stability / GPIB tasks across reboots.",
                )
                .size(12.2)
                .color(pal.text_muted),
            );

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Service Web Bind:").strong());
                ui.add(
                    egui::TextEdit::singleline(&mut app.service_web_bind_text)
                        .desired_width(145.0),
                );
                if ui
                    .small_button(format!("All IPs (0.0.0.0:{DEFAULT_WEB_PORT})"))
                    .clicked()
                {
                    app.service_web_bind_text = format!("0.0.0.0:{DEFAULT_WEB_PORT}");
                }
                if ui
                    .small_button(format!("Localhost (127.0.0.1:{DEFAULT_WEB_PORT})"))
                    .clicked()
                {
                    app.service_web_bind_text = format!("127.0.0.1:{DEFAULT_WEB_PORT}");
                }
                ui.separator();
                ui.checkbox(&mut app.service_auto_start_boot, "Start Automatically on OS Boot");
                if cfg!(windows) {
                    ui.checkbox(
                        &mut app.service_allow_uac_elevation,
                        "Prompt for Administrator (UAC) if Needed",
                    );
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Working Dir:");
                ui.add(
                    egui::TextEdit::singleline(&mut app.service_working_dir_text)
                        .desired_width(240.0),
                );
                ui.label("Config JSON:");
                ui.add(
                    egui::TextEdit::singleline(&mut app.service_config_path_text)
                        .desired_width(280.0),
                );
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Linux systemd Target:").strong());
                ui.selectable_value(
                    &mut app.service_linux_user_mode,
                    true,
                    "User Service (~/.config/systemd/user, no root)",
                );
                ui.selectable_value(
                    &mut app.service_linux_user_mode,
                    false,
                    "System Service (/etc/systemd/system)",
                );
                if !app.service_linux_user_mode {
                    ui.label("Run As User:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.service_linux_user_text)
                            .desired_width(110.0),
                    );
                }
            });

            ui.add_space(8.0);
            // Primary Service Control Action Buttons (explicit state-driven enablement & symmetric remove)
            let busy = app.service_op_in_flight;
            let is_installed = matches!(
                app.service_cached_state,
                OsServiceState::Running | OsServiceState::Stopped
            );
            let is_running = matches!(app.service_cached_state, OsServiceState::Running);
            ui.horizontal_wrapped(|ui| {
                let inst_lbl = if is_installed {
                    if cfg!(windows) {
                        "Update Registered Windows Service"
                    } else if cfg!(target_os = "macos") {
                        "Update macOS LaunchAgent"
                    } else {
                        "Update systemd Service"
                    }
                } else if cfg!(windows) {
                    "Install Windows Service"
                } else if cfg!(target_os = "macos") {
                    "Install & Load macOS LaunchAgent"
                } else {
                    "Install & Enable systemd Service"
                };
                let inst_btn =
                    egui::Button::new(RichText::new(inst_lbl).strong().color(Color32::WHITE))
                        .fill(pal.accent);
                if ui.add_enabled(!busy, inst_btn).clicked() {
                    Self::run_service_action_async(app, ui.ctx(), OsServiceAction::Install);
                }

                let start_svc_btn = egui::Button::new(
                    RichText::new("Start Service").strong().color(Color32::WHITE),
                )
                .fill(pal.good);
                if ui
                    .add_enabled(!busy && is_installed && !is_running, start_svc_btn)
                    .on_disabled_hover_text(if busy {
                        "OS service operation in progress..."
                    } else if !is_installed {
                        "Service is not installed yet"
                    } else {
                        "Service is already running"
                    })
                    .clicked()
                {
                    Self::run_service_action_async(app, ui.ctx(), OsServiceAction::Start);
                }

                if ui
                    .add_enabled(
                        !busy && is_installed,
                        egui::Button::new(RichText::new("Stop Service").strong()),
                    )
                    .on_disabled_hover_text(if busy {
                        "OS service operation in progress..."
                    } else {
                        "Service is not installed"
                    })
                    .clicked()
                {
                    Self::run_service_action_async(app, ui.ctx(), OsServiceAction::Stop);
                }

                if ui
                    .add_enabled(!busy && is_installed, egui::Button::new("Restart Service"))
                    .on_disabled_hover_text(if busy {
                        "OS service operation in progress..."
                    } else {
                        "Service is not installed"
                    })
                    .clicked()
                {
                    Self::run_service_action_async(app, ui.ctx(), OsServiceAction::Restart);
                }

                let uninst_btn = egui::Button::new(
                    RichText::new("Stop & Remove Service (Uninstall)")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.fail);
                if ui
                    .add_enabled(!busy && is_installed, uninst_btn)
                    .on_hover_text("Stops the background service and completely removes its OS service registration")
                    .on_disabled_hover_text(if busy {
                        "OS service operation in progress..."
                    } else {
                        "No background service is currently installed"
                    })
                    .clicked()
                {
                    Self::run_service_action_async(app, ui.ctx(), OsServiceAction::Uninstall);
                }
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            // Exportable systemd .service, Windows .ps1 & macOS .plist Preview + Save
            let spec = Self::build_service_spec(app);
            let unit_filename = spec.systemd_unit_filename();
            let ps1_filename = format!("{}.ps1", spec.windows_service_name());
            let plist_filename = spec.launchd_plist_filename();

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Service Definition Files:").strong());
                ui.selectable_value(
                    &mut app.service_preview_tab,
                    0,
                    format!("Linux systemd ({unit_filename})"),
                );
                ui.selectable_value(
                    &mut app.service_preview_tab,
                    1,
                    format!("Windows Service ({ps1_filename})"),
                );
                ui.selectable_value(
                    &mut app.service_preview_tab,
                    2,
                    format!("macOS LaunchAgent ({plist_filename})"),
                );

                if ui
                    .button(format!("Save {unit_filename} to Working Dir"))
                    .clicked()
                {
                    let out_path = spec.working_dir.join(unit_filename);
                    match write_systemd_unit_file(&spec, &out_path) {
                        Ok(p) => {
                            let m = format!("Wrote systemd unit file -> {}", p.display());
                            app.push_log(LogLevel::Success, m.clone());
                            app.service_status_message = m;
                        }
                        Err(e) => app.service_status_message = e,
                    }
                }
                if ui
                    .button(format!("Save {ps1_filename} to Working Dir"))
                    .clicked()
                {
                    let out_path = spec.working_dir.join(&ps1_filename);
                    match write_windows_ps1_file(&spec, &out_path) {
                        Ok(p) => {
                            let m = format!("Wrote Windows Service script -> {}", p.display());
                            app.push_log(LogLevel::Success, m.clone());
                            app.service_status_message = m;
                        }
                        Err(e) => app.service_status_message = e,
                    }
                }
                if ui
                    .button(format!("Save {plist_filename} to Working Dir"))
                    .clicked()
                {
                    let out_path = spec.working_dir.join(plist_filename);
                    match write_macos_launchd_plist_file(&spec, &out_path) {
                        Ok(p) => {
                            let m = format!("Wrote macOS LaunchAgent plist -> {}", p.display());
                            app.push_log(LogLevel::Success, m.clone());
                            app.service_status_message = m;
                        }
                        Err(e) => app.service_status_message = e,
                    }
                }
            });

            let preview_text = match app.service_preview_tab {
                0 => generate_systemd_unit(&spec),
                1 => generate_windows_service_ps1(&spec),
                _ => generate_macos_launchd_plist(&spec),
            };

            ui.add_space(4.0);
            Frame::NONE
                .fill(pal.readout_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(match app.service_preview_tab {
                                0 => format!(
                                    "Generated {} (ready for /etc/systemd/system/ or ~/.config/systemd/user/)",
                                    unit_filename
                                ),
                                1 => format!("Generated {} (Administrator PowerShell helper)", ps1_filename),
                                _ => format!(
                                    "Generated {} (ready for ~/Library/LaunchAgents/)",
                                    plist_filename
                                ),
                            })
                            .size(12.0)
                            .color(Color32::from_rgb(148, 163, 184)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Copy Script").clicked() {
                                ui.ctx().copy_text(preview_text.clone());
                                app.service_status_message =
                                    "Copied service configuration to clipboard.".into();
                            }
                        });
                    });
                    ui.add_space(3.0);
                    let mut ro = preview_text;
                    ui.add(
                        egui::TextEdit::multiline(&mut ro)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(9)
                            .interactive(false),
                    );
                });
        });
    }
}
