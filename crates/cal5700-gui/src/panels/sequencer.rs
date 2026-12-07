//! Workspace 2: Calibration & Performance Verification (`57xxCal`).
//! Standard metrology `Operation mode` selector (`Basic Calibration`, `Extended Calibration`,
//! `Artifact Adjustment for 57xx`, `Full range-adjustment for 57xx`, `Artifact adjustment for 3458A`),
//! explicit GPIB I/O timeout controls, 1-click diagnostic `.log` export, and inline live burst plot.

use crate::app::{Cal5700App, ProcedurePreset, WorkspaceTab};
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::{
    manual_specs::{CalInterval, Meter3458ARefTier},
    protocol::SampleStage,
    CableHarnessMode, EngineCommand, LogLevel, OperationMode,
};
use cal5700_instruments::MeterOcompMode;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_plot::{HLine, Legend, Line, LineStyle, Plot, Points};

pub struct SequencerPanel;

impl SequencerPanel {
    fn show_mode_card(
        ui: &mut egui::Ui,
        pal: &Palette,
        selected: bool,
        mode: OperationMode,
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
        let (badge_fg, badge_bg) = match mode {
            OperationMode::BasicCalibration => (Color32::WHITE, pal.good),
            OperationMode::ExtendedCalibration => (Color32::WHITE, pal.pass),
            OperationMode::ArtifactAdjustment57xx => (Color32::WHITE, pal.weak),
            OperationMode::FullRangeAdjustment57xx => (Color32::WHITE, pal.accent),
            OperationMode::ArtifactAdjustment3458A => {
                (Color32::WHITE, Color32::from_rgb(124, 58, 237))
            }
        };

        let resp = Frame::NONE
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(62.0);
                ui.horizontal_wrapped(|ui| {
                    draw_pill(ui, mode.badge(), badge_fg, badge_bg);
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(mode.title())
                        .size(13.8)
                        .strong()
                        .color(if selected {
                            pal.accent_fg()
                        } else {
                            pal.text_primary
                        }),
                );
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
                        ui.label(
                            RichText::new("Calibration & Verification")
                                .size(28.0)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(
                                "Select an Operation mode for Fluke 5700A / 5720A / 5730A or HP 3458A metrology procedures.",
                            )
                            .color(pal.text_secondary),
                        );
                    });
                });
                ui.add_space(10.0);

                // 1. Operation mode selector (dropdown + 5 direct cards + active procedure summary)
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Operation mode:").size(14.5).strong());
                        let mut chosen = app.config.operation_mode;
                        egui::ComboBox::from_id_salt("seq_operation_mode_combo")
                            .selected_text(RichText::new(chosen.title()).strong())
                            .width(290.0)
                            .show_ui(ui, |ui| {
                                for m in OperationMode::ALL {
                                    ui.selectable_value(&mut chosen, m, m.title());
                                }
                            });
                        if chosen != app.config.operation_mode {
                            app.apply_operation_mode(chosen);
                        }

                        if app.config.operation_mode.writes_nvm() {
                            draw_pill(
                                ui,
                                "ADJUSTMENT MODE (Pre-Backup + Guarded Store)",
                                Color32::WHITE,
                                pal.weak,
                            );
                        } else {
                            draw_pill(
                                ui,
                                "READ-ONLY VERIFICATION (Zero NVM Writes)",
                                Color32::WHITE,
                                pal.good,
                            );
                        }
                    });

                    ui.add_space(8.0);
                    ui.columns(5, |cols| {
                        for (idx, mode) in OperationMode::ALL.into_iter().enumerate() {
                            if Self::show_mode_card(
                                &mut cols[idx],
                                pal,
                                app.config.operation_mode == mode,
                                mode,
                            ) {
                                app.apply_operation_mode(mode);
                            }
                        }
                    });

                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(app.config.operation_mode.summary())
                            .size(12.5)
                            .color(pal.text_secondary),
                    );
                });

                ui.add_space(10.0);

                // 2. Primary Execution, Live Progress & 1-Click Debug Log Export
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let is_running = app.phase_status.3;

                    ui.horizontal_wrapped(|ui| {
                        let start_lbl = match app.config.operation_mode {
                            OperationMode::BasicCalibration => "Start Basic Calibration",
                            OperationMode::ExtendedCalibration => "Start Extended Calibration",
                            OperationMode::ArtifactAdjustment57xx => {
                                "Start 57xx Artifact Adjustment"
                            }
                            OperationMode::FullRangeAdjustment57xx => {
                                "Start 57xx Range Adjustment"
                            }
                            OperationMode::ArtifactAdjustment3458A => {
                                "Start 3458A Artifact Adjustment"
                            }
                        };
                        let start_btn = egui::Button::new(
                            RichText::new(start_lbl)
                                .size(14.8)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(240.0, 40.0));

                        if ui.add_enabled(!is_running, start_btn).clicked() {
                            app.sync_config_from_forms();
                            app.persist_local_state();
                            let phases = app.selected_phases();
                            if phases.is_empty() {
                                app.push_log(
                                    LogLevel::Warn,
                                    "Select at least one procedure phase before starting."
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
                        .min_size(egui::vec2(172.0, 40.0));

                        if ui.add(stop_btn).clicked() {
                            app.channels.trigger_emergency_standby();
                        }

                        let log_btn = egui::Button::new(
                            RichText::new("Save Debug Log (.log)")
                                .size(13.2)
                                .strong()
                                .color(pal.accent_fg()),
                        )
                        .min_size(egui::vec2(168.0, 38.0));
                        if ui
                            .add(log_btn)
                            .on_hover_text(
                                "Save full diagnostic log (.log) including endpoints, instrument state, fault log, and chronological GPIB bus trace",
                            )
                            .clicked()
                        {
                            let _ = app.save_diagnostic_log_file();
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let view_btn = egui::Button::new(
                                RichText::new(format!(
                                    "Open Results & Plots ({} pts)  ->",
                                    app.completed_results.len()
                                ))
                                .strong()
                                .color(pal.accent_fg()),
                            )
                            .min_size(egui::vec2(215.0, 38.0));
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

                    if let Some(ref saved_log) = app.last_saved_debug_log {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            draw_pill(ui, "SAVED LOG", Color32::WHITE, pal.good);
                            ui.monospace(saved_log.display().to_string());
                        });
                    }
                });

                ui.add_space(10.0);

                // 3. Included Procedure Steps & Saved Workflows
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Procedure Steps:").strong());
                        let mut toggled = false;
                        toggled |= ui
                            .checkbox(&mut app.phase_preflight, "1. Preflight & Constant Backup")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_zero, "2. 57xx Zero (CAL_ZERO)")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_ext_artifact, "3. 57xx Artifacts (10V/10k/1Ω)")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_wideband, "4. Wideband / 5725A")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_range_adj, "5. 57xx Range Adjustment")
                            .changed();
                        toggled |= ui
                            .checkbox(&mut app.phase_verification, "6. Verification Points")
                            .changed();
                        toggled |= ui
                            .checkbox(
                                &mut app.phase_meter_3458a_artifact,
                                "7. 3458A Artifact Adjustment",
                            )
                            .changed();
                        if toggled {
                            app.active_preset = ProcedurePreset::Custom;
                            app.custom_phases_override = true;
                        }
                    });

                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Saved Procedures:").strong());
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
                                .hint_text("Save current procedure as...")
                                .desired_width(195.0),
                        );
                        let can_save = !app.workflow_preset_name_input.trim().is_empty();
                        if ui
                            .add_enabled(can_save, egui::Button::new("Save Procedure"))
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

                // 4. Two-Column Mode-Specific & Environment Configuration Cards
                ui.columns(2, |cols| {
                    // Left Column: Functions / Standards / Safety Interlocks (or 3458A Artifact Setup)
                    card_frame(pal).show(&mut cols[0], |ui| {
                        ui.set_width(ui.available_width());
                        if app.config.operation_mode == OperationMode::ArtifactAdjustment3458A
                            || (app.phase_meter_3458a_artifact
                                && !app.phase_verification
                                && !app.phase_range_adj)
                        {
                            ui.label(
                                RichText::new("HP 3458A Artifact Adjustment Setup")
                                    .size(16.0)
                                    .strong(),
                            );
                            ui.label(
                                RichText::new(
                                    "HP 3458A Calibration Manual external standards: 4-wire zero short (CAL 0), 10 V DC reference, and 10 kΩ standard.",
                                )
                                .size(12.2)
                                .color(pal.text_muted),
                            );
                            ui.add_space(8.0);
                            ui.checkbox(
                                &mut app.config.artifact_3458a.cal_zero_front,
                                "Front Terminals 4-Wire Low-Thermal Short (TERM FRONT; CAL 0)",
                            );
                            ui.checkbox(
                                &mut app.config.artifact_3458a.cal_zero_rear,
                                "Rear Terminals 4-Wire Low-Thermal Short (TERM REAR; CAL 0)",
                            );
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.checkbox(
                                    &mut app.config.artifact_3458a.cal_10v_enabled,
                                    "10 V DC Standard (CAL <10V>):",
                                );
                                ui.add_enabled(
                                    app.config.artifact_3458a.cal_10v_enabled,
                                    egui::DragValue::new(&mut app.config.artifact_3458a.exact_10v)
                                        .speed(1e-6)
                                        .range(9.5..=10.5)
                                        .fixed_decimals(7)
                                        .suffix(" V"),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.checkbox(
                                    &mut app.config.artifact_3458a.cal_10k_enabled,
                                    "10 kΩ 4W Standard (CAL <10E3>):",
                                );
                                ui.add_enabled(
                                    app.config.artifact_3458a.cal_10k_enabled,
                                    egui::DragValue::new(
                                        &mut app.config.artifact_3458a.exact_10k_ohm,
                                    )
                                    .speed(1e-3)
                                    .range(9500.0..=10500.0)
                                    .fixed_decimals(4)
                                    .suffix(" Ω"),
                                );
                            });
                            ui.add_space(6.0);
                            ui.checkbox(
                                &mut app.config.artifact_3458a.run_acal_all_after,
                                "Run ACAL ALL after external artifact steps (~12 min on hardware)",
                            );
                            egui::Grid::new("seq_3458a_sec_grid")
                                .num_columns(2)
                                .spacing([10.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("3458A Security Code:");
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut app.config.artifact_3458a.security_code,
                                        )
                                        .hint_text("3458 (blank if unsecured)")
                                        .desired_width(140.0),
                                    );
                                    ui.end_row();
                                    ui.label("Optional CALSTR Stamp:");
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut app.config.artifact_3458a.calstr_stamp,
                                        )
                                        .hint_text("e.g. 2026-12-06 732B/742A")
                                        .desired_width(210.0),
                                    );
                                    ui.end_row();
                                });
                        } else {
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

                            if app.phase_range_adj {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(4.0);
                                ui.checkbox(
                                    &mut app.config.perform_adjustment,
                                    "Store adjusted range constants to EEPROM (CAL_RNG STORE)",
                                );
                            }

                            if app.config.operation_mode == OperationMode::ExtendedCalibration {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Extended Calibration Standards & Uncertainties")
                                        .strong(),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(
                                        &mut app.config.extended_standards.use_752a_hv_dcv,
                                        "Fluke 752A + 3458A/Null (HV DCV):",
                                    );
                                    ui.add_enabled(
                                        app.config.extended_standards.use_752a_hv_dcv,
                                        egui::DragValue::new(
                                            &mut app.config.extended_standards.dcv_752a_uncert_ppm,
                                        )
                                        .speed(0.1)
                                        .range(0.1..=50.0)
                                        .fixed_decimals(2)
                                        .suffix(" ppm"),
                                    );
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(
                                        &mut app.config.extended_standards.use_5790a_acv,
                                        "Fluke 5790A AC Note (>700 V manual; <=700 V via 3458A):",
                                    )
                                    .on_hover_text(
                                        "Automated GPIB ACV measurements run on the HP 3458A within 700 V RMS / 1000 V pk using 3458A specs; >700 V AC points are marked for manual 5790A readout.",
                                    );
                                    ui.add_enabled(
                                        app.config.extended_standards.use_5790a_acv,
                                        egui::DragValue::new(
                                            &mut app.config.extended_standards.acv_5790a_uncert_ppm,
                                        )
                                        .speed(0.5)
                                        .range(1.0..=500.0)
                                        .fixed_decimals(1)
                                        .suffix(" ppm"),
                                    );
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(
                                        &mut app.config.extended_standards.use_fixed_current_shunts,
                                        "Fixed Resistors / Shunts (DCI/ACI/5725A):",
                                    );
                                    ui.add_enabled(
                                        app.config.extended_standards.use_fixed_current_shunts,
                                        egui::DragValue::new(
                                            &mut app
                                                .config
                                                .extended_standards
                                                .high_current_shunt_ohms,
                                        )
                                        .speed(0.01)
                                        .range(0.0001..=1000.0)
                                        .suffix(" Ω"),
                                    );
                                    ui.add_enabled(
                                        app.config.extended_standards.use_fixed_current_shunts,
                                        egui::DragValue::new(
                                            &mut app
                                                .config
                                                .extended_standards
                                                .current_shunt_uncert_ppm,
                                        )
                                        .speed(0.5)
                                        .range(0.5..=500.0)
                                        .fixed_decimals(1)
                                        .suffix(" ppm"),
                                    );
                                });
                            }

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
                        }
                    });

                    // Right Column: Reference Measurement, GPIB Timeout & Environment
                    card_frame(pal).show(&mut cols[1], |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Reference Measurement & Bus Timing")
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

                                ui.label("Samples per Point:");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.readings_per_point)
                                            .range(1..=2000)
                                            .suffix(" reads"),
                                    );
                                    let max_rej = app.config.readings_per_point.saturating_sub(1);
                                    if app.config.discard_first_readings > max_rej {
                                        app.config.discard_first_readings = max_rej;
                                    }
                                    ui.label("Reject First:");
                                    ui.add_enabled(
                                        max_rej > 0,
                                        egui::DragValue::new(
                                            &mut app.config.discard_first_readings,
                                        )
                                        .range(0..=max_rej),
                                    )
                                    .on_hover_text(
                                        "Discard initial settling samples (e.g. 500 of 600 on 1 A thermal soak, or 200 of 240 on 1 kV / high-ohms) before computing mean & uncertainty",
                                    );
                                    let kept = app
                                        .config
                                        .readings_per_point
                                        .saturating_sub(app.config.discard_first_readings)
                                        .max(1);
                                    ui.label(
                                        RichText::new(format!("(keep {kept})"))
                                            .size(11.5)
                                            .color(pal.text_muted),
                                    );
                                });
                                ui.end_row();

                                ui.label("3458A Ohms OCOMP:");
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("seq_3458a_ocomp")
                                        .selected_text(app.config.meter_ocomp_mode.label())
                                        .width(155.0)
                                        .show_ui(ui, |ui| {
                                            for m in [
                                                MeterOcompMode::OnUpTo100k,
                                                MeterOcompMode::OnUpTo10k,
                                                MeterOcompMode::Off,
                                            ] {
                                                ui.selectable_value(
                                                    &mut app.config.meter_ocomp_mode,
                                                    m,
                                                    m.label(),
                                                );
                                            }
                                        });
                                    ui.add_enabled(
                                        app.config.meter_ocomp_mode != MeterOcompMode::Off,
                                        egui::DragValue::new(
                                            &mut app.config.meter_ocomp_delay_secs,
                                        )
                                        .speed(0.05)
                                        .range(0.0..=5.0)
                                        .fixed_decimals(2)
                                        .prefix("DELAY ")
                                        .suffix(" s"),
                                    )
                                    .on_hover_text(
                                        "HP 3458A settling delay per OCOMP current-switched phase (default DELAY 0.20 s; restored to DELAY -1 outside OCOMP)",
                                    );
                                });
                                ui.end_row();

                                ui.label("GPIB I/O Timeout:");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.io_timeout_secs)
                                            .range(3..=120)
                                            .suffix(" s"),
                                    )
                                    .on_hover_text(
                                        "Minimum per-command read timeout (post-relay switch steps automatically allow >= 15 s for 5720A *WAI over VXI-11)",
                                    );
                                    ui.label(
                                        RichText::new("(>= 15 s on relay switch)")
                                            .size(11.5)
                                            .color(pal.text_muted),
                                    );
                                });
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

                                ui.label("Specification & 3458A:");
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("seq_tur_intv")
                                        .selected_text(app.config.ref_spec_interval.as_str())
                                        .width(92.0)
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
                                    egui::ComboBox::from_id_salt("seq_3458a_tier")
                                        .selected_text(app.config.meter_ref_tier.short_label())
                                        .width(125.0)
                                        .show_ui(ui, |ui| {
                                            for tier in [
                                                Meter3458ARefTier::Standard,
                                                Meter3458ARefTier::Opt002,
                                                Meter3458ARefTier::Hfl,
                                            ] {
                                                ui.selectable_value(
                                                    &mut app.config.meter_ref_tier,
                                                    tier,
                                                    tier.label(),
                                                );
                                            }
                                        })
                                        .response
                                        .on_hover_text(
                                            "HP / Agilent / Keysight 3458A DCV stability tier: Standard (8 ppm/yr), Opt 002 (4 ppm/yr), or HFL selected A9 (2 ppm/yr, 03458-66529)",
                                        );
                                    app.config.meter_has_opt002 =
                                        app.config.meter_ref_tier != Meter3458ARefTier::Standard;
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
                                        .button("Wiring...")
                                        .on_hover_text(
                                            "Open interactive binding-post wiring diagram",
                                        )
                                        .clicked()
                                    {
                                        app.wiring_guide_tab = match app.config.cable_harness {
                                            CableHarnessMode::Pentahose5Wire => 7,
                                            CableHarnessMode::Hexahose6WireGuard => 8,
                                            CableHarnessMode::IndividualLeads => 1,
                                        };
                                        app.wiring_guide_modal_open = true;
                                    }
                                    if ui
                                        .button("Help")
                                        .on_hover_text(
                                            "Open integrated Bench Wiring & Calibration Reference",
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

                                ui.label("Reports & Logs Dir:");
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
                                RichText::new("Certified 57xx Artifact Values (732B / 742A)")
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

                // 5. Inline Live Sample Strip-Chart Card (when active samples exist)
                if !app.live_pre_samples.is_empty() || !app.live_post_samples.is_empty() {
                    ui.add_space(10.0);
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Live Sample Readings — {} (Deviation in ppm)",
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
                                        last.human_function_name(),
                                        last.clean_test_point(false),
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
                                    let rej_pts: Vec<[f64; 2]> = app
                                        .live_pre_samples
                                        .iter()
                                        .filter(|s| s.stage == SampleStage::Settling)
                                        .map(|s| [(s.sample_index + 1) as f64, s.error_ppm])
                                        .collect();
                                    let pre_pts: Vec<[f64; 2]> = app
                                        .live_pre_samples
                                        .iter()
                                        .filter(|s| s.stage != SampleStage::Settling)
                                        .map(|s| [(s.sample_index + 1) as f64, s.error_ppm])
                                        .collect();
                                    let sp = app.live_pre_samples[0].spec_ppm;
                                    if sp > 0.0 {
                                        plot_ui.hline(
                                            HLine::new(sp)
                                                .style(LineStyle::Dashed { length: 6.0 })
                                                .color(pal.bad)
                                                .name("+UUT Spec"),
                                        );
                                        plot_ui.hline(
                                            HLine::new(-sp)
                                                .style(LineStyle::Dashed { length: 6.0 })
                                                .color(pal.bad)
                                                .name("-UUT Spec"),
                                        );
                                    }
                                    if !rej_pts.is_empty() {
                                        plot_ui.line(
                                            Line::new(rej_pts.clone())
                                                .style(LineStyle::Dashed { length: 4.0 })
                                                .name("Rejected Settling")
                                                .color(pal.text_muted),
                                        );
                                        plot_ui.points(
                                            Points::new(rej_pts)
                                                .radius(3.5_f32)
                                                .color(pal.text_muted),
                                        );
                                    }
                                    if !pre_pts.is_empty() {
                                        plot_ui.line(
                                            Line::new(pre_pts.clone())
                                                .name("As-Found (ppm)")
                                                .color(pal.pass),
                                        );
                                        plot_ui.points(
                                            Points::new(pre_pts).radius(4.0_f32).color(pal.pass),
                                        );
                                    }
                                }
                                if !app.live_post_samples.is_empty() {
                                    let post_pts: Vec<[f64; 2]> = app
                                        .live_post_samples
                                        .iter()
                                        .map(|s| [(s.sample_index + 1) as f64, s.error_ppm])
                                        .collect();
                                    plot_ui.line(
                                        Line::new(post_pts.clone())
                                            .name("As-Left (ppm)")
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
