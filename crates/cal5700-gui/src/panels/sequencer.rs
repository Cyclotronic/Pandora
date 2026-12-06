//! Workspace 2: Guided Calibration & Performance Verification.
//! Preset workflow cards, clear two-column configuration, safety interlocks,
//! and an inline live sample burst preview so operators have full situational awareness.

use crate::app::{Cal5700App, ProcedurePreset, WorkspaceTab};
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::{manual_specs::CalInterval, CableHarnessMode, EngineCommand, LogLevel};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_plot::{HLine, Legend, Line, LineStyle, Plot, Points};

pub struct SequencerPanel;

impl SequencerPanel {
    #[allow(clippy::too_many_arguments)]
    fn show_preset_card(
        ui: &mut egui::Ui,
        pal: &Palette,
        selected: bool,
        title: &str,
        badge_text: &str,
        badge_fg: Color32,
        badge_bg: Color32,
        desc: &str,
    ) -> bool {
        let fill = if selected {
            pal.accent_soft_bg
        } else {
            pal.card_bg
        };
        let stroke = if selected {
            Stroke::new(2.0_f32, pal.accent)
        } else {
            Stroke::new(1.0_f32, pal.border)
        };

        let resp = Frame::NONE
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(74.0);
                ui.horizontal_wrapped(|ui| {
                    draw_pill(ui, badge_text, badge_fg, badge_bg);
                });
                ui.add_space(3.0);
                ui.label(RichText::new(title).size(15.0).strong().color(if selected {
                    pal.accent_fg()
                } else {
                    pal.text_primary
                }));
                ui.add_space(2.0);
                ui.label(RichText::new(desc).size(12.0).color(pal.text_secondary));
            })
            .response
            .interact(egui::Sense::click());

        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp.clicked()
    }

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Calibrate and verify").size(30.0).strong());
                        ui.label(
                            RichText::new(
                                "Choose a guided metrology preset or customize SM Rev 2 Chapter 3 calibration phases.",
                            )
                            .color(pal.text_secondary),
                        );
                    });
                });
                ui.add_space(12.0);

                // 1. Top Row: 4 Selectable Guided Preset Cards
                ui.columns(4, |cols| {
                    if Self::show_preset_card(
                        &mut cols[0],
                        pal,
                        app.active_preset == ProcedurePreset::AsFoundVerify,
                        "As-Found Verification",
                        "SAFE • READ-ONLY",
                        Color32::WHITE,
                        pal.good,
                        "Checks ranges against Fluke SM Rev 2 specs using your 3458A. Never writes EEPROM.",
                    ) {
                        app.apply_preset(ProcedurePreset::AsFoundVerify);
                    }

                    if Self::show_preset_card(
                        &mut cols[1],
                        pal,
                        app.active_preset == ProcedurePreset::RangeTrim3458A,
                        "3458A Range Trim",
                        "CLOSED-LOOP TRIM",
                        Color32::WHITE,
                        pal.accent,
                        "Backs up EEPROM, runs internal Zero Cal, and trims TW1..TW60 range constants.",
                    ) {
                        app.apply_preset(ProcedurePreset::RangeTrim3458A);
                    }

                    if Self::show_preset_card(
                        &mut cols[2],
                        pal,
                        app.active_preset == ProcedurePreset::FullChapter3Cal,
                        "Full Chapter 3 Cal",
                        "ARTIFACTS + TRIM",
                        Color32::WHITE,
                        pal.weak,
                        "Zero Cal + 10 V / 10 kΩ / 1 Ω artifact transfer + 3458A trim + verification.",
                    ) {
                        app.apply_preset(ProcedurePreset::FullChapter3Cal);
                    }

                    if Self::show_preset_card(
                        &mut cols[3],
                        pal,
                        app.active_preset == ProcedurePreset::Custom,
                        "Custom Workflow",
                        "MANUAL PHASES",
                        pal.text_primary,
                        pal.card_alt_bg,
                        "Enable or skip individual Chapter 3 phases, wideband checks, and verification.",
                    ) {
                        app.apply_preset(ProcedurePreset::Custom);
                    }
                });

                ui.add_space(10.0);

                // Primary Execution & Live Progress Bar (always above the fold!)
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let is_running = app.phase_status.3;

                    ui.horizontal(|ui| {
                        let start_lbl = if app.config.perform_adjustment {
                            "Start Calibration Procedure"
                        } else {
                            "Start Verification Run"
                        };
                        let start_btn = egui::Button::new(
                            RichText::new(start_lbl)
                                .size(15.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(230.0, 40.0));

                        if ui.add_enabled(!is_running, start_btn).clicked() {
                            app.sync_config_from_forms();
                            app.persist_local_state();
                            let phases = app.selected_phases();
                            if phases.is_empty() {
                                app.push_log(
                                    LogLevel::Warn,
                                    "Select at least one workflow phase before starting."
                                        .to_string(),
                                );
                            } else {
                                app.completed_results.clear();
                                app.selected_result_idx = None;
                                app.live_pre_samples.clear();
                                app.live_post_samples.clear();
                                let _ = app.channels.cmd_tx.send(EngineCommand::StartCampaign {
                                    config: app.config.clone(),
                                    phases,
                                });
                            }
                        }

                        let stop_btn = egui::Button::new(
                            RichText::new("Stop & Standby (STBY)")
                                .size(14.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(175.0, 40.0));

                        if ui.add(stop_btn).clicked() {
                            app.channels.trigger_emergency_standby();
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let view_btn = egui::Button::new(
                                RichText::new(format!(
                                    "Open Full Graph & Results ({} pts)  ->",
                                    app.completed_results.len()
                                ))
                                .strong()
                                .color(pal.accent_fg()),
                            )
                            .min_size(egui::vec2(235.0, 38.0));
                            if ui.add(view_btn).clicked() {
                                app.active_workspace = WorkspaceTab::GraphAndResults;
                            }
                        });
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Progress:").strong());
                        ui.add(
                            egui::ProgressBar::new(app.phase_status.2.clamp(0.0, 1.0))
                                .text(&app.phase_status.1)
                                .animate(is_running)
                                .desired_width((ui.available_width() - 250.0).max(180.0)),
                        );
                        if let Some((ref lbl, rem, tot)) = app.settling_countdown {
                            draw_pill(
                                ui,
                                &format!("Settling {lbl}: {rem:.1}s / {tot:.0}s"),
                                Color32::WHITE,
                                pal.weak,
                            );
                        }
                    });
                });

                ui.add_space(10.0);

                // Ordered Phases Bar (always clear what will run; editable directly)
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Included Phases:").strong());
                        let mut toggled = false;
                        toggled |= ui
                            .checkbox(&mut app.phase_preflight, "1. Preflight & EEPROM Backup")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_zero, "2. Internal Zero (CAL_ZERO)")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_ext_artifact, "3. 10 V / 10 kΩ / 1 Ω Artifacts")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_wideband, "4. Wideband / 5725A Check")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_range_adj, "5. 3458A Range Trim (TW1..60)")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_verification, "6. Performance Verification")
                            .changed();
                        if toggled {
                            app.active_preset = ProcedurePreset::Custom;
                        }
                    });

                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("My Saved Workflows:").strong());
                        if !app.profiles_store.workflow_presets.is_empty() {
                            let names: Vec<String> = app
                                .profiles_store
                                .workflow_presets
                                .iter()
                                .map(|p| p.name.clone())
                                .collect();
                            for (idx, name) in names.iter().enumerate() {
                                let is_active = app
                                    .workflow_preset_name_input
                                    .trim()
                                    .eq_ignore_ascii_case(name);
                                if ui.selectable_label(is_active, name).clicked() {
                                    app.apply_saved_workflow_preset(idx);
                                }
                            }
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut app.workflow_preset_name_input)
                                .hint_text("Save current workflow as...")
                                .desired_width(195.0),
                        );
                        let can_save = !app.workflow_preset_name_input.trim().is_empty();
                        if ui
                            .add_enabled(can_save, egui::Button::new("Save Workflow"))
                            .clicked()
                        {
                            app.save_current_workflow_preset();
                        }
                        let entered = app.workflow_preset_name_input.trim().to_string();
                        let exists = !entered.is_empty()
                            && app
                                .profiles_store
                                .workflow_presets
                                .iter()
                                .any(|p| p.name.trim().eq_ignore_ascii_case(&entered));
                        if ui
                            .add_enabled(exists, egui::Button::new("Delete"))
                            .clicked()
                        {
                            app.delete_saved_workflow_preset(&entered);
                        }
                    });
                });

                ui.add_space(12.0);

                // 2. Two-Column Detailed Configuration Cards
                ui.columns(2, |cols| {
                    // Left Column: Functions & Safety Interlocks
                    card_frame(pal).show(&mut cols[0], |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Electrical Functions & Safety Interlocks")
                                    .size(16.0)
                                    .strong(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("DCV + OHM").clicked() {
                                        app.fn_dcv = true;
                                        app.fn_acv = false;
                                        app.fn_ohm = true;
                                        app.fn_dci = false;
                                        app.fn_aci = false;
                                    }
                                    if ui.small_button("All 5").clicked() {
                                        app.fn_dcv = true;
                                        app.fn_acv = true;
                                        app.fn_ohm = true;
                                        app.fn_dci = true;
                                        app.fn_aci = true;
                                    }
                                },
                            );
                        });
                        ui.add_space(6.0);

                        ui.checkbox(
                            &mut app.fn_dcv,
                            "DC Voltage (DCV)  —  220 mV to 1100 V ranges",
                        );
                        ui.checkbox(
                            &mut app.fn_acv,
                            "AC Voltage (ACV)  —  2.2 mV to 1100 V (10 Hz – 1 MHz)",
                        );
                        ui.checkbox(
                            &mut app.fn_ohm,
                            "4-Wire Resistance (OHM)  —  Short to 100 MΩ",
                        );
                        ui.checkbox(
                            &mut app.fn_dci,
                            "DC Current (DCI)  —  220 µA to 2.2 A (+ 5725A 11 A)",
                        );
                        ui.checkbox(
                            &mut app.fn_aci,
                            "AC Current (ACI)  —  220 µA to 2.2 A (+ 5725A 11 A)",
                        );

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);

                        ui.label(RichText::new("Calibration Write Mode").strong());
                        ui.radio_value(
                            &mut app.config.perform_adjustment,
                            false,
                            "Measure-Only (As-Found — Zero EEPROM Writes)",
                        );
                        ui.radio_value(
                            &mut app.config.perform_adjustment,
                            true,
                            "Closed-Loop Adjustment (Pre-Backup + CAL_RNG STORE)",
                        );

                        ui.add_space(8.0);
                        let hv_bg = if app.config.allow_hv_above_100v {
                            if pal.is_dark {
                                Color32::from_rgb(69, 18, 24)
                            } else {
                                Color32::from_rgb(254, 226, 226)
                            }
                        } else {
                            pal.card_alt_bg
                        };
                        let hv_border = if app.config.allow_hv_above_100v {
                            pal.hv_danger
                        } else {
                            pal.border
                        };
                        Frame::NONE
                            .fill(hv_bg)
                            .stroke(Stroke::new(1.0_f32, hv_border))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let hv_col = if app.config.allow_hv_above_100v {
                                    pal.hv_danger
                                } else {
                                    pal.text_secondary
                                };
                                ui.checkbox(
                                    &mut app.config.allow_hv_above_100v,
                                    RichText::new(
                                        "Unlock High-Voltage Output (> 100 V up to 1100 V)",
                                    )
                                    .strong()
                                    .color(hv_col),
                                );
                            });
                    });

                    // Right Column: HP 3458A Integration & Lab Environment
                    card_frame(pal).show(&mut cols[1], |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("HP 3458A Integration & Lab Environment")
                                .size(16.0)
                                .strong(),
                        );
                        ui.add_space(8.0);

                        egui::Grid::new("seq_metrology_grid")
                            .num_columns(2)
                            .spacing([14.0, 9.0])
                            .show(ui, |ui| {
                                ui.label("Integration Time:");
                                egui::ComboBox::from_id_salt("seq_nplc")
                                    .selected_text(match app.config.nplc as u32 {
                                        1 => "1 NPLC (Fast Diagnostic)",
                                        100 => "100 NPLC (Reference Low-Noise)",
                                        _ => "10 NPLC (Standard Metrology)",
                                    })
                                    .width(220.0)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut app.config.nplc,
                                            1.0,
                                            "1 NPLC (Fast Diagnostic)",
                                        );
                                        ui.selectable_value(
                                            &mut app.config.nplc,
                                            10.0,
                                            "10 NPLC (Standard Metrology)",
                                        );
                                        ui.selectable_value(
                                            &mut app.config.nplc,
                                            100.0,
                                            "100 NPLC (Reference Low-Noise)",
                                        );
                                    });
                                ui.end_row();

                                ui.label("Samples per Test Point:");
                                ui.add(
                                    egui::DragValue::new(&mut app.config.readings_per_point)
                                        .range(1..=100)
                                        .suffix(" reads"),
                                );
                                ui.end_row();

                                ui.label("Lab Ambient Temp:");
                                ui.add(
                                    egui::DragValue::new(&mut app.config.ambient_temp_c)
                                        .speed(0.1)
                                        .range(15.0..=35.0)
                                        .fixed_decimals(1)
                                        .suffix(" °C"),
                                );
                                ui.end_row();

                                ui.label("TUR Spec Window:");
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("seq_tur_intv")
                                        .selected_text(app.config.ref_spec_interval.as_str())
                                        .width(105.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut app.config.ref_spec_interval,
                                                CalInterval::Hours24,
                                                "24 Hours",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.ref_spec_interval,
                                                CalInterval::Days90,
                                                "90 Days",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.ref_spec_interval,
                                                CalInterval::Year1,
                                                "1 Year",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.ref_spec_interval,
                                                CalInterval::Years2,
                                                "2 Years",
                                            );
                                        });
                                    ui.checkbox(&mut app.config.meter_has_opt002, "3458A Opt 002");
                                });
                                ui.end_row();

                                ui.label("Test Lead Harness:");
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("seq_cable_harness")
                                        .selected_text(app.config.cable_harness.label())
                                        .width(215.0)
                                        .show_ui(ui, |ui| {
                                            for mode in [
                                                CableHarnessMode::IndividualLeads,
                                                CableHarnessMode::Pentahose5Wire,
                                                CableHarnessMode::Hexahose6WireGuard,
                                            ] {
                                                ui.selectable_value(
                                                    &mut app.config.cable_harness,
                                                    mode,
                                                    mode.label(),
                                                );
                                            }
                                        });
                                    if ui
                                        .button("Cable Diagram...")
                                        .on_hover_text(
                                            "Preview 5-Wire Pentahose (AUX -> 3458A I) and 6-Wire Hexahose (+ V-GUARD) pinout modal",
                                        )
                                        .clicked()
                                    {
                                        app.wiring_guide_tab = match app.config.cable_harness {
                                            CableHarnessMode::Hexahose6WireGuard => 1,
                                            _ => 0,
                                        };
                                        app.wiring_guide_modal_open = true;
                                    }
                                    if ui
                                        .button("Help Guide ↗")
                                        .on_hover_text(
                                            "Open the full illustrated HTML Bench Wiring & Calibration Procedure Help file in your browser",
                                        )
                                        .clicked()
                                    {
                                        let ctx = ui.ctx().clone();
                                        let anchor = match app.config.cable_harness {
                                            CableHarnessMode::Pentahose5Wire => "#pentahose",
                                            CableHarnessMode::Hexahose6WireGuard => "#hexahose",
                                            CableHarnessMode::IndividualLeads => "#overview",
                                        };
                                        app.open_wiring_help_guide(&ctx, anchor);
                                    }
                                });
                                ui.end_row();

                                ui.checkbox(&mut app.shunt_enabled, "Ext Shunt (> 1 A):");
                                if app.shunt_enabled {
                                    ui.add(
                                        egui::DragValue::new(&mut app.shunt_ohms_val)
                                            .speed(0.01)
                                            .range(0.001..=10.0)
                                            .suffix(" Ω"),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("Direct 3458A DCI/ACI (≤ 1 A)")
                                            .size(12.5)
                                            .color(pal.text_muted),
                                    );
                                }
                                ui.end_row();

                                ui.label("Reports Output Dir:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.output_dir_text)
                                        .desired_width(210.0),
                                );
                                ui.end_row();
                            });

                        if app.phase_ext_artifact {
                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Certified External Artifact Values (732B / 742A)")
                                    .strong(),
                            );
                            egui::Grid::new("seq_artifacts_grid")
                                .num_columns(4)
                                .spacing([10.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("+10 V:");
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.artifact_10v_pos)
                                            .speed(1e-6)
                                            .fixed_decimals(7),
                                    );
                                    ui.label("-10 V:");
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.artifact_10v_neg)
                                            .speed(1e-6)
                                            .fixed_decimals(7),
                                    );
                                    ui.end_row();

                                    ui.label("10 kΩ:");
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.artifact_10k_ohm)
                                            .speed(1e-3)
                                            .fixed_decimals(4),
                                    );
                                    ui.label("1 Ω:");
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.artifact_1_ohm)
                                            .speed(1e-6)
                                            .fixed_decimals(6),
                                    );
                                    ui.end_row();
                                });
                        }
                    });
                });

                // 3. Inline Live Sample Strip-Chart Card (when active samples exist)
                if !app.live_pre_samples.is_empty() || !app.live_post_samples.is_empty() {
                    ui.add_space(10.0);
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Live Sample Burst — {} (Error in ppm)",
                                    if app.active_point_label.is_empty() {
                                        "Active Point"
                                    } else {
                                        &app.active_point_label
                                    }
                                ))
                                .size(13.5)
                                .strong()
                                .color(pal.text_secondary),
                            );
                            if let Some(last) = app.completed_results.last() {
                                draw_pill(
                                    ui,
                                    &format!(
                                        "Last Completed: {} {} ({:+.2} ppm • {:?})",
                                        last.function,
                                        last.point_label,
                                        last.post_stats
                                            .as_ref()
                                            .unwrap_or(&last.pre_stats)
                                            .mean_ppm,
                                        last.effective_grade()
                                    ),
                                    Color32::WHITE,
                                    pal.grade_color(last.effective_grade()),
                                );
                            }
                        });

                        Plot::new("seq_inline_live_plot")
                            .height(145.0)
                            .legend(Legend::default())
                            .allow_scroll(false)
                            .show(ui, |plot_ui| {
                                if !app.live_pre_samples.is_empty() {
                                    let pre_pts: Vec<[f64; 2]> = app
                                        .live_pre_samples
                                        .iter()
                                        .map(|s| [(s.sample_index + 1) as f64, s.error_ppm])
                                        .collect();
                                    let sp = app.live_pre_samples[0].spec_ppm;
                                    if sp > 0.0 {
                                        plot_ui.hline(
                                            HLine::new(sp)
                                                .style(LineStyle::Dashed { length: 6.0 })
                                                .color(pal.bad)
                                                .name("+Spec"),
                                        );
                                        plot_ui.hline(
                                            HLine::new(-sp)
                                                .style(LineStyle::Dashed { length: 6.0 })
                                                .color(pal.bad)
                                                .name("-Spec"),
                                        );
                                    }
                                    plot_ui.line(
                                        Line::new(pre_pts.clone())
                                            .name("Pre-Trim (ppm)")
                                            .color(pal.pass),
                                    );
                                    plot_ui.points(
                                        Points::new(pre_pts).radius(4.0_f32).color(pal.pass),
                                    );
                                }
                                if !app.live_post_samples.is_empty() {
                                    let post_pts: Vec<[f64; 2]> = app
                                        .live_post_samples
                                        .iter()
                                        .map(|s| [(s.sample_index + 1) as f64, s.error_ppm])
                                        .collect();
                                    plot_ui.line(
                                        Line::new(post_pts.clone())
                                            .name("Post-Trim (ppm)")
                                            .color(pal.good),
                                    );
                                    plot_ui.points(
                                        Points::new(post_pts).radius(4.0_f32).color(pal.good),
                                    );
                                }
                            });
                    });
                }
            });
    }
}
