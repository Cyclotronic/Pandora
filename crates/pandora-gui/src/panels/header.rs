//! Top Command & Functional Area Bar + Calibration Instrument Readout Deck:
//! 1. `show_top_functional_bar`: Dark obsidian/slate command bar across both Dark & Light themes,
//!    with Pandora branding, Help & Lab Config controls, inline status/toast area,
//!    Global Options drawer toggle (housing Session, Config, Tools, Web & OS Service), and Web status.
//! 2. `show_calibration_deck`: Dual dark OLED/VFD instrument bezels (`Fluke 5700/5720/5730A` + `HP 3458A`),
//!    IEEE-488 `Local` disconnect, and `EMERGENCY STANDBY (Esc)`.

use crate::app::{Cal5700App, DriftLabSubView};
use crate::formatting::{
    format_compact_decimal, format_frequency, format_metrology_reading, format_setpoint,
    trim_trailing_zeros_in_readout,
};
use crate::service_manager::OsServiceState;
use crate::theme::{draw_pill, Palette, VfdPalette};
use crate::updater::{UpdateAvailability, UpdateUiState, APP_GIT_HASH, APP_VERSION_TAG};
use crate::AppFlavor;
use crate::WorkspaceTab;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use pandora_core::{model_display_str, EngineCommand};

