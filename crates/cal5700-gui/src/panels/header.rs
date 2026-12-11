//! Top Command & Functional Area Bar + Calibration Instrument Readout Deck:
//! 1. `show_top_functional_bar`: Dark obsidian/slate command bar across both Dark & Light themes,
//!    with whole-page top tabs (`5700 / 5720 / 5730A Calibration` vs `3458A CAL72 Drift & U180 Lab`),
//!    `Configuration v` menu (`System & Web Settings`, `Save Config`, `Export Config`, `Import Config`),
//!    `Import 3458A Log v` menu (`WinGPIB`, `tin-/3458a_diag`, `xDevs X18`, `TestController`), and Web status.
//! 2. `show_calibration_deck`: Dual dark OLED/VFD instrument bezels (`Fluke 5700/5720/5730A` + `HP 3458A`),
//!    IEEE-488 `Local` disconnect, and `EMERGENCY STANDBY (Esc)`.

use crate::app::Cal5700App;
use crate::formatting::{format_frequency, format_metrology_reading, format_setpoint};
use crate::theme::{draw_pill, Palette, ThemeMode};
use crate::updater::{UpdateAvailability, UpdateUiState, APP_GIT_HASH, APP_VERSION_TAG};
use crate::AppFlavor;
use cal5700_core::{model_display_str, EngineCommand, ExternalLogFormat};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};

pub struct HeaderPanel;

impl HeaderPanel {
    /// Renders the global dark command bar (Functional Area Tabs + Configuration Menu + Import Menu + Quick Controls).
    pub fn show_top_functional_bar(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let inactive_tab_bg = if pal.is_dark {
            Color32::from_rgb(24, 34, 52)
        } else {
            Color32::from_rgb(222, 230, 241)
        };
        let inactive_tab_border = if pal.is_dark {
            Color32::from_rgb(56, 74, 102)
        } else {
            Color32::from_rgb(148, 163, 184)
        };
        let top_fg = if pal.is_dark {
            Color32::from_rgb(241, 245, 249)
        } else {
            Color32::from_rgb(15, 23, 42)
        };
        let top_muted = if pal.is_dark {
            Color32::from_rgb(148, 163, 184)
        } else {
            Color32::from_rgb(71, 85, 105)
        };
        let base_style = (*ui.ctx().style()).clone();

        {
            let v = ui.visuals_mut();
            v.widgets.inactive.bg_fill = inactive_tab_bg;
            v.widgets.inactive.weak_bg_fill = inactive_tab_bg;
            v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, inactive_tab_border);
            v.widgets.inactive.fg_stroke = Stroke::new(1.1_f32, top_fg);
            v.widgets.hovered.bg_fill = if pal.is_dark {
                Color32::from_rgb(36, 50, 74)
            } else {
                Color32::from_rgb(198, 218, 242)
            };
            v.widgets.hovered.weak_bg_fill = v.widgets.hovered.bg_fill;
            v.widgets.hovered.fg_stroke = Stroke::new(
                1.2_f32,
                if pal.is_dark {
                    Color32::WHITE
                } else {
                    Color32::BLACK
                },
            );
            v.widgets.open.bg_fill = v.widgets.hovered.bg_fill;
            v.widgets.open.weak_bg_fill = v.widgets.hovered.bg_fill;
            v.widgets.open.fg_stroke = v.widgets.hovered.fg_stroke;
        }

        ui.horizontal_wrapped(|ui| {
            // Dedicated clickable application + version badge (opens About & Check for Updates)
            let brand_lbl = format!("{} {}", app.flavor.header_brand(), APP_VERSION_TAG);
            let brand_btn = egui::Button::new(
                RichText::new(&brand_lbl)
                    .size(12.2)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(Color32::from_rgb(2, 132, 199))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248)))
            .corner_radius(CornerRadius::same(5));
            if ui
                .add(brand_btn)
                .on_hover_text(format!(
                    "{} {} (git {}) — click for About & Check for Updates",
                    app.flavor.bin_name(),
                    APP_VERSION_TAG,
                    APP_GIT_HASH
                ))
                .clicked()
            {
                app.about_modal_open = true;
            }
            ui.label(
                RichText::new(app.flavor.header_subtitle())
                    .size(14.5)
                    .strong()
                    .color(top_fg),
            );
            ui.separator();

