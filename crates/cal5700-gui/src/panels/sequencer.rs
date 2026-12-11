//! Workspace 2: Calibration & Performance Verification (`57xxCal`).
//! Standard metrology `Operation mode` selector (`Basic Calibration`, `Extended Calibration`,
//! `Artifact Adjustment for 57xx`, `Full range-adjustment for 57xx`, `Artifact adjustment for 3458A`),
//! explicit GPIB I/O timeout controls, 1-click diagnostic `.log` export, and inline live burst plot.

use crate::app::{Cal5700App, WorkspaceTab};
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::{
    default_editable_points_for_profile,
    manual_specs::{CalInterval, Meter3458ARefTier, VerificationPointProfile},
    protocol::{
        CalibratorFamily, CurrentPostChoice, EditableTestPoint, Meter5790AInputChoice, SampleStage,
    },
    CableHarnessMode, EngineCommand, LogLevel, OperationMode, OperatorGate,
};

fn custom_range_choices_for(
    func: &str,
    is_datron: bool,
) -> &'static [(&'static str, &'static str)] {
    match (is_datron, func) {
        (false, "DCV") => &[
            ("DC220MV", "220 mV"),
            ("DC2.2V", "2.2 V"),
            ("DC11V", "11 V"),
            ("DC22V", "22 V"),
            ("DC220V", "220 V"),
            ("DC1100V", "1100 V"),
        ],
        (false, "ACV") => &[
            ("AC2.2MV", "2.2 mV"),
            ("AC22MV", "22 mV"),
            ("AC220MV", "220 mV"),
            ("AC2.2V", "2.2 V"),
            ("AC22V", "22 V"),
            ("AC220V", "220 V"),
            ("AC1100V", "1100 V"),
        ],
        (false, "OHM" | "OHM2W") => &[
            ("OHMSHORT", "0 Ω Short"),
            ("OHM1", "1 Ω"),
            ("OHM1.9", "1.9 Ω"),
            ("OHM10", "10 Ω"),
            ("OHM19", "19 Ω"),
            ("OHM100", "100 Ω"),
            ("OHM190", "190 Ω"),
            ("OHM1K", "1 kΩ"),
            ("OHM1.9K", "1.9 kΩ"),
            ("OHM10K", "10 kΩ"),
            ("OHM19K", "19 kΩ"),
            ("OHM100K", "100 kΩ"),
            ("OHM190K", "190 kΩ"),
            ("OHM1M", "1 MΩ"),
            ("OHM1.9M", "1.9 MΩ"),
            ("OHM10M", "10 MΩ"),
            ("OHM19M", "19 MΩ"),
            ("OHM100M", "100 MΩ"),
        ],
        (false, "DCI") => &[
            ("DC220UA", "220 µA"),
            ("DC2.2MA", "2.2 mA"),
            ("DC22MA", "22 mA"),
            ("DC220MA", "220 mA"),
            ("DC2.2A", "2.2 A"),
            ("DC11A", "11 A (5725A)"),
        ],
        (false, _) => &[
            ("AC220UA", "220 µA"),
            ("AC2.2MA", "2.2 mA"),
            ("AC22MA", "22 mA"),
            ("AC220MA", "220 mA"),
            ("AC2.2A", "2.2 A"),
            ("AC11A", "11 A (5725A)"),
        ],
        (true, "DCV") => &[
            ("R1", "100 µV (R1)"),
            ("R2", "1 mV (R2)"),
            ("R3", "10 mV (R3)"),
            ("R4", "100 mV (R4)"),
            ("R5", "1 V (R5)"),
            ("R6", "10 V (R6)"),
            ("R7", "100 V (R7)"),
            ("R8", "1000 V (R8)"),
        ],
        (true, "ACV") => &[
            ("R3", "10 mV (R3)"),
            ("R4", "100 mV (R4)"),
            ("R5", "1 V (R5)"),
            ("R6", "10 V (R6)"),
            ("R7", "100 V (R7)"),
            ("R8", "1000 V (R8)"),
        ],
        (true, "OHM" | "OHM2W") => &[
            ("R0", "0 Ω Short (R0)"),
            ("R1", "10 Ω (R1)"),
            ("R2", "100 Ω (R2)"),
            ("R3", "1 kΩ (R3)"),
            ("R4", "10 kΩ (R4)"),
            ("R5", "100 kΩ (R5)"),
            ("R6", "1 MΩ (R6)"),
            ("R7", "10 MΩ (R7)"),
            ("R8", "100 MΩ (R8)"),
        ],
        (true, _) => &[
            ("R1", "100 µA (R1)"),
            ("R2", "1 mA (R2)"),
            ("R3", "10 mA (R3)"),
            ("R4", "100 mA (R4)"),
            ("R5", "1 A (R5)"),
        ],
    }
}
use cal5700_instruments::MeterOcompMode;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{HLine, Legend, Line, LineStyle, Plot, Points};

pub struct SequencerPanel;