/// Maps `Pandora-3458A` background schedule & datalogger state flags to the single authoritative
/// 3-state vocabulary (`STOPPED` / `TRIGGERED` / `RUNNING`) displayed in the top header bar.
pub(crate) fn study3458a_daemon_status_badge(
    cal72_active: bool,
    cal72_polling_now: bool,
    datalogger_running: bool,
    next_due_utc: Option<chrono::DateTime<chrono::Utc>>,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> (&'static str, String) {
    if cal72_polling_now || datalogger_running {
        let detail = match (cal72_polling_now, datalogger_running) {
            (true, true) => "RUNNING • ACAL + Datalogger",
            (true, false) => "RUNNING • ACAL",
            (false, true) => "RUNNING • Datalogger",
            (false, false) => "RUNNING",
        };
        ("RUNNING", detail.to_string())
    } else if cal72_active {
        if let Some(next_due) = next_due_utc {
            let rem = (next_due - now_utc).num_seconds().max(0);
            (
                "TRIGGERED",
                format!(
                    "TRIGGERED • {:02}:{:02}:{:02}",
                    rem / 3600,
                    (rem % 3600) / 60,
                    rem % 60
                ),
            )
        } else {
            ("TRIGGERED", "TRIGGERED • --:--:--".to_string())
        }
    } else {
        ("STOPPED", "STOPPED".to_string())
    }
}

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

        let mut outer_toast_left_x = 0.0_f32;
        let mut outer_toast_right_x: Option<f32> = None;
        let mut outer_wrap_right_cluster = false;

        let bar_resp = ui.horizontal_wrapped(|ui| {
            // Hideable Left Navigation Panel toggle (standard on Study3458a, extensible across flavors)
            if app.flavor == AppFlavor::Study3458a || app.left_panel_collapsed {
                let rail_lbl = if app.left_panel_collapsed {
                    "☰ Show Panels ▶"
                } else {
                    "◀ Panels"
                };
                let rail_btn = egui::Button::new(
                    RichText::new(rail_lbl)
                        .size(12.0)
                        .strong()
                        .color(if app.left_panel_collapsed {
                            Color32::WHITE
                        } else {
                            top_fg
                        }),
                )
                .fill(if app.left_panel_collapsed {
                    Color32::from_rgb(2, 132, 199)
                } else {
                    inactive_tab_bg
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if app.left_panel_collapsed {
                        Color32::from_rgb(56, 189, 248)
                    } else {
                        inactive_tab_border
                    },
                ));
                if ui
                    .add(rail_btn)
                    .on_hover_text(if app.left_panel_collapsed {
                        "Left navigation panel is currently hidden — click to show navigation & unit analyzers (Ctrl+B)"
                    } else {
                        "Left navigation panel is currently visible — click to collapse for full-width graphs (Ctrl+B)"
                    })
                    .clicked()
                {
                    app.left_panel_collapsed = !app.left_panel_collapsed;
                    app.persist_local_state();
                }

                // When left panel is hidden on Study3458a, display a quick view indicator & switcher right beside it!
                if app.left_panel_collapsed && app.flavor == AppFlavor::Study3458a {
                    let cur_view_lbl = match app.drift_subview {
                        DriftLabSubView::StackedMonitor => "View: Stacked Monitor".to_string(),
                        DriftLabSubView::SetupAndSchedule => {
                            "View: Meters & Schedule".to_string()
                        }
                        DriftLabSubView::Datalogger => "View: Datalogger".to_string(),
                        DriftLabSubView::TempcoAndTables => {
                            "View: Tempco & CSV Logs".to_string()
                        }
                        DriftLabSubView::GpibBusMonitor => {
                            "View: I/O Stream Log".to_string()
                        }
                        DriftLabSubView::SessionAndImport => {
                            "View: Session & Data Import".to_string()
                        }
                        DriftLabSubView::Adjustment => "View: Adjustment".to_string(),
                        DriftLabSubView::Service => "View: Service".to_string(),
                        DriftLabSubView::UnitAnalyzer(idx) => {
                            let name = app
                                .cal72_slots
                                .get(idx)
                                .map(|s| s.label.as_str())
                                .unwrap_or("Unit");
                            format!("View: {name} Analyzer")
                        }
                    };
                    ui.menu_button(
                        RichText::new(cur_view_lbl)
                            .size(12.2)
                            .strong()
                            .color(top_fg),
                        |ui| {
                            *ui.style_mut() = base_style.clone();
                            ui.set_min_width(240.0);
                            for (sv, lbl) in [
                                (DriftLabSubView::StackedMonitor, "Stacked Monitor"),
                                (DriftLabSubView::SetupAndSchedule, "Meters & Schedule"),
                                (DriftLabSubView::Datalogger, "Datalogger"),
                                (DriftLabSubView::TempcoAndTables, "Tempco & CSV Logs"),
                                (DriftLabSubView::GpibBusMonitor, "I/O Stream Log"),
                                (
                                    DriftLabSubView::SessionAndImport,
                                    "Session & Data Import",
                                ),
                                (DriftLabSubView::Adjustment, "Adjustment"),
                                (DriftLabSubView::Service, "Service"),
                            ] {
                                if ui
                                    .selectable_label(app.drift_subview == sv, lbl)
                                    .clicked()
                                {
                                    app.drift_subview = sv;
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            let mut pick_unit = None;
                            for (idx, s) in app.cal72_slots.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        app.drift_subview == DriftLabSubView::UnitAnalyzer(idx),
                                        format!("{} — Deep Analyzer", s.label),
                                    )
                                    .clicked()
                                {
                                    pick_unit = Some(idx);
                                    ui.close_menu();
                                }
                            }
                            if let Some(u) = pick_unit {
                                app.open_deep_analyzer(u);
                            }
                        },
                    );
                }
            }

            // Approved Pandora horizontal logo + clickable version badge (opens About & Updates)
            if crate::branding::show_horizontal_logo(ui, pal.is_dark, 20.0)
                .on_hover_text(format!(
                    "{} {} (git {}) — click for About & Software Info",
                    app.flavor.bin_name(),
                    APP_VERSION_TAG,
                    APP_GIT_HASH
                ))
                .clicked()
            {
                app.about_modal_open = true;
            }
            let brand_btn = egui::Button::new(
                RichText::new(APP_VERSION_TAG)
                    .size(11.5)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(Color32::from_rgb(2, 132, 199))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248)))
            .corner_radius(CornerRadius::same(5));
            if ui
                .add(brand_btn)
                .on_hover_text(format!(
                    "{} {} (git {}) — click for About & Software Info",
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

            // On Pandora-3458A, display ONE authoritative 3-state daemon status badge
            // (STOPPED / TRIGGERED • HH:MM:SS / RUNNING) with zero duplication elsewhere.
            if app.flavor == AppFlavor::Study3458a {
                let (state_kind, badge_text) = study3458a_daemon_status_badge(
                    app.cal72_active,
                    app.cal72_polling_now,
                    app.datalogger_3458a.running,
                    app.cal72_next_due_utc,
                    chrono::Utc::now(),
                );
                let (fg, bg, border) = match state_kind {
                    "RUNNING" => (
                        Color32::from_rgb(20, 20, 20),
                        Color32::from_rgb(251, 191, 36),
                        Color32::from_rgb(245, 158, 11),
                    ),
                    "TRIGGERED" => (
                        if pal.is_dark {
                            Color32::from_rgb(134, 239, 172)
                        } else {
                            Color32::from_rgb(6, 78, 59)
                        },
                        if pal.is_dark {
                            Color32::from_rgb(12, 58, 38)
                        } else {
                            Color32::from_rgb(209, 250, 229)
                        },
                        if pal.is_dark {
                            Color32::from_rgb(34, 197, 94)
                        } else {
                            Color32::from_rgb(16, 185, 129)
                        },
                    ),
                    _ => (top_muted, inactive_tab_bg, inactive_tab_border),
                };
                let tooltip = match state_kind {
                    "RUNNING" => format!(
                        "RUNNING — actively executing ACAL/constants capture or datalogger collection.{}",
                        if app.cal72_status_text.trim().is_empty() {
                            String::new()
                        } else {
                            format!("\n{}", app.cal72_status_text.trim())
                        }
                    ),
                    "TRIGGERED" => format!(
                        "TRIGGERED — schedule armed and waiting for interval timer to start the next ACAL/constant cycle.{}",
                        if app.cal72_status_text.trim().is_empty() {
                            String::new()
                        } else {
                            format!("\n{}", app.cal72_status_text.trim())
                        }
                    ),
                    _ => "STOPPED — no schedule or datalogger is active; no operations will execute."
                        .to_string(),
                };
                egui::Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(badge_text)
                                .monospace()
                                .size(12.2)
                                .strong()
                                .color(fg),
                        )
                        .on_hover_text(tooltip);
                    });
            }

            // Session, Config, and Tools actions live inside the slide-out Global Options drawer
            // across all flavors, keeping the top bar clean for status pills and toast messages.

            // Self-contained Integrated Help button in 57xxCal, DatronCal, and 3458aStudy
            let help_lbl = match app.flavor {
                AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => "Help & Wiring",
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
            let help_resp = ui
                .add(help_btn)
                .on_hover_text(
                    "Open the self-contained Integrated Help & Reference Manual (built directly into this binary)",
                );
            if help_resp.clicked() {
                let ctx = ui.ctx().clone();
                app.open_wiring_help_guide(&ctx, "#overview");
            }

            // Unified Lab Configuration button (pandora-environmentals: Lab details, T/RH/P sensors, optional weather, inclusion)
            let lab_open = app.lab_config_ui.open;
            let lab_btn = egui::Button::new(
                RichText::new(if lab_open { "Lab Config ✕" } else { "Lab Config" })
                    .size(12.2)
                    .strong()
                    .color(if lab_open { Color32::WHITE } else { top_fg }),
            )
            .fill(if lab_open {
                Color32::from_rgb(2, 132, 199)
            } else {
                inactive_tab_bg
            })
            .stroke(Stroke::new(
                1.0_f32,
                if lab_open {
                    Color32::from_rgb(56, 189, 248)
                } else {
                    inactive_tab_border
                },
            ));
            let lab_resp = ui.add(lab_btn).on_hover_text(
                "Open Lab Configuration (Lab details, standardized T/RH/P sensors, optional location weather, and analysis/graph/report inclusion)",
            );
            let mut toast_left_x = lab_resp.rect.right();
            if lab_resp.clicked() {
                app.lab_config_ui.open = !app.lab_config_ui.open;
            }

            // Decide single-row vs two-row top bar BEFORE drawing any dynamic status pill so
            // Idle <-> Running <-> Paused <-> Settling transitions NEVER wrap/unwrap the top bar!
            let fs_extra_w = if app.fullscreen_mode { 154.0 } else { 0.0 };
            let right_cluster_w = if app.flavor == AppFlavor::Study3458a {
                475.0 + fs_extra_w
            } else {
                460.0 + fs_extra_w
            };
            let avail_after_menus = ui.available_size_before_wrap().x;
            let wrap_right_cluster = avail_after_menus < right_cluster_w;
            let max_pill_chars = if wrap_right_cluster {
                38usize
            } else {
                (((avail_after_menus - right_cluster_w - 30.0).max(0.0)) / 7.2) as usize
            };

            // Inline Top-Bar Passive Run / Service / Pause Status Pill (always explicit about state!)
            if max_pill_chars >= 12 {
                if app.campaign_paused {
                    draw_pill(
                        ui,
                        "⏸ PAUSED",
                        if pal.is_dark {
                            Color32::from_rgb(254, 243, 199)
                        } else {
                            Color32::from_rgb(120, 53, 15)
                        },
                        if pal.is_dark {
                            Color32::from_rgb(92, 45, 12)
                        } else {
                            Color32::from_rgb(254, 243, 199)
                        },
                    );
                } else if let Some((ref op_lbl, el_s, est_s)) = app.service_op_progress {
                    let raw_txt = format!("{op_lbl} ({el_s}s / ~{est_s}s)");
                    let pill_txt = format!(
                        "⏺ {}",
                        Self::truncate_bar_text(&raw_txt, max_pill_chars)
                    );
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
                    let mut raw_txt = app.phase_status.1.clone();
                    if let Some((_, rem, _)) = app.settling_countdown {
                        raw_txt.push_str(&format!(" ({rem:.0}s)"));
                    }
                    let run_txt = Self::truncate_bar_text(&raw_txt, max_pill_chars);
                    draw_pill(
                        ui,
                        &format!("⏺ {run_txt}"),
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
                toast_left_x = toast_left_x.max(ui.cursor().min.x);
            }
            let mut toast_right_x: Option<f32> = None;
            // Right-aligned controls (on narrow/tiny screens, wrap cleanly onto rows so buttons never overlap)
            let mut draw_right_cluster = |ui: &mut egui::Ui| {
                // 1. Global Slide-Out Options Menu Toggle (replaces opaque 'Service' button; houses
                //    Theme, ENG/SCI, Zoom, Config, OS Service install/uninstall, and Updates)
                let has_update = {
                    let guard = app
                        .update_check_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    matches!(
                        &*guard,
                        UpdateUiState::Checked(rep)
                            if rep.availability == UpdateAvailability::UpdateAvailable
                    )
                };
                let svc_running = matches!(app.service_cached_state, OsServiceState::Running);
                let opt_lbl = if app.options_drawer_open {
                    "⚙ Options ✕".to_string()
                } else if has_update {
                    "⚙ Options ↑".to_string()
                } else if svc_running {
                    "⚙ Options ●".to_string()
                } else {
                    "⚙ Options".to_string()
                };
                let opt_btn = egui::Button::new(
                    RichText::new(opt_lbl)
                        .size(12.2)
                        .strong()
                        .color(if app.options_drawer_open {
                            Color32::WHITE
                        } else if has_update {
                            Color32::from_rgb(254, 243, 199)
                        } else {
                            top_fg
                        }),
                )
                .fill(if app.options_drawer_open {
                    Color32::from_rgb(2, 132, 199)
                } else if has_update {
                    Color32::from_rgb(120, 53, 15)
                } else {
                    inactive_tab_bg
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if app.options_drawer_open {
                        Color32::from_rgb(56, 189, 248)
                    } else if has_update {
                        Color32::from_rgb(245, 158, 11)
                    } else {
                        inactive_tab_border
                    },
                ));
                let opt_resp = ui
                    .add(opt_btn)
                    .on_hover_text(
                        "Open or close Global Options (Dark/Light theme, Engineering/Scientific format, UI scale, Config, OS Service install/remove, and Software Updates)",
                    );
                let mut leftmost_right_x = opt_resp.rect.left();
                if opt_resp.clicked() {
                    app.options_drawer_open = !app.options_drawer_open;
                }

                // 2. Always keep a visible 1-tap Exit Full Screen button in the top bar while Full Screen is active!
                if app.fullscreen_mode {
                    let exit_fs_btn = egui::Button::new(
                        RichText::new("Exit Full Screen (Esc)")
                            .size(12.2)
                            .strong()
                            .color(if pal.is_dark {
                                Color32::from_rgb(254, 243, 199)
                            } else {
                                Color32::from_rgb(120, 53, 15)
                            }),
                    )
                    .fill(if pal.is_dark {
                        Color32::from_rgb(78, 38, 10)
                    } else {
                        Color32::from_rgb(254, 243, 199)
                    })
                    .stroke(Stroke::new(
                        1.2_f32,
                        if pal.is_dark {
                            Color32::from_rgb(251, 191, 36)
                        } else {
                            Color32::from_rgb(217, 119, 6)
                        },
                    ))
                    .min_size(egui::vec2(142.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    let fs_r = ui
                        .add(exit_fs_btn)
                        .on_hover_text(
                            "Tap or click to exit Full Screen mode (or press Esc / F11 on a keyboard)",
                        );
                    leftmost_right_x = leftmost_right_x.min(fs_r.rect.left());
                    if fs_r.clicked() {
                        let ctx = ui.ctx().clone();
                        app.set_fullscreen(&ctx, false);
                    }
                }

                // 3. Novice Mode toggle on Calibrator flavors (hides advanced GUI sections; display-only).
                //    Appearance, Zoom, Theme, Display Bezel, ENG/SCI, and Full Screen live in Options to avoid duplication.
                if app.flavor.is_calibrator_suite() {
                    let novice_fill = if app.novice_mode {
                        if pal.is_dark {
                            Color32::from_rgb(12, 74, 110)
                        } else {
                            Color32::from_rgb(224, 242, 254)
                        }
                    } else {
                        inactive_tab_bg
                    };
                    let novice_stroke = if app.novice_mode {
                        Stroke::new(1.2_f32, pal.accent)
                    } else {
                        Stroke::new(1.0_f32, inactive_tab_border)
                    };
                    let novice_fg = if app.novice_mode {
                        pal.accent_fg()
                    } else {
                        top_fg
                    };
                    let novice_btn = egui::Button::new(
                        RichText::new(if app.novice_mode {
                            "Novice Mode: ON"
                        } else {
                            "Novice Mode"
                        })
                        .size(12.0)
                        .strong()
                        .color(novice_fg),
                    )
                    .fill(novice_fill)
                    .stroke(novice_stroke);
                    let nr = ui.add(novice_btn).on_hover_text(
                        "Toggle Novice Mode to hide advanced sections and enable 5-second hover guidance tooltips. Functionality is unchanged.",
                    );
                    crate::theme::novice_datatip(
                        &nr,
                        app.novice_mode,
                        "Novice Mode",
                        "Novice Mode simplifies the workspace by hiding advanced configuration panels and extra table columns while keeping Export Data controls accessible and showing 5-second hover descriptions on buttons.",
                    );
                    leftmost_right_x = leftmost_right_x.min(nr.rect.left());
                    if nr.clicked() {
                        app.novice_mode = !app.novice_mode;
                        if app.novice_mode {
                            if app.plot_tab == 2 {
                                app.plot_tab = crate::panels::plots::PlotsPanel::OVERVIEW;
                            }
                            app.gum_view_mode = 0;
                            if matches!(
                                app.active_workspace,
                                WorkspaceTab::TestPointProtocol
                                    | WorkspaceTab::Adjustments
                                    | WorkspaceTab::AcFlatness
                                    | WorkspaceTab::WbvTest
                                    | WorkspaceTab::Vault
                                    | WorkspaceTab::DeepCalAnalyzer
                                    | WorkspaceTab::GpibMonitor
                            ) {
                                app.active_workspace = WorkspaceTab::Workflow;
                            }
                        }
                    }
                }

                // 4. Explicit Web Console Status Indicator
                let display_url = app
                    .clickable_lan_web_url()
                    .unwrap_or_else(|| app.clickable_local_web_url());
                if app.web_running_bind().is_some() {
                    let web_pill = egui::Button::new(
                        RichText::new(format!("● {display_url} ↗"))
                            .monospace()
                            .size(12.0)
                            .strong()
                            .color(if pal.is_dark { Color32::from_rgb(74, 222, 128) } else { Color32::from_rgb(21, 128, 61) }),
                    )
                    .fill(if pal.is_dark { Color32::from_rgb(10, 42, 30) } else { Color32::from_rgb(220, 253, 230) })
                    .stroke(Stroke::new(1.0_f32, if pal.is_dark { Color32::from_rgb(34, 197, 94) } else { Color32::from_rgb(22, 163, 74) }));
                    let resp = ui.add(web_pill).on_hover_text(format!(
                        "Embedded Web Console RUNNING at {display_url} — Left-click to open in browser, Right-click to open Web & Service options",
                    ));
                    leftmost_right_x = leftmost_right_x.min(resp.rect.left());
                    if resp.clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&display_url));
                    } else if resp.secondary_clicked() {
                        app.options_drawer_open = true;
                    }
                } else {
                    let (_, port_num) = app.web_security.host_and_port();
                    let web_off = egui::Button::new(
                        RichText::new(format!("○ Web Off (:{port_num})"))
                            .monospace()
                            .size(12.0)
                            .color(top_muted),
                    )
                    .fill(inactive_tab_bg)
                    .stroke(Stroke::new(1.0_f32, inactive_tab_border));
                    let resp = ui.add(web_off).on_hover_text(format!(
                        "Embedded Web Console STOPPED ({display_url}) — Click to open Options where you can start, stop, or configure Web & OS Service",
                    ));
                    leftmost_right_x = leftmost_right_x.min(resp.rect.left());
                    if resp.clicked() || resp.secondary_clicked() {
                        app.options_drawer_open = true;
                    }
                }

                // 5. Primary Study3458a Session Controls (with explicit live state labels)
                if app.flavor == AppFlavor::Study3458a {
                    let one_shot_lbl = if app.cal72_polling_now {
                        "Capturing…"
                    } else {
                        "Capture Now"
                    };
                    let one_shot = egui::Button::new(
                        RichText::new(one_shot_lbl)
                            .size(12.2)
                            .strong()
                            .color(top_fg),
                    )
                    .fill(inactive_tab_bg)
                    .stroke(Stroke::new(1.0_f32, inactive_tab_border));
                    let one_shot_resp = ui
                        .add_enabled(!app.cal72_polling_now, one_shot)
                        .on_hover_text("Trigger one immediate ACAL / CAL? capture cycle across enabled 3458As")
                        .on_disabled_hover_text("A 3458A capture cycle is currently in progress");
                    leftmost_right_x = leftmost_right_x.min(one_shot_resp.rect.left());
                    if one_shot_resp.clicked() {
                        let cfg = app.build_cal72_config();
                        app.persist_local_state();
                        let _ = app
                            .channels
                            .cmd_tx
                            .send(EngineCommand::TriggerCal72PollNow { config: cfg });
                    }

                    if app.cal72_active || app.cal72_polling_now {
                        let stop_btn = egui::Button::new(
                            RichText::new("Reset All (Esc)")
                                .size(12.4)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(220, 38, 38))
                        .stroke(Stroke::new(1.2_f32, Color32::from_rgb(248, 113, 113)));
                        let stop_resp = ui
                            .add(stop_btn)
                            .on_hover_text(
                                "Reset All: immediately aborts all active workers/timers, clears & resets connected hardware, and returns to Start/Idle with zero subsequent bus traffic",
                            );
                        leftmost_right_x = leftmost_right_x.min(stop_resp.rect.left());
                        if stop_resp.clicked() {
                            app.channels.trigger_emergency_standby();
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
                        let start_resp = ui
                            .add(start_btn)
                            .on_hover_text(if has_existing {
                                "Resumes scheduled ACAL / CAL? polling while preserving your existing Day-0 CSV baseline"
                            } else {
                                "Starts scheduled ACAL / CAL? polling on all enabled 3458A units"
                            });
                        leftmost_right_x = leftmost_right_x.min(start_resp.rect.left());
                        if start_resp.clicked() {
                            let cfg = app.build_cal72_config();
                            app.persist_local_state();
                            let _ = app.channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                                config: cfg,
                                capture_immediately: true,
                            });
                        }
                    }
                }
                toast_right_x = Some(leftmost_right_x);
            };
            if wrap_right_cluster {
                ui.end_row();
                ui.horizontal_wrapped(|ui| {
                    draw_right_cluster(ui);
                });
            } else {
                let row = egui::vec2(
                    ui.available_size_before_wrap().x,
                    ui.spacing().interact_size.y,
                );
                ui.allocate_ui_with_layout(
                    row,
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        draw_right_cluster(ui);
                    },
                );
            }
            outer_toast_left_x = outer_toast_left_x.max(toast_left_x);
            outer_toast_right_x = toast_right_x;
            outer_wrap_right_cluster = wrap_right_cluster;
        });

        let toast_gap_x = (!outer_wrap_right_cluster)
            .then_some(outer_toast_right_x)
            .flatten()
            .filter(|&rx| rx > outer_toast_left_x + 120.0)
            .map(|rx| (outer_toast_left_x, rx));
        Self::show_header_toast_overlay(app, ui, pal, bar_resp.response.rect, toast_gap_x);
    }

    fn show_header_toast_overlay(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        bar_rect: egui::Rect,
        toast_gap_x: Option<(f32, f32)>,
    ) {
        let now = std::time::Instant::now();
        // A standing storage fault stays in the header until it clears; it takes the place of
        // the short-lived toast so the operator cannot miss an unrecorded result.
        let storage_fault = app.storage_fault_summary();
        let showing_storage_fault = storage_fault.is_some();
        let Some((level, full_msg)) = app
            .header_toast
            .as_mut()
            .and_then(|toast| {
                if storage_fault.is_some() {
                    return None;
                }
                if toast.dismissed {
                    return None;
                }
                // Auto-close all live header messages after a short timeout so they never stay stuck.
                let ttl = match toast.level {
                    pandora_core::LogLevel::Success => std::time::Duration::from_secs(6),
                    pandora_core::LogLevel::Info | pandora_core::LogLevel::Warn => {
                        std::time::Duration::from_secs(8)
                    }
                    pandora_core::LogLevel::Error => std::time::Duration::from_secs(12),
                };
                let elapsed = now.saturating_duration_since(toast.created_at);
                if elapsed >= ttl {
                    toast.dismissed = true;
                    return None;
                }
                let rem = (ttl - elapsed).max(std::time::Duration::from_millis(250));
                ui.ctx().request_repaint_after(rem);
                Some((toast.level, toast.message.clone()))
            })
            .or_else(|| storage_fault.map(|m| (pandora_core::LogLevel::Error, m)))
        else {
            return;
        };

        let (bg, border, fg, icon) = match level {
            pandora_core::LogLevel::Success => {
                if pal.is_dark {
                    (
                        Color32::from_rgb(10, 48, 34),
                        Color32::from_rgb(34, 197, 94),
                        Color32::from_rgb(209, 250, 229),
                        "✓",
                    )
                } else {
                    (
                        Color32::from_rgb(220, 252, 231),
                        Color32::from_rgb(22, 163, 74),
                        Color32::from_rgb(6, 78, 59),
                        "✓",
                    )
                }
            }
            pandora_core::LogLevel::Warn => {
                if pal.is_dark {
                    (
                        Color32::from_rgb(78, 38, 8),
                        Color32::from_rgb(245, 158, 11),
                        Color32::from_rgb(254, 243, 199),
                        "⚠",
                    )
                } else {
                    (
                        Color32::from_rgb(254, 243, 199),
                        Color32::from_rgb(217, 119, 6),
                        Color32::from_rgb(120, 53, 15),
                        "⚠",
                    )
                }
            }
            _ => {
                if pal.is_dark {
                    (
                        Color32::from_rgb(88, 16, 24),
                        Color32::from_rgb(248, 113, 113),
                        Color32::from_rgb(254, 226, 226),
                        "⛔",
                    )
                } else {
                    (
                        Color32::from_rgb(254, 226, 226),
                        Color32::from_rgb(220, 38, 38),
                        Color32::from_rgb(127, 29, 29),
                        "⛔",
                    )
                }
            }
        };

        // Strictly stay inside the empty horizontal gap between existing header buttons;
        // never overlap buttons when the window is too narrow.
        let Some((lx, rx)) = toast_gap_x else {
            return;
        };
        let pad_x = 12.0;
        let box_left = (lx + pad_x).max(bar_rect.left() + 6.0);
        let box_right = (rx - pad_x).min(bar_rect.right() - 6.0);
        let toast_w = box_right - box_left;
        if toast_w < 110.0 {
            return;
        }
        let clean_msg = Self::clean_single_line(&full_msg);
        let box_h = (bar_rect.height() - 10.0).clamp(22.0, 26.0);
        let box_top = bar_rect.center().y - box_h * 0.5;
        // Expand clip_rect by 2 px outside the frame so the 1.25 px border stroke is never clipped.
        let clip_rect = egui::Rect::from_min_size(
            egui::pos2(box_left - 2.0, bar_rect.top()),
            egui::vec2(toast_w + 4.0, bar_rect.height()),
        );
        let mut dismiss_clicked = false;

        egui::Area::new(egui::Id::new("top_header_toast_banner"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(box_left, box_top))
            .interactable(true)
            .show(ui.ctx(), |ui| {
                ui.set_clip_rect(clip_rect);
                ui.set_min_size(egui::vec2(toast_w, box_h));
                ui.set_max_size(egui::vec2(toast_w, box_h));
                Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.25_f32, border))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        let inner_w = (toast_w - 18.0).max(60.0);
                        let inner_h = (box_h - 4.0).max(16.0);
                        ui.set_min_size(egui::vec2(inner_w, inner_h));
                        ui.set_max_size(egui::vec2(inner_w, inner_h));
                        let (row_rect, _) = ui.allocate_exact_size(
                            egui::vec2(inner_w, inner_h),
                            egui::Sense::hover(),
                        );
                        let (content_rect, close_hit_rect, close_icon_rect) =
                            Self::toast_row_rects(row_rect);

                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .max_rect(content_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            |ui| {
                                ui.set_clip_rect(content_rect.intersect(clip_rect));
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(RichText::new(icon).size(11.8).strong().color(fg));
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&clean_msg).size(11.6).strong().color(fg),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&full_msg);
                            },
                        );

                        if Self::draw_toast_close_button(
                            ui,
                            close_hit_rect,
                            close_icon_rect,
                            fg,
                            pal.is_dark,
                        )
                        .clicked()
                        {
                            dismiss_clicked = true;
                        }
                    });
            });

        if dismiss_clicked {
            if showing_storage_fault {
                app.engine_storage_faults.clear();
                app.dismissed_storage_fault = Some(full_msg);
            }
            if let Some(ref mut toast) = app.header_toast {
                toast.dismissed = true;
            }
        }
    }

    /// Computes vertically centered layout rects for the header notification toast:
    /// `(content_rect, close_hit_rect, close_icon_rect)`.
    fn toast_row_rects(row_rect: egui::Rect) -> (egui::Rect, egui::Rect, egui::Rect) {
        let close_size = 16.0_f32.min(row_rect.height()).max(12.0);
        let close_gap = 8.0_f32;
        let close_center = egui::pos2(row_rect.right() - close_size * 0.5, row_rect.center().y);
        let close_icon_rect =
            egui::Rect::from_center_size(close_center, egui::vec2(close_size, close_size));
        let close_hit_rect = egui::Rect::from_center_size(
            close_center,
            egui::vec2((close_size + 4.0).min(row_rect.width()), row_rect.height()),
        );
        let content_right = (close_icon_rect.left() - close_gap).max(row_rect.left() + 24.0);
        let content_rect =
            egui::Rect::from_min_max(row_rect.min, egui::pos2(content_right, row_rect.max.y));
        (content_rect, close_hit_rect, close_icon_rect)
    }

    /// Paints a crisp vector rounded-square close icon (`×`) centered inside `icon_rect`
    /// with hover/press affordance and zero font-baseline drift.
    fn draw_toast_close_button(
        ui: &mut egui::Ui,
        hit_rect: egui::Rect,
        icon_rect: egui::Rect,
        fg: Color32,
        is_dark: bool,
    ) -> egui::Response {
        let resp = ui
            .interact(
                hit_rect,
                ui.id().with("toast_dismiss_btn"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Dismiss notification");

        let hovered = resp.hovered();
        let pressed = resp.is_pointer_button_down_on();
        let fill = if pressed {
            fg.gamma_multiply(if is_dark { 0.28 } else { 0.22 })
        } else if hovered {
            fg.gamma_multiply(if is_dark { 0.16 } else { 0.12 })
        } else {
            Color32::TRANSPARENT
        };
        let stroke_col = if hovered || pressed {
            fg
        } else {
            fg.gamma_multiply(0.90)
        };

        let painter = ui.painter();
        let box_rect = icon_rect.shrink(0.75);
        let corner = (box_rect.width() * 0.24).clamp(2.5, 4.5).round() as u8;
        let border_w = if hovered || pressed { 1.6_f32 } else { 1.4_f32 };
        painter.rect(
            box_rect,
            CornerRadius::same(corner),
            fill,
            Stroke::new(border_w, stroke_col),
            egui::StrokeKind::Middle,
        );

        let c = box_rect.center();
        let half = box_rect.width() * 0.215;
        let x_w = if hovered || pressed {
            1.75_f32
        } else {
            1.55_f32
        };
        let tl = egui::pos2(c.x - half, c.y - half);
        let br = egui::pos2(c.x + half, c.y + half);
        let tr = egui::pos2(c.x + half, c.y - half);
        let bl = egui::pos2(c.x - half, c.y + half);
        painter.line_segment([tl, br], Stroke::new(x_w, stroke_col));
        painter.line_segment([tr, bl], Stroke::new(x_w, stroke_col));
        let cap_r = x_w * 0.45;
        for pt in [tl, br, tr, bl] {
            painter.circle_filled(pt, cap_r, stroke_col);
        }

        resp
    }

    fn clean_single_line(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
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

    /// Resolves a canonical unit hint (`"OHM"`, `"A"`, `"V"`, `"Hz"`, `"°C"`, `"F"`, `"s"`)
    /// from either a driver's unit string (e.g. `"Ω"`, `"Ω (4W)"`, `"A DC"`) or a function token
    /// (e.g. `"OHM"`, `"OHMF"`, `"TRUE_OHMS"`, `"True-Ω"`, `"DCI"`, `"ACI"`).
    pub(crate) fn resolve_dmm_unit_hint(unit_s: &str, func_s: &str) -> &'static str {
        fn classify(token: &str) -> Option<&'static str> {
            let t = token.trim();
            if t.is_empty() {
                return None;
            }
            if t.contains('Ω') {
                return Some("OHM");
            }
            if t.contains("°C") {
                return Some("°C");
            }
            let up = t.to_ascii_uppercase();
            if matches!(
                up.as_str(),
                "OHM"
                    | "OHMS"
                    | "OHMF"
                    | "OHM2W"
                    | "OHM4W"
                    | "RES"
                    | "TRUE_OHMS"
                    | "HI_OHMS"
                    | "FRES"
            ) || up.contains("OHM")
                || up.contains("RES")
            {
                return Some("OHM");
            }
            if matches!(up.as_str(), "A" | "A DC" | "A AC" | "DCI" | "ACI")
                || up.starts_with("A ")
                || up.starts_with("CURR")
            {
                return Some("A");
            }
            if matches!(up.as_str(), "HZ" | "FREQ") {
                return Some("Hz");
            }
            if matches!(up.as_str(), "PRT" | "TEMP" | "C") {
                return Some("°C");
            }
            if matches!(up.as_str(), "F" | "CAP") {
                return Some("F");
            }
            if matches!(up.as_str(), "S" | "PER") {
                return Some("s");
            }
            if matches!(up.as_str(), "V" | "V DC" | "V AC" | "DCV" | "ACV" | "WB")
                || up.starts_with("V ")
                || up.starts_with("VOLT")
            {
                return Some("V");
            }
            None
        }

        classify(unit_s).or_else(|| classify(func_s)).unwrap_or("V")
    }

    pub(crate) fn unit_symbol_from_hint(unit_hint: &str) -> &'static str {
        match unit_hint {
            "OHM" | "Ω" => "Ω",
            "A" => "A",
            "Hz" => "Hz",
            "°C" => "°C",
            "F" => "F",
            "s" => "s",
            _ => "V",
        }
    }

    fn format_plus_minus_si(u_si: f64, unit_hint: &str) -> String {
        let u_sym = Self::unit_symbol_from_hint(unit_hint);
        let mag = u_si.abs();
        if mag >= 1e6 {
            format!("±{} M{u_sym}", format_compact_decimal(mag * 1e-6, 3))
        } else if mag >= 1e3 && u_sym == "Ω" {
            format!("±{} k{u_sym}", format_compact_decimal(mag * 1e-3, 3))
        } else if mag >= 1.0 {
            format!("±{} {u_sym}", format_compact_decimal(mag, 3))
        } else if mag >= 1e-3 {
            format!("±{} m{u_sym}", format_compact_decimal(mag * 1e3, 3))
        } else if mag >= 1e-6 {
            format!("±{} µ{u_sym}", format_compact_decimal(mag * 1e6, 2))
        } else if mag >= 1e-9 {
            format!("±{} n{u_sym}", format_compact_decimal(mag * 1e9, 2))
        } else if mag == 0.0 {
            format!("±0 {u_sym}")
        } else {
            trim_trailing_zeros_in_readout(&format!("±{mag:.2e} {u_sym}"))
        }
    }

    /// Computes live burst statistics (`n`, `min`, `max`, `median`, `mean`, sample `std_dev`) over kept
    /// (non-settling, finite) samples in the active measurement burst.
    pub(crate) fn compute_live_burst_stats(
        samples: &[pandora_core::LiveSampleEvent],
    ) -> Option<(usize, f64, f64, f64, Option<f64>)> {
        let mut vals: Vec<f64> = samples
            .iter()
            .filter(|s| s.stage != pandora_core::SampleStage::Settling && s.raw_reading.is_finite())
            .map(|s| s.raw_reading)
            .collect();
        let n = vals.len();
        if n == 0 {
            return None;
        }
        vals.sort_by(|a, b| a.total_cmp(b));
        let min_v = vals[0];
        let max_v = vals[n - 1];
        let median_v = if n % 2 == 1 {
            vals[n / 2]
        } else {
            0.5 * (vals[n / 2 - 1] + vals[n / 2])
        };
        let std_dev = if n >= 2 {
            let mean = vals.iter().sum::<f64>() / (n as f64);
            let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / ((n - 1) as f64);
            Some(var.sqrt())
        } else {
            None
        };
        Some((n, min_v, max_v, median_v, std_dev))
    }

    fn compute_live_burst_mean(samples: &[pandora_core::LiveSampleEvent]) -> Option<f64> {
        let mut sum = 0.0_f64;
        let mut n = 0usize;
        for s in samples {
            if s.stage != pandora_core::SampleStage::Settling && s.raw_reading.is_finite() {
                sum += s.raw_reading;
                n += 1;
            }
        }
        (n > 0).then_some(sum / (n as f64))
    }

    /// Formats a burst statistic (`MEAN`, `MIN`, `MAX`, `MEDIAN`) in both absolute SI units and ppm
    /// with meaningless trailing zeros removed.
    pub(crate) fn format_live_stat_abs_and_ppm(
        val: f64,
        nom_opt: Option<f64>,
        range_si: Option<f64>,
        unit_hint: &str,
        raw_sci: bool,
    ) -> String {
        let abs_s = trim_trailing_zeros_in_readout(&format_metrology_reading(
            val, unit_hint, 8, true, raw_sci,
        ));
        if let Some(nom) = nom_opt.filter(|n| n.is_finite() && n.abs() > 1e-12) {
            let ppm = ((val - nom) / nom.abs()) * 1e6;
            if ppm.is_finite() {
                let sign = if ppm >= 0.0 { "+" } else { "" };
                return format!("{abs_s} ({sign}{} ppm)", format_compact_decimal(ppm, 2));
            }
        } else if let Some(rng) = range_si.filter(|r| r.is_finite() && *r > 1e-12) {
            let ppm_fs = (val / rng) * 1e6;
            if ppm_fs.is_finite() {
                let sign = if ppm_fs >= 0.0 { "+" } else { "" };
                return format!(
                    "{abs_s} ({sign}{} ppm FS)",
                    format_compact_decimal(ppm_fs, 2)
                );
            }
        }
        abs_s
    }

    /// Formats the burst sample standard deviation in both absolute SI units and ppm
    /// with meaningless trailing zeros removed.
    pub(crate) fn format_live_stddev_abs_and_ppm(
        sd: f64,
        nom_opt: Option<f64>,
        range_si: Option<f64>,
        unit_hint: &str,
    ) -> String {
        let abs_s = Self::format_plus_minus_si(sd, unit_hint);
        if let Some(nom) = nom_opt.filter(|n| n.is_finite() && n.abs() > 1e-12) {
            let ppm = (sd / nom.abs()) * 1e6;
            if ppm.is_finite() {
                return format!("{abs_s} (±{} ppm)", format_compact_decimal(ppm, 2));
            }
        } else if let Some(rng) = range_si.filter(|r| r.is_finite() && *r > 1e-12) {
            let ppm_fs = (sd / rng) * 1e6;
            if ppm_fs.is_finite() {
                return format!("{abs_s} (±{} ppm FS)", format_compact_decimal(ppm_fs, 2));
            }
        }
        abs_s
    }

    fn draw_vfd_aux_kv_compact(
        ui: &mut egui::Ui,
        vfd: &VfdPalette,
        key: &str,
        val: &str,
        val_col: Color32,
    ) {
        let row_w = ui.available_width().max(48.0);
        ui.allocate_ui_with_layout(
            egui::vec2(row_w, 15.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().interact_size.y = 14.0;
                ui.add_sized(
                    [44.0, 14.0],
                    egui::Label::new(RichText::new(key).size(9.5).strong().color(vfd.label_muted))
                        .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(val)
                            .monospace()
                            .size(10.6)
                            .strong()
                            .color(val_col),
                    )
                    .truncate(),
                );
            },
        );
    }

    fn draw_meter_bezel_tabs(
        active_5790a: &mut bool,
        active_6010b: &mut bool,
        ui: &mut egui::Ui,
        pal: &Palette,
        primary_dmm: pandora_core::PrimaryReferenceDmm,
        show_5790a_tab: bool,
        show_6010b_tab: bool,
    ) {
        if !show_5790a_tab && !show_6010b_tab {
            return;
        }
        let mk_tab = |ui: &mut egui::Ui, label: &str, active: bool| -> egui::Response {
            let btn = if active {
                egui::Button::new(
                    RichText::new(label)
                        .size(11.0)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.accent)
            } else {
                egui::Button::new(RichText::new(label).size(11.0))
            };
            ui.add(btn)
        };
        if show_6010b_tab
            && mk_tab(ui, "6010B", *active_6010b)
                .on_hover_text("Switch right status window to MIL 6010B DCC Resistance Bridge")
                .clicked()
        {
            *active_6010b = true;
            *active_5790a = false;
        }
        if show_5790a_tab
            && mk_tab(ui, "5790A", !*active_6010b && *active_5790a)
                .on_hover_text("Switch right status window to Fluke 5790A AC Standard")
                .clicked()
        {
            *active_5790a = true;
            *active_6010b = false;
        }
        if mk_tab(
            ui,
            primary_dmm.short_label(),
            !*active_6010b && !*active_5790a,
        )
        .on_hover_text(format!(
            "Switch right status window to {}",
            primary_dmm.label()
        ))
        .clicked()
        {
            *active_5790a = false;
            *active_6010b = false;
        }
    }

    /// Computes the live manufacturer-specification uncertainty for the currently arriving
    /// Reference DMM sample using value, current range, and the user-selected Reference spec interval.
    fn format_live_dmm_uncertainty(
        app: &Cal5700App,
        dmm: pandora_core::PrimaryReferenceDmm,
        func_code: &str,
        reading: f64,
        range_si: Option<f64>,
        freq_hz: f64,
        unit_hint: &str,
    ) -> Option<String> {
        if !reading.is_finite() {
            return None;
        }
        let u_ppm = if reading.abs() <= 1e-12 {
            let rng = range_si.unwrap_or(1.0);
            pandora_core::primary_dmm::primary_dmm_zero_uncertainty_ppm_fs(
                dmm,
                func_code,
                rng,
                rng,
                app.config.ref_spec_interval,
                app.config.effective_meter_ref_tier(),
            )?
        } else {
            pandora_core::primary_dmm::primary_dmm_uncertainty_ppm(
                dmm,
                func_code,
                reading,
                freq_hz,
                app.config.ref_spec_interval,
                app.config.effective_meter_ref_tier(),
                range_si,
            )?
        };
        if !u_ppm.is_finite() || u_ppm <= 0.0 {
            return None;
        }
        let scale = if reading.abs() > 1e-12 {
            reading.abs()
        } else {
            range_si.unwrap_or(1.0)
        };
        let u_si = (u_ppm * 1e-6) * scale;
        let abs_str = Self::format_plus_minus_si(u_si, unit_hint);
        if reading.abs() > 1e-12 {
            Some(format!(
                "{abs_str} ({} ppm)",
                format_compact_decimal(u_ppm, 1)
            ))
        } else {
            Some(abs_str)
        }
    }

    /// Calculates the measured sampling period between the 2nd and 3rd sample (`samples[2] - samples[1]`)
    /// once at least 3 samples have arrived, and estimates remaining time to complete the point.
    fn format_live_period_and_eta(
        samples: &[pandora_core::LiveSampleEvent],
        target_samples: usize,
    ) -> (String, String) {
        if samples.len() < 3 {
            return ("calc (3rd)…".to_string(), "—".to_string());
        }
        let period_s = (samples[2].elapsed_secs - samples[1].elapsed_secs).max(0.0);
        if !period_s.is_finite() || period_s <= 0.0 {
            return ("—".to_string(), "—".to_string());
        }
        let period_txt = if period_s >= 1.0 {
            format!("{period_s:.2} s")
        } else {
            format!("{:.0} ms", period_s * 1000.0)
        };
        let rem = target_samples.saturating_sub(samples.len());
        let eta_s = period_s * (rem as f64);
        let eta_txt = if rem == 0 {
            "0.0 s".to_string()
        } else if eta_s >= 60.0 {
            let mins = (eta_s / 60.0).floor() as u64;
            let secs = eta_s - (mins as f64) * 60.0;
            format!("{mins}m {secs:.0}s")
        } else {
            format!("{eta_s:.1} s")
        };
        (period_txt, eta_txt)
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

    fn draw_vfd_annunciator_row(
        ui: &mut egui::Ui,
        vfd: &VfdPalette,
        total_w: f32,
        tiles: &[(&str, String, bool)],
    ) {
        let n = tiles.len().max(1) as f32;
        let gap = 4.0_f32;
        let tile_w = ((total_w - gap * (n - 1.0)) / n).floor().max(48.0);
        let tile_h = 28.0_f32;

        ui.allocate_ui_with_layout(
            egui::vec2(total_w, tile_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (lbl, val, lit) in tiles {
                    let (bg, stroke_col, val_col) = if *lit {
                        (
                            vfd.tile_active_bg,
                            vfd.tile_active_stroke,
                            vfd.tile_active_fg,
                        )
                    } else {
                        (vfd.tile_bg, vfd.tile_stroke, vfd.title_fg)
                    };
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(tile_w, tile_h), egui::Sense::hover());
                    let painter = ui.painter_at(rect);
                    painter.rect(
                        rect,
                        CornerRadius::same(4),
                        bg,
                        Stroke::new(1.0_f32, stroke_col),
                        egui::epaint::StrokeKind::Inside,
                    );
                    painter.text(
                        egui::pos2(rect.left() + 6.0, rect.top() + 3.0),
                        egui::Align2::LEFT_TOP,
                        *lbl,
                        egui::FontId::proportional(9.5),
                        vfd.label_muted,
                    );
                    painter.text(
                        egui::pos2(rect.left() + 6.0, rect.bottom() - 3.0),
                        egui::Align2::LEFT_BOTTOM,
                        val,
                        egui::FontId::monospace(11.6),
                        val_col,
                    );
                }
            },
        );
    }

    fn draw_vfd_aux_kv(
        ui: &mut egui::Ui,
        vfd: &VfdPalette,
        key: &str,
        val: &str,
        val_col: Color32,
    ) {
        let row_w = ui.available_width().max(64.0);
        ui.allocate_ui_with_layout(
            egui::vec2(row_w, 17.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().interact_size.y = 16.0;
                ui.add_sized(
                    [56.0, 16.0],
                    egui::Label::new(
                        RichText::new(key)
                            .size(10.5)
                            .strong()
                            .color(vfd.label_muted),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(val)
                            .monospace()
                            .size(12.8)
                            .strong()
                            .color(val_col),
                    )
                    .truncate(),
                );
            },
        );
    }

    fn draw_locked_bezel_shell(
        ui: &mut egui::Ui,
        inst_w: f32,
        deck_h: f32,
        vfd: &VfdPalette,
        add_contents: impl FnOnce(&mut egui::Ui),
    ) -> f32 {
        let (outer_rect, _) =
            ui.allocate_exact_size(egui::vec2(inst_w, deck_h), egui::Sense::hover());
        ui.painter().rect(
            outer_rect,
            CornerRadius::same(8),
            vfd.bezel_bg,
            Stroke::new(1.3_f32, vfd.bezel_stroke),
            egui::epaint::StrokeKind::Inside,
        );
        let inner_rect = outer_rect.shrink2(egui::vec2(12.0, 8.0));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        child.set_clip_rect(outer_rect.shrink(1.5));
        child.spacing_mut().item_spacing.y = 5.0;
        child.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        add_contents(&mut child);
        outer_rect.height()
    }

    /// Renders full-width dual VFD/LCD instrument displays (Source Calibrator + Reference Multimeter)
    /// with recessed smoked-glass primary readouts, split calibration-procedure auxiliary panes, and
    /// separated illuminated annunciator tiles. Pure stateless sizing guarantees 0.00 px layout drift.
    pub fn show_calibration_deck(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let vfd = app.display_theme.vfd_palette(pal);
        let total_w = ui.available_width();
        let gap = 6.0_f32;
        let inst_w = ((total_w - gap).max(360.0) * 0.5).floor();
        let deck_h = 204.0_f32;
        let inner_w = (inst_w - 24.0_f32).max(160.0);
        let glass_h = 112.0_f32;
        let mut cal_bezel_h = deck_h;
        let mut ref_bezel_h = deck_h;
        let primary_digit_sz = if inst_w >= 620.0 {
            28.5_f32
        } else if inst_w >= 500.0 {
            24.5_f32
        } else {
            20.5_f32
        };

        let cal_tag = app.config.user_tags.calibrator.trim().to_string();
        let m3458a_tag = app.config.user_tags.meter_3458a.trim().to_string();
        let m5790a_tag = app.config.user_tags.meter_5790a.trim().to_string();
        let active_proc_step = app
            .phase_status
            .3
            .then(|| Self::truncate_bar_text(&app.phase_status.1, 34));

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            // =========================================================================
            // 1. Source Calibrator VFD Bezel (Fluke 5700/5720/5730A or Datron 4708/4808)
            // =========================================================================
            cal_bezel_h = Self::draw_locked_bezel_shell(ui, inst_w, deck_h, &vfd, |ui| {
                            if let Some(cs) = &app.calibrator_state {
                                let is_datron = cs.serial.starts_with("Datron")
                                    || matches!(
                                        cs.model,
                                        pandora_core::CalibratorModel::Datron4808
                                            | pandora_core::CalibratorModel::Datron4708
                                            | pandora_core::CalibratorModel::Datron4200A
                                    )
                                    || app.is_datron_active();
                                let is_unknown = matches!(
                                    cs.state_certainty,
                                    pandora_instruments::HardwareStateCertainty::Unknown { .. }
                                ) || app.calibrator_unknown_reason.is_some();
                                let is_local_unpolled = matches!(
                                    cs.state_certainty,
                                    pandora_instruments::HardwareStateCertainty::LocalControlUnknown
                                );

                                // Band 1: Modelplate & Hardware State Lamp
                                ui.allocate_ui_with_layout(
                                    egui::vec2(inner_w, 22.0),
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if is_unknown {
                                            draw_pill(ui, "STATE UNKNOWN", Color32::WHITE, pal.bad);
                                        } else if is_local_unpolled {
                                            draw_pill(
                                                ui,
                                                "LOCAL (GTL)",
                                                Color32::from_rgb(20, 20, 20),
                                                pal.weak,
                                            );
                                        } else if cs.high_voltage_active {
                                            draw_pill(
                                                ui,
                                                &format!(
                                                    "HV >{} V",
                                                    pandora_core::HV_GATE_THRESHOLD_V as u32
                                                ),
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
                                        if !cal_tag.is_empty() {
                                            draw_pill(
                                                ui,
                                                &Self::truncate_bar_text(&cal_tag, 18),
                                                pal.accent_fg(),
                                                pal.accent_soft_bg,
                                            );
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                let cal_hdr_lbl = if is_datron {
                                                    format!(
                                                        "{}  •  FW {}",
                                                        model_display_str(cs.model),
                                                        cs.firmware
                                                    )
                                                } else {
                                                    format!(
                                                        "{}  •  SN {}  (FW {})",
                                                        model_display_str(cs.model),
                                                        cs.serial,
                                                        cs.firmware
                                                    )
                                                };
                                                ui.label(
                                                    RichText::new(cal_hdr_lbl)
                                                        .size(12.6)
                                                        .strong()
                                                        .color(vfd.title_fg),
                                                );
                                            },
                                        );
                                    },
                                );

                                // Band 2: Recessed Smoked-Glass VFD Window
                                Frame::NONE
                                    .fill(vfd.glass_bg)
                                    .stroke(Stroke::new(1.1_f32, vfd.glass_stroke))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(12, 7))
                                    .show(ui, |ui| {
                                        let gw = (inner_w - 26.2_f32).max(120.0);
                                        let gh = glass_h - 16.2_f32;
                                        ui.set_min_size(egui::vec2(gw, gh));
                                        ui.set_max_size(egui::vec2(gw, gh));

                                        if is_unknown {
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 4.0;
                                                ui.label(
                                                    RichText::new("STATE UNKNOWN")
                                                        .monospace()
                                                        .size(primary_digit_sz * 0.85)
                                                        .strong()
                                                        .color(pal.bad),
                                                );
                                                let reason = match &cs.state_certainty {
                                                    pandora_instruments::HardwareStateCertainty::Unknown {
                                                        reason,
                                                    } => reason.clone(),
                                                    _ => app
                                                        .calibrator_unknown_reason
                                                        .clone()
                                                        .unwrap_or_default(),
                                                };
                                                ui.label(
                                                    RichText::new(Self::format_unknown_prompt(&reason))
                                                        .size(12.6)
                                                        .color(pal.bad),
                                                );
                                            });
                                        } else if is_local_unpolled {
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 4.0;
                                                ui.label(
                                                    RichText::new("LOCAL CONTROL — UNPOLLED")
                                                        .monospace()
                                                        .size(primary_digit_sz * 0.82)
                                                        .strong()
                                                        .color(pal.weak),
                                                );
                                                ui.label(
                                                    RichText::new(
                                                        "Front panel unlocked (IEEE-488 GTL) — Poll Bench to verify state",
                                                    )
                                                    .size(12.6)
                                                    .color(pal.weak),
                                                );
                                            });
                                        } else {
                                            let left_pane_w = (gw * 0.58).floor();
                                            let right_pane_w = (gw - left_pane_w - 14.0).max(90.0);
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(left_pane_w, gh),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.y = 3.0;
                                                        let disp_u =
                                                            pandora_instruments::units::display_unit_symbol(
                                                                &cs.output_unit,
                                                            );
                                                        let val_txt = if app.raw_scientific_readout {
                                                            trim_trailing_zeros_in_readout(
                                                                &format_metrology_reading(
                                                                    cs.output_value,
                                                                    disp_u,
                                                                    8,
                                                                    true,
                                                                    true,
                                                                ),
                                                            )
                                                        } else if cs.output_value == 0.0 {
                                                            format!("0 {disp_u}")
                                                        } else {
                                                            format_setpoint(cs.output_value, disp_u)
                                                        };
                                                        let digit_col = if cs.high_voltage_active {
                                                            pal.bad
                                                        } else {
                                                            vfd.source_primary
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(val_txt)
                                                                    .monospace()
                                                                    .size(primary_digit_sz)
                                                                    .strong()
                                                                    .color(digit_col),
                                                            )
                                                            .truncate(),
                                                        );

                                                        let is_ohm = cs
                                                            .output_unit
                                                            .eq_ignore_ascii_case("OHM")
                                                            || cs.output_unit == "Ω";
                                                        let freq_part = if is_ohm {
                                                            " Cardinal / Synth Ω".to_string()
                                                        } else if cs.frequency_hz > 0.0 {
                                                            format!(
                                                                "AC  •  {}",
                                                                format_frequency(cs.frequency_hz)
                                                            )
                                                        } else {
                                                            "DC Output".to_string()
                                                        };
                                                        let sub_line = match &active_proc_step {
                                                            Some(step) => {
                                                                format!("{freq_part}  •  {step}")
                                                            }
                                                            None => freq_part,
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(sub_line)
                                                                    .monospace()
                                                                    .size(12.6)
                                                                    .color(vfd.secondary),
                                                            )
                                                            .truncate(),
                                                        );
                                                    },
                                                );

                                                let (div_rect, _) = ui.allocate_exact_size(
                                                    egui::vec2(2.0, gh),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().line_segment(
                                                    [div_rect.center_top(), div_rect.center_bottom()],
                                                    Stroke::new(1.0_f32, vfd.divider),
                                                );

                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(right_pane_w, gh),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.y = 3.5;
                                                        let human_range =
                                                            pandora_instruments::units::human_calibrator_range_label(
                                                                &cs.active_range,
                                                            );
                                                        let (rng_txt, rng_col) = if cs.range_locked {
                                                            (
                                                                format!("{human_range} [LOCK]"),
                                                                vfd.tile_active_fg,
                                                            )
                                                        } else {
                                                            (
                                                                format!("{human_range} [AUTO]"),
                                                                vfd.secondary,
                                                            )
                                                        };
                                                        Self::draw_vfd_aux_kv(
                                                            ui,
                                                            &vfd,
                                                            "RANGE",
                                                            &rng_txt,
                                                            rng_col,
                                                        );

                                                        let uncert_lbl =
                                                            if let Some(u) = cs.live_uncert_ppm {
                                                                format!(
                                                                    "±{} ppm",
                                                                    format_compact_decimal(u, 2)
                                                                )
                                                            } else {
                                                                "—".to_string()
                                                            };
                                                        Self::draw_vfd_aux_kv(
                                                            ui,
                                                            &vfd,
                                                            "UNCERT",
                                                            &uncert_lbl,
                                                            vfd.secondary,
                                                        );

                                                        if let Some((f_code, ref f_msg)) =
                                                            cs.last_fault
                                                        {
                                                            Self::draw_vfd_aux_kv(
                                                                ui,
                                                                &vfd,
                                                                "FAULT",
                                                                &format!("{f_code}: {f_msg}"),
                                                                pal.bad,
                                                            );
                                                        } else if let Some(ct) = cs.cal_temp_c {
                                                            Self::draw_vfd_aux_kv(
                                                                ui,
                                                                &vfd,
                                                                "CAL TEMP",
                                                                &format!(
                                                                    "{} °C",
                                                                    format_compact_decimal(ct, 1)
                                                                ),
                                                                vfd.title_fg,
                                                            );
                                                        } else {
                                                            let state_s = if cs.operate {
                                                                "OPERATE ACTIVE"
                                                            } else {
                                                                "STANDBY SAFE"
                                                            };
                                                            Self::draw_vfd_aux_kv(
                                                                ui,
                                                                &vfd,
                                                                "STATE",
                                                                state_s,
                                                                vfd.title_fg,
                                                            );
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                    });

                                // Band 3: Separated Front-Panel Annunciator Tiles
                                let tiles: [(&str, String, bool); 5] = if is_datron {
                                    let fn_s = match cs.function {
                                        Some(pandora_instruments::CalFunction::DcVolts) => "F0 DCV",
                                        Some(pandora_instruments::CalFunction::AcVolts)
                                        | Some(pandora_instruments::CalFunction::WidebandAc) => {
                                            "F1 ACV"
                                        }
                                        Some(pandora_instruments::CalFunction::DcCurrent) => {
                                            "F2 DCI"
                                        }
                                        Some(pandora_instruments::CalFunction::AcCurrent) => {
                                            "F3 ACI"
                                        }
                                        Some(pandora_instruments::CalFunction::Resistance2W)
                                        | Some(pandora_instruments::CalFunction::Resistance4W) => {
                                            "F4 OHM"
                                        }
                                        None => "IDLE",
                                    };
                                    let w_s = match cs.cal_switch_enabled {
                                        Some(true) => ("W1 CAL EN", true),
                                        Some(false) => ("W0 RUN", false),
                                        None => ("UNKNOWN", false),
                                    };
                                    [
                                        ("FUNCTION", fn_s.to_string(), !is_unknown),
                                        (
                                            "SENSE",
                                            if cs.ext_sense {
                                                "S1 4W EXT".into()
                                            } else {
                                                "S0 2W INT".into()
                                            },
                                            cs.ext_sense,
                                        ),
                                        (
                                            "GUARD",
                                            if cs.ext_guard {
                                                "G1 EXT".into()
                                            } else {
                                                "G0 INT".into()
                                            },
                                            cs.ext_guard,
                                        ),
                                        ("CAL KEY", w_s.0.into(), w_s.1),
                                        (
                                            "OUTPUT",
                                            if cs.operate {
                                                "O1 ON".into()
                                            } else {
                                                "O0 STBY".into()
                                            },
                                            cs.operate,
                                        ),
                                    ]
                                } else {
                                    let cal_sw = match cs.cal_switch_enabled {
                                        Some(true) => ("ENABLE", true),
                                        Some(false) => ("NORMAL", false),
                                        None => ("—", false),
                                    };
                                    let post_s = if cs.cur_post.trim().is_empty() {
                                        "NORMAL"
                                    } else {
                                        cs.cur_post.as_str()
                                    };
                                    [
                                        (
                                            "SENSE",
                                            if cs.ext_sense {
                                                "4W EXT".into()
                                            } else {
                                                "2W INT".into()
                                            },
                                            cs.ext_sense,
                                        ),
                                        (
                                            "GUARD",
                                            if cs.ext_guard {
                                                "EXT".into()
                                            } else {
                                                "INT".into()
                                            },
                                            cs.ext_guard,
                                        ),
                                        (
                                            "CUR POST",
                                            post_s.to_string(),
                                            !post_s.eq_ignore_ascii_case("NORMAL"),
                                        ),
                                        (
                                            "BOOST",
                                            if cs.is_5725a_actively_used() {
                                                "5725A ON".into()
                                            } else if cs.boost_5725a {
                                                "5725A READY".into()
                                            } else {
                                                "OFF".into()
                                            },
                                            cs.is_5725a_actively_used(),
                                        ),
                                        ("CAL SW", cal_sw.0.into(), cal_sw.1),
                                    ]
                                };
                                Self::draw_vfd_annunciator_row(ui, &vfd, inner_w, &tiles);
                            } else {
                                let offline_title = if app.is_datron_active() {
                                    "Datron / Wavetek 4708 / 4808 Calibrator"
                                } else {
                                    "Fluke 5700 / 5720 / 5730A Calibrator"
                                };
                                ui.allocate_ui_with_layout(
                                    egui::vec2(inner_w, 24.0),
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        draw_pill(
                                            ui,
                                            "OFFLINE",
                                            vfd.title_fg,
                                            vfd.tile_stroke,
                                        );
                                        if !cal_tag.is_empty() {
                                            draw_pill(
                                                ui,
                                                &Self::truncate_bar_text(&cal_tag, 18),
                                                pal.accent_fg(),
                                                pal.accent_soft_bg,
                                            );
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(offline_title)
                                                        .size(12.6)
                                                        .strong()
                                                        .color(vfd.title_fg),
                                                );
                                            },
                                        );
                                    },
                                );
                                Frame::NONE
                                    .fill(vfd.glass_bg)
                                    .stroke(Stroke::new(1.1_f32, vfd.glass_stroke))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(12, 7))
                                    .show(ui, |ui| {
                                        let gw = (inner_w - 26.2_f32).max(120.0);
                                        let gh = glass_h - 16.2_f32;
                                        ui.set_min_size(egui::vec2(gw, gh));
                                        ui.set_max_size(egui::vec2(gw, gh));
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 4.0;
                                            ui.label(
                                                RichText::new("NOT CONNECTED")
                                                    .monospace()
                                                    .size(primary_digit_sz * 0.85)
                                                    .strong()
                                                    .color(vfd.label_muted),
                                            );
                                            ui.label(
                                                RichText::new(
                                                    "Select gateway in Connect the Bench and click Connect & Verify.",
                                                )
                                                .size(12.4)
                                                .color(vfd.label_muted),
                                            );
                                        });
                                    });
                                let idle_tiles = [
                                    ("SENSE", "—".into(), false),
                                    ("GUARD", "—".into(), false),
                                    ("RANGE", "—".into(), false),
                                    ("UNCERT", "—".into(), false),
                                    ("STATE", "OFFLINE".into(), false),
                                ];
                                Self::draw_vfd_annunciator_row(ui, &vfd, inner_w, &idle_tiles);
                            }
            });

            // =========================================================================
            // 2. Reference Meter VFD Bezel (Primary DMM, Fluke 5790A, or MIL 6010B DCC)
            // =========================================================================
            ref_bezel_h = Self::draw_locked_bezel_shell(ui, inst_w, deck_h, &vfd, |ui| {
                            let primary_dmm = app.config.primary_dmm;
                            let primary_dmm_has_state = match primary_dmm {
                                pandora_core::PrimaryReferenceDmm::Hp3458A => app.meter_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Keithley2002 => app.meter_2002_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Keithley2001 => app.meter_2001_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Fluke8508a => app.meter_8508a_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Datron1281 => app.meter_1281_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Datron1271 => app.meter_1271_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Datron4950 => app.meter_4950_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Hp34420a => app.meter_34420a_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Keithley182 => app.meter_182_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::Keithley2182 => app.meter_2182_state.is_some(),
                                pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => app.meter_sdm3065x_state.is_some(),
                            };
                            let show_5790a_tab = app.meter_5790a_enabled
                                || app.meter_5790a_state.is_some()
                                || app.detector_5790a_last_fault.is_some();
                            let show_6010b_tab = app.config.mil6010b_enabled
                                || app.mil6010b_state.connected
                                || app.mil6010b_running
                                || !app.mil6010b_samples.is_empty();
                            let prefer_5790a_only =
                                !app.config.meter_3458a_enabled && app.meter_5790a_enabled;
                            let show_6010b_now = app.active_meter_bezel_mil6010b && show_6010b_tab;
                            let show_5790a_now = !show_6010b_now
                                && (prefer_5790a_only
                                    || (app.active_meter_bezel_5790a
                                        && (app.meter_5790a_state.is_some()
                                            || app.detector_5790a_last_fault.is_some()))
                                    || (!primary_dmm_has_state
                                        && (app.meter_5790a_state.is_some()
                                            || app.detector_5790a_last_fault.is_some())));
                            let ref_nom_opt = app
                                .calibrator_state
                                .as_ref()
                                .filter(|c| c.operate)
                                .map(|c| c.output_value)
                                .or_else(|| app.live_pre_samples.last().map(|s| s.nominal));

                            if show_6010b_now {
                                // MIL 6010B DCC Resistance Bridge VFD Bezel Tab (3-column layout)
                                let st = app.mil6010b_state.clone();
                                let cfg = &app.config.mil6010b_config;
                                ui.allocate_ui_with_layout(
                                    egui::vec2(inner_w, 22.0),
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        Self::draw_meter_bezel_tabs(
                                            &mut app.active_meter_bezel_5790a,
                                            &mut app.active_meter_bezel_mil6010b,
                                            ui,
                                            pal,
                                            primary_dmm,
                                            show_5790a_tab,
                                            show_6010b_tab,
                                        );
                                        if app.mil6010b_running {
                                            draw_pill(ui, "MEASURING", Color32::WHITE, pal.accent);
                                        } else if st.connected {
                                            draw_pill(
                                                ui,
                                                "STANDBY",
                                                Color32::from_rgb(10, 30, 18),
                                                pal.good,
                                            );
                                        } else {
                                            draw_pill(ui, "IDLE", vfd.title_fg, vfd.tile_stroke);
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new("MIL 6010B DCC Resistance Bridge")
                                                        .size(12.6)
                                                        .strong()
                                                        .color(vfd.title_fg),
                                                );
                                            },
                                        );
                                    },
                                );
                                Frame::NONE
                                    .fill(vfd.glass_bg)
                                    .stroke(Stroke::new(1.1_f32, vfd.glass_stroke))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        let gw = (inner_w - 22.2_f32).max(160.0);
                                        let gh = glass_h - 14.2_f32;
                                        ui.set_min_size(egui::vec2(gw, gh));
                                        ui.set_max_size(egui::vec2(gw, gh));
                                        let col1_w = (gw * 0.39).floor();
                                        let col2_w = (gw * 0.27).floor();
                                        let col3_w = (gw - col1_w - col2_w - 16.0).max(90.0);
                                        let nom_ratio = cfg.ratio_rx_over_rs();
                                        let (est_u_ppm, _) =
                                            pandora_instruments::compute_measurand_uncertainty(
                                                st.latest_reading
                                                    .as_ref()
                                                    .map(|r| r.ratio)
                                                    .unwrap_or(nom_ratio),
                                                st.latest_reading
                                                    .as_ref()
                                                    .map(|r| r.rx_ohms)
                                                    .unwrap_or(cfg.rx_nominal_ohms),
                                                cfg.rs_uncert_ppm,
                                            );
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            // Col 1: Primary Rx Reading & Ratio
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(col1_w, gh),
                                                egui::Layout::top_down(egui::Align::LEFT),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.y = 2.5;
                                                    let rdg_txt = if let Some(ref rdg) =
                                                        st.latest_reading
                                                    {
                                                        trim_trailing_zeros_in_readout(
                                                            &format_metrology_reading(
                                                                rdg.rx_ohms,
                                                                "OHM",
                                                                9,
                                                                false,
                                                                app.raw_scientific_readout,
                                                            ),
                                                        )
                                                    } else if app.mil6010b_running {
                                                        "BALANCING…".to_string()
                                                    } else {
                                                        "IDLE  •  6010B".to_string()
                                                    };
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(rdg_txt)
                                                                .monospace()
                                                                .size(primary_digit_sz * 0.90)
                                                                .strong()
                                                                .color(vfd.meter_primary),
                                                        )
                                                        .truncate(),
                                                    );
                                                    let sub1 = if let Some(ref err_msg) =
                                                        st.last_error
                                                    {
                                                        err_msg.clone()
                                                    } else if let Some(ref rdg) = st.latest_reading
                                                    {
                                                        format!(
                                                            "Rx/Rs {} • #{}/{}",
                                                            format_compact_decimal(rdg.ratio, 8),
                                                            rdg.sample_index,
                                                            app.config
                                                                .mil6010b_config
                                                                .meas_count
                                                                .max(1)
                                                        )
                                                    } else if !st.status_summary.is_empty() {
                                                        format!(
                                                            "{} • Nom Rx/Rs {}",
                                                            st.status_summary,
                                                            format_compact_decimal(nom_ratio, 4)
                                                        )
                                                    } else {
                                                        format!(
                                                            "Nom Rx/Rs {} (max 14)",
                                                            format_compact_decimal(nom_ratio, 4)
                                                        )
                                                    };
                                                    let sub1_col = if st.last_error.is_some() {
                                                        Color32::from_rgb(255, 110, 110)
                                                    } else {
                                                        vfd.secondary
                                                    };
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(sub1)
                                                                .monospace()
                                                                .size(11.4)
                                                                .color(sub1_col),
                                                        )
                                                        .truncate(),
                                                    );
                                                    if let Some(ref rdg) = st.latest_reading {
                                                        let sign = if rdg.deviation_ppm >= 0.0 {
                                                            "+"
                                                        } else {
                                                            ""
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(format!(
                                                                    "Dev {sign}{} ppm",
                                                                    format_compact_decimal(
                                                                        rdg.deviation_ppm,
                                                                        3
                                                                    )
                                                                ))
                                                                .monospace()
                                                                .size(11.0)
                                                                .color(vfd.tile_active_fg),
                                                            )
                                                            .truncate(),
                                                        );
                                                    }
                                                },
                                            );
                                            let (div1, _) = ui.allocate_exact_size(
                                                egui::vec2(2.0, gh),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().line_segment(
                                                [div1.center_top(), div1.center_bottom()],
                                                Stroke::new(1.0_f32, vfd.divider),
                                            );
                                            // Col 2: Ratio / Uncertainty / Spec (always shown)
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(col2_w, gh),
                                                egui::Layout::top_down(egui::Align::LEFT),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.y = 3.0;
                                                    let r_now = st
                                                        .latest_reading
                                                        .as_ref()
                                                        .map(|r| r.ratio)
                                                        .unwrap_or(nom_ratio);
                                                    Self::draw_vfd_aux_kv_compact(
                                                        ui,
                                                        &vfd,
                                                        "RANGE",
                                                        &format!(
                                                            "1:{} (≤14)",
                                                            format_compact_decimal(
                                                                r_now.max(1.0 / r_now.max(1e-12)),
                                                                3
                                                            )
                                                        ),
                                                        vfd.secondary,
                                                    );
                                                    Self::draw_vfd_aux_kv_compact(
                                                        ui,
                                                        &vfd,
                                                        "UNCERT",
                                                        &format!(
                                                            "±{} ppm",
                                                            format_compact_decimal(est_u_ppm, 3)
                                                        ),
                                                        vfd.title_fg,
                                                    );
                                                    Self::draw_vfd_aux_kv_compact(
                                                        ui,
                                                        &vfd,
                                                        "SPEC",
                                                        &format!(
                                                            "Rs {} Ω",
                                                            format_compact_decimal(cfg.rs_ohms, 6)
                                                        ),
                                                        vfd.tile_active_fg,
                                                    );
                                                },
                                            );
                                            let (div2, _) = ui.allocate_exact_size(
                                                egui::vec2(2.0, gh),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().line_segment(
                                                [div2.center_top(), div2.center_bottom()],
                                                Stroke::new(1.0_f32, vfd.divider),
                                            );
                                            // Col 3: Compact Statistics
                                            ui.allocate_ui_with_layout(
                                                egui::vec2(col3_w, gh),
                                                egui::Layout::top_down(egui::Align::LEFT),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.y = 0.5;
                                                    let fmt_s = |v: Option<f64>| match v {
                                                        Some(x) => trim_trailing_zeros_in_readout(
                                                            &format_metrology_reading(
                                                                x,
                                                                "OHM",
                                                                8,
                                                                false,
                                                                app.raw_scientific_readout,
                                                            ),
                                                        ),
                                                        None => "—".to_string(),
                                                    };
                                                    let sd_s = match (
                                                        st.rolling_stdev_ohms,
                                                        st.rolling_stdev_ppm,
                                                    ) {
                                                        (Some(sd_o), Some(sd_p)) => format!(
                                                            "{} (±{} ppm)",
                                                            Self::format_plus_minus_si(sd_o, "OHM"),
                                                            format_compact_decimal(sd_p, 3)
                                                        ),
                                                        (Some(sd_o), None) => {
                                                            Self::format_plus_minus_si(sd_o, "OHM")
                                                        }
                                                        _ => "—".to_string(),
                                                    };
                                                    Self::draw_vfd_aux_kv_compact(
                                                        ui,
                                                        &vfd,
                                                        "MEAN",
                                                        &fmt_s(st.rolling_mean_ohms),
                                                        vfd.title_fg,
                                                    );
                                                    Self::draw_vfd_aux_kv_compact(
                                                        ui,
                                                        &vfd,
                                                        "MEDIAN",
                                                        &fmt_s(st.rolling_median_ohms),
                                                        vfd.title_fg,
                                                    );
                                                    Self::draw_vfd_aux_kv_compact(
                                                        ui,
                                                        &vfd,
                                                        "STDDEV",
                                                        &sd_s,
                                                        vfd.tile_active_fg,
                                                    );
                                                    Self::draw_vfd_aux_kv_compact(
                                                        ui,
                                                        &vfd,
                                                        "MIN",
                                                        &fmt_s(st.rolling_min_ohms),
                                                        vfd.secondary,
                                                    );
                                                    Self::draw_vfd_aux_kv_compact(
                                                        ui,
                                                        &vfd,
                                                        "MAX",
                                                        &fmt_s(st.rolling_max_ohms),
                                                        vfd.secondary,
                                                    );
                                                },
                                            );
                                        });
                                    });
                                let tiles = [
                                    (
                                        "TEST Ix",
                                        format!("{} mA", format_compact_decimal(cfg.ix_ma, 3)),
                                        app.mil6010b_running,
                                    ),
                                    ("REV T", format!("{} s", cfg.reversal_time_secs), false),
                                    (
                                        "REF Rs",
                                        format!("{} Ω", format_compact_decimal(cfg.rs_ohms, 6)),
                                        false,
                                    ),
                                    (
                                        "RATIO",
                                        format_compact_decimal(
                                            st.latest_reading
                                                .as_ref()
                                                .map(|r| r.ratio)
                                                .unwrap_or_else(|| cfg.ratio_rx_over_rs()),
                                            5,
                                        ),
                                        true,
                                    ),
                                    (
                                        "STATE",
                                        if app.mil6010b_running {
                                            "ACTIVE".into()
                                        } else if st.connected {
                                            "READY".into()
                                        } else {
                                            "IDLE".into()
                                        },
                                        app.mil6010b_running,
                                    ),
                                ];
                                Self::draw_vfd_annunciator_row(ui, &vfd, inner_w, &tiles);
                            } else if !show_5790a_now {
                                if primary_dmm_has_state {
                                    // Unified Dynamic Reference DMM VFD Bezel for all 11 supported DMMs (including HP 3458A)
                                    let (
                                        title_s,
                                        is_unknown,
                                        is_local_unpolled,
                                        unknown_reason,
                                        pill_s,
                                        reading_opt,
                                        unit_s,
                                        func_s,
                                        range_s,
                                        aper_s,
                                        input_s,
                                        cond_s,
                                    ) = match primary_dmm {
                                        pandora_core::PrimaryReferenceDmm::Hp3458A => {
                                            let ms = app.meter_state.as_ref().unwrap();
                                            let unk = matches!(
                                                ms.state_certainty,
                                                pandora_instruments::HardwareStateCertainty::Unknown { .. }
                                            );
                                            let loc = matches!(
                                                ms.state_certainty,
                                                pandora_instruments::HardwareStateCertainty::LocalControlUnknown
                                            );
                                            let reason = match &ms.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = if ms.id_string.is_empty() {
                                                "HP / Keysight 3458A Reference DMM".to_string()
                                            } else {
                                                ms.id_string.clone()
                                            };
                                            let pill = if let Some(t) = ms.internal_temp_c {
                                                if ms.acal_recommended() {
                                                    format!("{t:.1}°C • ACAL REC")
                                                } else {
                                                    format!("{t:.1}°C • ACAL OK")
                                                }
                                            } else {
                                                "8.5-DIGIT HPL".to_string()
                                            };
                                            let fn_up = ms.active_function.trim().to_ascii_uppercase();
                                            let (fn_lbl, unit_lbl) = match fn_up.as_str() {
                                                "DCV" => ("DCV", "V"),
                                                "ACV" | "ACDCV" => ("ACV", "V"),
                                                "DCI" => ("DCI", "A"),
                                                "ACI" | "ACDCI" => ("ACI", "A"),
                                                "OHM" | "OHM2W" => ("OHM 2W", "Ω"),
                                                "OHMF" | "OHM4W" => ("OHM 4W", "Ω"),
                                                "FREQ" => ("FREQ", "Hz"),
                                                _ => ("DCV", "V"),
                                            };
                                            let rng_txt = if ms.meter_range > 0.0 {
                                                format_compact_decimal(ms.meter_range, 4)
                                            } else {
                                                "AUTO".to_string()
                                            };
                                            let cond = if ms.display_state
                                                == Some(pandora_instruments::Hp3458ADisplayState::Off)
                                            {
                                                "VFD BLANKED".to_string()
                                            } else if ms.acal_recommended() {
                                                "ACAL REC".to_string()
                                            } else {
                                                "READY".to_string()
                                            };
                                            (
                                                title,
                                                unk,
                                                loc,
                                                reason,
                                                pill,
                                                ms.latest_reading.or_else(|| {
                                                    app.live_pre_samples
                                                        .last()
                                                        .map(|p| p.raw_reading)
                                                }),
                                                unit_lbl,
                                                fn_lbl.to_string(),
                                                rng_txt,
                                                format!("{:.2} NPLC", ms.nplc),
                                                "FRONT".to_string(),
                                                cond,
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Keithley2002 => {
                                            let s = app.meter_2002_state.as_ref().unwrap();
                                            let unk = matches!(
                                                s.state_certainty,
                                                pandora_instruments::HardwareStateCertainty::Unknown { .. }
                                            );
                                            let loc = matches!(
                                                s.state_certainty,
                                                pandora_instruments::HardwareStateCertainty::LocalControlUnknown
                                            );
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = if s.identity.model.is_empty() {
                                                "Keithley 2002 Reference DMM".to_string()
                                            } else {
                                                format!(
                                                    "Keithley {} (SN {}, {})",
                                                    s.identity.model,
                                                    s.identity.serial,
                                                    s.identity.firmware_display_str()
                                                )
                                            };
                                            let az_lbl = match s.autozero_type {
                                                pandora_instruments::Keithley2002AutozeroType::Synchronous => "SYNC AZER",
                                                pandora_instruments::Keithley2002AutozeroType::Normal => "NORM AZER",
                                            };
                                            let pill = format!("{} • {az_lbl}", s.options.memory.label());
                                            let mut cond_parts: Vec<&str> = Vec::new();
                                            if s.line_sync { cond_parts.push("LSYN"); }
                                            if s.ocomp_on { cond_parts.push("OCOMP"); }
                                            if s.filter_enabled { cond_parts.push("DFILT"); }
                                            if !s.display_enabled { cond_parts.push("VFD OFF"); }
                                            let cond = if cond_parts.is_empty() {
                                                "READY".to_string()
                                            } else {
                                                cond_parts.join(" ")
                                            };
                                            let term = match s.front_inputs {
                                                Some(true) => "FRONT",
                                                Some(false) => "REAR",
                                                None => "—",
                                            };
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range > 0.0 {
                                                format!(
                                                    "{} {}",
                                                    pandora_instruments::units::format_trimmed_value(s.meter_range, 4),
                                                    s.active_function.unit()
                                                )
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title,
                                                unk,
                                                loc,
                                                reason,
                                                pill,
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                s.active_function.unit(),
                                                s.active_function.scpi_func_name().to_string(),
                                                rng_txt,
                                                format!("{:.2} NPLC • {}d", s.nplc, s.digits),
                                                term.to_string(),
                                                cond,
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                                            let s = app.meter_2001_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = if s.identity.model.is_empty() {
                                                "Keithley 2001 Reference DMM".to_string()
                                            } else {
                                                format!("Keithley {} (SN {}, {})", s.identity.model, s.identity.serial, s.identity.firmware_display_str())
                                            };
                                            let pill = if s.preamp_1801_enabled { "1801 PREAMP" } else { s.options.memory.label() }.to_string();
                                            let term = match s.front_inputs { Some(true) => "FRONT", Some(false) => "REAR", None => "—" };
                                            let rng_txt = if s.autorange { "AUTO".to_string() } else if s.meter_range > 0.0 {
                                                format!("{} {}", pandora_instruments::units::format_trimmed_value(s.meter_range, 4), s.active_function.unit())
                                            } else { "—".to_string() };
                                            (
                                                title, unk, loc, reason, pill,
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                s.active_function.unit(),
                                                s.active_function.scpi_func_name().to_string(),
                                                rng_txt,
                                                format!("{:.2} NPLC • {}d", s.nplc, s.digits),
                                                term.to_string(),
                                                if s.ocomp_on { "OCOMP".to_string() } else { "READY".to_string() },
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Fluke8508a => {
                                            let s = app.meter_8508a_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = format!("Fluke {} ({})", s.identity.model, s.identity.firmware);
                                            let u = s.active_function.unit();
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range > 0.0 {
                                                format!(
                                                    "{} {u}",
                                                    pandora_instruments::units::format_trimmed_value(s.meter_range, 4)
                                                )
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title, unk, loc, reason,
                                                s.input_terminal.label().to_string(),
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                u,
                                                s.active_function.short_label().to_string(),
                                                rng_txt,
                                                s.resolution.short_label().to_string(),
                                                s.input_terminal.command_arg().to_string(),
                                                if s.acv_hires { "HIRES AC".to_string() } else { "READY".to_string() },
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Datron1281 => {
                                            let s = app.meter_1281_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = format!("Datron {} ({})", s.identity.model, s.identity.firmware);
                                            let u = s.active_function.unit();
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range > 0.0 {
                                                format!(
                                                    "{} {u}",
                                                    pandora_instruments::units::format_trimmed_value(s.meter_range, 4)
                                                )
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title, unk, loc, reason,
                                                if s.selfcorr_enabled { "SELFCORR ON" } else { "SELFCORR OFF" }.to_string(),
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                u,
                                                s.active_function.short_label().to_string(),
                                                rng_txt,
                                                s.resolution.short_label().to_string(),
                                                s.input_terminal.command_arg().to_string(),
                                                if s.acv_hires { "HIRES AC".to_string() } else { "READY".to_string() },
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Datron1271 => {
                                            let s = app.meter_1271_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = format!("Datron {} ({})", s.identity.model, s.identity.firmware);
                                            let u = s.active_function.unit();
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range > 0.0 {
                                                format!(
                                                    "{} {u}",
                                                    pandora_instruments::units::format_trimmed_value(s.meter_range, 4)
                                                )
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title, unk, loc, reason,
                                                if s.selfcorr_enabled { "SELFCORR ON" } else { "SELFCORR OFF" }.to_string(),
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                u,
                                                s.active_function.short_label().to_string(),
                                                rng_txt,
                                                s.resolution.short_label().to_string(),
                                                s.input_terminal.command_arg().to_string(),
                                                "READY".to_string(),
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Datron4950 => {
                                            let s = app.meter_4950_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = format!("Datron {} ({})", s.identity.model, s.identity.firmware);
                                            let u = s.active_function.unit();
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range > 0.0 {
                                                format!(
                                                    "{} {u}",
                                                    pandora_instruments::units::format_trimmed_value(s.meter_range, 4)
                                                )
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title, unk, loc, reason,
                                                if s.selfcorr_enabled { "SELFCORR ON" } else { "SELFCORR OFF" }.to_string(),
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                u,
                                                s.active_function.short_label().to_string(),
                                                rng_txt,
                                                s.resolution.short_label().to_string(),
                                                s.input_terminal.command_arg().to_string(),
                                                "READY".to_string(),
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Hp34420a => {
                                            let s = app.meter_34420a_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = if s.identity.model.is_empty() {
                                                "HP / Agilent 34420A NanoVolt/Micro-Ohm".to_string()
                                            } else {
                                                format!("HP {} ({})", s.identity.model, s.identity.firmware)
                                            };
                                            let u = if s.active_function.is_resistance() { "Ω" } else { "V" };
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range > 0.0 {
                                                format!(
                                                    "{} {u}",
                                                    pandora_instruments::units::format_trimmed_value(s.meter_range, 4)
                                                )
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title, unk, loc, reason,
                                                s.active_channel.label().to_string(),
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                u,
                                                s.active_function.scpi_func().to_string(),
                                                rng_txt,
                                                format!("{:.2} NPLC", s.nplc),
                                                s.active_channel.scpi_token().to_string(),
                                                if s.ocomp_on { "OCOMP".to_string() } else { "READY".to_string() },
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Keithley182 => {
                                            let s = app.meter_182_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = if s.identity.model.is_empty() {
                                                "Keithley 182 Sensitive Digital Voltmeter".to_string()
                                            } else {
                                                format!("Keithley {} ({})", s.identity.model, s.identity.firmware)
                                            };
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range_v > 0.0 {
                                                format!(
                                                    "{} V",
                                                    pandora_instruments::units::format_trimmed_value(s.meter_range_v, 4)
                                                )
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title, unk, loc, reason,
                                                if s.analog_filter { "AFILT ON" } else { "NANOVOLT" }.to_string(),
                                                s.latest_reading_v.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                "V",
                                                "DCV".to_string(),
                                                rng_txt,
                                                format!("{:?}", s.integration_rate),
                                                "FRONT".to_string(),
                                                if s.rel_enabled { "REL ON".to_string() } else { "READY".to_string() },
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::Keithley2182 => {
                                            let s = app.meter_2182_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = if s.identity.model.is_empty() {
                                                "Keithley 2182A Nanovoltmeter".to_string()
                                            } else {
                                                format!("Keithley {} ({})", s.identity.model, s.identity.firmware)
                                            };
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range > 0.0 {
                                                pandora_instruments::keithley2182::format_2182_range_label(s.meter_range)
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title, unk, loc, reason,
                                                s.active_channel.label().to_string(),
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                "V",
                                                s.active_function.label().to_string(),
                                                rng_txt,
                                                format!("{:.2} NPLC • {}d", s.nplc, s.resolution_digits),
                                                s.active_channel.label().to_string(),
                                                if s.autozero_enabled { "AZERO ON".to_string() } else { "READY".to_string() },
                                            )
                                        }
                                        pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => {
                                            let s = app.meter_sdm3065x_state.as_ref().unwrap();
                                            let unk = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::Unknown { .. });
                                            let loc = matches!(s.state_certainty, pandora_instruments::HardwareStateCertainty::LocalControlUnknown);
                                            let reason = match &s.state_certainty {
                                                pandora_instruments::HardwareStateCertainty::Unknown { reason } => reason.clone(),
                                                _ => String::new(),
                                            };
                                            let title = if s.identity.serial.is_empty() {
                                                format!("Siglent {} ({})", s.identity.model, s.identity.firmware)
                                            } else {
                                                format!("Siglent {} (SN {}, {})", s.identity.model, s.identity.serial, s.identity.firmware)
                                            };
                                            let rng_txt = if s.autorange {
                                                "AUTO".to_string()
                                            } else if s.meter_range > 0.0 {
                                                pandora_instruments::format_sdm3065x_range_label(s.active_function, s.meter_range)
                                            } else {
                                                "—".to_string()
                                            };
                                            (
                                                title, unk, loc, reason,
                                                if s.high_z_10g { "10 GΩ HI-Z" } else { "6.5-DIGIT SCPI" }.to_string(),
                                                s.latest_reading.or_else(|| app.live_pre_samples.last().map(|p| p.raw_reading)),
                                                s.active_function.unit_label(),
                                                s.active_function.scpi_conf_token().to_string(),
                                                rng_txt,
                                                format!("{} NPLC", s.nplc),
                                                "FRONT".to_string(),
                                                if s.autozero == pandora_instruments::SiglentSdm3065xAutozero::On {
                                                    "AZERO ON".to_string()
                                                } else {
                                                    "READY".to_string()
                                                },
                                            )
                                        }
                                    };

                                    ui.allocate_ui_with_layout(
                                        egui::vec2(inner_w, 22.0),
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            Self::draw_meter_bezel_tabs(
                                                &mut app.active_meter_bezel_5790a,
                                                &mut app.active_meter_bezel_mil6010b,
                                                ui,
                                                pal,
                                                primary_dmm,
                                                show_5790a_tab,
                                                show_6010b_tab,
                                            );
                                            if is_unknown {
                                                draw_pill(ui, "STATE UNKNOWN", Color32::WHITE, pal.bad);
                                            } else if is_local_unpolled {
                                                draw_pill(ui, "LOCAL (GTL)", Color32::from_rgb(20, 20, 20), pal.weak);
                                            } else if !pill_s.is_empty() {
                                                draw_pill(ui, &Self::truncate_bar_text(&pill_s, 22), Color32::from_rgb(10, 30, 18), pal.good);
                                            }
                                            if !m3458a_tag.is_empty() {
                                                draw_pill(ui, &Self::truncate_bar_text(&m3458a_tag, 16), pal.accent_fg(), pal.accent_soft_bg);
                                            }
                                            if primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Hp3458A
                                                && app
                                                    .meter_state
                                                    .as_ref()
                                                    .and_then(|ms| ms.display_state)
                                                    == Some(
                                                        pandora_instruments::Hp3458ADisplayState::Off,
                                                    )
                                            {
                                                draw_pill(
                                                    ui,
                                                    "VFD BLANKED",
                                                    pal.weak,
                                                    pal.card_alt_bg,
                                                );
                                            }
                                            ui.with_layout(
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(&title_s)
                                                            .size(12.6)
                                                            .strong()
                                                            .color(vfd.title_fg),
                                                    );
                                                },
                                            );
                                        },
                                    );
                                    Frame::NONE
                                        .fill(vfd.glass_bg)
                                        .stroke(Stroke::new(1.1_f32, vfd.glass_stroke))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(12, 7))
                                        .show(ui, |ui| {
                                            let gw = (inner_w - 26.2_f32).max(120.0);
                                            let gh = glass_h - 16.2_f32;
                                            ui.set_min_size(egui::vec2(gw, gh));
                                            ui.set_max_size(egui::vec2(gw, gh));
                                            if is_unknown {
                                                ui.vertical(|ui| {
                                                    ui.label(RichText::new("STATE UNKNOWN").monospace().size(primary_digit_sz * 0.85).strong().color(pal.bad));
                                                    ui.label(RichText::new(&unknown_reason).size(11.5).color(vfd.label_muted));
                                                });
                                            } else if is_local_unpolled {
                                                ui.vertical(|ui| {
                                                    ui.label(RichText::new("LOCAL (GTL)").monospace().size(primary_digit_sz * 0.85).strong().color(pal.weak));
                                                    ui.label(RichText::new("Released to front-panel local control").size(12.0).color(vfd.label_muted));
                                                });
                                            } else {
                                                let active_samples: &[pandora_core::LiveSampleEvent] =
                                                    if !app.live_post_samples.is_empty() {
                                                        &app.live_post_samples
                                                    } else {
                                                        &app.live_pre_samples
                                                    };
                                                let live_sample = if app.live_burst_active {
                                                    active_samples.last()
                                                } else {
                                                    None
                                                };
                                                let unit_hint = if let Some(ls) = live_sample {
                                                    if !ls.function.trim().is_empty() {
                                                        Self::resolve_dmm_unit_hint(
                                                            &ls.function,
                                                            unit_s,
                                                        )
                                                    } else {
                                                        Self::resolve_dmm_unit_hint(unit_s, &func_s)
                                                    }
                                                } else {
                                                    Self::resolve_dmm_unit_hint(unit_s, &func_s)
                                                };
                                                let live_rdg_opt = live_sample
                                                    .map(|s| s.raw_reading)
                                                    .filter(|v| v.is_finite());
                                                let _ = reading_opt;
                                                let rdg_txt = match live_rdg_opt {
                                                    Some(v) => trim_trailing_zeros_in_readout(
                                                        &format_metrology_reading(
                                                            v,
                                                            unit_hint,
                                                            9,
                                                            true,
                                                            app.raw_scientific_readout,
                                                        ),
                                                    ),
                                                    None if app.phase_status.3 => {
                                                        "N/A  •  TRIGGER WAIT".to_string()
                                                    }
                                                    None => "N/A  •  IDLE".to_string(),
                                                };
                                                let cur_range_si = match primary_dmm {
                                                    pandora_core::PrimaryReferenceDmm::Keithley2002 => app.meter_2002_state.as_ref().map(|s| s.meter_range),
                                                    pandora_core::PrimaryReferenceDmm::Keithley2001 => app.meter_2001_state.as_ref().map(|s| s.meter_range),
                                                    pandora_core::PrimaryReferenceDmm::Fluke8508a => app.meter_8508a_state.as_ref().map(|s| s.meter_range),
                                                    pandora_core::PrimaryReferenceDmm::Datron1281 => app.meter_1281_state.as_ref().map(|s| s.meter_range),
                                                    pandora_core::PrimaryReferenceDmm::Datron1271 => app.meter_1271_state.as_ref().map(|s| s.meter_range),
                                                    pandora_core::PrimaryReferenceDmm::Datron4950 => app.meter_4950_state.as_ref().map(|s| s.meter_range),
                                                    pandora_core::PrimaryReferenceDmm::Hp34420a => app.meter_34420a_state.as_ref().map(|s| s.meter_range),
                                                    pandora_core::PrimaryReferenceDmm::Keithley182 => app.meter_182_state.as_ref().map(|s| s.meter_range_v),
                                                    pandora_core::PrimaryReferenceDmm::Keithley2182 => app.meter_2182_state.as_ref().map(|s| s.meter_range),
                                                    pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => app.meter_sdm3065x_state.as_ref().map(|s| s.meter_range),
                                                    _ => None,
                                                }
                                                .filter(|&r| r.is_finite() && r > 0.0);
                                                let live_uncert_txt = live_sample.and_then(|ls| {
                                                    Self::format_live_dmm_uncertainty(
                                                        app,
                                                        primary_dmm,
                                                        &ls.function,
                                                        ls.raw_reading,
                                                        cur_range_si,
                                                        ls.measured_freq_hz.unwrap_or(0.0),
                                                        unit_hint,
                                                    )
                                                });
                                                let (period_txt, eta_txt) = if let Some(ls) = live_sample {
                                                    Self::format_live_period_and_eta(
                                                        active_samples,
                                                        ls.target_samples,
                                                    )
                                                } else {
                                                    ("—".to_string(), "—".to_string())
                                                };
                                                let burst_stats = if live_sample.is_some() {
                                                    Self::compute_live_burst_stats(active_samples)
                                                } else {
                                                    None
                                                };
                                                let stat_nom_opt = live_sample
                                                    .map(|s| s.nominal)
                                                    .or(ref_nom_opt);
                                                let burst_mean = if live_sample.is_some() {
                                                    Self::compute_live_burst_mean(active_samples)
                                                } else {
                                                    None
                                                };
                                                let col1_w = (gw * 0.39).floor();
                                                let col2_w = (gw * 0.27).floor();
                                                let col3_w =
                                                    (gw - col1_w - col2_w - 16.0).max(95.0);

                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                    // Column 1: Primary Reading & Aperture/Period
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col1_w, gh),
                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.y = 2.5;
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(rdg_txt)
                                                                        .monospace()
                                                                        .size(primary_digit_sz * 0.90)
                                                                        .strong()
                                                                        .color(vfd.meter_primary),
                                                                )
                                                                .truncate(),
                                                            );
                                                            let sub_s = if let Some(last_s) = live_sample {
                                                                format!(
                                                                    "Sample {}/{} • {}",
                                                                    last_s.sample_index + 1,
                                                                    last_s.target_samples,
                                                                    aper_s
                                                                )
                                                            } else {
                                                                format!("{func_s} • {aper_s}")
                                                            };
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(sub_s)
                                                                        .monospace()
                                                                        .size(11.4)
                                                                        .color(vfd.secondary),
                                                                )
                                                                .truncate(),
                                                            );
                                                            if live_sample.is_some() {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(format!(
                                                                            "Per {period_txt} • ETA {eta_txt}"
                                                                        ))
                                                                        .monospace()
                                                                        .size(10.8)
                                                                        .color(vfd.tile_active_fg),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                            }
                                                        },
                                                    );

                                                    let (div1, _) = ui.allocate_exact_size(
                                                        egui::vec2(2.0, gh),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().line_segment(
                                                        [div1.center_top(), div1.center_bottom()],
                                                        Stroke::new(1.0_f32, vfd.divider),
                                                    );

                                                    // Column 2: Range, Uncertainty & Spec (ALWAYS shown)
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col2_w, gh),
                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.y = 3.0;
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "RANGE",
                                                                &range_s,
                                                                vfd.secondary,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "UNCERT",
                                                                live_uncert_txt
                                                                    .as_deref()
                                                                    .unwrap_or("—"),
                                                                vfd.title_fg,
                                                            );
                                                            let spec_txt = if let Some(ls) = live_sample {
                                                                if ls.spec_ppm.is_finite() && ls.spec_ppm > 0.0 {
                                                                    format!(
                                                                        "±{} ppm ({})",
                                                                        format_compact_decimal(ls.spec_ppm, 2),
                                                                        app.config.ref_spec_interval.as_str()
                                                                    )
                                                                } else {
                                                                    app.config.ref_spec_interval.as_str().to_string()
                                                                }
                                                            } else {
                                                                app.config.ref_spec_interval.as_str().to_string()
                                                            };
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "SPEC",
                                                                &spec_txt,
                                                                vfd.tile_active_fg,
                                                            );
                                                        },
                                                    );

                                                    let (div2, _) = ui.allocate_exact_size(
                                                        egui::vec2(2.0, gh),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().line_segment(
                                                        [div2.center_top(), div2.center_bottom()],
                                                        Stroke::new(1.0_f32, vfd.divider),
                                                    );

                                                    // Column 3: Statistics (compressed spacing)
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col3_w, gh),
                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.y = 0.5;
                                                            let (mean_s, med_s, sd_s, min_s, max_s) =
                                                                if let Some((_, min_v, max_v, med_v, sd_opt)) =
                                                                    burst_stats
                                                                {
                                                                    (
                                                                        burst_mean
                                                                            .map(|mv| {
                                                                                Self::format_live_stat_abs_and_ppm(
                                                                                    mv,
                                                                                    stat_nom_opt,
                                                                                    cur_range_si,
                                                                                    unit_hint,
                                                                                    app.raw_scientific_readout,
                                                                                )
                                                                            })
                                                                            .unwrap_or_else(|| "—".to_string()),
                                                                        Self::format_live_stat_abs_and_ppm(
                                                                            med_v,
                                                                            stat_nom_opt,
                                                                            cur_range_si,
                                                                            unit_hint,
                                                                            app.raw_scientific_readout,
                                                                        ),
                                                                        sd_opt
                                                                            .map(|sd| {
                                                                                Self::format_live_stddev_abs_and_ppm(
                                                                                    sd,
                                                                                    stat_nom_opt,
                                                                                    cur_range_si,
                                                                                    unit_hint,
                                                                                )
                                                                            })
                                                                            .unwrap_or_else(|| "—".to_string()),
                                                                        Self::format_live_stat_abs_and_ppm(
                                                                            min_v,
                                                                            stat_nom_opt,
                                                                            cur_range_si,
                                                                            unit_hint,
                                                                            app.raw_scientific_readout,
                                                                        ),
                                                                        Self::format_live_stat_abs_and_ppm(
                                                                            max_v,
                                                                            stat_nom_opt,
                                                                            cur_range_si,
                                                                            unit_hint,
                                                                            app.raw_scientific_readout,
                                                                        ),
                                                                    )
                                                                } else if live_sample.is_some() {
                                                                    (
                                                                        "settling…".to_string(),
                                                                        "settling…".to_string(),
                                                                        "—".to_string(),
                                                                        "settling…".to_string(),
                                                                        "settling…".to_string(),
                                                                    )
                                                                } else {
                                                                    (
                                                                        "—".to_string(),
                                                                        "—".to_string(),
                                                                        "—".to_string(),
                                                                        "—".to_string(),
                                                                        "—".to_string(),
                                                                    )
                                                                };
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "MEAN",
                                                                &mean_s,
                                                                vfd.title_fg,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "MEDIAN",
                                                                &med_s,
                                                                vfd.title_fg,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "STDDEV",
                                                                &sd_s,
                                                                vfd.tile_active_fg,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "MIN",
                                                                &min_s,
                                                                vfd.secondary,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "MAX",
                                                                &max_s,
                                                                vfd.secondary,
                                                            );
                                                        },
                                                    );
                                                });
                                            }
                                        });
                                    let tiles = [
                                        ("FUNCTION", func_s, true),
                                        ("RANGE", range_s, true),
                                        ("INTEG / RES", aper_s, true),
                                        ("INPUT", input_s, true),
                                        ("COND", cond_s, true),
                                    ];
                                    Self::draw_vfd_annunciator_row(ui, &vfd, inner_w, &tiles);
                                } else if let Some(ms) = &app.meter_state {
                                    let is_unknown = matches!(
                                        ms.state_certainty,
                                        pandora_instruments::HardwareStateCertainty::Unknown { .. }
                                    );
                                    let is_local_unpolled = matches!(
                                        ms.state_certainty,
                                        pandora_instruments::HardwareStateCertainty::LocalControlUnknown
                                    );

                                    // Band 1: Modelplate & ACAL / State Lamp
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(inner_w, 22.0),
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            Self::draw_meter_bezel_tabs(
                                                &mut app.active_meter_bezel_5790a,
                                                &mut app.active_meter_bezel_mil6010b,
                                                ui,
                                                pal,
                                                primary_dmm,
                                                show_5790a_tab,
                                                show_6010b_tab,
                                            );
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
                                                    "LOCAL (GTL)",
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
                                            if !m3458a_tag.is_empty() {
                                                draw_pill(
                                                    ui,
                                                    &Self::truncate_bar_text(&m3458a_tag, 16),
                                                    pal.accent_fg(),
                                                    pal.accent_soft_bg,
                                                );
                                            }
                                            if let Some(disp) = ms.display_state {
                                                if disp
                                                    == pandora_instruments::Hp3458ADisplayState::Off
                                                {
                                                    draw_pill(
                                                        ui,
                                                        "VFD BLANKED",
                                                        pal.weak,
                                                        pal.card_alt_bg,
                                                    );
                                                }
                                            }
                                            ui.with_layout(
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    let title_s = if ms.id_string.is_empty() {
                                                        "HP / Keysight 3458A Reference DMM"
                                                    } else {
                                                        &ms.id_string
                                                    };
                                                    ui.label(
                                                        RichText::new(title_s)
                                                            .size(12.6)
                                                            .strong()
                                                            .color(vfd.title_fg),
                                                    );
                                                },
                                            );
                                        },
                                    );

                                    // Band 2: Recessed Smoked-Glass 8.5-Digit VFD Window
                                    Frame::NONE
                                        .fill(vfd.glass_bg)
                                        .stroke(Stroke::new(1.1_f32, vfd.glass_stroke))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(12, 7))
                                        .show(ui, |ui| {
                                            let gw = (inner_w - 26.2_f32).max(120.0);
                                            let gh = glass_h - 16.2_f32;
                                            ui.set_min_size(egui::vec2(gw, gh));
                                            ui.set_max_size(egui::vec2(gw, gh));

                                            if is_unknown {
                                                ui.vertical(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 4.0;
                                                    ui.label(
                                                        RichText::new("STATE UNKNOWN")
                                                            .monospace()
                                                            .size(primary_digit_sz * 0.85)
                                                            .strong()
                                                            .color(pal.bad),
                                                    );
                                                    let reason = match &ms.state_certainty {
                                                        pandora_instruments::HardwareStateCertainty::Unknown {
                                                            reason,
                                                        } => reason.clone(),
                                                        _ => String::new(),
                                                    };
                                                    ui.label(
                                                        RichText::new(Self::format_unknown_prompt(
                                                            &reason,
                                                        ))
                                                        .size(12.6)
                                                        .color(pal.bad),
                                                    );
                                                });
                                            } else if is_local_unpolled {
                                                ui.vertical(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 4.0;
                                                    ui.label(
                                                        RichText::new("LOCAL CONTROL — UNPOLLED")
                                                            .monospace()
                                                            .size(primary_digit_sz * 0.82)
                                                            .strong()
                                                            .color(pal.weak),
                                                    );
                                                    ui.label(
                                                        RichText::new(
                                                            "Front panel unlocked (IEEE-488 GTL) — Poll Bench to verify state",
                                                        )
                                                        .size(12.6)
                                                        .color(pal.weak),
                                                    );
                                                });
                                            } else {
                                                let active_samples: &[pandora_core::LiveSampleEvent] =
                                                    if !app.live_post_samples.is_empty() {
                                                        &app.live_post_samples
                                                    } else {
                                                        &app.live_pre_samples
                                                    };
                                                let live_sample = if app.live_burst_active {
                                                    active_samples.last()
                                                } else {
                                                    None
                                                };
                                                let unit_hint = if let Some(ls) = live_sample {
                                                    if !ls.function.trim().is_empty() {
                                                        Self::resolve_dmm_unit_hint(
                                                            &ls.function,
                                                            &ms.active_function,
                                                        )
                                                    } else {
                                                        Self::resolve_dmm_unit_hint(
                                                            &ms.active_function,
                                                            "",
                                                        )
                                                    }
                                                } else {
                                                    Self::resolve_dmm_unit_hint(
                                                        &ms.active_function,
                                                        "",
                                                    )
                                                };
                                                let live_rdg_opt = live_sample
                                                    .map(|s| s.raw_reading)
                                                    .filter(|v| v.is_finite());
                                                let rdg_txt = match live_rdg_opt {
                                                    Some(v) => trim_trailing_zeros_in_readout(
                                                        &format_metrology_reading(
                                                            v,
                                                            unit_hint,
                                                            9,
                                                            true,
                                                            app.raw_scientific_readout,
                                                        ),
                                                    ),
                                                    None if app.phase_status.3 => {
                                                        "N/A  •  TRIGGER WAIT".to_string()
                                                    }
                                                    None => "N/A  •  IDLE".to_string(),
                                                };
                                                let cur_range_si =
                                                    (ms.meter_range.is_finite() && ms.meter_range > 0.0)
                                                        .then_some(ms.meter_range);
                                                let live_uncert_txt = live_sample.and_then(|ls| {
                                                    Self::format_live_dmm_uncertainty(
                                                        app,
                                                        pandora_core::PrimaryReferenceDmm::Hp3458A,
                                                        &ls.function,
                                                        ls.raw_reading,
                                                        cur_range_si,
                                                        ls.measured_freq_hz.unwrap_or(0.0),
                                                        unit_hint,
                                                    )
                                                });
                                                let (period_txt, eta_txt) = if let Some(ls) = live_sample {
                                                    Self::format_live_period_and_eta(
                                                        active_samples,
                                                        ls.target_samples,
                                                    )
                                                } else {
                                                    ("—".to_string(), "—".to_string())
                                                };
                                                let burst_stats = if live_sample.is_some() {
                                                    Self::compute_live_burst_stats(active_samples)
                                                } else {
                                                    None
                                                };
                                                let stat_nom_opt = live_sample
                                                    .map(|s| s.nominal)
                                                    .or(ref_nom_opt);
                                                let burst_mean = if live_sample.is_some() {
                                                    Self::compute_live_burst_mean(active_samples)
                                                } else {
                                                    None
                                                };
                                                let col1_w = (gw * 0.39).floor();
                                                let col2_w = (gw * 0.27).floor();
                                                let col3_w =
                                                    (gw - col1_w - col2_w - 16.0).max(95.0);
                                                let rng_disp = format!(
                                                    "{} {}",
                                                    pandora_instruments::units::format_trimmed_value(
                                                        ms.meter_range,
                                                        6
                                                    ),
                                                    Self::unit_symbol_from_hint(unit_hint)
                                                );

                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                    // Column 1: Primary Reading & Aperture/Period
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col1_w, gh),
                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.y = 2.5;
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(rdg_txt)
                                                                        .monospace()
                                                                        .size(primary_digit_sz * 0.90)
                                                                        .strong()
                                                                        .color(vfd.meter_primary),
                                                                )
                                                                .truncate(),
                                                            );

                                                            let aperture_ms = ms
                                                                .measured_sample_ms
                                                                .unwrap_or(ms.nplc * 1000.0 / 60.0);
                                                            let sub_s = if let Some(last_s) = live_sample {
                                                                format!(
                                                                    "Sample {}/{} • {} NPLC",
                                                                    last_s.sample_index + 1,
                                                                    last_s.target_samples,
                                                                    format_compact_decimal(ms.nplc, 3)
                                                                )
                                                            } else if let Some(fh) = app
                                                                .latest_measured_freq_hz
                                                                .filter(|&f| {
                                                                    f > 0.0
                                                                        && (ms.active_function
                                                                            == "ACV"
                                                                            || ms.active_function
                                                                                == "ACI")
                                                                })
                                                            {
                                                                format!(
                                                                    "Freq {} • {}",
                                                                    format_frequency(fh),
                                                                    ms.acv_mode
                                                                )
                                                            } else {
                                                                format!(
                                                                    "{} NPLC ({} ms)",
                                                                    format_compact_decimal(ms.nplc, 3),
                                                                    format_compact_decimal(aperture_ms, 1)
                                                                )
                                                            };
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(sub_s)
                                                                        .monospace()
                                                                        .size(11.4)
                                                                        .color(vfd.secondary),
                                                                )
                                                                .truncate(),
                                                            );
                                                            if live_sample.is_some() {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(format!(
                                                                            "Per {period_txt} • ETA {eta_txt}"
                                                                        ))
                                                                        .monospace()
                                                                        .size(10.8)
                                                                        .color(vfd.tile_active_fg),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                            }
                                                        },
                                                    );

                                                    let (div1, _) = ui.allocate_exact_size(
                                                        egui::vec2(2.0, gh),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().line_segment(
                                                        [div1.center_top(), div1.center_bottom()],
                                                        Stroke::new(1.0_f32, vfd.divider),
                                                    );

                                                    // Column 2: Range, Uncertainty & Spec (ALWAYS shown)
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col2_w, gh),
                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.y = 3.0;
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "RANGE",
                                                                &rng_disp,
                                                                vfd.secondary,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "UNCERT",
                                                                live_uncert_txt
                                                                    .as_deref()
                                                                    .unwrap_or("—"),
                                                                vfd.title_fg,
                                                            );
                                                            let spec_txt = if let Some(ls) = live_sample {
                                                                if ls.spec_ppm.is_finite() && ls.spec_ppm > 0.0 {
                                                                    format!(
                                                                        "±{} ppm ({})",
                                                                        format_compact_decimal(ls.spec_ppm, 2),
                                                                        app.config.meter_ref_tier.label()
                                                                    )
                                                                } else {
                                                                    app.config.meter_ref_tier.label().to_string()
                                                                }
                                                            } else {
                                                                app.config.meter_ref_tier.label().to_string()
                                                            };
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "SPEC",
                                                                &spec_txt,
                                                                vfd.tile_active_fg,
                                                            );
                                                        },
                                                    );

                                                    let (div2, _) = ui.allocate_exact_size(
                                                        egui::vec2(2.0, gh),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().line_segment(
                                                        [div2.center_top(), div2.center_bottom()],
                                                        Stroke::new(1.0_f32, vfd.divider),
                                                    );

                                                    // Column 3: Statistics (compressed spacing)
                                                    ui.allocate_ui_with_layout(
                                                        egui::vec2(col3_w, gh),
                                                        egui::Layout::top_down(egui::Align::LEFT),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.y = 0.5;
                                                            let (mean_s, med_s, sd_s, min_s, max_s) =
                                                                if let Some((_, min_v, max_v, med_v, sd_opt)) =
                                                                    burst_stats
                                                                {
                                                                    (
                                                                        burst_mean
                                                                            .map(|mv| {
                                                                                Self::format_live_stat_abs_and_ppm(
                                                                                    mv,
                                                                                    stat_nom_opt,
                                                                                    cur_range_si,
                                                                                    unit_hint,
                                                                                    app.raw_scientific_readout,
                                                                                )
                                                                            })
                                                                            .unwrap_or_else(|| "—".to_string()),
                                                                        Self::format_live_stat_abs_and_ppm(
                                                                            med_v,
                                                                            stat_nom_opt,
                                                                            cur_range_si,
                                                                            unit_hint,
                                                                            app.raw_scientific_readout,
                                                                        ),
                                                                        sd_opt
                                                                            .map(|sd| {
                                                                                Self::format_live_stddev_abs_and_ppm(
                                                                                    sd,
                                                                                    stat_nom_opt,
                                                                                    cur_range_si,
                                                                                    unit_hint,
                                                                                )
                                                                            })
                                                                            .unwrap_or_else(|| "—".to_string()),
                                                                        Self::format_live_stat_abs_and_ppm(
                                                                            min_v,
                                                                            stat_nom_opt,
                                                                            cur_range_si,
                                                                            unit_hint,
                                                                            app.raw_scientific_readout,
                                                                        ),
                                                                        Self::format_live_stat_abs_and_ppm(
                                                                            max_v,
                                                                            stat_nom_opt,
                                                                            cur_range_si,
                                                                            unit_hint,
                                                                            app.raw_scientific_readout,
                                                                        ),
                                                                    )
                                                                } else if live_sample.is_some() {
                                                                    (
                                                                        "settling…".to_string(),
                                                                        "settling…".to_string(),
                                                                        "—".to_string(),
                                                                        "settling…".to_string(),
                                                                        "settling…".to_string(),
                                                                    )
                                                                } else {
                                                                    (
                                                                        "—".to_string(),
                                                                        "—".to_string(),
                                                                        "—".to_string(),
                                                                        "—".to_string(),
                                                                        "—".to_string(),
                                                                    )
                                                                };
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "MEAN",
                                                                &mean_s,
                                                                vfd.title_fg,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "MEDIAN",
                                                                &med_s,
                                                                vfd.title_fg,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "STDDEV",
                                                                &sd_s,
                                                                vfd.tile_active_fg,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "MIN",
                                                                &min_s,
                                                                vfd.secondary,
                                                            );
                                                            Self::draw_vfd_aux_kv_compact(
                                                                ui,
                                                                &vfd,
                                                                "MAX",
                                                                &max_s,
                                                                vfd.secondary,
                                                            );
                                                        },
                                                    );
                                                });
                                            }
                                        });

                                    // Band 3: Separated 3458A Annunciator Tiles
                                    let is_high_z =
                                        ms.active_function == "DCV" && ms.meter_range <= 10.0;
                                    let rng_str = format!(
                                        "{} {}",
                                        pandora_instruments::units::format_trimmed_value(
                                            ms.meter_range,
                                            6
                                        ),
                                        Self::unit_symbol_from_hint(Self::resolve_dmm_unit_hint(
                                            &ms.active_function,
                                            "",
                                        ))
                                    );
                                    let cond_str = if ms.ocomp_on {
                                        ("OCOMP ON".to_string(), true)
                                    } else if ms.active_function == "ACV"
                                        || ms.active_function == "ACI"
                                    {
                                        (ms.acv_mode.clone(), true)
                                    } else {
                                        ("AZERO ON".to_string(), false)
                                    };
                                    let tiles = [
                                        ("FUNCTION", ms.active_function.clone(), !is_unknown),
                                        ("RANGE", rng_str, false),
                                        ("APERTURE", format!("{} NPLC", ms.nplc), ms.nplc >= 10.0),
                                        (
                                            "INPUT Z",
                                            if is_high_z {
                                                ">10 GΩ".into()
                                            } else {
                                                "10 MΩ".into()
                                            },
                                            is_high_z,
                                        ),
                                        ("COND", cond_str.0, cond_str.1),
                                    ];
                                    Self::draw_vfd_annunciator_row(ui, &vfd, inner_w, &tiles);
                                } else {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(inner_w, 22.0),
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            Self::draw_meter_bezel_tabs(
                                                &mut app.active_meter_bezel_5790a,
                                                &mut app.active_meter_bezel_mil6010b,
                                                ui,
                                                pal,
                                                primary_dmm,
                                                show_5790a_tab,
                                                show_6010b_tab,
                                            );
                                            draw_pill(
                                                ui,
                                                if app.config.meter_3458a_enabled {
                                                    "OFFLINE"
                                                } else {
                                                    "DISABLED"
                                                },
                                                vfd.title_fg,
                                                vfd.tile_stroke,
                                            );
                                            if !m3458a_tag.is_empty() {
                                                draw_pill(
                                                    ui,
                                                    &Self::truncate_bar_text(&m3458a_tag, 18),
                                                    pal.accent_fg(),
                                                    pal.accent_soft_bg,
                                                );
                                            }
                                            ui.with_layout(
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} Reference DMM",
                                                            primary_dmm.label()
                                                        ))
                                                        .size(12.6)
                                                        .strong()
                                                        .color(vfd.title_fg),
                                                    );
                                                },
                                            );
                                        },
                                    );
                                    Frame::NONE
                                        .fill(vfd.glass_bg)
                                        .stroke(Stroke::new(1.1_f32, vfd.glass_stroke))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(12, 7))
                                        .show(ui, |ui| {
                                            let gw = (inner_w - 26.2_f32).max(120.0);
                                            let gh = glass_h - 16.2_f32;
                                            ui.set_min_size(egui::vec2(gw, gh));
                                            ui.set_max_size(egui::vec2(gw, gh));
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 4.0;
                                                let disabled_lbl = format!(
                                                    "{} DISABLED",
                                                    primary_dmm.short_label()
                                                );
                                                ui.label(
                                                    RichText::new(
                                                        if app.config.meter_3458a_enabled {
                                                            "NOT CONNECTED"
                                                        } else if app.meter_5790a_enabled {
                                                            disabled_lbl.as_str()
                                                        } else {
                                                            "NO REF METER"
                                                        },
                                                    )
                                                    .monospace()
                                                    .size(primary_digit_sz * 0.85)
                                                    .strong()
                                                    .color(vfd.label_muted),
                                                );
                                                let proto_hint = match primary_dmm {
                                                    pandora_core::PrimaryReferenceDmm::Hp3458A => {
                                                        "HPL mode (ID?, FUNC?, TEMP?, ACAL, 8.5-digit TARM SGL)"
                                                    }
                                                    pandora_core::PrimaryReferenceDmm::Keithley2002 => {
                                                        "SCPI-1991.0 (:SENS:FUNC, :READ?, 8.5-digit, SYNC AZER)"
                                                    }
                                                    pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                                                        "SCPI-1991.0 (:SENS:FUNC, :READ?, 7.5-digit / 1801 Preamp)"
                                                    }
                                                    pandora_core::PrimaryReferenceDmm::Fluke8508a => {
                                                        "IEEE-488.2 (DCV/ACV/OHMS, RESL5..8, INPUT FRONT/REAR/F_R)"
                                                    }
                                                    pandora_core::PrimaryReferenceDmm::Datron1281
                                                    | pandora_core::PrimaryReferenceDmm::Datron1271
                                                    | pandora_core::PrimaryReferenceDmm::Datron4950 => {
                                                        "IEEE-488.2 (DCV/ACV/OHMS, RESL4..8, SELFCORR, TRUE_OHMS)"
                                                    }
                                                    pandora_core::PrimaryReferenceDmm::Hp34420a => {
                                                        "SCPI-1994.0 (CONF:VOLT:DC / FRES, 7.5-digit NanoVolt)"
                                                    }
                                                    pandora_core::PrimaryReferenceDmm::Keithley182 => {
                                                        "DDC mode (R1..R5, S0..S2, 6.5-digit Sensitive DVM)"
                                                    }
                                                    pandora_core::PrimaryReferenceDmm::Keithley2182 => {
                                                        "SCPI-1996.0 (:SENS:VOLT:DC, CH1/CH2, 7.5-digit NanoVolt)"
                                                    }
                                                    pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => {
                                                        "SCPI (CONF:VOLT:DC/AC/CURR/RES/FRES, 6.5-digit LAN/USB)"
                                                    }
                                                };
                                                ui.label(
                                                    RichText::new(
                                                        if !app.config.meter_3458a_enabled
                                                            && !app.meter_5790a_enabled
                                                        {
                                                            "Calibrator-only mode (checks & backups)"
                                                        } else {
                                                            proto_hint
                                                        },
                                                    )
                                                    .size(12.4)
                                                    .color(vfd.label_muted),
                                                );
                                            });
                                        });
                                    let idle_tiles = [
                                        ("FUNCTION", "—".into(), false),
                                        ("RANGE", "—".into(), false),
                                        ("APERTURE", "—".into(), false),
                                        ("INPUT Z", "—".into(), false),
                                        ("COND", "OFFLINE".into(), false),
                                    ];
                                    Self::draw_vfd_annunciator_row(ui, &vfd, inner_w, &idle_tiles);
                                }
                            } else if let Some(fs) = &app.meter_5790a_state {
                                let is_unknown = matches!(
                                    fs.state_certainty,
                                    pandora_instruments::HardwareStateCertainty::Unknown { .. }
                                );
                                let is_local_unpolled = matches!(
                                    fs.state_certainty,
                                    pandora_instruments::HardwareStateCertainty::LocalControlUnknown
                                );
                                ui.allocate_ui_with_layout(
                                    egui::vec2(inner_w, 22.0),
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        Self::draw_meter_bezel_tabs(
                                            &mut app.active_meter_bezel_5790a,
                                            &mut app.active_meter_bezel_mil6010b,
                                            ui,
                                            pal,
                                            primary_dmm,
                                            show_5790a_tab,
                                            show_6010b_tab,
                                        );
                                        if is_unknown {
                                            draw_pill(ui, "STATE UNKNOWN", Color32::WHITE, pal.bad);
                                        } else if is_local_unpolled {
                                            draw_pill(
                                                ui,
                                                "LOCAL (GTL)",
                                                Color32::from_rgb(20, 20, 20),
                                                pal.weak,
                                            );
                                        } else if app.detector_5790a_last_fault.is_some() {
                                            draw_pill(
                                                ui,
                                                "5790A FAULT",
                                                Color32::WHITE,
                                                pal.bad,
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
                                        if !m5790a_tag.is_empty() {
                                            draw_pill(
                                                ui,
                                                &Self::truncate_bar_text(&m5790a_tag, 16),
                                                pal.accent_fg(),
                                                pal.accent_soft_bg,
                                            );
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Fluke 5790A  •  SN {}  (FW {})",
                                                        fs.serial,
                                                        fs.firmware_display()
                                                    ))
                                                    .size(12.6)
                                                    .strong()
                                                    .color(vfd.title_fg),
                                                );
                                            },
                                        );
                                    },
                                );

                                Frame::NONE
                                    .fill(vfd.glass_bg)
                                    .stroke(Stroke::new(1.1_f32, vfd.glass_stroke))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(12, 7))
                                    .show(ui, |ui| {
                                        let gw = (inner_w - 26.2_f32).max(120.0);
                                        let gh = glass_h - 16.2_f32;
                                        ui.set_min_size(egui::vec2(gw, gh));
                                        ui.set_max_size(egui::vec2(gw, gh));

                                        if is_unknown {
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 4.0;
                                                ui.label(
                                                    RichText::new("STATE UNKNOWN")
                                                        .monospace()
                                                        .size(primary_digit_sz * 0.85)
                                                        .strong()
                                                        .color(pal.bad),
                                                );
                                                let reason = match &fs.state_certainty {
                                                    pandora_instruments::HardwareStateCertainty::Unknown {
                                                        reason,
                                                    } => reason.clone(),
                                                    _ => String::new(),
                                                };
                                                ui.label(
                                                    RichText::new(Self::format_unknown_prompt(
                                                        &reason,
                                                    ))
                                                    .size(12.6)
                                                    .color(pal.bad),
                                                );
                                            });
                                        } else if is_local_unpolled {
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 4.0;
                                                ui.label(
                                                    RichText::new("LOCAL CONTROL — UNPOLLED")
                                                        .monospace()
                                                        .size(primary_digit_sz * 0.82)
                                                        .strong()
                                                        .color(pal.weak),
                                                );
                                                ui.label(
                                                    RichText::new(
                                                        "Front panel unlocked (IEEE-488 GTL) — Poll Bench to verify state",
                                                    )
                                                    .size(12.6)
                                                    .color(pal.weak),
                                                );
                                            });
                                        } else {
                                            let left_pane_w = (gw * 0.58).floor();
                                            let right_pane_w =
                                                (gw - left_pane_w - 14.0).max(90.0);
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(left_pane_w, gh),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.y = 3.0;
                                                        let val_txt = trim_trailing_zeros_in_readout(
                                                            &format_metrology_reading(
                                                                fs.latest_volts,
                                                                "V",
                                                                8,
                                                                true,
                                                                app.raw_scientific_readout,
                                                            ),
                                                        );
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(val_txt)
                                                                    .monospace()
                                                                    .size(primary_digit_sz)
                                                                    .strong()
                                                                    .color(vfd.meter_primary),
                                                            )
                                                            .truncate(),
                                                        );
                                                        let freq_s = if fs.latest_freq_hz > 0.0 {
                                                            format!(
                                                                "Freq: {}",
                                                                format_frequency(fs.latest_freq_hz)
                                                            )
                                                        } else {
                                                            "DC / Transfer Standby".to_string()
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(freq_s)
                                                                    .monospace()
                                                                    .size(12.6)
                                                                    .color(vfd.secondary),
                                                            )
                                                            .truncate(),
                                                        );
                                                    },
                                                );

                                                let (div_rect, _) = ui.allocate_exact_size(
                                                    egui::vec2(2.0, gh),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().line_segment(
                                                    [
                                                        div_rect.center_top(),
                                                        div_rect.center_bottom(),
                                                    ],
                                                    Stroke::new(1.0_f32, vfd.divider),
                                                );

                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(right_pane_w, gh),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.y = 3.5;
                                                        let rel_s = Self::format_relative_stat(
                                                            fs.latest_volts,
                                                            ref_nom_opt,
                                                        );
                                                        let clean_rel = rel_s
                                                            .trim()
                                                            .trim_start_matches('(')
                                                            .trim_end_matches(')');
                                                        Self::draw_vfd_aux_kv(
                                                            ui,
                                                            &vfd,
                                                            "DELTA",
                                                            if clean_rel.is_empty() {
                                                                "—"
                                                            } else {
                                                                clean_rel
                                                            },
                                                            vfd.secondary,
                                                        );
                                                        let uncert_str =
                                                            if let Some(u) = fs.live_uncert_ppm {
                                                                format!(
                                                                    "±{} ppm",
                                                                    format_compact_decimal(u, 2)
                                                                )
                                                            } else {
                                                                "—".to_string()
                                                            };
                                                        Self::draw_vfd_aux_kv(
                                                            ui,
                                                            &vfd,
                                                            "UNCERT?",
                                                            &uncert_str,
                                                            vfd.title_fg,
                                                        );
                                                        if let Some(ref fmsg) =
                                                            app.detector_5790a_last_fault
                                                        {
                                                            Self::draw_vfd_aux_kv(
                                                                ui,
                                                                &vfd,
                                                                "FAULT",
                                                                fmsg,
                                                                pal.bad,
                                                            );
                                                        } else {
                                                            Self::draw_vfd_aux_kv(
                                                                ui,
                                                                &vfd,
                                                                "STATUS",
                                                                if fs.status_code == 0 {
                                                                    "SETTLED"
                                                                } else {
                                                                    "CHECK"
                                                                },
                                                                vfd.tile_active_fg,
                                                            );
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                    });

                                let rng_lbl =
                                    pandora_instruments::fluke5790a::format_5790a_range_label(
                                        fs.active_range_v,
                                    );
                                let rng_s = if fs.range_locked {
                                    format!("{rng_lbl} LCK")
                                } else {
                                    format!("{rng_lbl} AUTO")
                                };
                                let tiles = [
                                    ("INPUT", fs.active_input.clone(), true),
                                    ("RANGE", rng_s, fs.range_locked),
                                    ("DFILT", fs.filter_mode.clone(), false),
                                    (
                                        "GUARD",
                                        if fs.ext_guard {
                                            "EXT".into()
                                        } else {
                                            "INT".into()
                                        },
                                        fs.ext_guard,
                                    ),
                                    (
                                        "RES",
                                        if fs.hires {
                                            "HIRES ON".into()
                                        } else {
                                            "STD".into()
                                        },
                                        fs.hires,
                                    ),
                                ];
                                Self::draw_vfd_annunciator_row(ui, &vfd, inner_w, &tiles);
                            } else {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(inner_w, 24.0),
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if app.detector_5790a_last_fault.is_some() {
                                            draw_pill(ui, "5790A FAULT", Color32::WHITE, pal.bad);
                                        } else {
                                            draw_pill(
                                                ui,
                                                "OFFLINE",
                                                vfd.title_fg,
                                                vfd.tile_stroke,
                                            );
                                        }
                                        if !m5790a_tag.is_empty() {
                                            draw_pill(
                                                ui,
                                                &Self::truncate_bar_text(&m5790a_tag, 18),
                                                pal.accent_fg(),
                                                pal.accent_soft_bg,
                                            );
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(
                                                        "Fluke 5790A AC Measurement Standard",
                                                    )
                                                    .size(12.6)
                                                    .strong()
                                                    .color(vfd.title_fg),
                                                );
                                            },
                                        );
                                    },
                                );
                                Frame::NONE
                                    .fill(vfd.glass_bg)
                                    .stroke(Stroke::new(1.1_f32, vfd.glass_stroke))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(12, 7))
                                    .show(ui, |ui| {
                                        let gw = (inner_w - 26.2_f32).max(120.0);
                                        let gh = glass_h - 16.2_f32;
                                        ui.set_min_size(egui::vec2(gw, gh));
                                        ui.set_max_size(egui::vec2(gw, gh));
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 4.0;
                                            if let Some(ref fmsg) = app.detector_5790a_last_fault {
                                                ui.label(
                                                    RichText::new("5790A FAULT")
                                                        .monospace()
                                                        .size(primary_digit_sz * 0.85)
                                                        .strong()
                                                        .color(pal.bad),
                                                );
                                                ui.label(
                                                    RichText::new(fmsg)
                                                        .size(12.4)
                                                        .color(pal.bad),
                                                );
                                            } else {
                                                ui.label(
                                                    RichText::new("NOT CONNECTED")
                                                        .monospace()
                                                        .size(primary_digit_sz * 0.85)
                                                        .strong()
                                                        .color(vfd.label_muted),
                                                );
                                                ui.label(
                                                    RichText::new(
                                                        "Configure Fluke 5790A in Connect the Bench and click Connect & Verify.",
                                                    )
                                                    .size(12.4)
                                                    .color(vfd.label_muted),
                                                );
                                            }
                                        });
                                    });
                                let idle_tiles = [
                                    ("INPUT", "—".into(), false),
                                    ("RANGE", "—".into(), false),
                                    ("DFILT", "—".into(), false),
                                    ("GUARD", "—".into(), false),
                                    ("RES", "OFFLINE".into(), false),
                                ];
                                Self::draw_vfd_annunciator_row(ui, &vfd, inner_w, &idle_tiles);
                            }
            });
        });
        app.last_bezel_heights = Some((cal_bezel_h, ref_bezel_h));
    }
}

