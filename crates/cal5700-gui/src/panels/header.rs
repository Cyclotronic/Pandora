//! Persistent Top Instrument Readout Deck & Safety Controls:
//! Crisp dark instrument bezels with grouped engineering digits, clear status pills,
//! Light/Dark theme + Zoom controls, and Emergency Standby (`STBY`).

use crate::app::Cal5700App;
use crate::formatting::{format_frequency, format_metrology_reading};
use crate::theme::{draw_pill, Palette, ThemeMode};
use cal5700_core::model_display_str;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};

pub struct HeaderPanel;

impl HeaderPanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let total_w = ui.available_width();
        let spacing = ui.spacing().item_spacing.x;
        let ctrl_w = 340.0_f32;
        let inst_w = ((total_w - ctrl_w - spacing * 2.0) * 0.5).max(260.0);
        let card_h = 92.0_f32;

        ui.with_layout(egui::Layout::left_to_right(egui::Align::TOP), |ui| {
            // 1. Source Instrument Card — Fluke 5700 / 5720 / 5730A
            ui.allocate_ui_with_layout(
                egui::vec2(inst_w, card_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.set_max_width(inst_w);
                    Frame::NONE
                        .fill(pal.readout_bg)
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(55, 70, 92)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.set_width((inst_w - 28.0).max(200.0));
                            ui.set_min_height(card_h - 16.0);
                            if let Some(cs) = &app.calibrator_state {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}  •  SN {}  ({})",
                                            model_display_str(cs.model),
                                            cs.serial,
                                            cs.firmware
                                        ))
                                        .size(12.5)
                                        .strong()
                                        .color(Color32::from_rgb(203, 213, 225)),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if cs.high_voltage_active {
                                                draw_pill(
                                                    ui,
                                                    "HV >100 V",
                                                    Color32::WHITE,
                                                    Color32::from_rgb(220, 38, 38),
                                                );
                                            } else if cs.operate {
                                                draw_pill(
                                                    ui,
                                                    "OPERATE",
                                                    Color32::from_rgb(20, 20, 20),
                                                    Color32::from_rgb(251, 191, 36),
                                                );
                                            } else {
                                                draw_pill(
                                                    ui,
                                                    "STANDBY",
                                                    Color32::from_rgb(10, 30, 18),
                                                    Color32::from_rgb(74, 222, 128),
                                                );
                                            }
                                        },
                                    );
                                });

                                let val_txt = format_metrology_reading(
                                    cs.output_value,
                                    &cs.output_unit,
                                    8,
                                    true,
                                    app.raw_scientific_readout,
                                );
                                let freq_txt = if cs.output_unit.eq_ignore_ascii_case("OHM") {
                                    String::new()
                                } else {
                                    format!("  {}", format_frequency(cs.frequency_hz))
                                };
                                let digit_col = if cs.high_voltage_active {
                                    Color32::from_rgb(248, 113, 113)
                                } else if cs.operate {
                                    Color32::from_rgb(251, 191, 36)
                                } else {
                                    pal.source_digits
                                };

                                ui.label(
                                    RichText::new(format!("{val_txt}{freq_txt}"))
                                        .monospace()
                                        .size(24.0)
                                        .strong()
                                        .color(digit_col),
                                );

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("Range: {}", cs.active_range))
                                            .size(12.0)
                                            .color(Color32::from_rgb(148, 163, 184)),
                                    );
                                    ui.label(
                                        RichText::new("•").color(Color32::from_rgb(100, 116, 139)),
                                    );
                                    ui.label(
                                        RichText::new(if cs.ext_sense {
                                            "4-Wire Sense"
                                        } else {
                                            "2-Wire Internal"
                                        })
                                        .size(12.0)
                                        .color(if cs.ext_sense {
                                            pal.source_digits
                                        } else {
                                            Color32::from_rgb(148, 163, 184)
                                        }),
                                    );
                                    if cs.range_locked {
                                        ui.label(
                                            RichText::new("• Locked")
                                                .size(12.0)
                                                .color(Color32::from_rgb(251, 191, 36)),
                                        );
                                    }
                                    if let Some((code, ref msg)) = cs.last_fault {
                                        ui.label(
                                            RichText::new(format!("• Fault {code}: {msg}"))
                                                .size(12.0)
                                                .color(Color32::from_rgb(248, 113, 113)),
                                        );
                                    }
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Fluke 5700 / 5720 / 5730A Calibrator")
                                            .size(12.5)
                                            .strong()
                                            .color(Color32::from_rgb(203, 213, 225)),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            draw_pill(
                                                ui,
                                                "OFFLINE",
                                                Color32::from_rgb(203, 213, 225),
                                                Color32::from_rgb(51, 65, 85),
                                            );
                                        },
                                    );
                                });
                                ui.label(
                                    RichText::new("Not Connected")
                                        .monospace()
                                        .size(22.0)
                                        .color(Color32::from_rgb(100, 116, 139)),
                                );
                                ui.label(
                                    RichText::new(
                                        "Configure gateway in '1. Bench Connection' and Poll Bench.",
                                    )
                                    .size(12.0)
                                    .color(Color32::from_rgb(148, 163, 184)),
                                );
                            }
                        });
                },
            );

            // 2. Reference DMM Card — HP / Keysight 3458A
            ui.allocate_ui_with_layout(
                egui::vec2(inst_w, card_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.set_max_width(inst_w);
                    Frame::NONE
                        .fill(pal.readout_bg)
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(55, 70, 92)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.set_width((inst_w - 28.0).max(200.0));
                            ui.set_min_height(card_h - 16.0);
                            if let Some(ms) = &app.meter_state {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}  •  {}  ({} NPLC)",
                                            if ms.id_string.is_empty() {
                                                "HP 3458A"
                                            } else {
                                                &ms.id_string
                                            },
                                            ms.active_function,
                                            ms.nplc
                                        ))
                                        .size(12.5)
                                        .strong()
                                        .color(Color32::from_rgb(203, 213, 225)),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if let Some(t) = ms.internal_temp_c {
                                                if ms.acal_recommended() {
                                                    draw_pill(
                                                        ui,
                                                        &format!("{t:.1}°C • ACAL DUE"),
                                                        Color32::from_rgb(20, 20, 20),
                                                        Color32::from_rgb(251, 191, 36),
                                                    );
                                                } else {
                                                    draw_pill(
                                                        ui,
                                                        &format!("{t:.1}°C • ACAL OK"),
                                                        Color32::from_rgb(10, 30, 18),
                                                        Color32::from_rgb(74, 222, 128),
                                                    );
                                                }
                                            }
                                        },
                                    );
                                });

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
                                    None => "Armed (Waiting for Trigger)".to_string(),
                                };

                                ui.label(
                                    RichText::new(rdg_txt)
                                        .monospace()
                                        .size(24.0)
                                        .strong()
                                        .color(pal.meter_digits),
                                );

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Read {}/{}",
                                            ms.current_read_index, ms.target_reads
                                        ))
                                        .size(12.0)
                                        .color(Color32::from_rgb(148, 163, 184)),
                                    );
                                    if let Some(mean) = ms.rolling_mean {
                                        ui.label(
                                            RichText::new(format!(
                                                "• Mean: {}",
                                                format_metrology_reading(
                                                    mean,
                                                    unit_hint,
                                                    8,
                                                    true,
                                                    app.raw_scientific_readout,
                                                )
                                            ))
                                            .size(12.0)
                                            .color(Color32::from_rgb(203, 213, 225)),
                                        );
                                    }
                                    if let Some(sp) = ms.spread_ppm {
                                        ui.label(
                                            RichText::new(format!("• ±{sp:.2} ppm"))
                                                .size(12.0)
                                                .color(Color32::from_rgb(148, 163, 184)),
                                        );
                                    }
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("HP / Keysight 3458A Reference DMM")
                                            .size(12.5)
                                            .strong()
                                            .color(Color32::from_rgb(203, 213, 225)),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            draw_pill(
                                                ui,
                                                "OFFLINE",
                                                Color32::from_rgb(203, 213, 225),
                                                Color32::from_rgb(51, 65, 85),
                                            );
                                        },
                                    );
                                });
                                ui.label(
                                    RichText::new("Not Connected")
                                        .monospace()
                                        .size(22.0)
                                        .color(Color32::from_rgb(100, 116, 139)),
                                );
                                ui.label(
                                    RichText::new(
                                        "HPL mode (ID?, TEMP?, ACAL, 8.5-digit TARM SGL)",
                                    )
                                    .size(12.0)
                                    .color(Color32::from_rgb(148, 163, 184)),
                                );
                            }
                        });
                },
            );

            // 3. Display Preferences + Unmistakable Emergency Standby Cluster
            ui.allocate_ui_with_layout(
                egui::vec2(ctrl_w, card_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.horizontal(|ui| {
                        let fmt_lbl = if app.raw_scientific_readout {
                            "Digits: SCI"
                        } else {
                            "Digits: ENG"
                        };
                        if ui
                            .button(RichText::new(fmt_lbl).size(12.5))
                            .on_hover_text(
                                "Toggle grouped engineering units vs scientific notation",
                            )
                            .clicked()
                        {
                            app.raw_scientific_readout = !app.raw_scientific_readout;
                            app.persist_local_state();
                        }

                        let theme_lbl = match app.theme_mode {
                            ThemeMode::Light => "Theme: Light",
                            ThemeMode::Dark => "Theme: Dark",
                        };
                        if ui.button(RichText::new(theme_lbl).size(12.5)).clicked() {
                            app.theme_mode = match app.theme_mode {
                                ThemeMode::Light => ThemeMode::Dark,
                                ThemeMode::Dark => ThemeMode::Light,
                            };
                            app.style_dirty = true;
                            app.persist_local_state();
                        }

                        egui::ComboBox::from_id_salt("hdr_ui_zoom")
                            .selected_text(format!("{:.0}%", app.ui_zoom * 100.0))
                            .width(62.0)
                            .show_ui(ui, |ui| {
                                for &(z, lbl) in &[
                                    (0.90_f32, "90%"),
                                    (1.00_f32, "100%"),
                                    (1.15_f32, "115%"),
                                    (1.25_f32, "125%"),
                                ] {
                                    if ui.selectable_value(&mut app.ui_zoom, z, lbl).clicked() {
                                        app.style_dirty = true;
                                        app.persist_local_state();
                                    }
                                }
                            });

                        let any_connected =
                            app.calibrator_state.is_some() || app.meter_state.is_some();
                        if ui
                            .add_enabled(
                                any_connected,
                                egui::Button::new(RichText::new("Local").size(12.5)),
                            )
                            .on_hover_text(
                                "Disconnect bench instruments (STBY, TARM AUTO, IEEE-488 GTL local control)",
                            )
                            .clicked()
                        {
                            app.sync_config_from_forms();
                            let _ = app.channels.cmd_tx.send(
                                cal5700_core::EngineCommand::DisconnectBench {
                                    config: app.config.clone(),
                                },
                            );
                        }
                    });

                    ui.add_space(4.0);
                    let stby_btn = egui::Button::new(
                        RichText::new("EMERGENCY STANDBY  (Esc)")
                            .color(Color32::WHITE)
                            .size(15.0)
                            .strong(),
                    )
                    .fill(pal.hv_danger)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(egui::vec2(ui.available_width(), 52.0));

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
        });
    }
}