impl SequencerPanel {
    fn mode_badge_for(mode: OperationMode, is_datron: bool) -> &'static str {
        if !is_datron {
            return mode.badge();
        }
        match mode {
            OperationMode::BasicCalibration => "VERIFY • 3458A STD",
            OperationMode::ExtendedCalibration => "VERIFY • 752A / 5790A / SHUNTS",
            OperationMode::ArtifactAdjustment57xx => "ADJUST 4708/4808 • W1 / C2",
            OperationMode::FullRangeAdjustment57xx => "ADJUST • SEC 8 AUTOCAL",
            OperationMode::ArtifactAdjustment3458A => "ADJUST 3458A • CAL 0 / 10V / 10K",
        }
    }

    fn mode_title_for(mode: OperationMode, is_datron: bool) -> &'static str {
        if !is_datron {
            return mode.title();
        }
        match mode {
            OperationMode::BasicCalibration => "Basic Calibration",
            OperationMode::ExtendedCalibration => "Extended Calibration",
            OperationMode::ArtifactAdjustment57xx => "Master Ref & Zero for 4708/4808",
            OperationMode::FullRangeAdjustment57xx => "Section 8 Autocal for 4708/4808",
            OperationMode::ArtifactAdjustment3458A => "Artifact adjustment for 3458A",
        }
    }

    fn mode_summary_for(mode: OperationMode, is_datron: bool) -> &'static str {
        if !is_datron {
            return mode.summary();
        }
        match mode {
            OperationMode::BasicCalibration => {
                "Verifies Datron 4708 / 4808 Section 7 output ranges (RS1/RS2/RS3) against a golden HP 3458A. Read-only (zero NVM writes)."
            }
            OperationMode::ExtendedCalibration => {
                "Verifies Datron 4708 / 4808 ranges using external transfer standards (752A divider, 5790A ACV, precision shunts). Read-only."
            }
            OperationMode::ArtifactAdjustment57xx => {
                "Datron zero/precal (C3) and master reference (C2) adjustment (requires rear ENABLE key). No automatic backup: take one in 5. Service & Backups first."
            }
            OperationMode::FullRangeAdjustment57xx => {
                "Datron Section 8 range-by-range autocalibration (W1, C0..C5, I<stamp>). No automatic backup: take one in 5. Service & Backups first."
            }
            OperationMode::ArtifactAdjustment3458A => mode.summary(),
        }
    }

    fn show_mode_card(
        ui: &mut egui::Ui,
        pal: &Palette,
        selected: bool,
        mode: OperationMode,
        is_datron: bool,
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
                    draw_pill(
                        ui,
                        Self::mode_badge_for(mode, is_datron),
                        badge_fg,
                        badge_bg,
                    );
                });
                ui.add_space(4.0);
                // `columns` justifies text, which letter-spaces a wrapped title.
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(Self::mode_title_for(mode, is_datron))
                            .size(13.8)
                            .strong()
                            .color(if selected {
                                pal.accent_fg()
                            } else {
                                pal.text_primary
                            }),
                    );
                });
            })
            .response
            .interact(egui::Sense::click());

        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp.clicked()
    }

    fn show_verify_heading(ui: &mut egui::Ui, pal: &Palette) {
        ui.label(
            RichText::new("VERIFY • read-only")
                .size(13.0)
                .strong()
                .color(pal.good),
        );
    }

    fn show_adjust_heading(ui: &mut egui::Ui, pal: &Palette, can_adjust: bool) {
        let text = if can_adjust {
            "ADJUST • writes memory"
        } else {
            "ADJUST • locked"
        };
        ui.label(RichText::new(text).size(13.0).strong().color(pal.weak))
            .on_hover_text(
                "Adjustment modes unlock after an As-Found run completes, or with 'Unlock Adjustments' below",
            );
    }

    fn show_mode_choice(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        mode: OperationMode,
        is_datron: bool,
        can_adjust: bool,
    ) {
        ui.add_enabled_ui(can_adjust || !mode.writes_nvm(), |ui| {
            let selected = app.config.operation_mode == mode;
            if Self::show_mode_card(ui, pal, selected, mode, is_datron) {
                app.apply_operation_mode(mode);
            }
        });
    }

    /// Wiring, backup and approval state for the selected adjustment mode.
    fn show_write_readiness(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        is_datron: bool,
    ) {
        // Only the 57xx artifact adjustment stops for approval before storing.
        let gated_store =
            !is_datron && app.config.operation_mode == OperationMode::ArtifactAdjustment57xx;
        let wiring = match &app.pending_gate {
            Some((_, OperatorGate::WiringChange { title, .. })) => {
                (format!("Waiting for you: {title}"), pal.weak)
            }
            _ => (
                "Prompted before each lead change".to_string(),
                pal.text_primary,
            ),
        };
        let backup_path = if app.config.operation_mode == OperationMode::ArtifactAdjustment3458A {
            app.last_meter_backup_path.as_ref()
        } else {
            app.last_cal_backup_path.as_ref()
        };
        let backup = match backup_path.and_then(|p| p.file_name()) {
            Some(name) => (format!("Saved: {}", name.to_string_lossy()), pal.good),
            None => ("None recorded since the app started".to_string(), pal.weak),
        };
        let write = match &app.pending_gate {
            Some((_, OperatorGate::ConfirmCalStore { .. })) => (
                "APPROVAL PENDING: calibration store".to_string(),
                pal.hv_danger,
            ),
            Some(_) => ("Run is waiting for your answer".to_string(), pal.weak),
            None if gated_store => (
                "Stops for your approval before CAL_STORE".to_string(),
                pal.text_primary,
            ),
            None => (
                "No commit approval in this mode: constants are written as the run proceeds"
                    .to_string(),
                pal.weak,
            ),
        };
        for (name, (value, color)) in [("Wiring", wiring), ("Backup", backup), ("Write", write)] {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{name}:")).strong());
                ui.label(RichText::new(value).color(color));
            });
        }
    }

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let is_datron =
            app.flavor == crate::AppFlavor::Datron4708 || app.config.calibrator_family.is_datron();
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
                            RichText::new(if is_datron {
                                "Select an Operation mode for Datron / Wavetek 4708 & 4808 (IEEE-488 R2D2) or HP 3458A metrology procedures."
                            } else {
                                "Select an Operation mode for Fluke 5700A / 5720A / 5730A or HP 3458A metrology procedures."
                            })
                            .color(pal.text_secondary),
                        );
                    });
                });
                ui.add_space(10.0);

                // 1. Operation mode: read-only verification and calibration writes are separate groups
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let can_adjust = app.config.adjustments_unlocked
                        || app.calibration_completed_in_session;
                    if ui.available_width() >= 1300.0 {
                        ui.columns(5, |cols| {
                            for (idx, mode) in OperationMode::ALL.into_iter().enumerate() {
                                let ui = &mut cols[idx];
                                match idx {
                                    0 => Self::show_verify_heading(ui, pal),
                                    2 => Self::show_adjust_heading(ui, pal, can_adjust),
                                    _ => {
                                        ui.label(RichText::new(" ").size(13.0));
                                    }
                                }
                                Self::show_mode_choice(app, ui, pal, mode, is_datron, can_adjust);
                            }
                        });
                    } else {
                        for writes in [false, true] {
                            if writes {
                                ui.add_space(8.0);
                                Self::show_adjust_heading(ui, pal, can_adjust);
                            } else {
                                Self::show_verify_heading(ui, pal);
                            }
                            let modes: Vec<OperationMode> = OperationMode::ALL
                                .into_iter()
                                .filter(|m| m.writes_nvm() == writes)
                                .collect();
                            ui.columns(modes.len(), |cols| {
                                for (idx, mode) in modes.iter().enumerate() {
                                    Self::show_mode_choice(
                                        app,
                                        &mut cols[idx],
                                        pal,
                                        *mode,
                                        is_datron,
                                        can_adjust,
                                    );
                                }
                            });
                        }
                    }

                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(Self::mode_summary_for(app.config.operation_mode, is_datron))
                            .size(12.5)
                            .color(pal.text_secondary),
                    );
                    if app.config.operation_mode.writes_nvm() {
                        ui.add_space(8.0);
                        Self::show_write_readiness(app, ui, pal, is_datron);
                    }
                });

                ui.add_space(10.0);

                // 2. Primary Execution, Live Progress & 1-Click Debug Log Export
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let is_running = app.phase_status.3;

                    ui.horizontal_wrapped(|ui| {
                        let start_lbl = match (app.config.operation_mode, is_datron) {
                            (OperationMode::BasicCalibration, _) => "Start Basic Calibration",
                            (OperationMode::ExtendedCalibration, _) => "Start Extended Calibration",
                            (OperationMode::ArtifactAdjustment57xx, true) => {
                                "Start 4708/4808 Master Ref Cal"
                            }
                            (OperationMode::ArtifactAdjustment57xx, false) => {
                                "Start 57xx Artifact Adjustment"
                            }
                            (OperationMode::FullRangeAdjustment57xx, true) => {
                                "Start Section 8 Autocal"
                            }
                            (OperationMode::FullRangeAdjustment57xx, false) => {
                                "Start 57xx Range Adjustment"
                            }
                            (OperationMode::ArtifactAdjustment3458A, _) => {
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

                        if ui.add_enabled(!is_running && app.service_op_progress.is_none(), start_btn).clicked() {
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
                                app.aborted_banner = None;
                                app.phase_status = (None, "Starting run".into(), 0.0, false);
                                app.completed_results.clear();
                                app.suncal_reports.clear();
                                app.suncal_running_point = None;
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
                            RichText::new(if is_datron {
                                "Stop & Standby (O0=)"
                            } else {
                                "Stop & Standby (STBY)"
                            })
                            .size(14.0)
                            .strong()
                            .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(172.0, 40.0));

                        if ui.add(stop_btn).clicked() {
                            app.channels.trigger_emergency_standby();
                        }

                        if ui.add_enabled(is_running, egui::Button::new(if app.campaign_paused { "▶ RESUME" } else { "⏸ PAUSE" })).on_hover_text("Finishes the ongoing hardware measurement point cleanly and waits until you click RESUME").clicked() {
                            let next = !app.campaign_paused;
                            app.campaign_paused = next;
                            app.channels.set_paused(next);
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

                // 3. Saved Workflows
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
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
                let setup_columns = if ui.available_width() >= 1400.0 { 2 } else { 1 };
                ui.columns(setup_columns, |cols| {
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
                                    RichText::new("Calibration Test Protocol & Safety Features")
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
                                            app.fn_ohm_2w = false;
                                            app.fn_dci = false;
                                            app.fn_aci = false;
                                        }
                                        if ui.small_button("All 6").clicked() {
                                            app.fn_dcv = true;
                                            app.fn_acv = true;
                                            app.fn_ohm = true;
                                            app.fn_ohm_2w = true;
                                            app.fn_dci = true;
                                            app.fn_aci = true;
                                        }
                                    },
                                );
                            });
                            ui.add_space(6.0);

                            ui.horizontal_wrapped(|ui| {
                                ui.label(if is_datron {
                                    "Datron Model:"
                                } else {
                                    "Calibrator Family:"
                                });
                                egui::ComboBox::from_id_salt("seq_calibrator_family")
                                    .selected_text(app.config.calibrator_family.label())
                                    .width(220.0)
                                    .show_ui(ui, |ui| {
                                        for fam in CalibratorFamily::ALL {
                                            if app.flavor == crate::AppFlavor::Datron4708
                                                && fam.is_fluke()
                                            {
                                                continue;
                                            }
                                            if app.flavor == crate::AppFlavor::Cal57xx
                                                && fam.is_datron()
                                            {
                                                continue;
                                            }
                                            ui.selectable_value(
                                                &mut app.config.calibrator_family,
                                                fam,
                                                fam.label(),
                                            );
                                        }
                                    });
                                if ui
                                    .small_button("Model Reference & Manuals ->")
                                    .on_hover_text(
                                        "Open integrated help for the selected calibrator model, installed options, and reference standards",
                                    )
                                    .clicked()
                                {
                                    app.wiring_guide_tab = 12;
                                    app.wiring_guide_modal_open = true;
                                }
                            });
                            if is_datron {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("Installed Options:")
                                            .size(12.2)
                                            .color(pal.text_secondary),
                                    );
                                    if app.config.calibrator_family
                                        == CalibratorFamily::Datron4708
                                    {
                                        ui.checkbox(&mut app.config.datron_opt_20_acv, "Opt 20 (ACV)")
                                            .on_hover_text("4708 Option 20: AC Voltage 1 mV..1000 V");
                                        let mut opt30_4708 = app.config.datron_opt_40_current
                                            || app.config.datron_opt_50_resistance;
                                        if ui
                                            .checkbox(
                                                &mut opt30_4708,
                                                "Opt 30 (DCI/ACI + Ohms)",
                                            )
                                            .on_hover_text(
                                                "4708 Option 30 bundles DCI/ACI (100 uA..1 A) and Resistance (10 Ohm..100 MOhm)",
                                            )
                                            .changed()
                                        {
                                            app.config.datron_opt_40_current = opt30_4708;
                                            app.config.datron_opt_50_resistance = opt30_4708;
                                        }
                                    } else {
                                        ui.checkbox(&mut app.config.datron_opt_20_acv, "Opt 20 (ACV)");
                                        ui.checkbox(
                                            &mut app.config.datron_opt_30_hv_1000v,
                                            "Opt 30 (1000 V)",
                                        );
                                        ui.checkbox(
                                            &mut app.config.datron_opt_40_current,
                                            "Opt 40 (I <= 2 A)",
                                        );
                                        ui.checkbox(
                                            &mut app.config.datron_opt_50_resistance,
                                            "Opt 50 (Ohms)",
                                        );
                                        ui.checkbox(
                                            &mut app.config.datron_opt_60_current_10a,
                                            "Opt 60 (4600 10 A)",
                                        );
                                        ui.checkbox(
                                            &mut app.config.datron_opt_70_wideband,
                                            "Opt 70 (Wideband)",
                                        );
                                    }
                                });
                            }
                            ui.add_space(4.0);

                            if is_datron {
                                ui.checkbox(
                                    &mut app.fn_dcv,
                                    "DC Voltage (DCV)  —  100 µV to 1000 V",
                                );
                                ui.checkbox(
                                    &mut app.fn_acv,
                                    "AC Voltage (ACV)  —  10 mV to 1000 V (10 Hz – 1 MHz)",
                                );
                                ui.checkbox(
                                    &mut app.fn_ohm,
                                    "4-Wire Resistance (OHM)  —  0 Ω Short + 10 Ω to 100 MΩ",
                                );
                                ui.checkbox(
                                    &mut app.fn_ohm_2w,
                                    "2-Wire Resistance (OHM 2W)  —  0 Ω Short + 10 Ω to 100 MΩ",
                                );
                                ui.checkbox(
                                    &mut app.fn_dci,
                                    "DC Current (DCI)  —  Ascending 100 µA..1 A (≤ 1.05 A 3458A direct)",
                                );
                                ui.checkbox(
                                    &mut app.fn_aci,
                                    "AC Current (ACI)  —  Ascending 100 µA..1 A (≤ 1.05 A 3458A direct)",
                                );
                            } else {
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
                                    "4-Wire Resistance (OHM)  —  0 Ω Short to 100 MΩ",
                                );
                                ui.checkbox(
                                    &mut app.fn_ohm_2w,
                                    "2-Wire Resistance (OHM 2W)  —  0 Ω Short to 100 MΩ",
                                );
                                ui.checkbox(
                                    &mut app.fn_dci,
                                    "DC Current (DCI)  —  Ascending 100 µA..2.2 A (+ 5725A 11 A)",
                                );
                                ui.checkbox(
                                    &mut app.fn_aci,
                                    "AC Current (ACI)  —  Ascending 100 µA..2.2 A (+ 5725A 11 A)",
                                );
                            }

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(4.0);
                            let c_acv = ui
                                .checkbox(
                                    &mut app.config.use_5790a_for_acv,
                                    if is_datron {
                                        "Alternate AC Voltage (ACV) — 10 mV to 1000 V (10 Hz - 1 MHz) using Fluke 5790A"
                                    } else {
                                        "Alternate AC Voltage (ACV) — 2.2 mV to 1100 V (10 Hz - 1 MHz) using Fluke 5790A"
                                    },
                                )
                                .on_hover_text(
                                    "3458A is not used for ACV when enabled; all ACV points measure on Fluke 5790A.",
                                );
                            let c_aci = ui
                                .checkbox(
                                    &mut app.config.use_5790a_for_aci,
                                    if is_datron {
                                        "Alternate AC Current (ACI) — 100 µA to 1 A (10 A Opt 60) using Fluke 5790A + A40B"
                                    } else {
                                        "Alternate AC Current (ACI) — 220 µA to 2.2 A (11 A) using Fluke 5790A + A40B"
                                    },
                                )
                                .on_hover_text(
                                    "3458A is not used for ACI when enabled; all ACI points measure across A40B shunt on Fluke 5790A.",
                                );
                            if (c_acv.changed() || c_aci.changed())
                                && (app.config.use_5790a_for_acv || app.config.use_5790a_for_aci)
                            {
                                app.meter_5790a_enabled = true;
                            }

                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                if !is_datron {
                                    ui.label("Current Output Post:");
                                    for post in CurrentPostChoice::ALL {
                                        ui.selectable_value(
                                            &mut app.config.current_post,
                                            post,
                                            post.short_label(),
                                        )
                                        .on_hover_text(post.label());
                                    }
                                    ui.separator();
                                }
                                ui.checkbox(
                                    &mut app.config.ext_guard_enabled,
                                    if is_datron {
                                        "Remote Guard (G1=)"
                                    } else {
                                        "External Guard (EXTGUARD ON)"
                                    },
                                )
                                .on_hover_text(if is_datron {
                                    "Enable Datron remote guard (`G1=`) only when driving an external guard shield"
                                } else {
                                    "Fluke Service Manual shielded DCV / 4W Ohms / 5790A ACV leave 57xx EXTGUARD OFF; check only when driving external guard via V-GUARD"
                                });
                            });

                            if app.phase_range_adj {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(4.0);
                                ui.checkbox(
                                    &mut app.config.perform_adjustment,
                                    if is_datron {
                                        "Execute Datron Section 8 Autocalibration (W1= / C0=)"
                                    } else {
                                        "Store adjusted range constants to EEPROM (CAL_RNG STORE)"
                                    },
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

                                    ui.add_space(4.0);
                                    ui.checkbox(
                                        &mut app.config.dont_stop_on_faults,
                                        RichText::new("Don't stop with faults or errors (Diagnostics mode)")
                                        .color(pal.text_secondary),
                                    );

                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.label("Adjustment Unlock:");
                                        ui.add_enabled(!app.config.adjustments_unlocked, egui::TextEdit::singleline(&mut app.adj_password_input).hint_text("Enter unlock password").desired_width(170.0).password(true));
                                        if ui
                                            .add_enabled(
                                                !app.config.adjustments_unlocked,
                                                egui::Button::new("Unlock Adjustments"),
                                            )
                                            .clicked()
                                            && app.adj_password_input
                                                == cal5700_core::ADJUSTMENT_UNLOCK_PASSWORD
                                        {
                                            app.config.adjustments_unlocked = true;
                                        }
                                        if app.config.adjustments_unlocked || app.calibration_completed_in_session {
                                            draw_pill(ui, "ADJUSTMENTS UNLOCKED", Color32::WHITE, pal.hv_danger);
                                        } else {
                                            draw_pill(ui, "MEASURE-ONLY LOCKED", Color32::WHITE, pal.weak);
                                        }
                                    });
                                    if app.config.calibrator_family == CalibratorFamily::Fluke5730A {
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            ui.label("5730A CAL_SECURE Passcode:");
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut app.config.cal_secure_5730a_passcode,
                                                )
                                                .hint_text("Unit passcode for CAL_SECURE OFF")
                                                .desired_width(210.0)
                                                .password(true),
                                            );
                                        });
                                    }
                                });
                        }
                    });

                    // Right Column: Reference Measurement, GPIB Timeout & Environment
                    card_frame(pal).show(&mut cols[setup_columns - 1], |ui| {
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
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.nplc)
                                            .speed(0.5)
                                            .range(0.001..=1000.0)
                                            .fixed_decimals(3)
                                            .suffix(" NPLC"),
                                    );
                                    for &(preset, lbl) in &[
                                        (0.1_f64, "0.1"),
                                        (1.0, "1"),
                                        (10.0, "10"),
                                        (100.0, "100"),
                                    ] {
                                        let active = (app.config.nplc - preset).abs() < 1e-4;
                                        if ui.selectable_label(active, lbl).clicked() {
                                            app.config.nplc = preset;
                                        }
                                    }
                                });
                                ui.end_row();

                                ui.label("Samples per Point:");
                                ui.horizontal_wrapped(|ui| {
                                    let samples_resp = ui.add(
                                        egui::DragValue::new(&mut app.config.readings_per_point)
                                            .range(1..=1_000_000)
                                            .suffix(" reads"),
                                    );
                                    let max_rej = app.config.readings_per_point.saturating_sub(1);
                                    if !samples_resp.has_focus()
                                        && app.config.discard_first_readings > max_rej
                                    {
                                        app.config.discard_first_readings = max_rej;
                                    }
                                    ui.label("Reject First:");
                                    let rej_bound =
                                        max_rej.max(app.config.discard_first_readings);
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut app.config.discard_first_readings,
                                        )
                                        .range(0..=rej_bound),
                                    )
                                    .on_hover_text(
                                        "Discard initial settling samples (up to 999,999; bursts > 4096 compute exact GUM stats over all kept samples and decimate plotted points to 4096)",
                                    );
                                    let ap_ms = app.config.nplc * 1000.0 / 60.0;
                                    let rate = if ap_ms > 0.0 { 1000.0 / ap_ms } else { 0.0 };
                                    let nmrr = if app.config.nplc >= 1.0 { ">= 60 dB" } else { "0 dB" };
                                    ui.label(
                                        RichText::new(format!("Aperture: {:.2} ms (@60 Hz) • Rate: {:.2} Sa/s • NMRR: {}", ap_ms, rate, nmrr))
                                            .size(12.0)
                                            .color(pal.text_muted),
                                    );
                                });
                                ui.end_row();

                                ui.label("3458A Ohms OCOMP:");
                                ui.horizontal(|ui| {
                                    for m in MeterOcompMode::ALL {
                                        ui.selectable_value(
                                            &mut app.config.meter_ocomp_mode,
                                            m,
                                            m.label(),
                                        );
                                    }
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
                                    .on_hover_text(if is_datron {
                                        "Minimum per-command read timeout across VXI-11 / GPIB"
                                    } else {
                                        "Minimum per-command read timeout (post-relay switch steps automatically allow >= 15 s for 5720A *WAI over VXI-11)"
                                    });
                                    ui.label(
                                        RichText::new(if is_datron {
                                            "(unchained single-token R2D2 writes)"
                                        } else {
                                            "(>= 15 s on relay switch)"
                                        })
                                        .size(12.0)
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
                                        .width(185.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut app.config.meter_ref_tier,
                                                Meter3458ARefTier::Opt002,
                                                "3458A Opt 002 (4 ppm/yr)",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.meter_ref_tier,
                                                Meter3458ARefTier::Standard,
                                                "3458A Standard (8 ppm/yr)",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.meter_ref_tier,
                                                Meter3458ARefTier::Hfl,
                                                "3458A HFL (2 ppm/yr)",
                                            );
                                        })
                                        .response
                                        .on_hover_text(
                                            "HP / Agilent / Keysight 3458A stability tier: Standard (8 ppm/yr), Opt 002 (4 ppm/yr), or HFL (2 ppm/yr)",
                                        );
                                    app.config.meter_has_opt002 =
                                        app.config.meter_ref_tier != Meter3458ARefTier::Standard;
                                });
                                ui.end_row();

                                ui.label("5790A Input:");
                                ui.horizontal_wrapped(|ui| {
                                    ui.radio_value(
                                        &mut app.config.meter_5790a_input,
                                        Meter5790AInputChoice::Input1,
                                        "INPUT 1 (Type-N)",
                                    );
                                    ui.radio_value(
                                        &mut app.config.meter_5790a_input,
                                        Meter5790AInputChoice::Input2,
                                        "INPUT 2 (Binding Posts)",
                                    );
                                });
                                ui.end_row();

                                ui.label("5790A Guard:");
                                ui.horizontal_wrapped(|ui| {
                                    ui.radio_value(
                                        &mut app.config.meter_5790a_ext_guard,
                                        false,
                                        "Internal (EXTGUARD OFF)",
                                    );
                                    ui.radio_value(
                                        &mut app.config.meter_5790a_ext_guard,
                                        true,
                                        "External (EXTGUARD ON)",
                                    );
                                });
                                ui.end_row();

                                ui.label("5790A High Res:");
                                ui.horizontal_wrapped(|ui| {
                                    ui.radio_value(
                                        &mut app.config.meter_5790a_hires,
                                        false,
                                        "Disable (HIRES OFF)",
                                    );
                                    ui.radio_value(
                                        &mut app.config.meter_5790a_hires,
                                        true,
                                        "Enable (HIRES ON)",
                                    );
                                });
                                ui.end_row();

                                ui.label("Custom Ref Uncert:");
                                ui.horizontal_wrapped(|ui| {
                                    let mut ovr_on = app.config.custom_ref_uncert_ppm.is_some();
                                    if ui
                                        .checkbox(&mut ovr_on, "Override Reference Unc:")
                                        .changed()
                                    {
                                        app.config.custom_ref_uncert_ppm =
                                            if ovr_on { Some(2.0) } else { None };
                                    }
                                    if let Some(ref mut u_ppm) = app.config.custom_ref_uncert_ppm {
                                        ui.add(
                                            egui::DragValue::new(u_ppm)
                                                .speed(0.05)
                                                .range(0.05..=50_000.0)
                                                .fixed_decimals(2)
                                                .suffix(" ppm"),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("Auto from 3458A / 5790A table")
                                                .size(12.0)
                                                .color(pal.text_muted),
                                        );
                                    }
                                });
                                ui.end_row();

                                ui.label("LAN THP Sensor:");
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(&mut app.config.env_sensor.enabled, "Enable");
                                    ui.add_enabled(
                                        app.config.env_sensor.enabled,
                                        egui::TextEdit::singleline(&mut app.config.env_sensor.host)
                                            .hint_text("host / IP")
                                            .desired_width(118.0),
                                    );
                                    ui.label(":");
                                    ui.add_enabled(
                                        app.config.env_sensor.enabled,
                                        egui::DragValue::new(&mut app.config.env_sensor.port)
                                            .range(1..=65535),
                                    );
                                });
                                ui.end_row();

                                ui.label("Test Lead Harness:");
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("seq_cable_harness")
                                        .selected_text(app.config.cable_harness.label())
                                        .width(225.0)
                                        .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut app.config.cable_harness,
                                                    CableHarnessMode::Pentahose5Wire,
                                                    "5-Wire Combined Harness",
                                                );
                                                ui.selectable_value(
                                                    &mut app.config.cable_harness,
                                                    CableHarnessMode::Hexahose6WireGuard,
                                                    "6-Wire Shielded Harness",
                                                );
                                                ui.selectable_value(
                                                    &mut app.config.cable_harness,
                                                    CableHarnessMode::IndividualLeads,
                                                    "Individual Leads",
                                                );
                                                ui.selectable_value(
                                                    &mut app.config.cable_harness,
                                                    CableHarnessMode::ShieldedServiceManual,
                                                    "Shielded Service Manual",
                                                );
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
                                            CableHarnessMode::IndividualLeads
                                            | CableHarnessMode::ShieldedServiceManual => 1,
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
                                            CableHarnessMode::IndividualLeads
                                            | CableHarnessMode::ShieldedServiceManual => "#overview",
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

                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(
                            RichText::new("Pre-Run Custom SCPI / GPIB Commands")
                                .size(13.0)
                                .strong(),
                        )
                        .id_salt("seq_pre_run_custom_cmds")
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Calibrator pre-run commands (one per line, sent in STBY):")
                                    .size(12.0)
                                    .color(pal.text_secondary),
                            );
                            ui.add(
                                egui::TextEdit::multiline(&mut app.config.pre_run_calibrator_cmds)
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY)
                                    .code_editor()
                                .hint_text(if is_datron {
                                    "e.g. K0=\nL0=\nQ2=\nO0="
                                } else {
                                    "e.g. PHASE 0; EXTSENSE OFF"
                                }),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Reference Meter (3458A) pre-run commands:")
                                    .size(12.0)
                                    .color(pal.text_secondary),
                            );
                            ui.add(
                                egui::TextEdit::multiline(&mut app.config.pre_run_meter_cmds)
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY)
                                    .code_editor()
                                    .hint_text("e.g. AZERO ON; NDIG 8"),
                            );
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

                // 4b. Collapsible Test Point Protocol Table
                ui.add_space(10.0);
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());

                    let d_model = match app.config.calibrator_family {
                        CalibratorFamily::Datron4708 => {
                            cal5700_instruments::datron4708::DatronModel::Datron4708
                        }
                        _ => cal5700_instruments::datron4708::DatronModel::Datron4808,
                    };
                    let d_intv = match app.config.ref_spec_interval {
                        CalInterval::Hours24 => cal5700_core::datron_specs::DatronSpecInterval::Hours24,
                        CalInterval::Days90 => cal5700_core::datron_specs::DatronSpecInterval::Days90,
                        CalInterval::Year1 | CalInterval::Years2 => cal5700_core::datron_specs::DatronSpecInterval::Year1,
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Test Point Protocol:").size(14.5).strong());
                        let prev_prof = app.config.point_profile;
                        for prof in VerificationPointProfile::ALL {
                            ui.selectable_value(
                                &mut app.config.point_profile,
                                prof,
                                prof.label(),
                            );
                        }
                        if app.config.point_profile == VerificationPointProfile::CustomTable
                            && app.config.custom_points.is_empty()
                        {
                            if is_datron {
                                app.config.custom_points =
                                    cal5700_core::protocol::default_editable_points_for_datron(
                                        d_model,
                                        d_intv,
                                        app.config.operation_mode
                                            == OperationMode::ExtendedCalibration
                                            || app.config.use_5790a_for_acv,
                                    );
                            } else {
                                app.config.custom_points =
                                    default_editable_points_for_profile(prev_prof);
                            }
                        }
                    });

                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            if is_datron {
                                if ui.button("Load Datron 4708/4808 -> Custom").clicked() {
                                    app.config.custom_points =
                                        cal5700_core::protocol::default_editable_points_for_datron(
                                            d_model,
                                            d_intv,
                                            app.config.operation_mode
                                                == OperationMode::ExtendedCalibration
                                                || app.config.use_5790a_for_acv,
                                        );
                                    app.config.point_profile =
                                        VerificationPointProfile::CustomTable;
                                }
                            } else {
                                if ui.button("Load Service Manual -> Custom").clicked() {
                                    app.config.custom_points = default_editable_points_for_profile(
                                        VerificationPointProfile::ServiceManual,
                                    );
                                    app.config.point_profile =
                                        VerificationPointProfile::CustomTable;
                                }
                                if ui.button("Load 3458A 10%/50%/100% -> Custom").clicked() {
                                    app.config.custom_points = default_editable_points_for_profile(
                                        VerificationPointProfile::Dmm3458AAligned,
                                    );
                                    app.config.point_profile =
                                        VerificationPointProfile::CustomTable;
                                }
                            }
                            if app.config.point_profile == VerificationPointProfile::CustomTable {
                                if ui.button("+ Add Point").clicked() {
                                    app.config.custom_points.push(EditableTestPoint {
                                        enabled: true,
                                        function: "DCV".to_string(),
                                        range_token: if is_datron {
                                            "R6".to_string()
                                        } else {
                                            "DC11V".to_string()
                                        },
                                        value: 10.0,
                                        unit: "V".to_string(),
                                        freq_hz: 0.0,
                                        custom_ref_uncert_ppm: None,
                                        dmm_range_override: None,
                                        samples_override: None,
                                        reject_override: None,
                                        range_lock_from: None,
                                    });
                                }
                                if ui.button("Enable All").clicked() {
                                    for p in &mut app.config.custom_points {
                                        p.enabled = true;
                                    }
                                }
                                if ui.button("Disable > 100 V").clicked() {
                                    for p in &mut app.config.custom_points {
                                        if p.unit.eq_ignore_ascii_case("V") && p.value.abs() > 100.0
                                        {
                                            p.enabled = false;
                                        }
                                    }
                                }
                            }
                        });
                        ui.add_space(4.0);

                        if app.config.point_profile == VerificationPointProfile::CustomTable {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Protocol CSV:");
                                if app.protocol_csv_path_text.trim().is_empty() {
                                    app.protocol_csv_path_text = cal5700_transport::resolve_app_path(
                                        std::path::Path::new(&app.output_dir_text),
                                    )
                                    .join("protocol_custom.csv")
                                    .display()
                                    .to_string();
                                }
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.protocol_csv_path_text)
                                        .desired_width(280.0),
                                );
                                if ui.button("Export Protocol (.csv)").clicked() {
                                    let path = cal5700_transport::resolve_app_path(
                                        std::path::Path::new(app.protocol_csv_path_text.trim()),
                                    );
                                    if let Some(parent) = path.parent() {
                                        let _ = std::fs::create_dir_all(parent);
                                    }
                                    match cal5700_core::protocol::export_editable_points_csv(
                                        &app.config.custom_points,
                                        &path,
                                    ) {
                                        Ok(p) => {
                                            app.protocol_csv_path_text = p.display().to_string();
                                            app.push_log(
                                                LogLevel::Success,
                                                format!("Exported protocol CSV -> {}", p.display()),
                                            );
                                        }
                                        Err(e) => {
                                            app.push_log(
                                                LogLevel::Error,
                                                format!("Export failed: {e}"),
                                            );
                                        }
                                    }
                                }
                                if ui.button("Import Protocol (.csv)").clicked() {
                                    let path = cal5700_transport::resolve_app_path(
                                        std::path::Path::new(app.protocol_csv_path_text.trim()),
                                    );
                                    match cal5700_core::protocol::import_editable_points_csv(&path) {
                                        Ok(pts) => {
                                            app.config.custom_points = pts;
                                            app.protocol_csv_path_text = path.display().to_string();
                                            app.push_log(
                                                LogLevel::Success,
                                                format!("Imported protocol CSV <- {}", path.display()),
                                            );
                                        }
                                        Err(e) => {
                                            app.push_log(
                                                LogLevel::Error,
                                                format!("Import failed: {e}"),
                                            );
                                        }
                                    }
                                }
                                if ui.button("Open Folder").clicked() {
                                    let path = cal5700_transport::resolve_app_path(
                                        std::path::Path::new(app.protocol_csv_path_text.trim()),
                                    );
                                    Cal5700App::open_path_in_os_file_manager(&path);
                                }
                            });
                            ui.add_space(4.0);
                            let mut remove_idx: Option<usize> = None;
                            let n_rows = app.config.custom_points.len();
                            let table_h = (crate::theme::remaining_viewport_height(ui) - 110.0).max(280.0);
                            TableBuilder::new(ui)
                                .striped(true)
                                .resizable(true)
                                .max_scroll_height(table_h)
                                .column(Column::initial(42.0))
                                .column(Column::initial(76.0))
                                .column(Column::initial(96.0))
                                .column(Column::initial(120.0))
                                .column(Column::initial(64.0))
                                .column(Column::initial(104.0))
                                .column(Column::initial(126.0))
                                .column(Column::initial(80.0))
                                .column(Column::initial(80.0))
                                .column(Column::initial(80.0))
                                .column(Column::remainder())
                                .header(22.0, |mut h| {
                                    for col_lbl in [
                                        "On",
                                        "Func",
                                        "Range",
                                        "Value",
                                        "Unit",
                                        "Freq (Hz)",
                                        "Ref Unc (ppm)",
                                        "DMM Range",
                                        "Samples",
                                        "Reject",
                                        "Action",
                                    ] {
                                        h.col(|ui| {
                                            ui.label(RichText::new(col_lbl).strong());
                                        });
                                    }
                                })
                                .body(|body| {
                                    body.rows(24.0, n_rows, |mut row| {
                                        let i = row.index();
                                        let pt = &mut app.config.custom_points[i];
                                        row.col(|ui| {
                                            ui.checkbox(&mut pt.enabled, "");
                                        });
                                        row.col(|ui| {
                                            egui::ComboBox::from_id_salt(("cust_pt_fn", i))
                                                .selected_text(&pt.function)
                                                .width(72.0)
                                                .show_ui(ui, |ui| {
                                                    for f in ["DCV", "ACV", "OHM", "OHM2W", "DCI", "ACI"] {
                                                        if ui
                                                            .selectable_label(pt.function == f, f)
                                                            .clicked()
                                                        {
                                                            pt.function = f.to_string();
                                                            pt.unit = match f {
                                                                "OHM" | "OHM2W" => "OHM",
                                                                "DCI" | "ACI" => "A",
                                                                _ => "V",
                                                            }
                                                            .to_string();
                                                            if let Some(&(def_tok, _)) =
                                                                custom_range_choices_for(f, is_datron)
                                                                    .first()
                                                            {
                                                                pt.range_token = def_tok.to_string();
                                                            }
                                                        }
                                                    }
                                                });
                                        });
                                        row.col(|ui| {
                                            let cal_fn = match pt.function.to_ascii_uppercase().as_str() {
                                                "ACV" => cal5700_instruments::CalFunction::AcVolts,
                                                "OHM" => cal5700_instruments::CalFunction::Resistance4W,
                                                "OHM2W" => cal5700_instruments::CalFunction::Resistance2W,
                                                "DCI" => cal5700_instruments::CalFunction::DcCurrent,
                                                "ACI" => cal5700_instruments::CalFunction::AcCurrent,
                                                _ => cal5700_instruments::CalFunction::DcVolts,
                                            };
                                            let human_rng = if is_datron {
                                                cal5700_instruments::units::human_datron_range_label(
                                                    cal_fn,
                                                    &pt.range_token,
                                                )
                                            } else {
                                                cal5700_instruments::units::human_calibrator_range_label(
                                                    &pt.range_token,
                                                )
                                            };
                                            let choices =
                                                custom_range_choices_for(&pt.function, is_datron);
                                            egui::ComboBox::from_id_salt(("cust_pt_rng", i))
                                                .selected_text(&human_rng)
                                                .width(92.0)
                                                .show_ui(ui, |ui| {
                                                    for &(tok, lbl) in choices {
                                                        ui.selectable_value(
                                                            &mut pt.range_token,
                                                            tok.to_string(),
                                                            lbl,
                                                        );
                                                    }
                                                })
                                                .response
                                                .on_hover_text(format!(
                                                    "Range: {human_rng} ({})",
                                                    pt.range_token
                                                ));
                                        });
                                        row.col(|ui| {
                                            ui.add(
                                                egui::DragValue::new(&mut pt.value).custom_formatter(|v, _| cal5700_instruments::units::format_trimmed_value(v, 8))
                                                    .speed(0.01)
                                                    .max_decimals(8),
                                            );
                                        });
                                        row.col(|ui| {
                                            ui.monospace(cal5700_instruments::units::display_unit_symbol(&pt.unit));
                                        });
                                        row.col(|ui| {
                                            ui.add(
                                                egui::DragValue::new(&mut pt.freq_hz)
                                                    .speed(10.0)
                                                    .range(0.0..=30_000_000.0),
                                            );
                                        });
                                        row.col(|ui| {
                                            let mut has_u = pt.custom_ref_uncert_ppm.is_some();
                                            ui.horizontal(|ui| {
                                                if ui.checkbox(&mut has_u, "").changed() {
                                                    pt.custom_ref_uncert_ppm =
                                                        if has_u { Some(2.5) } else { None };
                                                }
                                                if let Some(ref mut u) = pt.custom_ref_uncert_ppm {
                                                    ui.add(
                                                        egui::DragValue::new(u)
                                                            .speed(0.1)
                                                            .range(0.05..=50_000.0),
                                                    );
                                                } else {
                                                    ui.weak("Auto");
                                                }
                                            });
                                        });
                                        row.col(|ui| {
                                            let mut has_dmm = pt.dmm_range_override.is_some();
                                            ui.horizontal(|ui| {
                                                if ui.checkbox(&mut has_dmm, "").changed() {
                                                    pt.dmm_range_override = if has_dmm { Some(pt.value) } else { None };
                                                }
                                                if let Some(ref mut r) = pt.dmm_range_override {
                                                    ui.add(egui::DragValue::new(r));
                                                } else {
                                                    ui.weak("default");
                                                }
                                            });
                                        });
                                        row.col(|ui| {
                                            let mut has_s = pt.samples_override.is_some();
                                            ui.horizontal(|ui| {
                                                if ui.checkbox(&mut has_s, "").changed() {
                                                    pt.samples_override = if has_s { Some(app.config.readings_per_point) } else { None };
                                                }
                                                if let Some(ref mut s) = pt.samples_override {
                                                    ui.add(egui::DragValue::new(s));
                                                } else {
                                                    ui.weak("default");
                                                }
                                            });
                                        });
                                        row.col(|ui| {
                                            let mut has_r = pt.reject_override.is_some();
                                            ui.horizontal(|ui| {
                                                if ui.checkbox(&mut has_r, "").changed() {
                                                    pt.reject_override = if has_r { Some(app.config.discard_first_readings) } else { None };
                                                }
                                                if let Some(ref mut r) = pt.reject_override {
                                                    ui.add(egui::DragValue::new(r));
                                                } else {
                                                    ui.weak("default");
                                                }
                                            });
                                        });
                                        row.col(|ui| {
                                            if ui.small_button("Delete").clicked() {
                                                remove_idx = Some(i);
                                            }
                                        });
                                    });
                                });
                            if let Some(idx) = remove_idx {
                                if idx < app.config.custom_points.len() {
                                    app.config.custom_points.remove(idx);
                                }
                            }
                        } else {
                            let preview = if is_datron {
                                cal5700_core::protocol::default_editable_points_for_datron(
                                    d_model,
                                    d_intv,
                                    app.config.operation_mode == OperationMode::ExtendedCalibration
                                        || app.config.use_5790a_for_acv,
                                )
                            } else {
                                default_editable_points_for_profile(app.config.point_profile)
                            };
                            let table_h = (crate::theme::remaining_viewport_height(ui) - 110.0).max(280.0);
                            TableBuilder::new(ui)
                                .striped(true)
                                .resizable(true)
                                .max_scroll_height(table_h)
                                .column(Column::initial(42.0))
                                .column(Column::initial(70.0))
                                .column(Column::initial(96.0))
                                .column(Column::initial(130.0))
                                .column(Column::initial(70.0))
                                .column(Column::remainder())
                                .header(22.0, |mut h| {
                                    for col_lbl in ["#", "Func", "Range", "Nominal", "Unit", "Freq (Hz)"]
                                    {
                                        h.col(|ui| {
                                            ui.label(RichText::new(col_lbl).strong());
                                        });
                                    }
                                })
                                .body(|body| {
                                    body.rows(21.0, preview.len(), |mut row| {
                                        let i = row.index();
                                        let pt = &preview[i];
                                        row.col(|ui| {
                                            ui.label((i + 1).to_string());
                                        });
                                        row.col(|ui| {
                                            ui.monospace(&pt.function);
                                        });
                                        row.col(|ui| {
                                            let cal_fn = match pt.function.to_ascii_uppercase().as_str() {
                                                "ACV" => cal5700_instruments::CalFunction::AcVolts,
                                                "OHM" => cal5700_instruments::CalFunction::Resistance4W,
                                                "DCI" => cal5700_instruments::CalFunction::DcCurrent,
                                                "ACI" => cal5700_instruments::CalFunction::AcCurrent,
                                                _ => cal5700_instruments::CalFunction::DcVolts,
                                            };
                                            let rng_lbl = if is_datron {
                                                cal5700_instruments::units::human_datron_range_label(
                                                    cal_fn,
                                                    &pt.range_token,
                                                )
                                            } else {
                                                cal5700_instruments::units::human_calibrator_range_label(
                                                    &pt.range_token,
                                                )
                                            };
                                            ui.monospace(rng_lbl);
                                        });
                                        row.col(|ui| {
                                            ui.monospace(
                                                cal5700_instruments::units::format_trimmed_value(
                                                    pt.value, 8,
                                                ),
                                            );
                                        });
                                        row.col(|ui| {
                                            ui.monospace(
                                                cal5700_instruments::units::display_unit_symbol(
                                                    &pt.unit,
                                                ),
                                            );
                                        });
                                        row.col(|ui| {
                                            ui.monospace(format!("{:.1}", pt.freq_hz));
                                        });
                                    });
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

                            crate::theme::with_subtle_plot_grid(ui, pal, |ui| {
                        Plot::new("seq_inline_live_plot")
                            .height(145.0)
                            .legend(Legend::default())
                            .allow_scroll(false)
                            .show(ui, |plot_ui| {
                                crate::theme::draw_subtle_grid_marks(plot_ui);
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
                    });
                }
            });
    }
}