#[cfg(test)]
mod tests {
    use super::{study3458a_daemon_status_badge, HeaderPanel};
    use chrono::{Duration, TimeZone, Utc};
    use eframe::egui;

    #[test]
    fn header_toast_close_button_is_vertically_centered_and_right_aligned() {
        for (w, h) in [(180.0_f32, 18.0_f32), (420.0, 22.0), (800.0, 22.0)] {
            let row = egui::Rect::from_min_size(egui::pos2(100.0, 12.0), egui::vec2(w, h));
            let (content, hit, icon) = HeaderPanel::toast_row_rects(row);

            assert!(
                (content.center().y - row.center().y).abs() < 0.01,
                "content center.y ({}) must match row center.y ({})",
                content.center().y,
                row.center().y
            );
            assert!(
                (icon.center().y - row.center().y).abs() < 0.01,
                "close icon center.y ({}) must match row center.y ({})",
                icon.center().y,
                row.center().y
            );
            assert!(
                (hit.center().y - row.center().y).abs() < 0.01,
                "close hit center.y ({}) must match row center.y ({})",
                hit.center().y,
                row.center().y
            );
            assert!(
                (icon.right() - row.right()).abs() < 0.01,
                "close icon must align to right edge of toast inner row"
            );
            assert!(
                content.right() < icon.left(),
                "message content ({}) must not overlap close icon ({})",
                content.right(),
                icon.left()
            );
            assert!(
                (icon.width() - icon.height()).abs() < 0.01,
                "close icon must be square: {icon:?}"
            );
        }
    }