            // Session Menu + Direct New Fresh Session Button
            ui.menu_button(
                RichText::new("Session v")
                    .size(12.8)
                    .strong()
                    .color(top_fg),
                |ui| {
                    *ui.style_mut() = base_style.clone();
                    ui.set_min_width(290.0);
                    match app.flavor {
                        AppFlavor::Study3458a => {
                            let total_pts: usize =
                                app.cal72_slots.iter().map(|s| s.samples.len()).sum();
                            if !app.cal72_active {
                                let start_lbl = if total_pts > 0 {
                                    format!("Resume Existing Session ({total_pts} samples)")
                                } else {
                                    "Start Monitoring Session".to_string()
                                };
                                if ui
                                    .button(RichText::new(start_lbl).strong().color(pal.good))
                                    .clicked()
                                {
                                    let cfg = app.build_cal72_config();
                                    app.persist_local_state();
                                    let _ =
                                        app.channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                                            config: cfg,
                                            capture_immediately: true,
                                        });
                                    ui.close_menu();
                                }
                            } else if ui.button("Stop Monitoring (Return 3458As to LOCAL)").clicked()
                            {
                                let _ = app.channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
                                ui.close_menu();
                            }
                            if ui
                                .button("Reload Saved Session CSVs from Disk")
                                .clicked()
                            {
                                let _ = app.channels.cmd_tx.send(
                                    EngineCommand::LoadOrResumeCal72Session {
                                        log_dir: std::path::PathBuf::from(
                                            app.cal72_log_dir_text.trim(),
                                        ),
                                        allow_auto_resume: false,
                                    },
                                );
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui
                                .button(
                                    RichText::new(
                                        "New Fresh Session (Archive CSVs & Reset Day-0)...",
                                    )
                                    .strong(),
                                )
                                .clicked()
                            {
                                app.fresh_session_modal_open = true;
                                ui.close_menu();
                            }
                        }
                        AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                            if ui
                                .button(
                                    RichText::new("New Fresh Session (Clear Run Results)...")
                                        .strong(),
                                )
                                .clicked()
                            {
                                app.fresh_session_modal_open = true;
                                ui.close_menu();
                            }
                        }
                    }
                    ui.separator();
                    if ui
                        .button(
                            RichText::new("Save Diagnostic Log (.log)").color(pal.accent_fg()),
                        )
                        .clicked()
                    {
                        let _ = app.save_diagnostic_log_file();
                        ui.close_menu();
                    }
                },
            );

            // Dedicated Configuration Menu (Save / Export / Import / Web & PIN Settings)
            ui.menu_button(
                RichText::new("Config v")
                    .size(12.6)
                    .strong()
                    .color(top_fg),
                |ui| {
                    *ui.style_mut() = base_style.clone();
                    ui.set_min_width(275.0);
                    if ui
                        .button(RichText::new("Web, PIN & OS Service Tab...").strong())
                        .clicked()
                    {
                        app.open_web_and_service_tab();
                        ui.close_menu();
                    }
                    if ui
                        .button("System & Display Settings...")
                        .clicked()
                    {
                        app.config_modal_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Save Configuration Now").clicked() {
                        app.persist_local_state();
                        app.push_log(
                            cal5700_core::LogLevel::Success,
                            "Saved configuration to local profile.".into(),
                        );
                        ui.close_menu();
                    }
                    if ui.button("Save Diagnostic Log (.log)").clicked() {
                        let _ = app.save_diagnostic_log_file();
                        ui.close_menu();
                    }
                    if ui.button("Export Config Bundle (.json)...").clicked() {
                        app.config_bundle_is_import = false;
                        if app.config_bundle_path_text.trim().is_empty() {
                            app.config_bundle_path_text =
                                app.flavor.default_bundle_filename().into();
                        }
                        app.config_bundle_modal_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Import Config Bundle (.json)...").clicked() {
                        app.config_bundle_is_import = true;
                        app.config_bundle_modal_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    let next_theme_lbl = match app.theme_mode {
                        ThemeMode::Dark => "Switch to High-Contrast Light Mode",
                        ThemeMode::Light => "Switch to Obsidian Dark Mode",
                    };
                    if ui.button(next_theme_lbl).clicked() {
                        app.theme_mode = match app.theme_mode {
                            ThemeMode::Dark => ThemeMode::Light,
                            ThemeMode::Light => ThemeMode::Dark,
                        };
                        app.style_dirty = true;
                        app.persist_local_state();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .button(
                            RichText::new(format!(
                                "About & Version ({APP_VERSION_TAG}, git {APP_GIT_HASH})..."
                            ))
                            .strong(),
                        )
                        .clicked()
                    {
                        app.about_modal_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Check GitHub for Updates Now...").clicked() {
                        let ctx = ui.ctx().clone();
                        app.trigger_update_check(&ctx);
                        ui.close_menu();
                    }
                },
            );

            if app.flavor == AppFlavor::Study3458a {
                ui.menu_button(
                    RichText::new("Import Log v")
                        .size(12.6)
                        .strong()
                        .color(top_fg),
                    |ui| {
                        *ui.style_mut() = base_style.clone();
                        ui.set_min_width(310.0);
                        ui.label(
                            RichText::new("Import External 3458A Log / DSV")
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                        ui.separator();
                        for fmt in [
                            ExternalLogFormat::AutoDetect,
                            ExternalLogFormat::IanJohnstonWinGpib,
                            ExternalLogFormat::Tin3458aDiag,
                            ExternalLogFormat::XdevsX18Dsv,
                            ExternalLogFormat::XdevsLegacyKeyValDsv,
                            ExternalLogFormat::TestController,
                            ExternalLogFormat::GenericDelimited,
                        ] {
                            if ui.button(fmt.menu_label()).clicked() {
                                app.open_import_modal_for_format(fmt);
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        ui.menu_button("Save Example Import Template ->", |ui| {
                            ui.set_min_width(275.0);
                            for fmt in [
                                ExternalLogFormat::GenericDelimited,
                                ExternalLogFormat::IanJohnstonWinGpib,
                                ExternalLogFormat::Tin3458aDiag,
                                ExternalLogFormat::XdevsX18Dsv,
                                ExternalLogFormat::XdevsLegacyKeyValDsv,
                                ExternalLogFormat::TestController,
                            ] {
                                if ui.button(fmt.menu_label()).clicked() {
                                    app.save_import_format_template(fmt);
                                    ui.close_menu();
                                }
                            }
                        });
                    },
                );
            }

            // ⏺ REC Button
            let recording = cal5700_transport::BusMonitor::active_session_recording();
            let rec_btn_text = if let Some((_, frames, _)) = recording {
                format!("⏺ REC ({frames})")
            } else {
                "⏺ REC".to_string()
            };
            let rec_color = if recording.is_some() {
                pal.hv_danger
            } else {
                top_fg
            };
            if ui
                .button(RichText::new(rec_btn_text).color(rec_color).size(12.2))
                .on_hover_text("Start or stop live IEEE-488 session recording (.jsonl)")
                .clicked()
            {
                if recording.is_some() {
                    if let Some((p, _)) = cal5700_transport::BusMonitor::stop_session_recording() {
                        app.push_log(
                            cal5700_core::LogLevel::Success,
                            format!("Session recording saved to {}", p.display()),
                        );
                    }
                } else {
                    let ts_slug = chrono::Utc::now().format("%Y%m%d_%H%M%SZ");
                    let file_name = format!("{}_session_{}.jsonl", app.flavor.bin_name(), ts_slug);
                    let p = cal5700_transport::resolve_app_path(std::path::Path::new("diagnostics"))
                        .join(file_name);
                    cal5700_transport::BusMonitor::start_session_recording(p.clone());
                    app.push_log(
                        cal5700_core::LogLevel::Info,
                        format!("Started session recording to {}", p.display()),
                    );
                }
            }

            // Tools & Diagnostics Dropdown (keeps top bar clean and collision-free at all widths)
            ui.menu_button(
                RichText::new("Tools v")
                    .size(12.4)
                    .strong()
                    .color(top_fg),
                |ui| {
                    *ui.style_mut() = base_style.clone();
                    ui.set_min_width(270.0);
                    if ui
                        .button(RichText::new("Capture Debug Bundle (.diag.json + .log)").strong())
                        .clicked()
                    {
                        let _ = app.capture_full_debug_bundle();
                        ui.close_menu();
                    }
                    if ui
                        .checkbox(&mut app.show_pyvisa_drawer, "SCPI / PyVISA Snippet Drawer")
                        .changed()
                    {
                        ui.close_menu();
                    }
                    if app.flavor.is_calibrator_suite()
                        && ui
                            .checkbox(
                                &mut app.show_signal_path_strip,
                                "Signal Path Telemetry Strip",
                            )
                            .changed()
                    {
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("New Fresh Session...").clicked() {
                        app.fresh_session_modal_open = true;
                        ui.close_menu();
                    }
                },
            );

            // Self-contained Integrated Help button in 57xxCal, DatronCal, and 3458aStudy
            let help_lbl = match app.flavor {
                AppFlavor::Cal57xx | AppFlavor::Datron4708 => "Help & Wiring",
                AppFlavor::Study3458a => "Help",
            };
            let help_btn = egui::Button::new(
                RichText::new(help_lbl)
                    .size(12.2)
                    .strong()
                    .color(if pal.is_dark { Color32::from_rgb(167, 243, 208) } else { Color32::from_rgb(6, 78, 59) }),
            )
            .fill(if pal.is_dark { Color32::from_rgb(16, 48, 42) } else { Color32::from_rgb(209, 250, 229) })
            .stroke(Stroke::new(1.0_f32, if pal.is_dark { Color32::from_rgb(52, 211, 153) } else { Color32::from_rgb(16, 185, 129) }));
            if ui
                .add(help_btn)
                .on_hover_text(
                    "Open the self-contained Integrated Help & Reference Manual (built directly into this binary)",
                )
                .clicked()
            {
                let ctx = ui.ctx().clone();
                app.open_wiring_help_guide(&ctx, "#overview");
            }

            // Inline Top-Bar Run / Service / Pause Status Pill (keeps CentralPanel fixed without vertical jumping)
            if app.campaign_paused {
                let resume_btn = egui::Button::new(
                    RichText::new("⏸ PAUSED — Click to Resume")
                        .size(11.8)
                        .strong()
                        .color(if pal.is_dark {
                            Color32::from_rgb(254, 243, 199)
                        } else {
                            Color32::from_rgb(120, 53, 15)
                        }),
                )
                .fill(if pal.is_dark {
                    Color32::from_rgb(92, 45, 12)
                } else {
                    Color32::from_rgb(254, 243, 199)
                })
                .stroke(Stroke::new(1.1_f32, pal.weak));
                if ui
                    .add(resume_btn)
                    .on_hover_text(
                        "Current hardware measurement point finished cleanly; click to resume campaign",
                    )
                    .clicked()
                {
                    app.channels.set_paused(false);
                    app.campaign_paused = false;
                }
            } else if let Some((ref op_lbl, el_s, est_s)) = app.service_op_progress {
                let pill_txt = format!("⏺ {} ({}s / ~{}s)", Self::truncate_bar_text(op_lbl, 34), el_s, est_s);
                draw_pill(
                    ui,
                    &pill_txt,
                    Color32::WHITE,
                    if pal.is_dark {
                        Color32::from_rgb(14, 116, 144)
                    } else {
                        Color32::from_rgb(3, 105, 161)
                    },
                );
            } else if app.phase_status.3 {
                let mut run_txt = Self::truncate_bar_text(&app.phase_status.1, 38);
                if let Some((_, rem, _)) = app.settling_countdown {
                    run_txt.push_str(&format!(" ({rem:.0}s)"));
                }
                let run_btn = egui::Button::new(
                    RichText::new(format!("⏺ {run_txt}  ⏸"))
                        .size(11.8)
                        .strong()
                        .color(if pal.is_dark {
                            Color32::from_rgb(209, 250, 229)
                        } else {
                            Color32::from_rgb(6, 78, 59)
                        }),
                )
                .fill(if pal.is_dark {
                    Color32::from_rgb(12, 58, 38)
                } else {
                    Color32::from_rgb(209, 250, 229)
                })
                .stroke(Stroke::new(1.1_f32, pal.good));
                if ui
                    .add(run_btn)
                    .on_hover_text(format!(
                        "RUNNING: {}\nClick to pause cleanly after the current hardware point",
                        app.phase_status.1
                    ))
                    .clicked()
                {
                    app.campaign_paused = true;
                    app.channels.set_paused(true);
                }
            } else if app.cal72_active {
                let c72_txt = format!(
                    "⏺ {}",
                    Self::truncate_bar_text(&app.cal72_status_text, 36)
                );
                draw_pill(
                    ui,
                    &c72_txt,
                    if pal.is_dark {
                        Color32::from_rgb(209, 250, 229)
                    } else {
                        Color32::from_rgb(6, 78, 59)
                    },
                    if pal.is_dark {
                        Color32::from_rgb(12, 58, 38)
                    } else {
                        Color32::from_rgb(209, 250, 229)
                    },
                );
            }
            // Right-aligned Web Indicator + Drift Quick Actions + Theme/Digits/Zoom
            let right_cluster_w = if app.flavor == AppFlavor::Study3458a {
                680.0
            } else {
                455.0
            };
            if ui.available_size_before_wrap().x < right_cluster_w {
                ui.end_row();
            }
            let row = egui::vec2(
                ui.available_size_before_wrap().x,
                ui.spacing().interact_size.y,
            );
            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let zoom_btn = egui::Button::new(
                    RichText::new(format!("{:.0}%", app.ui_zoom * 100.0))
                        .size(12.2)
                        .color(top_fg),
                )
                .fill(inactive_tab_bg)
                .stroke(Stroke::new(1.0_f32, inactive_tab_border));
                if ui
                    .add(zoom_btn)
                    .on_hover_text("Click to cycle presets or hold Ctrl + Mouse Wheel anywhere to scale UI (75%..225%)")
                    .clicked()
                {
                    app.ui_zoom = if (app.ui_zoom - 0.75).abs() < 0.03 {
                        1.00
                    } else if (app.ui_zoom - 1.00).abs() < 0.03 {
                        1.15
                    } else if (app.ui_zoom - 1.15).abs() < 0.03 {
                        1.25
                    } else if (app.ui_zoom - 1.25).abs() < 0.03 {
                        1.50
                    } else {
                        0.75
                    };
                    app.style_dirty = true;
                    app.persist_local_state();
                }

                let theme_lbl = match app.theme_mode {
                    ThemeMode::Dark => "Dark",
                    ThemeMode::Light => "Light",
                };
                let t_btn = egui::Button::new(RichText::new(theme_lbl).size(12.2).color(top_fg))
                    .fill(inactive_tab_bg)
                    .stroke(Stroke::new(1.0_f32, inactive_tab_border));
                if ui
                    .add(t_btn)
                    .on_hover_text("Switch Dark / Light theme")
                    .clicked()
                {
                    app.theme_mode = match app.theme_mode {
                        ThemeMode::Dark => ThemeMode::Light,
                        ThemeMode::Light => ThemeMode::Dark,
                    };
                    app.style_dirty = true;
                    app.persist_local_state();
                }

                let fmt_lbl = if app.raw_scientific_readout {
                    "SCI"
                } else {
                    "ENG"
                };
                let d_btn = egui::Button::new(RichText::new(fmt_lbl).size(12.2).color(top_fg))
                    .fill(inactive_tab_bg)
                    .stroke(Stroke::new(1.0_f32, inactive_tab_border));
                if ui
                    .add(d_btn)
                    .on_hover_text("Toggle engineering vs scientific notation")
                    .clicked()
                {
                    app.raw_scientific_readout = !app.raw_scientific_readout;
                    app.persist_local_state();
                }

                // Clickable Web URL Pill + 1-Click Web/Service Config Button
                let web_cfg_btn = egui::Button::new(
                    RichText::new("Service")
                        .size(12.0)
                        .color(top_fg),
                )
                .fill(inactive_tab_bg)
                .stroke(Stroke::new(1.0_f32, inactive_tab_border));
                if ui
                    .add(web_cfg_btn)
                    .on_hover_text(
                        "Open Web & OS Service tab (configure localhost vs 0.0.0.0, port 6380, PIN 901, systemd & Windows Service)",
                    )
                    .clicked()
                {
                    app.open_web_and_service_tab();
                }

                let display_url = app
                    .clickable_lan_web_url()
                    .unwrap_or_else(|| app.clickable_local_web_url());
                if app.web_running_bind().is_some() {
                    let web_pill = egui::Button::new(
                        RichText::new(format!("{display_url} ↗"))
                            .monospace()
                            .size(12.0)
                            .strong()
                            .color(if pal.is_dark { Color32::from_rgb(74, 222, 128) } else { Color32::from_rgb(21, 128, 61) }),
                    )
                    .fill(if pal.is_dark { Color32::from_rgb(10, 42, 30) } else { Color32::from_rgb(220, 253, 230) })
                    .stroke(Stroke::new(1.0_f32, if pal.is_dark { Color32::from_rgb(34, 197, 94) } else { Color32::from_rgb(22, 163, 74) }));
                    let resp = ui.add(web_pill).on_hover_text(format!(
                        "Embedded Web Console LIVE at {display_url} (default PIN: 901) — Left-click to open in browser, Right-click to configure",
                    ));
                    if resp.clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&display_url));
                    } else if resp.secondary_clicked() {
                        app.open_web_and_service_tab();
                    }
                } else {
                    let (_, port_num) = app.web_security.host_and_port();
                    let web_off = egui::Button::new(
                        RichText::new(format!("Web: Off (:{port_num})"))
                            .monospace()
                            .size(12.0)
                            .color(top_muted),
                    )
                    .fill(inactive_tab_bg)
                    .stroke(Stroke::new(1.0_f32, inactive_tab_border));
                    let resp = ui.add(web_off).on_hover_text(format!(
                        "Embedded Web Console stopped ({display_url}, default PIN: 901) — Left-click to start & open in browser, Right-click or click 'Service' to configure",
                    ));
                    if resp.clicked() {
                        app.web_security.enabled = true;
                        app.start_or_restart_web_server();
                        let live_u = app
                            .clickable_lan_web_url()
                            .unwrap_or_else(|| app.clickable_local_web_url());
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&live_u));
                    } else if resp.secondary_clicked() {
                        app.open_web_and_service_tab();
                    }
                }

                // Right-bar Update Status / Check button (always visible in both 57xxCal and 3458aStudy)
                let (upd_txt, upd_fg, upd_bg, upd_border) = {
                    let guard = app
                        .update_check_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    match &*guard {
                        UpdateUiState::Idle => (
                            "Updates".to_string(),
                            top_fg,
                            inactive_tab_bg,
                            inactive_tab_border,
                        ),
                        UpdateUiState::Checking => (
                            "Checking…".to_string(),
                            if pal.is_dark { Color32::from_rgb(186, 230, 253) } else { Color32::from_rgb(3, 105, 161) },
                            if pal.is_dark { Color32::from_rgb(17, 44, 74) } else { Color32::from_rgb(224, 242, 254) },
                            if pal.is_dark { Color32::from_rgb(56, 189, 248) } else { Color32::from_rgb(2, 132, 199) },
                        ),
                        UpdateUiState::Checked(rep) => match rep.availability {
                            UpdateAvailability::UpdateAvailable => (
                                format!("Update {} ↑", rep.latest_tag),
                                if pal.is_dark { Color32::from_rgb(254, 243, 199) } else { Color32::from_rgb(146, 64, 14) },
                                if pal.is_dark { Color32::from_rgb(120, 53, 15) } else { Color32::from_rgb(254, 243, 199) },
                                if pal.is_dark { Color32::from_rgb(245, 158, 11) } else { Color32::from_rgb(217, 119, 6) },
                            ),
                            UpdateAvailability::UpToDate | UpdateAvailability::AheadOfRelease => (
                                format!("{APP_VERSION_TAG} ✓"),
                                if pal.is_dark { Color32::from_rgb(167, 243, 208) } else { Color32::from_rgb(6, 95, 70) },
                                if pal.is_dark { Color32::from_rgb(10, 42, 30) } else { Color32::from_rgb(209, 250, 229) },
                                if pal.is_dark { Color32::from_rgb(34, 197, 94) } else { Color32::from_rgb(16, 185, 129) },
                            ),
                        },
                        UpdateUiState::Failed { .. } => (
                            "Updates (!)".to_string(),
                            if pal.is_dark { Color32::from_rgb(253, 230, 138) } else { Color32::from_rgb(146, 64, 14) },
                            if pal.is_dark { Color32::from_rgb(66, 32, 6) } else { Color32::from_rgb(254, 243, 199) },
                            Color32::from_rgb(217, 119, 6),
                        ),
                    }
                };
                let upd_btn = egui::Button::new(
                    RichText::new(upd_txt).size(12.0).strong().color(upd_fg),
                )
                .fill(upd_bg)
                .stroke(Stroke::new(1.0_f32, upd_border));
                if ui
                    .add(upd_btn)
                    .on_hover_text(format!(
                        "Running {} {} (git {}) — click to open About & Check GitHub for Updates",
                        app.flavor.bin_name(),
                        APP_VERSION_TAG,
                        APP_GIT_HASH
                    ))
                    .clicked()
                {
                    let is_idle = matches!(
                        *app.update_check_state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()),
                        UpdateUiState::Idle
                    );
                    if is_idle {
                        let ctx = ui.ctx().clone();
                        app.trigger_update_check(&ctx);
                    } else {
                        app.about_modal_open = true;
                    }
                }

                if app.flavor == AppFlavor::Study3458a {
                    let one_shot = egui::Button::new(
                        RichText::new("Capture Cycle")
                            .size(12.2)
                            .strong()
                            .color(top_fg),
                    )
                    .fill(inactive_tab_bg)
                    .stroke(Stroke::new(1.0_f32, inactive_tab_border));
                    if ui.add_enabled(!app.cal72_polling_now, one_shot).clicked() {
                        let cfg = app.build_cal72_config();
                        app.persist_local_state();
                        let _ = app
                            .channels
                            .cmd_tx
                            .send(EngineCommand::TriggerCal72PollNow { config: cfg });
                    }

                    if app.cal72_active || app.cal72_polling_now {
                        let stop_btn = egui::Button::new(
                            RichText::new("STOP ALL (Esc)")
                                .size(12.4)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(220, 38, 38))
                        .stroke(Stroke::new(1.2_f32, Color32::from_rgb(248, 113, 113)));
                        if ui
                            .add(stop_btn)
                            .on_hover_text(
                                "Immediately aborts any active ACAL wait or scheduled cycle (< 250 ms) and returns 3458As to LOCAL",
                            )
                            .clicked()
                        {
                            app.channels.trigger_emergency_standby();
                            let _ = app.channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
                        }
                    } else {
                        let has_existing = app.cal72_slots.iter().any(|s| !s.samples.is_empty());
                        let start_lbl = if has_existing {
                            "Resume Session"
                        } else {
                            "Start Session"
                        };
                        let start_btn = egui::Button::new(
                            RichText::new(start_lbl)
                                .size(12.2)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(16, 163, 104));
                        if ui
                            .add(start_btn)
                            .on_hover_text(if has_existing {
                                "Resumes scheduled ACAL / CAL? polling while preserving your existing Day-0 CSV baseline"
                            } else {
                                "Starts scheduled ACAL / CAL? polling on all enabled 3458A units"
                            })
                            .clicked()
                        {
                            let cfg = app.build_cal72_config();
                            app.persist_local_state();
                            let _ = app.channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                                config: cfg,
                                capture_immediately: true,
                            });
                        }
                    }
                }
            });
        });
    }

    fn truncate_bar_text(s: &str, max_chars: usize) -> String {
        let count = s.chars().count();
        if count <= max_chars {
            s.to_string()
        } else {
            let head: String = s.chars().take(max_chars.saturating_sub(1)).collect();
            format!("{head}…")
        }
    }

    fn format_relative_stat(val: f64, ref_nom: Option<f64>) -> String {
        let Some(nom) = ref_nom.filter(|n| n.is_finite() && n.abs() > 1e-12) else {
            return String::new();
        };
        let ppm = ((val - nom) / nom.abs()) * 1e6;
        if !ppm.is_finite() {
            String::new()
        } else if ppm.abs() >= 1_000.0 {
            format!(" ({:+.3}%)", ppm / 10_000.0)
        } else {
            format!(" ({:+.2} ppm)", ppm)
        }
    }

    fn format_unknown_prompt(reason: &str) -> String {
        if reason.trim().is_empty() {
            "Poll Bench to verify hardware state".to_string()
        } else if reason.contains("Poll Bench") {
            reason.to_string()
        } else {
            format!("{reason} — Poll Bench to verify hardware state")
        }
    }

    /// Renders the Fluke 5700/5720/5730A + HP 3458A calibration readout bezels and Emergency Standby.
    pub fn show_calibration_deck(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let total_w = ui.available_width();
        let spacing = ui.spacing().item_spacing.x;
        let tight = total_w < 1100.0;
        let ctrl_w = if tight { 196.0_f32 } else { 232.0_f32 };
        // 24 px of slack covers the two cards' frame margins and strokes.
        let slack = if tight { 24.0 } else { 0.0 };
        let inst_w = ((total_w - ctrl_w - spacing * 2.0 - slack) * 0.5).max(260.0);
        // Pure stateless equal height for BOTH instrument bezels (never stacked, never fed back!).
        let deck_h = 124.0_f32;
        // Exact vertical Frame overhead = inner_margin (7 + 7 = 14.0) + stroke (1.2 + 1.2 = 2.4) = 16.4 px
        let inner_min_h = deck_h - 16.4_f32;

        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            // 1. Bench Local Release + Compact Emergency Standby Cluster (aligned top-to-bottom with bezels)
            ui.allocate_ui_with_layout(
                egui::vec2(ctrl_w, deck_h),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let any_connected = app.calibrator_state.is_some()
                        || app.meter_state.is_some()
                        || app.meter_5790a_state.is_some();
                    let is_locked = app.phase_status.3 || app.service_op_progress.is_some();
                    if ui
                        .add_enabled(
                            any_connected && !is_locked,
                            egui::Button::new(
                                RichText::new("Release Bench to Local (GTL)").size(11.8),
                            )
                            .min_size(egui::vec2(ui.available_width(), 34.0)),
                        )
                        .on_hover_text(
                            "Places calibrator in STBY, parks 5790A at 1000 V, restores 3458A TARM AUTO, and sends IEEE-488 GTL",
                        )
                        .clicked()
                    {
                        app.sync_config_from_forms();
                        let _ = app.channels.cmd_tx.send(EngineCommand::DisconnectBench {
                            config: app.config.clone(),
                        });
                    }

                    let stby_btn = egui::Button::new(
                        RichText::new("EMERGENCY STANDBY\n(Esc)")
                            .color(Color32::WHITE)
                            .size(13.0)
                            .strong(),
                    )
                    .fill(pal.hv_danger)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(egui::vec2(ui.available_width(), deck_h - 40.0));

                    if ui
                        .add(stby_btn)
                        .on_hover_text(
                            "Immediately sends STBY to the calibrator and halts any running phase",
                        )
                        .clicked()
                    {
                        app.channels.trigger_emergency_standby();
                    }
                },
            );

            ui.with_layout(egui::Layout::left_to_right(egui::Align::TOP), |ui| {
                // A floating scrollbar takes no height from the cards.
                ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
                egui::ScrollArea::horizontal()
                    .id_salt("deck_cards")
                    .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            // 2. Source Instrument Card — Fluke 5700 / 5720 / 5730A or Datron 4708 / 4808
                            ui.allocate_ui_with_layout(
                                egui::vec2(inst_w, deck_h),
                                egui::Layout::top_down(egui::Align::LEFT),
                                |ui| {
                                    ui.set_max_width(inst_w);
                                    Frame::NONE
                                        .fill(pal.readout_bg)
                                        .stroke(Stroke::new(1.2_f32, pal.border_strong))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(14, 7))
                                        .show(ui, |ui| {
                                            ui.set_width((inst_w - 28.0).max(200.0));
                                            ui.set_min_height(inner_min_h);
                                            ui.set_max_height(inner_min_h);
                                            if let Some(cs) = &app.calibrator_state {
                                                let is_unknown = matches!(cs.state_certainty, cal5700_instruments::HardwareStateCertainty::Unknown { .. }) || app.calibrator_unknown_reason.is_some();
                                                let is_local_unpolled = matches!(cs.state_certainty, cal5700_instruments::HardwareStateCertainty::LocalControlUnknown);

                                                ui.horizontal(|ui| {
                                                    let cal_hdr_lbl = if cs.serial.starts_with("Datron") || matches!(cs.model, cal5700_core::CalibratorModel::Datron4808 | cal5700_core::CalibratorModel::Datron4708) {
                                                        format!("{}  •  FW {}", model_display_str(cs.model), cs.firmware)
                                                    } else {
                                                        format!(
                                                            "{}  •  SN {}  ({})",
                                                            model_display_str(cs.model),
                                                            cs.serial,
                                                            cs.firmware
                                                        )
                                                    };
                                                    ui.label(
                                                        RichText::new(cal_hdr_lbl)
                                                        .size(12.2)
                                                        .strong()
                                                        .color(pal.text_secondary),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            if is_unknown {
                                                                draw_pill(
                                                                    ui,
                                                                    "STATE UNKNOWN",
                                                                    Color32::WHITE,
                                                                    pal.bad,
                                                                );
                                                            } else if is_local_unpolled {
                                                                draw_pill(
                                                                    ui,
                                                                    "LOCAL (UNPOLLED)",
                                                                    Color32::from_rgb(20, 20, 20),
                                                                    pal.weak,
                                                                );
                                                            } else if cs.high_voltage_active {
                                                                draw_pill(
                                                                    ui,
                                                                    "HV >100 V",
                                                                    Color32::WHITE,
                                                                    pal.bad,
                                                                );
                                                            } else if cs.operate {
                                                                draw_pill(
                                                                    ui,
                                                                    "OPERATE",
                                                                    Color32::from_rgb(20, 20, 20),
                                                                    pal.weak,
                                                                );
                                                            } else {
                                                                draw_pill(
                                                                    ui,
                                                                    "STANDBY",
                                                                    Color32::from_rgb(10, 30, 18),
                                                                    pal.good,
                                                                );
                                                            }
                                                        },
                                                    );
                                                });

                                                if is_unknown {
                                                    ui.label(
                                                        RichText::new("STATE UNKNOWN")
                                                            .monospace()
                                                            .size(20.0)
                                                            .strong()
                                                            .color(pal.bad),
                                                    );
                                                    let reason = match &cs.state_certainty {
                                                        cal5700_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                        _ => app.calibrator_unknown_reason.clone().unwrap_or_default(),
                                                    };
                                                    ui.label(
                                                        RichText::new(Self::format_unknown_prompt(&reason))
                                                            .size(13.2)
                                                            .color(pal.bad),
                                                    );
                                                } else if is_local_unpolled {
                                                    ui.label(
                                                        RichText::new("LOCAL CONTROL — STATE UNKNOWN")
                                                            .monospace()
                                                            .size(20.0)
                                                            .strong()
                                                            .color(pal.weak),
                                                    );
                                                    ui.label(
                                                        RichText::new("Front panel unlocked (GTL) — Poll Bench to read active state")
                                                            .size(13.2)
                                                            .color(pal.weak),
                                                    );
                                                } else {
                                                    ui.add_space(4.0);
                                                    let card_avail_w = ui.available_width();
                                                    ui.horizontal(|ui| {
                                                        let left_resp = ui.vertical(|ui| {
                                                            ui.spacing_mut().item_spacing.y = 5.0;
                                                            let disp_u =
                                                                cal5700_instruments::units::display_unit_symbol(
                                                                    &cs.output_unit,
                                                                );
                                                            let val_txt = if app.raw_scientific_readout {
                                                                format_metrology_reading(
                                                                    cs.output_value,
                                                                    disp_u,
                                                                    8,
                                                                    true,
                                                                    true,
                                                                )
                                                            } else {
                                                                format_setpoint(cs.output_value, disp_u)
                                                            };
                                                            let digit_col = if cs.high_voltage_active {
                                                                pal.bad
                                                            } else {
                                                                pal.source_digits
                                                            };

                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(val_txt)
                                                                        .monospace()
                                                                        .size(21.0)
                                                                        .strong()
                                                                        .color(digit_col),
                                                                )
                                                                .wrap_mode(egui::TextWrapMode::Extend),
                                                            );
                                                            if !cs.output_unit.eq_ignore_ascii_case("OHM")
                                                                && !cs.output_unit.eq_ignore_ascii_case("Ω")
                                                            {
                                                                ui.label(
                                                                    RichText::new(format_frequency(
                                                                        cs.frequency_hz,
                                                                    ))
                                                                    .size(12.5)
                                                                    .color(pal.text_secondary),
                                                                );
                                                            }
                                                        });

                                                        let left_w = left_resp.response.rect.width();
                                                        let center_gap = ((card_avail_w * 0.44) - left_w).clamp(16.0, 96.0);
                                                        ui.add_space(center_gap);

                                                        ui.vertical(|ui| {
                                                            ui.spacing_mut().item_spacing.y = 5.0;
                                                            let human_range = cal5700_instruments::units::human_calibrator_range_label(
                                                                &cs.active_range,
                                                            );
                                                            let range_lbl = if cs.range_locked {
                                                                RichText::new(format!(
                                                                    "Range: {} [LOCKED]",
                                                                    human_range
                                                                ))
                                                                .color(pal.good)
                                                            } else {
                                                                RichText::new(format!(
                                                                    "Range: {} [AUTO]",
                                                                    human_range
                                                                ))
                                                                .color(pal.weak)
                                                            };
                                                            ui.label(range_lbl.size(12.8));

                                                            let sense_lbl = if cs.ext_sense { "4W External" } else { "2W Internal" };
                                                            let guard_lbl = if cs.ext_guard { "External" } else { "Internal" };
                                                            ui.label(RichText::new(format!("Sense: {}  •  Guard: {}", sense_lbl, guard_lbl)).size(12.8).color(pal.text_secondary));

                                                            let uncert_lbl = if let Some(u) = cs.live_uncert_ppm {
                                                                format!("±{:.2} ppm", u)
                                                            } else {
                                                                "UNKNOWN".to_string()
                                                            };
                                                            if cs.serial.starts_with("Datron")
                                                                || app.flavor == AppFlavor::Datron4708
                                                            {
                                                                let w_lbl = match cs.cal_switch_enabled {
                                                                    Some(true) => "W1 (Cal Enable)",
                                                                    Some(false) => "W0 (Run)",
                                                                    None => "UNKNOWN",
                                                                };
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "Source Uncert: {}  •  Mode: {}",
                                                                        uncert_lbl, w_lbl
                                                                    ))
                                                                    .size(12.8)
                                                                    .color(pal.text_secondary),
                                                                );
                                                            } else {
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "Source Uncert: {}  •  Post: {}",
                                                                        uncert_lbl, cs.cur_post
                                                                    ))
                                                                    .size(12.8)
                                                                    .color(pal.text_secondary),
                                                                );
                                                            }
                                                        });
                                                    });
                                                }
                                            } else {
                                                let offline_title = match app.flavor {
                                                    AppFlavor::Datron4708 => "Datron / Wavetek 4708 / 4808 Calibrator",
                                                    _ => "Fluke 5700 / 5720 / 5730A Calibrator",
                                                };
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(offline_title)
                                                            .size(12.2)
                                                            .strong()
                                                            .color(pal.text_secondary),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            draw_pill(
                                                                ui,
                                                                "OFFLINE",
                                                                pal.text_secondary,
                                                                pal.border_strong,
                                                            );
                                                        },
                                                    );
                                                });
                                                ui.label(
                                                    RichText::new("Not Connected")
                                                        .monospace()
                                                        .size(21.0)
                                                        .color(pal.text_muted),
                                                );
                                                ui.label(
                                                    RichText::new(
                                                        "Configure gateway in '1. Bench Connection' and Poll Bench.",
                                                    )
                                                    .size(12.0)
                                                    .color(pal.text_muted),
                                                );
                                            }
                                        });
                                },
                            );

                            // 2. Reference DMM Card — HP / Keysight 3458A
                            ui.allocate_ui_with_layout(
                                egui::vec2(inst_w, deck_h),
                                egui::Layout::top_down(egui::Align::LEFT),
                                |ui| {
                                    ui.set_max_width(inst_w);
                                    Frame::NONE
                                        .fill(pal.readout_bg)
                                        .stroke(Stroke::new(1.2_f32, pal.border_strong))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(14, 7))
                                        .show(ui, |ui| {
                                            ui.set_width((inst_w - 28.0).max(200.0));
                                            ui.set_min_height(inner_min_h);
                                            ui.set_max_height(inner_min_h);
                                            // Single Reference Meter Bezel: auto-follows active meter (3458A vs 5790A) with 1-click toggle when both exist
                                            let both_meters_available =
                                                app.meter_state.is_some() && app.meter_5790a_state.is_some();
                                            let show_5790a_now = (app.active_meter_bezel_5790a
                                                && app.meter_5790a_state.is_some())
                                                || (app.meter_state.is_none()
                                                    && app.meter_5790a_state.is_some());
                                            let ref_nom_opt = app
                                                .calibrator_state
                                                .as_ref()
                                                .filter(|c| c.operate)
                                                .map(|c| c.output_value)
                                                .or_else(|| app.live_pre_samples.last().map(|s| s.nominal));

                                            if !show_5790a_now {
                                                if let Some(ms) = &app.meter_state {
                                                    let is_unknown = matches!(
                                                        ms.state_certainty,
                                                        cal5700_instruments::HardwareStateCertainty::Unknown { .. }
                                                    );
                                                    let is_local_unpolled = matches!(
                                                        ms.state_certainty,
                                                        cal5700_instruments::HardwareStateCertainty::LocalControlUnknown
                                                    );

                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(ui.available_width(), 20.0),
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            if both_meters_available
                                                                && ui
                                                                    .small_button("5790A ⇄")
                                                                    .on_hover_text("Switch meter bezel view to Fluke 5790A")
                                                                    .clicked()
                                                            {
                                                                app.active_meter_bezel_5790a = true;
                                                            }
                                                            if is_unknown {
                                                                draw_pill(
                                                                    ui,
                                                                    "STATE UNKNOWN",
                                                                    Color32::WHITE,
                                                                    pal.bad,
                                                                );
                                                            } else if is_local_unpolled {
                                                                draw_pill(
                                                                    ui,
                                                                    "LOCAL (UNPOLLED)",
                                                                    Color32::from_rgb(20, 20, 20),
                                                                    pal.weak,
                                                                );
                                                            } else if let Some(t) = ms.internal_temp_c {
                                                                if ms.acal_recommended() {
                                                                    draw_pill(
                                                                        ui,
                                                                        &format!("{t:.1}°C • ACAL DUE"),
                                                                        Color32::from_rgb(20, 20, 20),
                                                                        pal.weak,
                                                                    );
                                                                } else {
                                                                    draw_pill(
                                                                        ui,
                                                                        &format!("{t:.1}°C • ACAL OK"),
                                                                        Color32::from_rgb(10, 30, 18),
                                                                        pal.good,
                                                                    );
                                                                }
                                                            }
                                                            ui.with_layout(
                                                                egui::Layout::left_to_right(egui::Align::Center),
                                                                |ui| {
                                                                    ui.style_mut().wrap_mode =
                                                                        Some(egui::TextWrapMode::Truncate);
                                                                    ui.label(
                                                                        RichText::new(if ms.id_string.is_empty() {
                                                                            "HP 3458A"
                                                                        } else {
                                                                            &ms.id_string
                                                                        })
                                                                        .size(12.2)
                                                                        .strong()
                                                                        .color(pal.text_secondary),
                                                                    );
                                                                    if !is_unknown && !is_local_unpolled {
                                                                        let is_high_z = ms.active_function == "DCV"
                                                                            && ms.meter_range <= 10.0;
                                                                        let zin_txt = if is_high_z {
                                                                            "Zin >10 GΩ"
                                                                        } else {
                                                                            "Zin 10 MΩ"
                                                                        };
                                                                        let zin_col = if is_high_z {
                                                                            pal.good
                                                                        } else {
                                                                            pal.text_secondary
                                                                        };
                                                                        ui.label(
                                                                            RichText::new(format!("• {zin_txt}"))
                                                                                .size(12.0)
                                                                                .color(zin_col),
                                                                        );
                                                                        let rng_str =
                                                                            cal5700_instruments::units::format_trimmed_value(
                                                                                ms.meter_range,
                                                                                6,
                                                                            );
                                                                        let hdr_detail = if ms.target_reads > 0 {
                                                                            format!(
                                                                                "• {} ({} NPLC) • Rng {} • {}/{}",
                                                                                ms.active_function,
                                                                                ms.nplc,
                                                                                rng_str,
                                                                                ms.current_read_index,
                                                                                ms.target_reads
                                                                            )
                                                                        } else {
                                                                            format!(
                                                                                "• {} ({} NPLC) • Rng {}",
                                                                                ms.active_function, ms.nplc, rng_str
                                                                            )
                                                                        };
                                                                        ui.label(
                                                                            RichText::new(hdr_detail)
                                                                                .size(12.0)
                                                                                .strong()
                                                                                .color(pal.text_primary),
                                                                        );
                                                                    }
                                                                },
                                                            );
                                                        },
                                                    );

                                                    if is_unknown {
                                                        ui.label(
                                                            RichText::new("STATE UNKNOWN")
                                                                .monospace()
                                                                .size(20.0)
                                                                .strong()
                                                                .color(pal.bad),
                                                        );
                                                        let reason = match &ms.state_certainty {
                                                            cal5700_instruments::HardwareStateCertainty::Unknown {
                                                                reason,
                                                            } => reason.clone(),
                                                            _ => String::new(),
                                                        };
                                                        ui.label(
                                                            RichText::new(Self::format_unknown_prompt(&reason))
                                                                .size(13.0)
                                                                .color(pal.bad),
                                                        );
                                                    } else if is_local_unpolled {
                                                        ui.label(
                                                            RichText::new("LOCAL CONTROL — STATE UNKNOWN")
                                                                .monospace()
                                                                .size(20.0)
                                                                .strong()
                                                                .color(pal.weak),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                "Front panel unlocked (GTL) — Poll Bench to read active state",
                                                            )
                                                            .size(13.0)
                                                            .color(pal.weak),
                                                        );
                                                    } else {
                                                        let has_stats =
                                                            ms.rolling_mean.is_some() && ms.latest_reading.is_some();
                                                        let unit_hint = match ms.active_function.as_str() {
                                                            "OHM" | "OHMF" => "OHM",
                                                            "DCI" | "ACI" => "A",
                                                            _ => "V",
                                                        };

                                                        let rdg_txt = match ms.latest_reading {
                                                            Some(v) => format_metrology_reading(
                                                                v,
                                                                unit_hint,
                                                                9,
                                                                true,
                                                                app.raw_scientific_readout,
                                                            ),
                                                            None => "Armed (Wait)".to_string(),
                                                        };
                                                        let stat_with_rel = |name: &str, value: Option<f64>| {
                                                            value.map(|v| {
                                                                let abs_s = format_metrology_reading(
                                                                    v,
                                                                    unit_hint,
                                                                    8,
                                                                    true,
                                                                    app.raw_scientific_readout,
                                                                );
                                                                let rel_s = Self::format_relative_stat(v, ref_nom_opt);
                                                                format!("{name:<7}{abs_s}{rel_s}")
                                                            })
                                                        };
                                                        let mono_width = |ui: &egui::Ui, text: &str, size: f32| {
                                                            ui.painter()
                                                                .layout_no_wrap(
                                                                    text.to_string(),
                                                                    egui::FontId::monospace(size),
                                                                    pal.text_primary,
                                                                )
                                                                .size()
                                                                .x
                                                        };
                                                        let stats_beside = has_stats && {
                                                            let widest = stat_with_rel("Max:", ms.rolling_max)
                                                                .map_or(0.0, |s| mono_width(ui, &s, 11.4));
                                                            mono_width(ui, &rdg_txt, 20.5)
                                                                + 12.0
                                                                + ui.spacing().item_spacing.x * 2.0
                                                                + widest
                                                                <= ui.available_width()
                                                        };

                                                        ui.horizontal(|ui| {
                                                            ui.vertical(|ui| {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(rdg_txt)
                                                                            .monospace()
                                                                            .size(20.5)
                                                                            .strong()
                                                                            .color(pal.meter_digits),
                                                                    )
                                                                    .wrap_mode(egui::TextWrapMode::Extend),
                                                                );

                                                                let mut sub_bits = Vec::new();
                                                                if has_stats {
                                                                    if let Some(sp) = ms.spread_ppm {
                                                                        sub_bits.push(format!("Spread ±{sp:.2} ppm"));
                                                                    }
                                                                }
                                                                if ms.active_function == "ACV"
                                                                    || ms.active_function == "ACI"
                                                                {
                                                                    if let Some(fh) = app
                                                                        .latest_measured_freq_hz
                                                                        .filter(|&f| f > 0.0)
                                                                    {
                                                                        sub_bits.push(format!(
                                                                            "Freq {}",
                                                                            format_frequency(fh)
                                                                        ));
                                                                    }
                                                                }
                                                                if !sub_bits.is_empty() {
                                                                    ui.label(
                                                                        RichText::new(sub_bits.join("  •  "))
                                                                            .size(12.2)
                                                                            .color(pal.text_secondary),
                                                                    );
                                                                }

                                                                let line_hz = 60.0_f64;
                                                                let aperture_ms = ms.nplc * 1000.0 / line_hz;
                                                                let mut timing_str =
                                                                    if let Some(actual_ms) = ms.measured_sample_ms {
                                                                        format!(
                                                                            "{} NPLC ({:.1} ms/sa)",
                                                                            ms.nplc, actual_ms
                                                                        )
                                                                    } else {
                                                                        format!(
                                                                            "{} NPLC ({:.1} ms)",
                                                                            ms.nplc, aperture_ms
                                                                        )
                                                                    };
                                                                if ms.ocomp_on {
                                                                    timing_str.push_str(" • OCOMP");
                                                                }
                                                                if ms.active_function == "ACV"
                                                                    || ms.active_function == "ACI"
                                                                {
                                                                    timing_str.push_str(&format!(" • {}", ms.acv_mode));
                                                                }
                                                                ui.label(
                                                                    RichText::new(timing_str)
                                                                        .size(11.8)
                                                                        .color(pal.text_secondary),
                                                                );
                                                            });

                                                            if stats_beside {
                                                                ui.add_space(12.0);
                                                                ui.vertical(|ui| {
                                                                    ui.spacing_mut().item_spacing.y = 1.5;
                                                                    for (opt_line, col) in [
                                                                        (stat_with_rel("Mean:", ms.rolling_mean), pal.text_primary),
                                                                        (stat_with_rel("Med:", ms.rolling_median), pal.source_digits),
                                                                        (stat_with_rel("Min:", ms.rolling_min), pal.source_digits),
                                                                        (stat_with_rel("Max:", ms.rolling_max), pal.source_digits),
                                                                    ] {
                                                                        if let Some(s) = opt_line {
                                                                            ui.label(
                                                                                RichText::new(s)
                                                                                    .monospace()
                                                                                    .size(11.4)
                                                                                    .color(col),
                                                                            );
                                                                        }
                                                                    }
                                                                });
                                                            } else if has_stats {
                                                                if let Some(mean_s) =
                                                                    stat_with_rel("Mean:", ms.rolling_mean)
                                                                {
                                                                    let tip_lines: Vec<String> = [
                                                                        stat_with_rel("Med:", ms.rolling_median),
                                                                        stat_with_rel("Min:", ms.rolling_min),
                                                                        stat_with_rel("Max:", ms.rolling_max),
                                                                    ]
                                                                    .into_iter()
                                                                    .flatten()
                                                                    .collect();
                                                                    ui.label(
                                                                        RichText::new(mean_s)
                                                                            .monospace()
                                                                            .size(11.4)
                                                                            .color(pal.text_primary),
                                                                    )
                                                                    .on_hover_text(tip_lines.join("\n"));
                                                                }
                                                            }
                                                        });
                                                    }
                                                } else {
                                                    ui.horizontal(|ui| {
                                                        ui.label(
                                                            RichText::new("HP / Keysight 3458A Reference DMM")
                                                                .size(12.2)
                                                                .strong()
                                                                .color(pal.text_secondary),
                                                        );
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(egui::Align::Center),
                                                            |ui| {
                                                                draw_pill(
                                                                    ui,
                                                                    "OFFLINE",
                                                                    pal.text_secondary,
                                                                    pal.border_strong,
                                                                );
                                                            },
                                                        );
                                                    });
                                                    ui.label(
                                                        RichText::new("Not Connected")
                                                            .monospace()
                                                            .size(21.0)
                                                            .color(pal.text_muted),
                                                    );
                                                    ui.label(
                                                        RichText::new(
                                                            "HPL mode (ID?, TEMP?, ACAL, 8.5-digit TARM SGL)",
                                                        )
                                                        .size(12.0)
                                                        .color(pal.text_muted),
                                                    );
                                                }
                                            } else if let Some(fs) = &app.meter_5790a_state {
                                                let is_unknown = matches!(
                                                    fs.state_certainty,
                                                    cal5700_instruments::HardwareStateCertainty::Unknown { .. }
                                                );
                                                let is_local_unpolled = matches!(
                                                    fs.state_certainty,
                                                    cal5700_instruments::HardwareStateCertainty::LocalControlUnknown
                                                );
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "Fluke 5790A  •  SN {}  (FW {})",
                                                            fs.serial, fs.main_fw
                                                        ))
                                                        .size(12.2)
                                                        .strong()
                                                        .color(pal.text_secondary),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            if both_meters_available
                                                                && ui
                                                                    .small_button("3458A ⇄")
                                                                    .on_hover_text("Switch meter bezel view to HP 3458A")
                                                                    .clicked()
                                                            {
                                                                app.active_meter_bezel_5790a = false;
                                                            }
                                                            if is_unknown {
                                                                draw_pill(
                                                                    ui,
                                                                    "STATE UNKNOWN",
                                                                    Color32::WHITE,
                                                                    pal.bad,
                                                                );
                                                            } else if is_local_unpolled {
                                                                draw_pill(
                                                                    ui,
                                                                    "LOCAL (UNPOLLED)",
                                                                    Color32::from_rgb(20, 20, 20),
                                                                    pal.weak,
                                                                );
                                                            } else if fs.status_code != 0 {
                                                                draw_pill(
                                                                    ui,
                                                                    &format!("FAULT {}", fs.status_code),
                                                                    Color32::WHITE,
                                                                    pal.bad,
                                                                );
                                                            } else {
                                                                draw_pill(
                                                                    ui,
                                                                    "ACTIVE AC STD",
                                                                    Color32::from_rgb(10, 30, 18),
                                                                    pal.good,
                                                                );
                                                            }
                                                        },
                                                    );
                                                });

                                                if is_unknown {
                                                    ui.label(
                                                        RichText::new("STATE UNKNOWN")
                                                            .monospace()
                                                            .size(20.0)
                                                            .strong()
                                                            .color(pal.bad),
                                                    );
                                                    let reason = match &fs.state_certainty {
                                                        cal5700_instruments::HardwareStateCertainty::Unknown {
                                                            reason,
                                                        } => reason.clone(),
                                                        _ => String::new(),
                                                    };
                                                    ui.label(
                                                        RichText::new(Self::format_unknown_prompt(&reason))
                                                            .size(13.0)
                                                            .color(pal.bad),
                                                    );
                                                } else if is_local_unpolled {
                                                    ui.label(
                                                        RichText::new("LOCAL CONTROL — STATE UNKNOWN")
                                                            .monospace()
                                                            .size(20.0)
                                                            .strong()
                                                            .color(pal.weak),
                                                    );
                                                    ui.label(
                                                        RichText::new(
                                                            "Front panel unlocked (GTL) — Poll Bench to read active state",
                                                        )
                                                        .size(13.0)
                                                        .color(pal.weak),
                                                    );
                                                } else {
                                                    ui.add_space(4.0);
                                                    ui.horizontal(|ui| {
                                                        ui.vertical(|ui| {
                                                            ui.spacing_mut().item_spacing.y = 4.5;
                                                            let val_txt = format_metrology_reading(
                                                                fs.latest_volts,
                                                                "V",
                                                                8,
                                                                true,
                                                                app.raw_scientific_readout,
                                                            );
                                                            let rel_txt =
                                                                Self::format_relative_stat(fs.latest_volts, ref_nom_opt);
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(val_txt)
                                                                        .monospace()
                                                                        .size(21.0)
                                                                        .strong()
                                                                        .color(pal.meter_digits),
                                                                )
                                                                .wrap_mode(egui::TextWrapMode::Extend),
                                                            );
                                                            let freq_line = if fs.latest_freq_hz > 0.0 {
                                                                format!(
                                                                    "Measured Freq: {}{}",
                                                                    format_frequency(fs.latest_freq_hz),
                                                                    rel_txt
                                                                )
                                                            } else if !rel_txt.is_empty() {
                                                                format!("Dev:{rel_txt}")
                                                            } else {
                                                                "DC / Standby".to_string()
                                                            };
                                                            ui.label(
                                                                RichText::new(freq_line)
                                                                    .size(12.5)
                                                                    .color(pal.text_secondary),
                                                            );
                                                        });
                                                        ui.add_space(18.0);
                                                        ui.vertical(|ui| {
                                                            ui.spacing_mut().item_spacing.y = 4.5;
                                                            let range_lbl = if fs.range_locked {
                                                                format!("{} V [LOCKED]", fs.active_range_v)
                                                            } else {
                                                                format!("{} V [AUTO]", fs.active_range_v)
                                                            };
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "Input: {}  •  Range: {}",
                                                                    fs.active_input, range_lbl
                                                                ))
                                                                .size(12.8)
                                                                .color(pal.text_primary),
                                                            );
                                                            let ext_guard = if fs.ext_guard {
                                                                "EXTGUARD"
                                                            } else {
                                                                "INTGUARD"
                                                            };
                                                            let hires_lbl = if fs.hires {
                                                                "HIRES ON"
                                                            } else {
                                                                "HIRES OFF"
                                                            };
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "DFILT: {}  •  {}  •  {}",
                                                                    fs.filter_mode, ext_guard, hires_lbl
                                                                ))
                                                                .size(12.6)
                                                                .color(pal.text_secondary),
                                                            );
                                                            let uncert_str = if let Some(u) = fs.live_uncert_ppm {
                                                                format!("±{:.2} ppm", u)
                                                            } else {
                                                                "UNKNOWN".to_string()
                                                            };
                                                            ui.label(
                                                                RichText::new(format!("5790A UNCERT?: {uncert_str}"))
                                                                    .size(12.6)
                                                                    .color(pal.text_secondary),
                                                            );
                                                        });
                                                    });
                                                }
                                            }
                                        });
                                },
                            );
                        });
                    });
            });
        });
    }
}
