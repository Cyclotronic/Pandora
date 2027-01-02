//! Slide-Out Global Options & State Drawer (`OptionsDrawerPanel`).
//!
//! Houses global display, notation, configuration, diagnostics, updates, and background
//! service controls in a non-modal docked right-side drawer so primary telemetry and charts
//! stay visible while adjusting preferences. Every control explicitly communicates its exact
//! current state and provides symmetric start/stop or install/uninstall actions.

use crate::app::Cal5700App;
use crate::panels::service_panel::ServicePanel;
use crate::service_manager::{OsServiceAction, OsServiceState};
use crate::theme::{card_frame, draw_pill, DisplayTheme, Palette, ThemeMode};
use crate::updater::{
    UpdateAvailability, UpdateUiState, APP_GIT_HASH, APP_VERSION_TAG, RELEASES_WEB_URL,
};
use crate::AppFlavor;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use pandora_core::{LogLevel, DEFAULT_WEB_PIN};

pub struct OptionsDrawerPanel;

impl OptionsDrawerPanel {
    /// Renders an unambiguous `[ Dark | Light ]` segmented selector where clicking `"Dark"`
    /// activates Dark mode and clicking `"Light"` activates Light mode, while visually
    /// highlighting whichever theme is currently active.
    pub fn show_theme_segmented(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let is_dark = app.theme_mode == ThemeMode::Dark;
        Frame::NONE
            .fill(if pal.is_dark {
                Color32::from_rgb(18, 24, 36)
            } else {
                Color32::from_rgb(226, 232, 240)
            })
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(3, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let dark_btn = egui::Button::new(
                        RichText::new(if is_dark { "● Dark" } else { "Dark" })
                            .size(12.0)
                            .strong()
                            .color(if is_dark {
                                Color32::WHITE
                            } else {
                                pal.text_secondary
                            }),
                    )
                    .fill(if is_dark {
                        Color32::from_rgb(2, 132, 199)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if is_dark {
                        Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248))
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(4));
                    let dark_r = ui.add(dark_btn).on_hover_text(if is_dark {
                        "Dark theme is currently active"
                    } else {
                        "Click to switch to Obsidian Dark theme"
                    });
                    if dark_r.clicked() && app.theme_mode != ThemeMode::Dark {
                        app.theme_mode = ThemeMode::Dark;
                        app.style_dirty = true;
                        app.persist_local_state();
                    }

                    let light_btn = egui::Button::new(
                        RichText::new(if !is_dark { "● Light" } else { "Light" })
                            .size(12.0)
                            .strong()
                            .color(if !is_dark {
                                Color32::from_rgb(15, 23, 42)
                            } else {
                                pal.text_secondary
                            }),
                    )
                    .fill(if !is_dark {
                        Color32::from_rgb(255, 255, 255)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if !is_dark {
                        Stroke::new(1.0_f32, Color32::from_rgb(2, 132, 199))
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(4));
                    let light_r = ui.add(light_btn).on_hover_text(if !is_dark {
                        "Light theme is currently active"
                    } else {
                        "Click to switch to High-Contrast Light theme"
                    });
                    if light_r.clicked() && app.theme_mode != ThemeMode::Light {
                        app.theme_mode = ThemeMode::Light;
                        app.style_dirty = true;
                        app.persist_local_state();
                    }
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(
                            egui::Id::new("theme_segmented_rects"),
                            (dark_r.rect, light_r.rect),
                        );
                    });
                });
            });
    }

    /// Renders a compact `[ Timestamp | Elapsed ]` time-axis toggle that persists to local state
    /// and resets plot bounds so all time-series charts re-fit immediately.
    pub fn show_time_axis_segmented(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let mut mode = app.graph_time_axis_mode;
        if crate::theme::show_time_axis_mode_segmented(&mut mode, ui, pal) {
            app.set_graph_time_axis_mode(mode);
        }
    }

    /// Renders an unambiguous `[ ENG | SCI ]` segmented selector where clicking `"ENG"`
    /// selects Engineering notation (`10³` SI prefixes) and clicking `"SCI"` selects
    /// Scientific notation (`1.234E+01`), clearly showing the active mode.
    pub fn show_notation_segmented(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let is_sci = app.raw_scientific_readout;
        Frame::NONE
            .fill(if pal.is_dark {
                Color32::from_rgb(18, 24, 36)
            } else {
                Color32::from_rgb(226, 232, 240)
            })
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(3, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let eng_btn = egui::Button::new(
                        RichText::new(if !is_sci { "● ENG" } else { "ENG" })
                            .size(12.0)
                            .strong()
                            .color(if !is_sci {
                                Color32::WHITE
                            } else {
                                pal.text_secondary
                            }),
                    )
                    .fill(if !is_sci {
                        Color32::from_rgb(2, 132, 199)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if !is_sci {
                        Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248))
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(4));
                    let eng_r = ui.add(eng_btn).on_hover_text(if !is_sci {
                        "Engineering SI-unit notation active (V, mV, µV, kΩ)"
                    } else {
                        "Click to switch readouts to Engineering SI-unit notation"
                    });
                    if eng_r.clicked() && app.raw_scientific_readout {
                        app.raw_scientific_readout = false;
                        app.persist_local_state();
                    }

                    let sci_btn = egui::Button::new(
                        RichText::new(if is_sci { "● SCI" } else { "SCI" })
                            .size(12.0)
                            .strong()
                            .color(if is_sci {
                                Color32::WHITE
                            } else {
                                pal.text_secondary
                            }),
                    )
                    .fill(if is_sci {
                        Color32::from_rgb(2, 132, 199)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if is_sci {
                        Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248))
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(4));
                    let sci_r = ui.add(sci_btn).on_hover_text(if is_sci {
                        "Scientific exponent notation active (+1.0000000E+01)"
                    } else {
                        "Click to switch readouts to Scientific exponent notation"
                    });
                    if sci_r.clicked() && !app.raw_scientific_readout {
                        app.raw_scientific_readout = true;
                        app.persist_local_state();
                    }
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(
                            egui::Id::new("notation_segmented_rects"),
                            (eng_r.rect, sci_r.rect),
                        );
                    });
                });
            });
    }

    pub fn show(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.options_drawer_open {
            return;
        }
        if !app.service_status_queried_once {
            app.service_status_queried_once = true;
            if app.screenshot_tour.is_none() {
                ServicePanel::refresh_service_status_async(app, ctx);
            }
        }

        let mut close_drawer = false;
        egui::SidePanel::right("global_options_drawer")
            .resizable(true)
            .default_width(390.0)
            .width_range(330.0..=540.0)
            .frame(
                Frame::NONE
                    .fill(pal.rail_bg)
                    .inner_margin(Margin::symmetric(14, 10))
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
                            RichText::new(
                                "Display, notation, config, updates & background services",
                            )
                            .size(11.6)
                            .color(pal.text_muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new("Close ✕").strong())
                            .on_hover_text("Close the Global Options slide-out panel")
                            .clicked()
                        {
                            close_drawer = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .id_salt("global_options_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        Self::show_appearance_and_layout_card(app, ctx, ui, pal);
                        ui.add_space(10.0);
                        Self::show_service_and_web_card(app, ctx, ui, pal, &mut close_drawer);
                        ui.add_space(10.0);
                        Self::show_config_and_diagnostics_card(app, ui, pal, &mut close_drawer);
                        ui.add_space(10.0);
                        Self::show_updates_and_about_card(app, ctx, ui, pal, &mut close_drawer);
                        ui.add_space(8.0);
                    });
            });

        if close_drawer {
            app.options_drawer_open = false;
        }
    }

    fn show_appearance_and_layout_card(
        app: &mut Cal5700App,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        pal: &Palette,
    ) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Appearance, Notation & Panels")
                    .size(13.8)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(6.0);

            // Theme row
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Color Theme:").strong());
                Self::show_theme_segmented(app, ui, pal);
            });

            ui.add_space(5.0);

            // Notation row
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Number Format:").strong());
                Self::show_notation_segmented(app, ui, pal);
                ui.label(
                    RichText::new(if app.raw_scientific_readout {
                        "(Scientific 10ⁿ)"
                    } else {
                        "(Engineering SI)"
                    })
                    .size(11.6)
                    .color(pal.text_muted),
                );
            });

            ui.add_space(5.0);

            // Time-Series X-Axis Mode row
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Time-Series X-Axis:").strong());
                Self::show_time_axis_segmented(app, ui, pal);
                ui.label(
                    RichText::new(match app.graph_time_axis_mode {
                        pandora_core::GraphTimeAxisMode::Timestamp => "(Record UTC Timestamp)",
                        pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
                            "(Elapsed Since Epoch)"
                        }
                    })
                    .size(11.6)
                    .color(pal.text_muted),
                );
            });

            if app.flavor.is_calibrator_suite() {
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Live Readout Bezel:").strong());
                    crate::theme::combo_box("opt_drawer_disp_theme")
                        .selected_text(app.display_theme.short_label())
                        .width(210.0)
                        .show_ui(ui, |ui| {
                            for dt in DisplayTheme::ALL {
                                if ui
                                    .selectable_value(&mut app.display_theme, dt, dt.menu_label())
                                    .changed()
                                {
                                    app.persist_local_state();
                                }
                            }
                        });
                });
            }

            ui.add_space(6.0);

            // UI Scale / Zoom row
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("UI Scale:").strong());
                for &(z, lbl) in &[
                    (0.85_f32, "85%"),
                    (1.00_f32, "100%"),
                    (1.15_f32, "115%"),
                    (1.25_f32, "125%"),
                    (1.50_f32, "150%"),
                ] {
                    let active = (app.ui_zoom - z).abs() < 0.03;
                    if ui.selectable_label(active, lbl).clicked() {
                        app.ui_zoom = z;
                        app.style_dirty = true;
                        app.persist_local_state();
                    }
                }
                let mut pct = app.ui_zoom * 100.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut pct)
                            .speed(1.0)
                            .range(75.0..=225.0)
                            .fixed_decimals(0)
                            .suffix("%"),
                    )
                    .on_hover_text("Tip: Hold Ctrl + Mouse Wheel anywhere to scale UI")
                    .changed()
                {
                    app.ui_zoom = (pct / 100.0).clamp(0.75, 2.25);
                    app.style_dirty = true;
                    app.persist_local_state();
                }
            });

            ui.add_space(5.0);

            // User-selectable UI Font Family row
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("UI Font:").strong());
                crate::theme::combo_box("opt_drawer_ui_font_family")
                    .selected_text(app.ui_font_family.label())
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for fam in crate::theme::UiFontFamily::ALL {
                            if ui
                                .selectable_value(&mut app.ui_font_family, fam, fam.label())
                                .changed()
                            {
                                app.applied_ui_font = None;
                                app.style_dirty = true;
                                app.persist_local_state();
                            }
                        }
                    });
            });

            ui.add_space(5.0);

            // User-selectable UI Font Size row
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Font Size:").strong());
                for &(pt, lbl) in &[
                    (11.5_f32, "Small"),
                    (13.5_f32, "Default"),
                    (15.0_f32, "Large"),
                    (17.0_f32, "XL"),
                ] {
                    let active = (app.ui_font_size - pt).abs() < 0.25;
                    if ui.selectable_label(active, lbl).clicked() {
                        app.ui_font_size = pt;
                        app.style_dirty = true;
                        app.persist_local_state();
                    }
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut app.ui_font_size)
                            .speed(0.25)
                            .range(crate::theme::UI_FONT_SIZE_MIN..=crate::theme::UI_FONT_SIZE_MAX)
                            .fixed_decimals(1)
                            .suffix(" pt"),
                    )
                    .on_hover_text(
                        "Base UI font size (scales headings, body text, buttons, and tables)",
                    )
                    .changed()
                {
                    app.ui_font_size = app.ui_font_size.clamp(
                        crate::theme::UI_FONT_SIZE_MIN,
                        crate::theme::UI_FONT_SIZE_MAX,
                    );
                    app.style_dirty = true;
                    app.persist_local_state();
                }
            });

            ui.add_space(5.0);

            // Clickable button visual affordance row
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Button Style:").strong());
                for &style_opt in crate::theme::ButtonAffordanceStyle::ALL {
                    let active = app.button_affordance == style_opt;
                    if ui
                        .selectable_label(active, style_opt.label())
                        .on_hover_text(
                            "Configure how clickable buttons are visually distinguished from static labels (subtle border, tinted text, or both)",
                        )
                        .clicked()
                    {
                        app.button_affordance = style_opt;
                        app.style_dirty = true;
                        app.persist_local_state();
                    }
                }
            });

            ui.add_space(6.0);

            // Left Panel toggle lives in Options only for Study3458a; Calibrator suites keep a single
            // hide/show button directly on the left rail / top bar (`◀ Hide` / `☰ Show Panels ▶`).
            if !app.flavor.is_calibrator_suite() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Left Navigation:").strong());
                    if ui
                        .selectable_label(!app.left_panel_collapsed, "● Shown")
                        .on_hover_text("Keep the left navigation panel visible (Ctrl+B)")
                        .clicked()
                        && app.left_panel_collapsed
                    {
                        app.left_panel_collapsed = false;
                        app.persist_local_state();
                    }
                    if ui
                        .selectable_label(app.left_panel_collapsed, "○ Hidden")
                        .on_hover_text(
                            "Hide the left navigation panel to maximize graph width (Ctrl+B)",
                        )
                        .clicked()
                        && !app.left_panel_collapsed
                    {
                        app.left_panel_collapsed = true;
                        app.persist_local_state();
                    }
                });
            }

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Window Mode:").strong());
                if ui
                    .selectable_label(!app.fullscreen_mode, "● Windowed")
                    .clicked()
                    && app.fullscreen_mode
                {
                    app.set_fullscreen(ctx, false);
                }
                if ui
                    .selectable_label(app.fullscreen_mode, "● Full Screen (F11 / Esc)")
                    .clicked()
                    && !app.fullscreen_mode
                {
                    app.set_fullscreen(ctx, true);
                }
            });

            ui.add_space(4.0);
            if ui
                .checkbox(&mut app.monochrome_verdicts, "Color-Neutral Verdicts")
                .on_hover_text(
                    "Render Verdict badges in high-contrast monochrome with explicit symbols (✓ / ≈ / ? / ! / ✕) instead of colored fills",
                )
                .changed()
            {
                app.persist_local_state();
            }

            if app.flavor == AppFlavor::Study3458a {
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Stacked Monitor Recent Rows:").strong());
                    if ui
                        .add(
                            egui::DragValue::new(&mut app.cal72_recent_readings_count)
                                .range(1..=500)
                                .speed(1.0),
                        )
                        .changed()
                    {
                        app.cal72_recent_readings_count =
                            app.cal72_recent_readings_count.clamp(1, 500);
                        app.persist_local_state();
                    }
                    for &preset in &[5usize, 10, 25] {
                        if ui
                            .selectable_label(
                                app.cal72_recent_readings_count == preset,
                                format!("{preset}"),
                            )
                            .clicked()
                        {
                            app.cal72_recent_readings_count = preset;
                            app.persist_local_state();
                        }
                    }
                });
            }
        });
    }

    fn show_service_and_web_card(
        app: &mut Cal5700App,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        pal: &Palette,
        close_drawer: &mut bool,
    ) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Web Console & Background OS Service")
                    .size(13.8)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(6.0);

            // --- Part A: Embedded Web Server ---
            let running_bind = app.web_running_bind();
            let display_url = app
                .clickable_lan_web_url()
                .unwrap_or_else(|| app.clickable_local_web_url());
            let (_, cfg_port) = app.web_security.host_and_port();

            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(
                    1.0_f32,
                    if running_bind.is_some() {
                        pal.good
                    } else {
                        pal.border
                    },
                ))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Embedded Web Server:").strong());
                        if let Some(ref b) = running_bind {
                            draw_pill(ui, &format!("RUNNING ({b})"), Color32::WHITE, pal.good);
                        } else {
                            draw_pill(
                                ui,
                                &format!("STOPPED (:{cfg_port})"),
                                pal.text_secondary,
                                pal.rail_bg,
                            );
                        }
                    });
                    let pin_note = if app.web_security.is_using_default_pin() {
                        format!("Control PIN: Default ({DEFAULT_WEB_PIN})")
                    } else if app.web_security.has_pin() {
                        "Control PIN: Custom SHA-256".to_string()
                    } else {
                        "Control PIN: Disabled (Unlocked)".to_string()
                    };
                    ui.label(
                        RichText::new(format!("{display_url} • {pin_note}"))
                            .monospace()
                            .size(11.6)
                            .color(pal.text_secondary),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if running_bind.is_some() {
                            if ui
                                .button(RichText::new("Open in Browser ↗").strong())
                                .clicked()
                            {
                                ctx.open_url(egui::OpenUrl::new_tab(&display_url));
                            }
                            let stop_btn = egui::Button::new(
                                RichText::new("Stop Web Server")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.fail);
                            if ui.add(stop_btn).clicked() {
                                app.stop_web_server();
                                app.persist_local_state();
                            }
                        } else {
                            let start_btn = egui::Button::new(
                                RichText::new("Start Web Server")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.good);
                            if ui.add(start_btn).clicked() {
                                app.start_or_restart_web_server();
                                app.persist_local_state();
                            }
                        }
                        if ui
                            .checkbox(&mut app.web_security.enabled, "Auto-start on launch")
                            .changed()
                        {
                            app.web_server_user_opt_in = app.web_security.enabled;
                            app.persist_local_state();
                        }
                    });
                    if let Some(ref err) = app.web_last_error {
                        ui.label(RichText::new(err).size(11.6).color(pal.bad));
                    }
                });

            ui.add_space(8.0);

            // --- Part B: Background OS Service (explicit status + explicit Remove/Uninstall!) ---
            let spec = ServicePanel::build_service_spec(app);
            let svc_identifier = if cfg!(windows) {
                format!("Windows Service '{}'", spec.windows_service_name())
            } else if cfg!(target_os = "macos") {
                format!("macOS LaunchAgent '{}'", spec.launchd_label())
            } else {
                format!("Linux systemd '{}'", spec.systemd_unit_filename())
            };

            let busy = app.service_op_in_flight;
            let (st_fg, st_bg) = match app.service_cached_state {
                OsServiceState::Checking => (Color32::WHITE, pal.accent),
                OsServiceState::Running => (Color32::WHITE, pal.good),
                OsServiceState::Stopped => (Color32::from_rgb(20, 20, 20), pal.weak),
                OsServiceState::NotInstalled => (pal.text_secondary, pal.rail_bg),
                OsServiceState::Unknown(_) => (Color32::WHITE, pal.fail),
            };

            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(
                    1.0_f32,
                    match app.service_cached_state {
                        OsServiceState::Checking => pal.accent,
                        OsServiceState::Running => pal.good,
                        OsServiceState::Stopped => pal.weak,
                        OsServiceState::NotInstalled => pal.border,
                        OsServiceState::Unknown(_) => pal.fail,
                    },
                ))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Background OS Service:").strong());
                        let badge = if busy {
                            "CHECKING..."
                        } else {
                            app.service_cached_state.badge_text()
                        };
                        draw_pill(ui, badge, st_fg, st_bg);
                        if ui
                            .add_enabled(!busy, egui::Button::new("↻ Refresh"))
                            .on_hover_text("Query live OS service registration & run state now")
                            .clicked()
                        {
                            ServicePanel::refresh_service_status_async(app, ctx);
                        }
                    });
                    ui.label(
                        RichText::new(&svc_identifier)
                            .monospace()
                            .size(11.5)
                            .color(pal.text_primary),
                    );
                    ui.label(
                        RichText::new(
                            "Registers this executable with the OS to run headless in the background across reboots.",
                        )
                        .size(11.4)
                        .color(pal.text_muted),
                    );
                    if !app.service_status_message.trim().is_empty() {
                        ui.label(
                            RichText::new(&app.service_status_message)
                                .size(11.5)
                                .color(pal.text_secondary),
                        );
                    }

                    if cfg!(windows) {
                        ui.checkbox(
                            &mut app.service_allow_uac_elevation,
                            "Prompt for Administrator (UAC) when installing/removing",
                        );
                    }

                    ui.add_space(4.0);
                    let is_not_installed = matches!(
                        app.service_cached_state,
                        OsServiceState::NotInstalled
                            | OsServiceState::Checking
                            | OsServiceState::Unknown(_)
                    );
                    let is_running = matches!(app.service_cached_state, OsServiceState::Running);

                    ui.horizontal_wrapped(|ui| {
                        if is_not_installed {
                            let inst_btn = egui::Button::new(
                                RichText::new("Install Background Service")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.accent);
                            if ui
                                .add_enabled(!busy, inst_btn)
                                .on_hover_text(format!(
                                    "Registers and starts {svc_identifier} bound to {}",
                                    spec.web_bind
                                ))
                                .clicked()
                            {
                                ServicePanel::run_service_action_async(
                                    app,
                                    ctx,
                                    OsServiceAction::Install,
                                );
                            }
                        } else {
                            if !is_running {
                                let start_btn = egui::Button::new(
                                    RichText::new("Start Service").strong().color(Color32::WHITE),
                                )
                                .fill(pal.good);
                                if ui.add_enabled(!busy, start_btn).clicked() {
                                    ServicePanel::run_service_action_async(
                                        app,
                                        ctx,
                                        OsServiceAction::Start,
                                    );
                                }
                            } else if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new(RichText::new("Stop Service").strong()),
                                )
                                .clicked()
                            {
                                ServicePanel::run_service_action_async(
                                    app,
                                    ctx,
                                    OsServiceAction::Stop,
                                );
                            }

                            let remove_btn = egui::Button::new(
                                RichText::new("Stop & Remove Service (Uninstall)")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.fail);
                            if ui
                                .add_enabled(!busy, remove_btn)
                                .on_hover_text(format!(
                                    "Stops {svc_identifier} and completely removes its OS background service registration"
                                ))
                                .clicked()
                            {
                                ServicePanel::run_service_action_async(
                                    app,
                                    ctx,
                                    OsServiceAction::Uninstall,
                                );
                            }
                        }
                    });
                });

            ui.add_space(6.0);
            egui::CollapsingHeader::new(
                RichText::new("Advanced Network, Port, PIN & Service Scripts")
                    .size(12.2)
                    .strong(),
            )
            .id_salt("options_advanced_web_service_settings")
            .default_open(false)
            .show(ui, |ui| {
                ServicePanel::show_advanced_network_and_pin(app, ui, pal);
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
                ServicePanel::show_advanced_service_scripts(app, ui, pal);
            });
            let _ = close_drawer;
        });
    }

    fn show_config_and_diagnostics_card(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        close_drawer: &mut bool,
    ) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Session, Configuration & Diagnostics")
                    .size(13.8)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(6.0);

            if app.flavor.is_calibrator_suite() {
                if ui
                    .button(RichText::new("New Fresh Session (Clear Run Results)...").strong())
                    .on_hover_text(
                        "Clear recorded run results and start a fresh calibration session",
                    )
                    .clicked()
                {
                    app.fresh_session_modal_open = true;
                    *close_drawer = true;
                }
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(5.0);
            }

            if let Some(ref p) = app.profiles_path {
                ui.label(
                    RichText::new(format!("Profile: {}", p.display()))
                        .monospace()
                        .size(11.3)
                        .color(pal.text_muted),
                );
                ui.add_space(4.0);
            }

            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(RichText::new("Save Config Now").strong())
                    .clicked()
                {
                    app.persist_local_state();
                    app.push_log(
                        LogLevel::Success,
                        "Saved configuration to local profile.".into(),
                    );
                }
                if ui.button("Export Bundle (.json)...").clicked() {
                    app.config_bundle_is_import = false;
                    if app.config_bundle_path_text.trim().is_empty() {
                        app.config_bundle_path_text = app.flavor.default_bundle_filename().into();
                    }
                    app.config_bundle_modal_open = true;
                    *close_drawer = true;
                }
                if ui.button("Import Bundle (.json)...").clicked() {
                    app.config_bundle_is_import = true;
                    app.config_bundle_modal_open = true;
                    *close_drawer = true;
                }
            });
            ui.add_space(4.0);
            if ui.button("System & Display Settings...").clicked() {
                app.config_modal_open = true;
                *close_drawer = true;
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(5.0);

            // Live IEEE-488 Bus Session Recording with explicit state
            let recording = pandora_transport::BusMonitor::active_session_recording();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("IEEE-488 Bus Recorder:").strong());
                if let Some((_, frames, _)) = recording {
                    draw_pill(
                        ui,
                        &format!("⏺ RECORDING ({frames} frames)"),
                        Color32::WHITE,
                        pal.hv_danger,
                    );
                } else {
                    draw_pill(
                        ui,
                        "IDLE (NOT RECORDING)",
                        pal.text_secondary,
                        pal.card_alt_bg,
                    );
                }
            });
            if let Some((ref rec_path, _, _)) = recording {
                ui.label(
                    RichText::new(format!("Writing: {}", rec_path.display()))
                        .monospace()
                        .size(11.3)
                        .color(pal.text_secondary),
                );
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if recording.is_some() {
                    let stop_rec = egui::Button::new(
                        RichText::new("Stop & Save Recording (.jsonl)")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.hv_danger);
                    if ui.add(stop_rec).clicked() {
                        if let Some((p, _)) =
                            pandora_transport::BusMonitor::stop_session_recording()
                        {
                            app.push_log(
                                LogLevel::Success,
                                format!("Session recording saved to {}", p.display()),
                            );
                        }
                    }
                } else if ui.button("Start Bus Recording (.jsonl)").clicked() {
                    let ts_slug = chrono::Utc::now().format("%Y%m%d_%H%M%SZ");
                    let file_name = format!("{}_session_{}.jsonl", app.flavor.bin_name(), ts_slug);
                    let p =
                        pandora_transport::resolve_app_path(std::path::Path::new("diagnostics"))
                            .join(file_name);
                    pandora_transport::BusMonitor::start_session_recording(p.clone());
                    app.push_log(
                        LogLevel::Info,
                        format!("Started session recording to {}", p.display()),
                    );
                }

                if ui.button("Capture Debug Bundle").clicked() {
                    let _ = app.capture_full_debug_bundle();
                }
                if ui.button("Save Diagnostic Log (.log)").clicked() {
                    let _ = app.save_diagnostic_log_file();
                }
            });

            ui.add_space(4.0);
            ui.checkbox(
                &mut app.show_pyvisa_drawer,
                "Show Bottom SCPI / PyVISA Snippet Drawer",
            );
            if app.flavor.is_calibrator_suite() {
                ui.checkbox(
                    &mut app.show_signal_path_strip,
                    "Show Signal-Path Telemetry Strip",
                );
            }
        });
    }

    fn show_updates_and_about_card(
        app: &mut Cal5700App,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        pal: &Palette,
        close_drawer: &mut bool,
    ) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Software Updates & About")
                    .size(13.8)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(5.0);
            ui.label(
                RichText::new(format!(
                    "{} {} (git {})",
                    app.flavor.bin_name(),
                    APP_VERSION_TAG,
                    APP_GIT_HASH
                ))
                .monospace()
                .size(12.2)
                .color(pal.text_secondary),
            );

            let upd_snapshot = app
                .update_check_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Update Status:").strong());
                match &upd_snapshot {
                    UpdateUiState::Idle => {
                        draw_pill(ui, "NOT CHECKED", pal.text_secondary, pal.card_alt_bg);
                    }
                    UpdateUiState::Checking => {
                        draw_pill(
                            ui,
                            "CHECKING GITHUB…",
                            Color32::WHITE,
                            Color32::from_rgb(2, 132, 199),
                        );
                    }
                    UpdateUiState::Checked(rep) => match rep.availability {
                        UpdateAvailability::UpdateAvailable => {
                            draw_pill(
                                ui,
                                &format!("UPDATE AVAILABLE ({})", rep.latest_tag),
                                Color32::from_rgb(20, 20, 20),
                                pal.weak,
                            );
                        }
                        UpdateAvailability::UpToDate | UpdateAvailability::AheadOfRelease => {
                            draw_pill(
                                ui,
                                &format!("UP TO DATE ({APP_VERSION_TAG})"),
                                Color32::WHITE,
                                pal.good,
                            );
                        }
                    },
                    UpdateUiState::Failed { .. } => {
                        draw_pill(ui, "CHECK FAILED", Color32::WHITE, pal.fail);
                    }
                }
            });

            if let UpdateUiState::Failed { ref message, .. } = upd_snapshot {
                ui.label(RichText::new(message).size(11.5).color(pal.bad));
            } else if let UpdateUiState::Checked(ref rep) = upd_snapshot {
                if rep.availability == UpdateAvailability::UpdateAvailable
                    && ui
                        .link(
                            RichText::new(format!(
                                "Open {} Release Page on GitHub ↗",
                                rep.latest_tag
                            ))
                            .strong()
                            .color(pal.accent_fg()),
                        )
                        .clicked()
                {
                    ctx.open_url(egui::OpenUrl::new_tab(RELEASES_WEB_URL));
                }
            }

            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                let is_checking = matches!(upd_snapshot, UpdateUiState::Checking);
                if ui
                    .add_enabled(
                        !is_checking,
                        egui::Button::new(RichText::new("Check for Updates Now").strong()),
                    )
                    .clicked()
                {
                    app.trigger_update_check(ctx);
                }
                if ui.button("About Pandora...").clicked() {
                    app.about_modal_open = true;
                    *close_drawer = true;
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_core::EngineChannels;

    #[test]
    fn theme_and_notation_segmented_buttons_match_clicked_target() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Study3458a, channels, true);
        assert_eq!(app.theme_mode, ThemeMode::Dark);
        assert!(!app.raw_scientific_readout);
        assert_eq!(app.cal72_recent_readings_count, 5);
        assert!(app.cal72_recent_table_open);
        assert!(!app.left_panel_collapsed);

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 400.0));

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let pal = app.palette();
                egui::CentralPanel::default().show(ctx, |ui| {
                    OptionsDrawerPanel::show_theme_segmented(&mut app, ui, &pal);
                    OptionsDrawerPanel::show_notation_segmented(&mut app, ui, &pal);
                });
            },
        );
        let (dark_rect, light_rect) = ctx
            .data(|d| {
                d.get_temp::<(egui::Rect, egui::Rect)>(egui::Id::new("theme_segmented_rects"))
            })
            .expect("theme segmented rects");
        assert!(
            dark_rect.center().x < light_rect.center().x
                && (dark_rect.center().y - light_rect.center().y).abs() < 1.0,
            "Dark and Light buttons must be side-by-side horizontally: {dark_rect:?} vs {light_rect:?}"
        );
        let (eng_rect, sci_rect) = ctx
            .data(|d| {
                d.get_temp::<(egui::Rect, egui::Rect)>(egui::Id::new("notation_segmented_rects"))
            })
            .expect("notation segmented rects");
        assert!(
            eng_rect.center().x < sci_rect.center().x
                && (eng_rect.center().y - sci_rect.center().y).abs() < 1.0,
            "ENG and SCI buttons must be side-by-side horizontally: {eng_rect:?} vs {sci_rect:?}"
        );

        let click_at = |ctx: &egui::Context, app: &mut Cal5700App, pos: egui::Pos2| {
            for pressed in [true, false] {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events: vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                        ..Default::default()
                    },
                    |ctx| {
                        let pal = app.palette();
                        egui::CentralPanel::default().show(ctx, |ui| {
                            OptionsDrawerPanel::show_theme_segmented(app, ui, &pal);
                            OptionsDrawerPanel::show_notation_segmented(app, ui, &pal);
                        });
                    },
                );
            }
        };

        // Clicking "Light" switches to Light; clicking "Light" again stays Light!
        click_at(&ctx, &mut app, light_rect.center());
        assert_eq!(app.theme_mode, ThemeMode::Light);
        click_at(&ctx, &mut app, light_rect.center());
        assert_eq!(app.theme_mode, ThemeMode::Light);

        // Re-fetch updated rects after label change ("Dark" / "● Light") and click "Dark" -> Dark!
        let (dark_rect2, _) = ctx
            .data(|d| {
                d.get_temp::<(egui::Rect, egui::Rect)>(egui::Id::new("theme_segmented_rects"))
            })
            .expect("theme segmented rects");
        click_at(&ctx, &mut app, dark_rect2.center());
        assert_eq!(app.theme_mode, ThemeMode::Dark);
        click_at(&ctx, &mut app, dark_rect2.center());
        assert_eq!(app.theme_mode, ThemeMode::Dark);

        // Clicking "SCI" switches to Scientific; clicking "ENG" switches back to Engineering!
        click_at(&ctx, &mut app, sci_rect.center());
        assert!(app.raw_scientific_readout);
        let (eng_rect2, _) = ctx
            .data(|d| {
                d.get_temp::<(egui::Rect, egui::Rect)>(egui::Id::new("notation_segmented_rects"))
            })
            .expect("notation segmented rects");
        click_at(&ctx, &mut app, eng_rect2.center());
        assert!(!app.raw_scientific_readout);

        // Verify persistence roundtrip for left_panel_collapsed and cal72_recent_readings_count
        app.left_panel_collapsed = true;
        app.cal72_recent_readings_count = 12;
        app.cal72_recent_table_open = false;
        let snap = app.build_snapshot_for_store();
        let store = crate::presets::UserProfilesStore {
            schema_version: pandora_core::record_upgrade::SETTINGS_SCHEMA_VERSION,
            bench_presets: Vec::new(),
            workflow_presets: Vec::new(),
            last_session: Some(snap),
            ..Default::default()
        };
        let (ch2, _r2, _t2) = EngineChannels::dummy();
        let mut app2 = Cal5700App::new_for_flavor(AppFlavor::Study3458a, ch2, true);
        app2.apply_loaded_store(store, true, false);
        assert!(app2.left_panel_collapsed);
        assert_eq!(app2.cal72_recent_readings_count, 12);
        assert!(!app2.cal72_recent_table_open);
    }

    #[test]
    fn options_drawer_consolidates_session_config_tools_and_web_service_for_calibrator() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Calibration, channels, true);
        app.service_status_queried_once = true;
        assert_eq!(
            crate::WorkspaceTab::ALL_CALIBRATOR.len(),
            13,
            "calibrator tabs include Block Diagram and MIL 6010B DCC Bridge without duplicate Web & OS Service tab"
        );
        assert!(!app.options_drawer_open);
        app.open_web_and_service_tab();
        assert!(
            app.options_drawer_open,
            "Web & OS Service entry point must open the Global Options drawer"
        );

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        for theme in [ThemeMode::Dark, ThemeMode::Light] {
            app.theme_mode = theme;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    let pal = app.palette();
                    egui::TopBottomPanel::top("test_hdr").show(ctx, |ui| {
                        crate::panels::header::HeaderPanel::show_top_functional_bar(
                            &mut app, ui, &pal,
                        );
                    });
                    OptionsDrawerPanel::show(&mut app, ctx, &pal);
                },
            );
        }
    }
}