    #[test]
    fn study3458a_daemon_status_badge_maps_all_three_states_unambiguously() {
        let now = Utc.with_ymd_and_hms(2026, 12, 22, 12, 0, 0).unwrap();

        let (k_stop, t_stop) = study3458a_daemon_status_badge(false, false, false, None, now);
        assert_eq!(k_stop, "STOPPED");
        assert_eq!(t_stop, "STOPPED");

        let due = now + Duration::seconds(3661);
        let (k_trig, t_trig) = study3458a_daemon_status_badge(true, false, false, Some(due), now);
        assert_eq!(k_trig, "TRIGGERED");
        assert_eq!(t_trig, "TRIGGERED • 01:01:01");

        let (k_trig_none, t_trig_none) =
            study3458a_daemon_status_badge(true, false, false, None, now);
        assert_eq!(k_trig_none, "TRIGGERED");
        assert_eq!(t_trig_none, "TRIGGERED • --:--:--");

        let (k_run_acal, t_run_acal) =
            study3458a_daemon_status_badge(true, true, false, Some(due), now);
        assert_eq!(k_run_acal, "RUNNING");
        assert_eq!(t_run_acal, "RUNNING • ACAL");

        let (k_run_dl, t_run_dl) = study3458a_daemon_status_badge(false, false, true, None, now);
        assert_eq!(k_run_dl, "RUNNING");
        assert_eq!(t_run_dl, "RUNNING • Datalogger");

        let (k_run_both, t_run_both) =
            study3458a_daemon_status_badge(true, true, true, Some(due), now);
        assert_eq!(k_run_both, "RUNNING");
        assert_eq!(t_run_both, "RUNNING • ACAL + Datalogger");
    }

