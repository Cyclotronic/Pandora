//! System & Web Configuration Modal + Export / Import Config Bundle Browser.
//! Accessible from the top `Configuration v` menu in both Calibration and 3458A Drift Lab modes.

use crate::app::Cal5700App;
use crate::theme::{draw_pill, Palette, ThemeMode};
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;

pub struct ConfigModal;

impl ConfigModal {
    pub fn show(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        Self::show_system_settings_modal(app, ctx, pal);
        Self::show_export_import_bundle_modal(app, ctx, pal);
    }

    fn show_system_settings_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.config_modal_open {
            return;
        }

        let mut open = app.config_modal_open;
        let mut save_and_close = false;

        egui::Window::new("System, Web Interface & Security Configuration")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(760.0)
            .min_width(720.0)
            .show(ctx, |ui| {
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
                    ui.checkbox(
                        &mut app.web_security.enabled,
                        "Auto-Start Web Server on Launch",
                    );
                    ui.separator();
                    ui.label("Listen Address:Port:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.web_security.bind_addr)
                            .hint_text("127.0.0.1:8750 or 0.0.0.0:8750")
                            .desired_width(175.0),
                    );
                    if ui.small_button("Localhost (127.0.0.1:8750)").clicked() {
                        app.web_security.bind_addr = "127.0.0.1:8750".into();
                    }
                    if ui.small_button("LAN / Pi (0.0.0.0:8750)").clicked() {
                        app.web_security.bind_addr = "0.0.0.0:8750".into();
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
                        app.web_security.set_pin(&p);
                        app.config_new_pin_input.clear();
                        app.sync_shared_web_security();
                        app.persist_local_state();
                        app.config_status_banner =
                            Some("Updated salted SHA-256 Web Control PIN.".into());
                    }
                    if app.web_security.has_pin() && ui.button("Clear PIN").clicked() {
                        app.web_security.clear_pin();
                        app.sync_shared_web_security();
                        app.persist_local_state();
                        app.config_status_banner =
                            Some("Cleared Web Control PIN (browser control unlocked).".into());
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
                                .size(11.5)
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
                        if app.web_security.enabled && app.web_running_bind().is_none() {
                            app.start_or_restart_web_server();
                        }
                        app.config_status_banner =
                            Some("Configuration saved to local profile.".into());
                        save_and_close = true;
                    }
                    if ui.button("Close").clicked() {
                        save_and_close = true;
                    }
                });
            });

        if save_and_close {
            open = false;
        }
        app.config_modal_open = open;
    }

    fn show_export_import_bundle_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.config_bundle_modal_open {
            return;
        }

        let mut open = app.config_bundle_modal_open;
        let mut close_now = false;
        let title = if app.config_bundle_is_import {
            "Import Cal5700 Configuration Bundle (.json)"
        } else {
            "Export Cal5700 Configuration Bundle (.json)"
        };

        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(640.0)
            .show(ctx, |ui| {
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
                    ui.label(
                        RichText::new(app.cal72_browser_dir.display().to_string())
                            .monospace()
                            .size(12.0)
                            .color(pal.text_muted),
                    );
                });

                ui.separator();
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

                egui::ScrollArea::vertical()
                    .max_height(190.0)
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

        if close_now {
            open = false;
        }
        app.config_bundle_modal_open = open;
    }
}
