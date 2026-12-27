//! System & Web Configuration Modal + Export / Import Config Bundle Browser.
//! Accessible from the top `Configuration v` menu in both Calibration and 3458A Drift Lab modes.

use crate::app::Cal5700App;
use crate::theme::{draw_pill, Palette, ThemeMode};
use crate::updater::{
    platform_label, UpdateAvailability, UpdateUiState, APP_GIT_HASH, APP_VERSION_TAG,
    RELEASES_WEB_URL, REPO_WEB_URL,
};
use crate::AppFlavor;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use std::path::PathBuf;

pub struct ConfigModal;

impl ConfigModal {
    pub fn show(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        Self::show_fresh_session_modal(app, ctx, pal);
        Self::show_system_settings_modal(app, ctx, pal);
        Self::show_export_import_bundle_modal(app, ctx, pal);
        Self::show_about_and_updates_modal(app, ctx, pal);
        Self::show_web_server_not_running_modal(app, ctx, pal);
    }

    fn show_web_server_not_running_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.web_server_not_running_modal_open {
            return;
        }
        let mut open = app.web_server_not_running_modal_open;
        let mut close_now = false;
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("web_not_running_scrim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (_, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(screen, 0.0, Color32::from_black_alpha(130));
            });
        egui::Window::new("Web Server Stopped")
            .id(egui::Id::new("web_server_not_running_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .fixed_size(egui::vec2(340.0, 120.0))
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Start Web-server first, please!")
                        .size(15.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("OK").strong()).clicked() {
                        close_now = true;
                    }
                });
            });
        if close_now {
            open = false;
        }
        app.web_server_not_running_modal_open = open;
    }

    fn show_fresh_session_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.fresh_session_modal_open {
            return;
        }
        let mut open = app.fresh_session_modal_open;
        let mut close_now = false;

        // Draw dimmed modal scrim behind the centered confirmation dialog
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("fresh_session_scrim"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (_, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(screen, 0.0, Color32::from_black_alpha(150));
            });

        let win_title = match app.flavor {
            AppFlavor::Study3458a => "Start New Fresh 3458A Session (Archive & Reset Baseline)",
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                "Start New Fresh Calibration / Verification Session"
            }
        };

        const FRESH_W: f32 = 640.0;
        let win_resp = egui::Window::new(win_title)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(FRESH_W)
            .min_width(FRESH_W)
            .max_width(FRESH_W)
            .show(ctx, |ui| {
                ui.set_min_width(FRESH_W);
                ui.set_max_width(FRESH_W);
                match app.flavor {
                AppFlavor::Study3458a => {
                    let total_pts: usize = app.cal72_slots.iter().map(|s| s.samples.len()).sum();
                    let max_days = app
                        .cal72_slots
                        .iter()
                        .map(|s| s.analysis.elapsed_days)
                        .fold(0.0_f64, f64::max);
                    let log_dir = app.cal72_log_dir_text.trim();
                    let keep_hint = if app.cal72_active {
                        "• To keep the active session running without resetting Day 0, click 'Cancel (Keep Active Session)'."
                    } else {
                        "• To continue appending to your existing CSV history instead, click 'Cancel' and use 'Resume Session'."
                    };

                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(FRESH_W - 26.0);
                            ui.label(
                                RichText::new(format!(
                                    "Current session on disk: {total_pts} recorded samples across {:.2} days",
                                    max_days
                                ))
                                .strong()
                                .color(pal.text_primary),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!(
                                    "• Zero data is deleted: existing slot CSVs and checkpoint in '{log_dir}' are moved into '{log_dir}/archive_<UTC-timestamp>/'.\n\
                                     • All enabled 3458A slots reset cleanly to Day 0.00 (Δ ppm = 0.000) so the next ACAL DCV reading establishes a fresh baseline.\n\
                                     {keep_hint}"
                                ))
                                .size(12.5)
                                .color(pal.text_secondary),
                            );
                        });

                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        let cancel_btn = egui::Button::new(
                            RichText::new(if app.cal72_active {
                                "Cancel (Keep Active Session)"
                            } else {
                                "Cancel (Keep Existing Session)"
                            })
                            .strong(),
                        );
                        let cancel_resp = ui.add(cancel_btn);
                        if cancel_resp.clicked() {
                            close_now = true;
                        }

                        let start_now_btn = egui::Button::new(
                            RichText::new("Archive Prior Logs & Start Polling Day-0 Now")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good);
                        if ui.add(start_now_btn).clicked() {
                            app.execute_start_fresh_session(true);
                            close_now = true;
                        }

                        let idle_reset_btn = egui::Button::new(
                            RichText::new("Archive & Reset to Idle Day-0").strong(),
                        );
                        if ui.add(idle_reset_btn).clicked() {
                            app.execute_start_fresh_session(false);
                            close_now = true;
                        }
                    });
                }
                AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    let pt_cnt = app.completed_results.len();
                    let out_dir = app.output_dir_text.trim();
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(FRESH_W - 26.0);
                            ui.label(
                                RichText::new(format!(
                                    "Current run in memory: {pt_cnt} completed verification / adjustment point(s)"
                                ))
                                .strong()
                                .color(pal.text_primary),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!(
                                    "• Non-destructive reset: any completed points in memory are automatically archived to '{out_dir}/archive_<UTC-timestamp>/' (CSV + JSON) before clearing.\n\
                                     • If a run is active, the calibrator is immediately placed in STANDBY (STBY).\n\
                                     • Saved EEPROM backups (.cal5700.json), bus journals, and PDF certificates in '{out_dir}' remain intact."
                                ))
                                .size(12.5)
                                .color(pal.text_secondary),
                            );
                        });

                    ui.add_space(10.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button(RichText::new("Cancel (Keep Current Run)").strong())
                            .clicked()
                        {
                            close_now = true;
                        }

                        let fresh_btn = egui::Button::new(
                            RichText::new(if pt_cnt > 0 {
                                "Archive Current Results & Start Fresh Session"
                            } else {
                                "Start Fresh Session"
                            })
                            .strong()
                            .color(Color32::WHITE),
                        )
                        .fill(pal.good);
                        if ui.add(fresh_btn).clicked() {
                            app.execute_start_fresh_session(false);
                            close_now = true;
                        }
                    });
                }
            }
            });
        if let Some(r) = win_resp {
            app.last_modal_rects
                .insert("fresh_session", r.response.rect);
        }

        if close_now {
            open = false;
        }
        app.fresh_session_modal_open = open;
    }

    fn show_system_settings_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.config_modal_open {
            return;
        }

        let mut open = app.config_modal_open;
        let mut save_and_close = false;

        const CFG_W: f32 = 760.0;
        let win_resp = egui::Window::new("System, Web Interface & Security Configuration")
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(CFG_W)
            .min_width(CFG_W)
            .max_width(CFG_W)
            .show(ctx, |ui| {
                ui.set_min_width(CFG_W);
                ui.set_max_width(CFG_W);
                // 1. Appearance & Readout Defaults
                ui.label(RichText::new("1. Appearance & Display Defaults").size(15.0).strong());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Default Theme:");
                    if ui
                        .selectable_label(app.theme_mode == ThemeMode::Dark, "Obsidian Dark (Default)")
                        .clicked()
                    {
                        app.theme_mode = ThemeMode::Dark;
                        app.style_dirty = true;
                    }
                    if ui
                        .selectable_label(app.theme_mode == ThemeMode::Light, "High-Contrast Studio Light")
                        .clicked()
                    {
                        app.theme_mode = ThemeMode::Light;
                        app.style_dirty = true;
                    }
                    ui.separator();
                    ui.label("UI Scale:");
                    for &(z, lbl) in &[
                        (0.90_f32, "90%"),
                        (1.00_f32, "100%"),
                        (1.15_f32, "115%"),
                        (1.25_f32, "125%"),
                    ] {
                        if ui
                            .selectable_label((app.ui_zoom - z).abs() < 0.02, lbl)
                            .clicked()
                        {
                            app.ui_zoom = z;
                            app.style_dirty = true;
                        }
                    }
                    ui.separator();
                    ui.checkbox(&mut app.raw_scientific_readout, "Scientific Notation Readouts");
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let fs_btn_lbl = if app.fullscreen_mode {
                        "Exit Full Screen Now (Esc)"
                    } else {
                        "Enter Full Screen Now (F11)"
                    };
                    if ui.button(RichText::new(fs_btn_lbl).strong()).clicked() {
                        app.toggle_fullscreen(ctx);
                    }
                    ui.checkbox(
                        &mut app.start_fullscreen,
                        "Launch in Full Screen on Startup (x86 Windows Tablet Mode)",
                    );
                });
                ui.label(
                    RichText::new(
                        "Tablet / Full Screen note: Press Esc (or F11) on a keyboard, or tap the 'Exit Full Screen (Esc)' button in the top bar at any time to drop out of Full Screen.",
                    )
                    .size(11.8)
                    .color(pal.text_muted),
                );

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                // 2. Embedded Web Interface & Configurable PIN Security
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("2. Embedded Web Interface & Control PIN (Windows / Linux / Raspberry Pi)")
                            .size(15.0)
                            .strong(),
                    );
                    if let Some(ref addr) = app.web_running_bind() {
                        draw_pill(ui, &format!("LISTENING {addr}"), Color32::WHITE, pal.good);
                    } else {
                        draw_pill(ui, "WEB STOPPED", pal.text_secondary, pal.card_alt_bg);
                    }
                });
                ui.label(
                    RichText::new(
                        "Serves an interactive low-footprint web console over HTTP/JSON. When a Control PIN is set, remote browsers open in safe Read-Only Viewer mode until unlocked (Emergency STBY remains active at all times).",
                    )
                    .size(12.0)
                    .color(pal.text_muted),
                );
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    let (_, mut cur_port) = app.web_security.host_and_port();
                    let is_local = app.web_security.is_localhost();
                    let is_all = app.web_security.is_all_interfaces();
                    if ui
                        .checkbox(
                            &mut app.web_security.enabled,
                            "Auto-Start Web Server on Launch",
                        )
                        .changed()
                    {
                        app.web_server_user_opt_in = app.web_security.enabled;
                    }
                    ui.separator();
                    if ui
                        .selectable_label(is_local, "Localhost (127.0.0.1)")
                        .clicked()
                    {
                        app.web_security.set_host_and_port("127.0.0.1", cur_port);
                    }
                    if ui
                        .selectable_label(is_all, "All IPs / LAN (0.0.0.0)")
                        .clicked()
                    {
                        app.web_security.set_host_and_port("0.0.0.0", cur_port);
                    }
                    ui.label("Port:");
                    if ui
                        .add(egui::DragValue::new(&mut cur_port).range(1..=65535))
                        .changed()
                    {
                        let (h, _) = app.web_security.host_and_port();
                        app.web_security.set_host_and_port(&h, cur_port);
                    }
                    let live_url = app.clickable_local_web_url();
                    if ui
                        .link(RichText::new(format!("{live_url} ↗")).monospace().strong())
                        .clicked()
                    {
                        if app.web_running_bind().is_none() {
                            app.web_server_not_running_modal_open = true;
                        } else {
                            ctx.open_url(egui::OpenUrl::new_tab(app.clickable_local_web_url()));
                        }
                    }
                    if ui.small_button("OS Service Manager ->").clicked() {
                        app.open_web_and_service_tab();
                        save_and_close = true;
                    }
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if app.web_running_bind().is_some() {
                        let stop_btn = egui::Button::new(
                            RichText::new("Stop Web Server Now")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.fail);
                        if ui.add(stop_btn).clicked() {
                            app.stop_web_server();
                        }
                    } else {
                        let start_btn = egui::Button::new(
                            RichText::new("Start Web Server Now")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good);
                        if ui.add(start_btn).clicked() {
                            app.start_or_restart_web_server();
                        }
                    }
                    if let Some(ref err) = app.web_last_error {
                        ui.label(RichText::new(err).color(pal.bad).size(12.0));
                    }
                });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Control Unlock PIN:").strong());
                    if app.web_security.has_pin() {
                        draw_pill(ui, "PIN ACTIVE (SHA-256)", Color32::WHITE, pal.pass);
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
                            .hint_text("Enter new 4–16 char PIN...")
                            .desired_width(165.0),
                    );
                    ui.checkbox(&mut app.config_reveal_pin_input, "Show");

                    let can_set_pin = !app.config_new_pin_input.trim().is_empty();
                    if ui
                        .add_enabled(can_set_pin, egui::Button::new("Set / Update PIN"))
                        .clicked()
                    {
                        let p = app.config_new_pin_input.trim().to_string();
                        let mut candidate = app.web_security.clone();
                        candidate.set_pin(&p);
                        let effective_bind = app
                            .web_running_bind()
                            .unwrap_or_else(|| app.web_security.bind_addr.clone());
                        if let Err(err) =
                            crate::web_server::validate_lan_bind_security(&candidate, &effective_bind)
                        {
                            app.web_last_error = Some(err.clone());
                            app.config_status_banner = Some(err);
                        } else {
                            app.web_security = candidate;
                            app.config_new_pin_input.clear();
                            app.web_last_error = None;
                            app.sync_shared_web_security();
                            app.persist_local_state();
                            app.config_status_banner =
                                Some("Updated salted SHA-256 Web Control PIN.".into());
                        }
                    }
                    if app.web_security.has_pin() && ui.button("Clear PIN").clicked() {
                        let mut candidate = app.web_security.clone();
                        candidate.clear_pin();
                        let effective_bind = app
                            .web_running_bind()
                            .unwrap_or_else(|| app.web_security.bind_addr.clone());
                        if let Err(err) =
                            crate::web_server::validate_lan_bind_security(&candidate, &effective_bind)
                        {
                            app.web_last_error = Some(err);
                            app.config_status_banner = Some(
                                "Cannot clear Control PIN while bound to a non-loopback address; switch to Localhost (127.0.0.1) or stop the LAN server first.".into(),
                            );
                        } else {
                            app.web_security.clear_pin();
                            app.web_last_error = None;
                            app.sync_shared_web_security();
                            app.persist_local_state();
                            app.config_status_banner =
                                Some("Cleared Web Control PIN (browser control unlocked).".into());
                        }
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                // 3. Storage Directories & Startup Behavior
                ui.label(RichText::new("3. Storage Paths & Background Daemon").size(15.0).strong());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Reports / Vault Dir:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.output_dir_text).desired_width(180.0),
                    );
                    ui.separator();
                    ui.label("3458A CAL72 CSV Dir:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.cal72_log_dir_text).desired_width(180.0),
                    );
                });
                ui.checkbox(
                    &mut app.cal72_auto_resume_on_launch,
                    "Auto-Resume 3458A CAL? 72 Monitor After OS Reboot / Patching",
                );

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                // 4. Quick Config Bundle Actions
                ui.horizontal(|ui| {
                    if ui.button("Export Config Bundle...").clicked() {
                        app.config_bundle_is_import = false;
                        app.config_bundle_modal_open = true;
                    }
                    if ui.button("Import Config Bundle...").clicked() {
                        app.config_bundle_is_import = true;
                        app.config_bundle_modal_open = true;
                    }
                    if let Some(ref p) = app.profiles_path {
                        ui.label(
                            RichText::new(format!("Active store: {}", p.display()))
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                    }
                });

                if let Some(ref msg) = app.config_status_banner {
                    ui.add_space(4.0);
                    ui.label(RichText::new(msg).color(pal.good).strong());
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let save_btn = egui::Button::new(
                        RichText::new("Save Configuration & Close")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.accent);
                    if ui.add(save_btn).clicked() {
                        app.sync_shared_web_security();
                        app.persist_local_state();
                        app.config_status_banner =
                            Some("Configuration saved to local profile.".into());
                        save_and_close = true;
                    }
                    if ui.button("Close").clicked() {
                        save_and_close = true;
                    }
                });
            });
        if let Some(r) = win_resp {
            app.last_modal_rects
                .insert("system_settings", r.response.rect);
        }

        if save_and_close {
            open = false;
        }
        app.config_modal_open = open;
    }

    fn show_export_import_bundle_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        #[derive(Clone, Default)]
        struct CachedBundleBrowserDir {
            dir: PathBuf,
            dirs: Vec<PathBuf>,
            files: Vec<PathBuf>,
        }
        let dir_cache_id = egui::Id::new("config_bundle_browser_dir_cache");

        if !app.config_bundle_modal_open {
            ctx.data_mut(|d| d.remove_temp::<CachedBundleBrowserDir>(dir_cache_id));
            return;
        }

        let mut open = app.config_bundle_modal_open;
        let mut close_now = false;
        let title = if app.config_bundle_is_import {
            format!(
                "Import {} Configuration Bundle (.json)",
                app.flavor.bin_name()
            )
        } else {
            format!(
                "Export {} Configuration Bundle (.json)",
                app.flavor.bin_name()
            )
        };

        const BUNDLE_W: f32 = 640.0;
        let win_resp = egui::Window::new(title)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(BUNDLE_W)
            .min_width(BUNDLE_W)
            .max_width(BUNDLE_W)
            .show(ctx, |ui| {
                ui.set_min_width(BUNDLE_W);
                ui.set_max_width(BUNDLE_W);
                ui.label(
                    RichText::new(if app.config_bundle_is_import {
                        "Select a previously exported .json configuration bundle to restore bench gateways, 3458A CAL? 72 slots, presets, theme, and Web/PIN settings."
                    } else {
                        "Export all bench gateways, 3458A CAL? 72 monitor slots & schedules, named presets, theme, and hashed Web PIN to a portable .json file (e.g. to copy onto a Linux / Raspberry Pi host)."
                    })
                    .size(12.2)
                    .color(pal.text_secondary),
                );
                ui.add_space(6.0);

                let mut force_refresh = false;
                ui.horizontal(|ui| {
                    if ui.button("Up Dir").clicked() {
                        if let Some(parent) = app.cal72_browser_dir.parent() {
                            app.cal72_browser_dir = parent.to_path_buf();
                        }
                    }
                    if ui.button("Workspace Root").clicked() {
                        if let Ok(cwd) = std::env::current_dir() {
                            app.cal72_browser_dir = cwd;
                        }
                    }
                    if ui.button("Refresh").clicked() {
                        force_refresh = true;
                    }
                    ui.label(
                        RichText::new(app.cal72_browser_dir.display().to_string())
                            .monospace()
                            .size(12.0)
                            .color(pal.text_muted),
                    );
                });

                ui.separator();
                let cached = if !force_refresh {
                    ui.ctx()
                        .data_mut(|d| d.get_temp::<CachedBundleBrowserDir>(dir_cache_id))
                        .filter(|c| c.dir == app.cal72_browser_dir)
                } else {
                    None
                };
                let (dirs, files) = if let Some(hit) = cached {
                    (hit.dirs, hit.files)
                } else {
                    let mut dirs = Vec::new();
                    let mut files = Vec::new();
                    if let Ok(rd) = std::fs::read_dir(&app.cal72_browser_dir) {
                        for entry in rd.flatten() {
                            let p = entry.path();
                            if p.is_dir() {
                                dirs.push(p);
                            } else if p.is_file() {
                                let ext = p
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .map(|s| s.to_ascii_lowercase())
                                    .unwrap_or_default();
                                if ext == "json" {
                                    files.push(p);
                                }
                            }
                        }
                    }
                    dirs.sort();
                    files.sort();
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(
                            dir_cache_id,
                            CachedBundleBrowserDir {
                                dir: app.cal72_browser_dir.clone(),
                                dirs: dirs.clone(),
                                files: files.clone(),
                            },
                        );
                    });
                    (dirs, files)
                };

                egui::ScrollArea::vertical()
                    .min_scrolled_height(190.0)
                    .max_height(190.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for d in dirs {
                            let name = d.file_name().and_then(|n| n.to_str()).unwrap_or("dir");
                            if ui.selectable_label(false, format!("[DIR]  {name}")).clicked() {
                                app.cal72_browser_dir = d;
                            }
                        }
                        for f in files {
                            let full = f.display().to_string();
                            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("cfg.json");
                            let sel = app.config_bundle_path_text == full;
                            if ui.selectable_label(sel, format!("       {name}")).clicked() {
                                app.config_bundle_path_text = full;
                            }
                        }
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Config File Path:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.config_bundle_path_text)
                            .hint_text("cal5700-bench.config.json")
                            .desired_width(450.0),
                    );
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let path_non_empty = !app.config_bundle_path_text.trim().is_empty();
                    if app.config_bundle_is_import {
                        let btn = egui::Button::new(
                            RichText::new("Import & Apply Configuration")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good);
                        if ui.add_enabled(path_non_empty, btn).clicked() {
                            let target = PathBuf::from(app.config_bundle_path_text.trim());
                            match app.import_config_bundle(&target) {
                                Ok(()) => {
                                    app.config_status_banner = Some(format!(
                                        "Imported configuration from {}",
                                        target.display()
                                    ));
                                    close_now = true;
                                }
                                Err(e) => {
                                    app.config_status_banner = Some(format!("Import error: {e}"));
                                }
                            }
                        }
                    } else {
                        let btn = egui::Button::new(
                            RichText::new("Export Configuration JSON")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.accent);
                        if ui.add_enabled(path_non_empty, btn).clicked() {
                            let target = PathBuf::from(app.config_bundle_path_text.trim());
                            match app.export_config_bundle(&target) {
                                Ok(()) => {
                                    app.config_status_banner = Some(format!(
                                        "Exported configuration to {}",
                                        target.display()
                                    ));
                                    close_now = true;
                                }
                                Err(e) => {
                                    app.config_status_banner = Some(format!("Export error: {e}"));
                                }
                            }
                        }
                    }

                    if ui.button("Cancel").clicked() {
                        close_now = true;
                    }
                });
            });
        if let Some(r) = win_resp {
            app.last_modal_rects
                .insert("config_bundle", r.response.rect);
        }

        if close_now {
            open = false;
        }
        app.config_bundle_modal_open = open;
    }

    fn show_about_and_updates_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.about_modal_open {
            return;
        }

        let mut open = app.about_modal_open;
        let mut close_now = false;
        let win_title = format!("About {} & Software Updates", app.flavor.display_name());

        const ABOUT_W: f32 = 660.0;
        let win_resp = egui::Window::new(win_title)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(ABOUT_W)
            .min_width(ABOUT_W)
            .max_width(ABOUT_W)
            .show(ctx, |ui| {
                ui.set_min_width(ABOUT_W);
                ui.set_max_width(ABOUT_W);
                ui.horizontal(|ui| {
                    crate::branding::show_horizontal_logo(ui, pal.is_dark, 34.0);
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(app.flavor.display_name())
                                .strong()
                                .size(14.5)
                                .color(pal.table_chart_title),
                        );
                        ui.label(
                            RichText::new(format!("{} (git {})", APP_VERSION_TAG, APP_GIT_HASH))
                                .monospace()
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                    });
                });
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.heading(
                    RichText::new("Credits & Acknowledgements").color(pal.table_chart_title),
                );
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ABOUT_W - 26.0);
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
                                    "(published teardowns, calibration procedures, and 3458A drift studies).",
                                )
                                .color(pal.text_secondary),
                            );
                        });
                    });
                ui.add_space(8.0);
                ui.heading(
                    RichText::new("Uncertainty Engine & References").color(pal.table_chart_title),
                );
                ui.label("Uncertainty propagation implements JCGM 100:2008 (GUM) and JCGM 101:2008 (Monte Carlo) natively in Rust under the MIT license, and exports standalone .yaml measurement projects for Sandia SunCAL (https://sandialabs.github.io/suncal/, https://pypi.org/project/suncal/).");
                ui.label("Sandia SunCAL — Copyright National Technology & Engineering Solutions of Sandia, LLC (NTESS), distributed separately under the GNU General Public License v3.0 (GPLv3). Pandora communicates strictly via local .yaml project files and unmodified external 'suncalf' CLI invocation; no SunCAL code, imports, or runtime patches are included in this MIT binary.");
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label("HP 3458A CalRAM Read/Write procedures inspired by Ian Johnston's open-source WinGPIB:");
                    if ui
                        .link(
                            RichText::new("https://github.com/Ian-Johnston/WinGPIBproj")
                                .monospace()
                                .size(11.8),
                        )
                        .clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(
                            "https://github.com/Ian-Johnston/WinGPIBproj",
                        ));
                    }
                });
                ui.add_space(10.0);

                // 1. Installed Build Identity Card
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width(ABOUT_W - 30.0);
                        ui.horizontal_wrapped(|ui| {
                            draw_pill(
                                ui,
                                &format!("{} {}", app.flavor.header_brand(), APP_VERSION_TAG),
                                Color32::WHITE,
                                pal.accent,
                            );
                            draw_pill(
                                ui,
                                &format!("git {APP_GIT_HASH}"),
                                pal.text_primary,
                                pal.card_bg,
                            );
                            draw_pill(
                                ui,
                                platform_label(),
                                pal.text_secondary,
                                pal.card_bg,
                            );
                            draw_pill(ui, "MIT License", pal.text_secondary, pal.card_bg);
                        });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(app.flavor.header_subtitle())
                                .size(14.0)
                                .strong()
                                .color(pal.text_primary),
                        );
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("Repository:")
                                    .size(12.2)
                                    .color(pal.text_muted),
                            );
                            if ui
                                .link(RichText::new(REPO_WEB_URL).monospace().size(12.2))
                                .clicked()
                            {
                                ctx.open_url(egui::OpenUrl::new_tab(REPO_WEB_URL));
                            }
                        });
                    });

                ui.add_space(10.0);

                // Snapshot current update check state without holding mutex across UI callbacks
                let state_snapshot = app
                    .update_check_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let is_checking = matches!(state_snapshot, UpdateUiState::Checking);

                // 2. Primary Action Toolbar
                ui.horizontal_wrapped(|ui| {
                    let check_lbl = if is_checking {
                        "Checking GitHub Releases…"
                    } else {
                        "Check GitHub for Updates"
                    };
                    let check_btn = egui::Button::new(
                        RichText::new(check_lbl).strong().color(Color32::WHITE),
                    )
                    .fill(pal.accent);
                    if ui.add_enabled(!is_checking, check_btn).clicked() {
                        app.trigger_update_check(ctx);
                    }

                    if ui.button("Open Releases Page ↗").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(RELEASES_WEB_URL));
                    }

                    if ui.button("Open Help Manual").clicked() {
                        app.open_wiring_help_guide(ctx, "#overview");
                        close_now = true;
                    }
                });

                ui.add_space(10.0);

                // 3. Update Check Result Panel
                match state_snapshot {
                    UpdateUiState::Idle => {
                        Frame::NONE
                            .fill(pal.card_alt_bg)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_width(ABOUT_W - 26.0);
                                ui.label(
                                    RichText::new(
                                        "On-demand update check (no background telemetry). Click 'Check GitHub for Updates' to compare this build against the latest published release on GitHub.",
                                    )
                                    .size(12.5)
                                    .color(pal.text_secondary),
                                );
                            });
                    }
                    UpdateUiState::Checking => {
                        Frame::NONE
                            .fill(pal.card_alt_bg)
                            .stroke(Stroke::new(1.0_f32, pal.accent))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(12, 12))
                            .show(ui, |ui| {
                                ui.set_width(ABOUT_W - 26.0);
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new(
                                            "Querying https://api.github.com/repos/Cyclotronic/cal5700/releases/latest …",
                                        )
                                        .size(12.5)
                                        .strong()
                                        .color(pal.text_primary),
                                    );
                                });
                            });
                    }
                    UpdateUiState::Checked(rep) => {
                        let (badge_txt, badge_fg, badge_bg, border_col, headline) =
                            match rep.availability {
                                UpdateAvailability::UpToDate => (
                                    "UP TO DATE",
                                    Color32::WHITE,
                                    pal.good,
                                    pal.good,
                                    format!(
                                        "You are running the latest published release ({}).",
                                        rep.latest_tag
                                    ),
                                ),
                                UpdateAvailability::UpdateAvailable => (
                                    "UPDATE AVAILABLE",
                                    Color32::from_rgb(20, 20, 20),
                                    pal.weak,
                                    pal.weak,
                                    format!(
                                        "Newer release available: {} (running v{})",
                                        rep.latest_tag, rep.current_version
                                    ),
                                ),
                                UpdateAvailability::AheadOfRelease => (
                                    "LOCAL DEV / AHEAD",
                                    Color32::WHITE,
                                    pal.pass,
                                    pal.pass,
                                    format!(
                                        "Running v{} — ahead of latest published GitHub tag ({}).",
                                        rep.current_version, rep.latest_tag
                                    ),
                                ),
                            };

                        Frame::NONE
                            .fill(pal.card_alt_bg)
                            .stroke(Stroke::new(1.3_f32, border_col))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_width(ABOUT_W - 26.6);
                                ui.horizontal_wrapped(|ui| {
                                    draw_pill(ui, badge_txt, badge_fg, badge_bg);
                                    ui.label(
                                        RichText::new(&headline)
                                            .size(13.5)
                                            .strong()
                                            .color(pal.text_primary),
                                    );
                                });
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Release: {}   •   Published: {}   •   Checked: {}",
                                        rep.release_name, rep.published_at, rep.checked_at_utc
                                    ))
                                    .size(12.0)
                                    .color(pal.text_muted),
                                );

                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    if let Some(ref asset) = rep.matched_asset {
                                        let size_mb = asset.size_bytes as f64 / (1024.0 * 1024.0);
                                        let dl_lbl = if size_mb >= 0.1 {
                                            format!("Download {} ({size_mb:.1} MB) ↗", asset.name)
                                        } else {
                                            format!("Download {} ↗", asset.name)
                                        };
                                        let dl_btn = egui::Button::new(
                                            RichText::new(dl_lbl).strong().color(Color32::WHITE),
                                        )
                                        .fill(
                                            if rep.availability
                                                == UpdateAvailability::UpdateAvailable
                                            {
                                                pal.good
                                            } else {
                                                pal.pass
                                            },
                                        );
                                        if ui.add(dl_btn).clicked() {
                                            ctx.open_url(egui::OpenUrl::new_tab(
                                                &asset.download_url,
                                            ));
                                        }
                                    }
                                    if let Some(ref sha_url) = rep.sha256_asset_url {
                                        if ui.button("SHA-256 Checksum ↗").clicked() {
                                            ctx.open_url(egui::OpenUrl::new_tab(sha_url));
                                        }
                                    }
                                    if ui
                                        .button(format!("View {} on GitHub ↗", rep.latest_tag))
                                        .clicked()
                                    {
                                        ctx.open_url(egui::OpenUrl::new_tab(&rep.html_url));
                                    }
                                });

                                if !rep.notes_excerpt.is_empty() {
                                    ui.add_space(8.0);
                                    ui.separator();
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new("Release Notes Summary:")
                                            .size(12.0)
                                            .strong()
                                            .color(pal.text_secondary),
                                    );
                                    egui::ScrollArea::vertical()
                                        .id_salt("about_release_notes_scroll")
                                        .max_height(175.0)
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(&rep.notes_excerpt)
                                                    .size(12.0)
                                                    .color(pal.text_primary),
                                            );
                                        });
                                }
                            });
                    }
                    UpdateUiState::Failed {
                        message,
                        checked_at_utc,
                    } => {
                        Frame::NONE
                            .fill(pal.card_alt_bg)
                            .stroke(Stroke::new(1.2_f32, pal.weak))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_width(ABOUT_W - 26.4);
                                ui.horizontal_wrapped(|ui| {
                                    draw_pill(
                                        ui,
                                        "OFFLINE / UNREACHABLE",
                                        Color32::from_rgb(20, 20, 20),
                                        pal.weak,
                                    );
                                    ui.label(
                                        RichText::new(format!("Checked: {checked_at_utc}"))
                                            .size(12.0)
                                            .color(pal.text_muted),
                                    );
                                });
                                ui.add_space(5.0);
                                ui.label(
                                    RichText::new(message)
                                        .size(12.5)
                                        .color(pal.text_primary),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        "If this bench PC is on an isolated lab LAN, check releases from an internet-connected host at: {RELEASES_WEB_URL}"
                                    ))
                                    .size(12.0)
                                    .color(pal.text_muted),
                                );
                            });
                    }
                }

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Close").strong()).clicked() {
                        close_now = true;
                    }
                });
            });
        if let Some(r) = win_resp {
            app.last_modal_rects.insert("about", r.response.rect);
        }

        if close_now {
            open = false;
        }
        app.about_modal_open = open;
    }
}
