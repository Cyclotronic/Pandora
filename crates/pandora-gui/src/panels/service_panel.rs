//! Compact **Web Console & OS Service Manager** helpers rendered inside `OptionsDrawerPanel`.
//! Provides:
//! 1. Localhost vs All IPs (`0.0.0.0`) vs Custom Interface IP + Port (`6380` default) controls,
//! 2. Salted SHA-256 Control PIN management (`901` default, with `0901` also accepted),
//! 3. Native **Windows Service (`SCM`)**, **macOS LaunchAgent**, and **Linux `systemd` Service**
//!    background operations and 1-click `.service` / `.ps1` / `.plist` configuration export.

use crate::app::Cal5700App;
use crate::service_manager::{
    control_os_service, generate_macos_launchd_plist, generate_systemd_unit,
    generate_windows_service_ps1, install_os_service, query_os_service_status,
    write_macos_launchd_plist_file, write_systemd_unit_file, write_windows_ps1_file,
    OsServiceAction, OsServiceAsyncResult, OsServiceState, ServiceInstallSpec,
};
use crate::theme::{draw_pill, Palette};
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

    /// Compact network interface binding, TCP port, and Control Unlock PIN controls
    /// rendered inside the Global Options drawer's collapsible Advanced section.
    pub fn show_advanced_network_and_pin(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let running_bind = app.web_running_bind();
        let (cfg_host, cfg_port) = app.web_security.host_and_port();

        let mut mode_idx = if app.web_security.is_localhost() {
            0usize
        } else if app.web_security.is_all_interfaces() {
            1usize
        } else {
            2usize
        };
        let mut port_val = cfg_port;
        let mut custom_ip = if mode_idx == 2 {
            cfg_host
        } else {
            app.detected_lan_ip
                .clone()
                .unwrap_or_else(|| "192.0.2.100".to_string())
        };
        let mut addr_changed = false;

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Listen:").strong());
            if ui
                .selectable_label(mode_idx == 0, "Localhost (127.0.0.1)")
                .clicked()
            {
                mode_idx = 0;
                addr_changed = true;
            }
            if ui
                .selectable_label(mode_idx == 1, "All IPs (0.0.0.0)")
                .clicked()
            {
                mode_idx = 1;
                addr_changed = true;
            }
            if ui.selectable_label(mode_idx == 2, "Custom IP").clicked() {
                mode_idx = 2;
                addr_changed = true;
            }
            if mode_idx == 2
                && ui
                    .add(
                        egui::TextEdit::singleline(&mut custom_ip)
                            .hint_text("192.0.2.50")
                            .desired_width(120.0),
                    )
                    .changed()
            {
                addr_changed = true;
            }
        });

        ui.horizontal_wrapped(|ui| {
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
            let apply_lbl = if running_bind.is_some() {
                "Apply & Restart"
            } else {
                "Apply & Start"
            };
            if ui.small_button(apply_lbl).clicked() {
                app.start_or_restart_web_server();
                app.persist_local_state();
            }
        });

        if addr_changed {
            let new_host = match mode_idx {
                0 => "127.0.0.1",
                1 => "0.0.0.0",
                _ => custom_ip.trim(),
            };
            app.web_security.set_host_and_port(new_host, port_val);
        }

        ui.add_space(5.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Control PIN:").strong());
            if app.web_security.is_using_default_pin() {
                draw_pill(
                    ui,
                    &format!("DEFAULT ({DEFAULT_WEB_PIN})"),
                    Color32::WHITE,
                    pal.pass,
                );
            } else if app.web_security.has_pin() {
                draw_pill(ui, "CUSTOM (SHA-256)", Color32::WHITE, pal.good);
            } else {
                draw_pill(ui, "UNLOCKED", Color32::from_rgb(20, 20, 20), pal.weak);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut app.config_new_pin_input)
                    .password(!app.config_reveal_pin_input)
                    .hint_text("New PIN (e.g. 901)...")
                    .desired_width(130.0),
            );
            ui.checkbox(&mut app.config_reveal_pin_input, "Show");

            let can_set_pin = !app.config_new_pin_input.trim().is_empty();
            if ui
                .add_enabled(can_set_pin, egui::Button::new("Set PIN").small())
                .clicked()
            {
                let p = app.config_new_pin_input.trim().to_string();
                app.web_security.set_pin(&p);
                app.config_new_pin_input.clear();
                app.sync_shared_web_security();
                app.persist_local_state();
                app.config_status_banner = Some("Updated salted SHA-256 Web Control PIN.".into());
            }
            if !app.web_security.is_using_default_pin()
                && ui
                    .small_button(format!("Default ({DEFAULT_WEB_PIN})"))
                    .clicked()
            {
                app.web_security.reset_default_pin();
                app.sync_shared_web_security();
                app.persist_local_state();
                app.config_status_banner = Some(format!(
                    "Reset Web Control PIN to default ({DEFAULT_WEB_PIN})."
                ));
            }
            if app.web_security.has_pin() && ui.small_button("Disable PIN").clicked() {
                app.web_security.clear_pin();
                app.sync_shared_web_security();
                app.persist_local_state();
                app.config_status_banner =
                    Some("Disabled Web Control PIN (browser control unlocked).".into());
            }
        });
        if let Some(ref banner) = app.config_status_banner {
            ui.label(RichText::new(banner).color(pal.good).size(11.4));
        }
    }

    /// Compact OS service bind/path configuration and `.service`/`.ps1`/`.plist` export controls
    /// rendered inside the Global Options drawer's collapsible Advanced section.
    pub fn show_advanced_service_scripts(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Service Bind:").strong());
            ui.add(egui::TextEdit::singleline(&mut app.service_web_bind_text).desired_width(130.0));
            if ui
                .small_button(format!("0.0.0.0:{DEFAULT_WEB_PORT}"))
                .clicked()
            {
                app.service_web_bind_text = format!("0.0.0.0:{DEFAULT_WEB_PORT}");
            }
            if ui
                .small_button(format!("127.0.0.1:{DEFAULT_WEB_PORT}"))
                .clicked()
            {
                app.service_web_bind_text = format!("127.0.0.1:{DEFAULT_WEB_PORT}");
            }
        });
        ui.checkbox(
            &mut app.service_auto_start_boot,
            "Start Automatically on OS Boot",
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Working Dir:");
            ui.add(
                egui::TextEdit::singleline(&mut app.service_working_dir_text).desired_width(210.0),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Config JSON:");
            ui.add(
                egui::TextEdit::singleline(&mut app.service_config_path_text).desired_width(210.0),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Linux systemd:").strong());
            ui.selectable_value(&mut app.service_linux_user_mode, true, "User");
            ui.selectable_value(&mut app.service_linux_user_mode, false, "System");
            if !app.service_linux_user_mode {
                ui.label("User:");
                ui.add(
                    egui::TextEdit::singleline(&mut app.service_linux_user_text)
                        .desired_width(90.0),
                );
            }
        });

        let busy = app.service_op_in_flight;
        let is_installed = matches!(
            app.service_cached_state,
            OsServiceState::Running | OsServiceState::Stopped
        );
        if is_installed {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!busy, egui::Button::new("Restart Service").small())
                    .clicked()
                {
                    Self::run_service_action_async(app, ui.ctx(), OsServiceAction::Restart);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("Update Registration").small())
                    .clicked()
                {
                    Self::run_service_action_async(app, ui.ctx(), OsServiceAction::Install);
                }
            });
        }

        ui.add_space(4.0);
        let spec = Self::build_service_spec(app);
        let unit_filename = spec.systemd_unit_filename();
        let ps1_filename = format!("{}.ps1", spec.windows_service_name());
        let plist_filename = spec.launchd_plist_filename();

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Script:").strong());
            ui.selectable_value(&mut app.service_preview_tab, 0, "systemd");
            ui.selectable_value(&mut app.service_preview_tab, 1, "Windows .ps1");
            ui.selectable_value(&mut app.service_preview_tab, 2, "macOS .plist");
        });

        let preview_text = match app.service_preview_tab {
            0 => generate_systemd_unit(&spec),
            1 => generate_windows_service_ps1(&spec),
            _ => generate_macos_launchd_plist(&spec),
        };

        ui.horizontal_wrapped(|ui| {
            if ui.small_button("Copy Script").clicked() {
                ui.ctx().copy_text(preview_text.clone());
                app.service_status_message = "Copied service configuration to clipboard.".into();
            }
            if ui.small_button("Save to Working Dir").clicked() {
                let res = match app.service_preview_tab {
                    0 => write_systemd_unit_file(&spec, &spec.working_dir.join(unit_filename)),
                    1 => write_windows_ps1_file(&spec, &spec.working_dir.join(&ps1_filename)),
                    _ => write_macos_launchd_plist_file(
                        &spec,
                        &spec.working_dir.join(plist_filename),
                    ),
                };
                match res {
                    Ok(p) => {
                        let m = format!("Wrote service definition -> {}", p.display());
                        app.push_log(LogLevel::Success, m.clone());
                        app.service_status_message = m;
                    }
                    Err(e) => app.service_status_message = e,
                }
            }
        });

        ui.add_space(3.0);
        Frame::NONE
            .fill(pal.readout_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(5))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut ro = preview_text;
                ui.add(
                    egui::TextEdit::multiline(&mut ro)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(6)
                        .interactive(false),
                );
            });
    }
}