    #[test]
    fn resolve_dmm_unit_hint_handles_all_dmm_unit_and_function_tokens() {
        // Datron 1281 / 1271 / 4950 & Fluke 8508A resistance & current tokens
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("Ω", "True-Ω"), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("", "True-Ω"), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("", "OHM"), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("", "TRUE_OHMS"), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("A", "DCI"), "A");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("", "ACI"), "A");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("°C", "PRT"), "°C");
        // Siglent SDM3065X descriptive unit_label() strings
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("Ω (4W)", "FRES"), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("Ω (2W)", "RES"), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("A DC", "CURR:DC"), "A");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("A AC", "CURR:AC"), "A");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("V DC", "VOLT:DC"), "V");
        // HP 3458A & HP 34420A tokens
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("OHMF", ""), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("OHM2W", ""), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("DCI", ""), "A");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("DCV", ""), "V");
        // Live sample function must override stale polled bezel units (e.g. OHM sample when bezel was V)
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("OHM", "V"), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("OHM2W", "DCV"), "OHM");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("DCI", "V"), "A");
        assert_eq!(HeaderPanel::resolve_dmm_unit_hint("DCV", "Ω"), "V");
    }

    #[test]
    fn compute_live_burst_stats_and_formatting_cover_abs_and_ppm() {
        let mk = |idx: usize, stage: pandora_core::SampleStage, val: f64| {
            pandora_core::LiveSampleEvent {
                point_label: "100 OHM".into(),
                function: "OHM".into(),
                stage,
                sample_index: idx,
                target_samples: 4,
                elapsed_secs: idx as f64,
                nominal: 100.0,
                raw_reading: val,
                error_ppm: ((val - 100.0) / 100.0) * 1e6,
                spec_ppm: 20.0,
                tur: None,
                meter_temp_c: None,
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                measured_freq_hz: None,
            }
        };
        let samples = vec![
            mk(0, pandora_core::SampleStage::Settling, 99.0),
            mk(1, pandora_core::SampleStage::Pre, 100.0040),
            mk(2, pandora_core::SampleStage::Pre, 100.0046),
            mk(3, pandora_core::SampleStage::Pre, 100.0052),
        ];
        assert_eq!(HeaderPanel::compute_live_burst_mean(&[]), None);
        assert_eq!(
            HeaderPanel::compute_live_burst_mean(&samples[..1]),
            None,
            "settling-only samples must yield None"
        );
        let mean_v = HeaderPanel::compute_live_burst_mean(&samples).expect("mean for n=3");
        assert!((mean_v - 100.0046).abs() < 1e-12);

        let (n, min_v, max_v, med_v, sd_opt) =
            HeaderPanel::compute_live_burst_stats(&samples).expect("3 kept samples");
        assert_eq!(n, 3);
        assert!((min_v - 100.0040).abs() < 1e-12);
        assert!((max_v - 100.0052).abs() < 1e-12);
        assert!((med_v - 100.0046).abs() < 1e-12);
        let sd = sd_opt.expect("stddev for n=3");
        assert!((sd - 0.0006).abs() < 1e-9);

        let med_txt = HeaderPanel::format_live_stat_abs_and_ppm(
            med_v,
            Some(100.0),
            Some(100.0),
            "OHM",
            false,
        );
        assert!(med_txt.contains('Ω'), "expected Ω in {med_txt}");
        assert!(med_txt.contains("+46 ppm"), "expected +46 ppm in {med_txt}");

        let sd_txt =
            HeaderPanel::format_live_stddev_abs_and_ppm(sd, Some(100.0), Some(100.0), "OHM");
        assert!(sd_txt.contains("µΩ"), "expected µΩ in {sd_txt}");
        assert!(sd_txt.contains("±6 ppm"), "expected ±6 ppm in {sd_txt}");

        let zero_sd_txt =
            HeaderPanel::format_live_stddev_abs_and_ppm(0.0001, Some(0.0), Some(100.0), "OHM");
        assert!(
            zero_sd_txt.contains("±1 ppm FS"),
            "expected ±1 ppm FS in {zero_sd_txt}"
        );
    }
}
