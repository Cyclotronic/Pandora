//! Live GPIB Bus Monitor, Activity/Fault Log & Interactive GPIB Command/Query Console.
//! Displays explicit `Instrument`, `Gateway / Host`, `GPIB / Bus`, and `PAD` columns for every
//! IEEE-488 frame, and provides direct `Write`, `Read`, and `Query` execution across all apps.

use crate::app::{Cal5700App, DriftLabSubView, EndpointFormState, GpibScannerReturnTarget};
use crate::theme::{card_frame, draw_pill, Palette};
use crate::AppFlavor;
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use pandora_core::{EngineCommand, LogLevel, ManualBusOp};
use pandora_transport::{BusDirection, EndpointConfig};
use std::path::PathBuf;

pub struct GpibMonitor;

fn format_elapsed_us(us: u64) -> String {
    if us >= 1_000_000 {
        format!("{:.2} s", us as f64 / 1_000_000.0)
    } else if us >= 1_000 {
        format!("{:.1} ms", us as f64 / 1_000.0)
    } else {
        format!("{us} µs")
    }
}

fn contains_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.len() > hb.len() {
        return false;
    }
    hb.windows(nb.len())
        .any(|w| w.iter().zip(nb).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

#[derive(Clone, Default)]
struct CachedBusTraceFilter {
    key: u64,
    filtered: std::sync::Arc<Vec<usize>>,
    ids: std::sync::Arc<Vec<u64>>,
}

#[derive(Clone, Default)]
struct CachedActivityIds {
    key: u64,
    ids: std::sync::Arc<Vec<u64>>,
}

impl GpibMonitor {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        if let Some(ret_tgt) = app.gpib_scanner_return_target {
            let ret_lbl = match ret_tgt {
                GpibScannerReturnTarget::BenchConnection => "<- Return to Connect the Bench",
                GpibScannerReturnTarget::MetersAndSchedule => "<- Return to Meters & Schedule",
            };
            egui::Frame::NONE
                .fill(pal.accent_soft_bg)
                .stroke(egui::Stroke::new(1.2_f32, pal.accent))
                .corner_radius(egui::CornerRadius::same(7))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let back_btn = egui::Button::new(
                            RichText::new(ret_lbl)
                                .size(13.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.accent)
                        .min_size(egui::vec2(230.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(back_btn).clicked() {
                            app.return_from_gpib_scanner();
                        }
                        ui.label(
                            RichText::new(
                                "1. Verify gateway & click Scan GPIB Bus  ->  2. Click Assign on any found instrument  ->  3. Return to Connect the Bench.",
                            )
                            .size(12.5)
                            .color(pal.text_primary),
                        );
                        if let Some(ref assigned_msg) = app.gpib_scanner_last_assigned {
                            draw_pill(ui, assigned_msg, Color32::WHITE, pal.good);
                        }
                    });
                });
            ui.add_space(6.0);
        }

        // The tabs sit on their own wrapping row: sharing the title's row drew them over it.
        ui.heading(
            RichText::new("I/O Stream Log & Diagnostic Console").color(pal.table_chart_title),
        );
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut app.monitor_subtab,
                0,
                format!(
                    "Live I/O Stream ({})",
                    crate::formatting::format_count_eng(app.bus_events.len())
                ),
            )
            .on_hover_text(format!("{} total I/O stream entries (uncapped)", app.bus_events.len()));
            ui.selectable_value(&mut app.monitor_subtab, 1, "GPIB Bus Scanner".to_string());
            ui.selectable_value(
                &mut app.monitor_subtab,
                2,
                format!(
                    "Activity & Fault Log ({})",
                    crate::formatting::format_count_eng(app.activity_log.len())
                ),
            )
            .on_hover_text(format!("{} total activity/fault log entries (uncapped)", app.activity_log.len()));
            let save_log_btn = egui::Button::new(
                RichText::new("Save Debug Log (.log)")
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(pal.accent);
            if ui
                .add(save_log_btn)
                .on_hover_text(
                    "Exports a complete plain-text diagnostic bundle (.log) with endpoints, instrument state, full Activity Log, and full GPIB Bus Trace",
                )
                .clicked()
            {
                let _ = app.save_diagnostic_log_file();
            }
            let clr_if_btn = egui::Button::new(
                RichText::new("Clear Interfaces")
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(Color32::from_rgb(180, 83, 9));
            if ui
                .add(clr_if_btn)
                .on_hover_text(
                    "Issues IEEE-488 Device/Interface Clear (VXI-11 device_abort + device_clear, Prologix ++ifc + ++clr, or VISA viClear) across ALL currently enabled bench interfaces and parks Fluke 5790A on RANGE 1000",
                )
                .clicked()
            {
                app.sync_config_from_forms();
                let _ = app.channels.cmd_tx.send(EngineCommand::ClearBusInterfaces {
                    config: app.config.clone(),
                    extra_endpoint: None,
                });
            }
        });
        ui.label(
            RichText::new(
                "Inspect every IEEE-488 command/response frame with explicit gateway, bus, and PAD addressing, or issue manual GPIB Write, Read, and Query operations.",
            )
            .size(12.2)
            .color(pal.text_secondary),
        );

        if let Some(ref saved_path) = app.last_saved_debug_log {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                draw_pill(ui, "LOG SAVED", Color32::WHITE, pal.good);
                let full_p = saved_path.display().to_string();
                ui.monospace(&full_p);
                if ui.button("Copy Path").clicked() {
                    ui.ctx().copy_text(full_p.clone());
                }
                if ui.button("Open Folder").clicked() {
                    if let Some(dir) = saved_path.parent() {
                        #[cfg(target_os = "windows")]
                        {
                            let _ = std::process::Command::new("explorer").arg(dir).spawn();
                        }
                        #[cfg(target_os = "linux")]
                        {
                            let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
                        }
                        #[cfg(target_os = "macos")]
                        {
                            let _ = std::process::Command::new("open").arg(dir).spawn();
                        }
                    }
                }
            });
        }

        ui.add_space(8.0);

        let custom_target_open = match app.flavor {
            AppFlavor::Study3458a => app.console_study_slot_idx == usize::MAX,
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                app.console_cal_target_idx == usize::MAX
            }
        };
        let bottom_console_h = if custom_target_open {
            142.0_f32
        } else {
            112.0_f32
        };
        let main_card_h = (ui.available_height() - bottom_console_h - 12.0).max(160.0);

        ui.allocate_ui(egui::vec2(ui.available_width(), main_card_h), |ui| {
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(ui.available_height());

                if app.monitor_subtab == 0 {
                    Self::show_bus_trace(app, ui, pal);
                } else if app.monitor_subtab == 1 {
                    Self::show_bus_scanner(app, ui, pal);
                } else {
                    Self::show_activity_log(app, ui, pal);
                }
            });
        });

        ui.add_space(10.0);
        Self::show_query_console_card(app, ui, pal);
    }

    fn resolve_study_console_target(app: &Cal5700App) -> (EndpointConfig, String) {
        if app.console_study_slot_idx < app.cal72_slots.len() {
            let slot = &app.cal72_slots[app.console_study_slot_idx];
            (slot.ep_form.to_endpoint(), slot.label.clone())
        } else {
            (
                app.console_custom_ep.to_endpoint(),
                "Custom 3458A Target".to_string(),
            )
        }
    }

    fn resolve_cal_console_target(app: &Cal5700App) -> (EndpointConfig, String, bool) {
        let cal_name = if app.is_datron_active() {
            "Datron 4708/4808"
        } else {
            "Fluke 5700/5720A"
        };
        match app.console_cal_target_idx {
            0 => (app.cal_ep_form.to_endpoint(), cal_name.to_string(), false),
            1 => (
                app.meter_ep_form.to_endpoint(),
                app.config.primary_dmm.label().to_string(),
                app.config.primary_dmm == pandora_core::PrimaryReferenceDmm::Hp3458A,
            ),
            2 => (
                app.meter_5790a_form.to_endpoint(),
                "Fluke 5790A".to_string(),
                false,
            ),
            3 => (
                app.mil6010b_ep_form.to_endpoint(),
                "MIL 6010B (DCC Bridge)".to_string(),
                false,
            ),
            usize::MAX => {
                let ep = app.console_custom_ep.to_endpoint();
                let is_3458 = ep.bus_summary().to_ascii_lowercase().contains("3458");
                (ep, "Custom GPIB Target".to_string(), is_3458)
            }
            idx => {
                if let Some(hit) = app.gpib_scan_hits.get(idx.saturating_sub(4)) {
                    let is_3458 = matches!(hit.kind, pandora_instruments::GpibScannedKind::Hp3458A);
                    (
                        hit.endpoint.clone(),
                        format!("PAD {} ({})", hit.pad, hit.id_string),
                        is_3458,
                    )
                } else {
                    (app.cal_ep_form.to_endpoint(), cal_name.to_string(), false)
                }
            }
        }
    }

    fn dispatch_console_op(app: &mut Cal5700App, op: ManualBusOp) {
        if app.phase_status.3 || app.service_op_progress.is_some() {
            app.console_last_reply = Some(Ok("Queued for next available bus slot...".to_string()));
        }
        match app.flavor {
            AppFlavor::Study3458a => {
                let (endpoint, label) = Self::resolve_study_console_target(app);
                let _ = app.channels.cmd_tx.send(EngineCommand::ManualBusCommand {
                    endpoint,
                    label,
                    is_3458a: true,
                    op,
                    payload: app.console_query.clone(),
                    allow_hv_above_100v: false,
                });
            }
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                app.sync_config_from_forms();
                let (endpoint, label, is_3458a) = Self::resolve_cal_console_target(app);
                let _ = app.channels.cmd_tx.send(EngineCommand::ManualBusCommand {
                    endpoint,
                    label,
                    is_3458a,
                    op,
                    payload: app.console_query.clone(),
                    allow_hv_above_100v: app.config.allow_hv_above_100v,
                });
            }
        }
    }

    fn show_query_console_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("GPIB Command & Query Console").strong());
                ui.label(
                    RichText::new("(Ungated Debug I/O)")
                        .size(11.5)
                        .color(pal.weak),
                )
                .on_hover_text(
                    "Ungated manual I/O debug toolkit: sends whatever you type verbatim without automated safety, HV, or SI-prefix gates. Automated runs remain strictly gated.",
                );

                ui.label(RichText::new("Quick Presets:").size(12.3).color(pal.text_muted));
                let is_3458a_mode = app.flavor == AppFlavor::Study3458a
                    || (app.flavor != AppFlavor::Study3458a
                        && Self::resolve_cal_console_target(app).2);
                let is_5790a_mode =
                    app.flavor != AppFlavor::Study3458a && app.console_cal_target_idx == 2;
                let is_mil6010b_mode =
                    app.flavor != AppFlavor::Study3458a && app.console_cal_target_idx == 3;
                let is_primary_dmm_target =
                    app.flavor != AppFlavor::Study3458a && app.console_cal_target_idx == 1;
                let scanned_hit_kind = if app.flavor != AppFlavor::Study3458a
                    && app.console_cal_target_idx >= 4
                    && app.console_cal_target_idx != usize::MAX
                {
                    app.gpib_scan_hits
                        .get(app.console_cal_target_idx - 4)
                        .map(|h| h.kind.clone())
                } else {
                    None
                };

                // Generic presets always available
                let generic_presets: &[(&str, &str, ManualBusOp)] = &[
                    ("*IDN?", "*IDN?", ManualBusOp::Query),
                    ("ID?", "ID?", ManualBusOp::Query),
                    ("*TST?", "*TST?", ManualBusOp::Query),
                ];

                // Instrument-specific presets only when recognized
                let inst_presets: &[(&str, &str, ManualBusOp)] = if is_3458a_mode
                    || matches!(
                        scanned_hit_kind,
                        Some(pandora_instruments::GpibScannedKind::Hp3458A)
                    ) {
                    &[
                        ("REV?", "REV?", ManualBusOp::Query),
                        ("TEMP?", "TEMP?", ManualBusOp::Query),
                        ("CAL? 72", "CAL? 72", ManualBusOp::Query),
                        ("CAL? 2,1", "CAL? 2,1", ManualBusOp::Query),
                        ("CAL? 1,1", "CAL? 1,1", ManualBusOp::Query),
                        ("CALNUM?", "CALNUM?", ManualBusOp::Query),
                        ("ERRSTR?", "ERRSTR?", ManualBusOp::Query),
                    ]
                } else if is_mil6010b_mode {
                    &[
                        ("Q (Status)", "Q", ManualBusOp::Query),
                        ("S (Standby)", "S", ManualBusOp::Write),
                        ("R (Remote)", "R", ManualBusOp::Write),
                        ("L (Local)", "L", ManualBusOp::Write),
                        ("M10", "M10", ManualBusOp::Write),
                    ]
                } else if is_5790a_mode
                    || matches!(
                        scanned_hit_kind,
                        Some(pandora_instruments::GpibScannedKind::Fluke5790A)
                    )
                {
                    &[
                        ("RANGE?", "RANGE?", ManualBusOp::Query),
                        ("INPUT?", "INPUT?", ManualBusOp::Query),
                        ("VAL?", "VAL?", ManualBusOp::Query),
                        ("UNCERT?", "UNCERT?", ManualBusOp::Query),
                        ("HIRES?", "HIRES?", ManualBusOp::Query),
                        ("FAULT?", "FAULT?", ManualBusOp::Query),
                        ("RANGE 1000", "RANGE 1000", ManualBusOp::Write),
                    ]
                } else if is_primary_dmm_target
                    || matches!(
                        scanned_hit_kind,
                        Some(
                            pandora_instruments::GpibScannedKind::Datron1271
                                | pandora_instruments::GpibScannedKind::Datron1281
                                | pandora_instruments::GpibScannedKind::Datron4950
                                | pandora_instruments::GpibScannedKind::Fluke8508a
                                | pandora_instruments::GpibScannedKind::Keithley2001
                                | pandora_instruments::GpibScannedKind::Keithley2002
                                | pandora_instruments::GpibScannedKind::Hp34420a
                                | pandora_instruments::GpibScannedKind::Keithley2182
                                | pandora_instruments::GpibScannedKind::SiglentSdm3065x
                        )
                    )
                {
                    let is_datron_dmm = matches!(
                        scanned_hit_kind,
                        Some(
                            pandora_instruments::GpibScannedKind::Datron1271
                                | pandora_instruments::GpibScannedKind::Datron1281
                                | pandora_instruments::GpibScannedKind::Datron4950
                                | pandora_instruments::GpibScannedKind::Fluke8508a
                        )
                    ) || (is_primary_dmm_target
                        && matches!(
                            app.config.primary_dmm,
                            pandora_core::PrimaryReferenceDmm::Datron1271
                                | pandora_core::PrimaryReferenceDmm::Datron1281
                                | pandora_core::PrimaryReferenceDmm::Datron4950
                                | pandora_core::PrimaryReferenceDmm::Fluke8508a
                        ));
                    if is_datron_dmm {
                        &[
                            ("CNFTST?", "CNFTST?", ManualBusOp::Query),
                            ("ERR?", "ERR?", ManualBusOp::Query),
                            ("X?", "X?", ManualBusOp::Query),
                            ("CAL_INFO?", "CAL_INFO?", ManualBusOp::Query),
                        ]
                    } else {
                        &[
                            (":SYST:ERR?", ":SYST:ERR?", ManualBusOp::Query),
                            ("READ?", "READ?", ManualBusOp::Query),
                            ("FETCH?", "FETCH?", ManualBusOp::Query),
                            ("*OPC?", "*OPC?", ManualBusOp::Query),
                        ]
                    }
                } else if matches!(
                    scanned_hit_kind,
                    Some(pandora_instruments::GpibScannedKind::Datron4708Or4808)
                ) || (app.console_cal_target_idx == 0 && app.is_datron_active())
                {
                    &[
                        ("V3= (FW ID)", "V3=", ManualBusOp::Query),
                        ("V2= (Status)", "V2=", ManualBusOp::Query),
                        ("V0= (Output)", "V0=", ManualBusOp::Query),
                        ("V1= (Freq)", "V1=", ManualBusOp::Query),
                        ("P1= (90d Spec)", "P1=", ManualBusOp::Query),
                        ("X8= (Stamp)", "X8=", ManualBusOp::Query),
                        ("O0= (Stby)", "O0=", ManualBusOp::Write),
                        ("Q2= (Term)", "Q2=", ManualBusOp::Write),
                    ]
                } else if matches!(
                    scanned_hit_kind,
                    Some(pandora_instruments::GpibScannedKind::Fluke57xx)
                ) || (app.console_cal_target_idx == 0 && !app.is_datron_active())
                {
                    &[
                        ("ISR?", "ISR?", ManualBusOp::Query),
                        ("OUT?", "OUT?", ManualBusOp::Query),
                        ("RANGE?", "RANGE?", ManualBusOp::Query),
                        ("UNCERT?", "UNCERT?", ManualBusOp::Query),
                        ("FAULT?", "FAULT?", ManualBusOp::Query),
                        ("STBY", "STBY", ManualBusOp::Write),
                    ]
                } else {
                    // Unidentified or custom unrecognized target: generic presets only.
                    &[]
                };
                for &(lbl, cmd, op) in generic_presets.iter().chain(inst_presets.iter()) {
                    if ui.button(lbl).clicked() {
                        app.console_query = cmd.to_string();
                        Self::dispatch_console_op(app, op);
                    }
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                match app.flavor {
                    AppFlavor::Study3458a => {
                        if app.console_study_slot_idx != usize::MAX
                            && app.console_study_slot_idx >= app.cal72_slots.len()
                        {
                            app.console_study_slot_idx = 0;
                        }
                        let sel_txt = if app.console_study_slot_idx < app.cal72_slots.len() {
                            let s = &app.cal72_slots[app.console_study_slot_idx];
                            format!(
                                "{}: {}  [{}]",
                                app.console_study_slot_idx + 1,
                                s.label,
                                s.ep_form.to_endpoint().bus_summary()
                            )
                        } else {
                            format!(
                                "Custom 3458A  [{}]",
                                app.console_custom_ep.to_endpoint().bus_summary()
                            )
                        };
                        crate::theme::combo_box("gpib_q_study_tgt")
                            .selected_text(sel_txt)
                            .width(340.0)
                            .show_ui(ui, |ui| {
                                for (i, s) in app.cal72_slots.iter().enumerate() {
                                    let opt_lbl = format!(
                                        "{}. {}  —  {}",
                                        i + 1,
                                        s.label,
                                        s.ep_form.to_endpoint().bus_summary()
                                    );
                                    ui.selectable_value(
                                        &mut app.console_study_slot_idx,
                                        i,
                                        opt_lbl,
                                    );
                                }
                                ui.separator();
                                ui.selectable_value(
                                    &mut app.console_study_slot_idx,
                                    usize::MAX,
                                    "Custom Gateway / GPIB / PAD...",
                                );
                            });

                        if app.console_study_slot_idx < app.cal72_slots.len()
                            && ui
                                .button("Edit Addresses")
                                .on_hover_text("Open 'Meters & Schedule' to edit slot gateways and PADs")
                                .clicked()
                        {
                            app.drift_subview = DriftLabSubView::SetupAndSchedule;
                        }
                    }
                    AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                        let cal_bus = app.cal_ep_form.to_endpoint().bus_summary();
                        let mtr_bus = app.meter_ep_form.to_endpoint().bus_summary();
                        let m90_bus = app.meter_5790a_form.to_endpoint().bus_summary();
                        let dcc_bus = app.mil6010b_ep_form.to_endpoint().bus_summary();
                        let cal_name = if app.is_datron_active() {
                            "Datron 4708/4808"
                        } else {
                            "Fluke 5700/5720A"
                        };
                        let (sel_ep, sel_lbl, _) = Self::resolve_cal_console_target(app);
                        let cur_lbl = format!("{sel_lbl}  [{}]", sel_ep.bus_summary());
                        crate::theme::combo_box("gpib_q_tgt")
                            .selected_text(cur_lbl)
                            .width(335.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_value(
                                        &mut app.console_cal_target_idx,
                                        0,
                                        format!("{cal_name}  —  {cal_bus}"),
                                    )
                                    .clicked()
                                {
                                    app.console_target_is_meter = false;
                                }
                                if ui
                                    .selectable_value(
                                        &mut app.console_cal_target_idx,
                                        1,
                                        format!("DMM / Detector  —  {mtr_bus}"),
                                    )
                                    .clicked()
                                {
                                    app.console_target_is_meter = true;
                                }
                                if ui
                                    .selectable_value(
                                        &mut app.console_cal_target_idx,
                                        2,
                                        format!("Fluke 5790A (AC Std)  —  {m90_bus}"),
                                    )
                                    .clicked()
                                {
                                    app.console_target_is_meter = false;
                                }
                                if app.config.has_dcc_bridge()
                                    && ui
                                        .selectable_value(
                                            &mut app.console_cal_target_idx,
                                            3,
                                            format!("MIL 6010B (DCC Bridge)  —  {dcc_bus}"),
                                        )
                                        .clicked()
                                {
                                    app.console_target_is_meter = false;
                                }
                                if !app.gpib_scan_hits.is_empty() {
                                    ui.separator();
                                    for (hi, hit) in app.gpib_scan_hits.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut app.console_cal_target_idx,
                                            4 + hi,
                                            format!(
                                                "Scanned PAD {} — {} [{}]",
                                                hit.pad,
                                                hit.id_string,
                                                hit.endpoint.bus_summary()
                                            ),
                                        );
                                    }
                                }
                                ui.separator();
                                ui.selectable_value(
                                    &mut app.console_cal_target_idx,
                                    usize::MAX,
                                    "Custom Gateway / GPIB / PAD...",
                                );
                            });
                    }
                }

                let resp = ui.add(
                    egui::TextEdit::singleline(&mut app.console_query)
                        .hint_text("Enter GPIB command or query, e.g. ID?, V3=, O0=, OUT 10 V")
                        .desired_width(220.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui
                    .add(egui::Button::new(RichText::new("Write").strong()))
                    .on_hover_text("Send command without reading a response (e.g. O0=, STBY, TARM HOLD); queued for next bus slot if a run is active")
                    .clicked()
                {
                    Self::dispatch_console_op(app, ManualBusOp::Write);
                }
                if ui
                    .add(egui::Button::new(RichText::new("Read").strong()))
                    .on_hover_text("Read pending reply bytes to EOI from the selected instrument; queued for next bus slot if a run is active")
                    .clicked()
                {
                    Self::dispatch_console_op(app, ManualBusOp::Read);
                }
                let send_btn =
                    egui::Button::new(RichText::new("Send Query").strong().color(Color32::WHITE))
                        .fill(pal.accent);
                if ui
                    .add(send_btn)
                    .on_hover_text("Write command and read reply to EOI; queued for next bus slot if a run is active")
                    .clicked()
                    || enter
                {
                    Self::dispatch_console_op(app, ManualBusOp::Query);
                }
                if ui
                    .add(egui::Button::new(RichText::new("Serial Poll").strong()))
                    .on_hover_text("Perform an IEEE-488 Serial Poll (SPOLL / Read Status Byte STB) on the selected instrument")
                    .clicked()
                {
                    Self::dispatch_console_op(app, ManualBusOp::SerialPoll);
                }

                match &app.console_last_reply {
                    Some(Ok(r)) => {
                        ui.label(
                            RichText::new(format!("Result:  {r}"))
                                .monospace()
                                .strong()
                                .color(pal.good),
                        );
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("Error: {e}")).color(pal.bad));
                    }
                    None => {
                        ui.label(
                            RichText::new(
                                "Manual Write, Read, and Query frames are sent directly (unfiltered) and logged in Live I/O Stream.",
                            )
                            .size(12.0)
                            .color(pal.text_muted),
                        );
                    }
                }
            });

            let show_custom_bar = match app.flavor {
                AppFlavor::Study3458a => app.console_study_slot_idx == usize::MAX,
                AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    app.console_cal_target_idx == usize::MAX
                }
            };
            if show_custom_bar {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Custom Endpoint:").strong().size(12.2));
                    let b_names = [
                        "VISA",
                        "Prologix TCP",
                        "Prologix USB",
                        "VXI-11 LAN",
                        "Simulated",
                    ];
                    let cur_b = app.console_custom_ep.backend_idx.min(4);
                    crate::theme::combo_box("gpib_custom_bk")
                        .selected_text(b_names[cur_b])
                        .width(115.0)
                        .show_ui(ui, |ui| {
                            for (bi, b_lbl) in b_names.iter().enumerate() {
                                ui.selectable_value(
                                    &mut app.console_custom_ep.backend_idx,
                                    bi,
                                    *b_lbl,
                                );
                            }
                        });
                    match app.console_custom_ep.backend_idx {
                        0 => {
                            ui.label("Resource:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.console_custom_ep.visa_resource)
                                    .hint_text("GPIB0::22::INSTR")
                                    .desired_width(170.0),
                            );
                        }
                        1 => {
                            ui.label("Gateway:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.console_custom_ep.prologix_host)
                                    .desired_width(120.0),
                            );
                            ui.label("Port:");
                            ui.add(
                                egui::DragValue::new(&mut app.console_custom_ep.prologix_port)
                                    .range(1..=65535),
                            );
                            ui.label("PAD:");
                            ui.add(
                                egui::DragValue::new(&mut app.console_custom_ep.prologix_pad)
                                    .range(0..=30),
                            );
                        }
                        2 => {
                            ui.label("Serial:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.console_custom_ep.usb_port_name)
                                    .desired_width(88.0),
                            );
                            ui.label("PAD:");
                            ui.add(
                                egui::DragValue::new(&mut app.console_custom_ep.usb_pad)
                                    .range(0..=30),
                            );
                        }
                        3 => {
                            ui.label("VXI-11 Host:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.console_custom_ep.vxi11_host)
                                    .hint_text("192.0.2.10")
                                    .desired_width(120.0),
                            );
                            ui.label("GPIB Bus:");
                            ui.add(
                                egui::TextEdit::singleline(
                                    &mut app.console_custom_ep.vxi11_interface,
                                )
                                .hint_text("gpib0")
                                .desired_width(64.0),
                            );
                            ui.label("PAD:");
                            ui.add(
                                egui::DragValue::new(&mut app.console_custom_ep.vxi11_pad)
                                    .range(0..=30),
                            );
                        }
                        _ => {
                            ui.label("Sim Profile:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.console_custom_ep.sim_profile)
                                    .desired_width(120.0),
                            );
                            ui.label("PAD:");
                            ui.add(
                                egui::DragValue::new(&mut app.console_custom_ep.sim_pad)
                                    .range(0..=30),
                            );
                        }
                    }
                });
            }
        });
    }

    fn show_bus_trace(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let lock_seq_id = egui::Id::new("gpib_bus_trace_scroll_lock_max_seq");
        let reset_scroll_id = egui::Id::new("gpib_bus_trace_reset_scroll");
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut app.gpib_paused, "Pause Capture");
            if ui.button("Clear Trace").clicked() {
                app.bus_events.clear();
                ui.ctx().data_mut(|d| {
                    d.remove::<u64>(lock_seq_id);
                    d.insert_temp(reset_scroll_id, true);
                });
            }

            ui.separator();
            if ui
                .button("Save Debug Capture Bundle (.diag.json + .log)")
                .clicked()
            {
                let _ = app.capture_full_debug_bundle();
            }

            ui.separator();
            let recording = pandora_transport::BusMonitor::active_session_recording();
            if let Some((_path, frames, _start_t)) = recording {
                if ui
                    .button(
                        RichText::new(format!(
                            "⏺ Stop Session Recording (.jsonl) - {frames} frames"
                        ))
                        .color(Color32::WHITE),
                    )
                    .clicked()
                {
                    if let Some((p, _)) = pandora_transport::BusMonitor::stop_session_recording() {
                        app.replay_file_path_text = p.display().to_string();
                        app.push_log(
                            LogLevel::Success,
                            format!("Session recording saved to {}", p.display()),
                        );
                    }
                }
            } else if ui.button("⏺ Start Session Recording (.jsonl)").clicked() {
                let ts_slug = chrono::Utc::now().format("%Y%m%d_%H%M%SZ");
                let file_name = format!("{}_session_{}.jsonl", app.flavor.bin_name(), ts_slug);
                let p = pandora_transport::resolve_app_path(std::path::Path::new("diagnostics"))
                    .join(file_name);
                pandora_transport::BusMonitor::start_session_recording(p.clone());
                app.push_log(
                    LogLevel::Info,
                    format!("Started session recording to {}", p.display()),
                );
            }

            ui.separator();
            ui.label("Replay (.jsonl / .diag.json):");
            if app.replay_file_path_text.trim().is_empty() {
                // This session's flight log (one file per session lives in the same folder).
                app.replay_file_path_text = pandora_transport::BusMonitor::global_flight_log_path()
                    .unwrap_or_else(|| {
                        pandora_transport::resolve_app_path(std::path::Path::new("diagnostics"))
                    })
                    .display()
                    .to_string();
            }
            ui.add(egui::TextEdit::singleline(&mut app.replay_file_path_text).desired_width(210.0));
            if ui.button("Load Replay").clicked() {
                let path = pandora_transport::resolve_app_path(std::path::Path::new(
                    app.replay_file_path_text.trim(),
                ));
                match pandora_transport::BusMonitor::load_recorded_events(&path) {
                    Ok(events) => {
                        app.gpib_paused = true;
                        app.bus_events.clear();
                        ui.ctx().data_mut(|d| {
                            d.remove::<u64>(lock_seq_id);
                            d.insert_temp(reset_scroll_id, true);
                        });
                        for ev in events.into_iter().rev() {
                            app.bus_events.push_back(ev);
                        }
                        app.push_log(
                            LogLevel::Success,
                            format!(
                                "Loaded {} frames from {}",
                                app.bus_events.len(),
                                path.display()
                            ),
                        );
                    }
                    Err(e) => {
                        app.push_log(LogLevel::Error, format!("Failed to load recording: {e}"));
                    }
                }
            }
            if app.gpib_paused && ui.button("Resume Live").clicked() {
                app.gpib_paused = false;
            }

            ui.separator();
            match app.flavor {
                AppFlavor::Study3458a => {
                    let cur_flt_lbl = if app.gpib_target_filter == 0 {
                        "Instrument: All Units".to_string()
                    } else if let Some(s) = app.cal72_slots.get(app.gpib_target_filter - 1) {
                        format!("Unit: {}", s.label)
                    } else {
                        app.gpib_target_filter = 0;
                        "Instrument: All Units".to_string()
                    };
                    crate::theme::combo_box("gpib_tgt_flt_study")
                        .selected_text(cur_flt_lbl)
                        .width(195.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut app.gpib_target_filter,
                                0,
                                "Instrument: All Units",
                            );
                            for (i, s) in app.cal72_slots.iter().enumerate() {
                                ui.selectable_value(
                                    &mut app.gpib_target_filter,
                                    i + 1,
                                    format!(
                                        "{} ({})",
                                        s.label,
                                        s.ep_form.to_endpoint().bus_summary()
                                    ),
                                );
                            }
                        });
                }
                AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    crate::theme::combo_box("gpib_tgt_flt")
                        .selected_text(match app.gpib_target_filter {
                            1 => "Instrument: Calibrator",
                            2 => "Instrument: DMM / Detector",
                            3 => "Instrument: MIL 6010B (DCC)",
                            _ => "Instrument: All",
                        })
                        .width(195.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut app.gpib_target_filter, 0, "Instrument: All");
                            ui.selectable_value(
                                &mut app.gpib_target_filter,
                                1,
                                "Instrument: Calibrator",
                            );
                            ui.selectable_value(
                                &mut app.gpib_target_filter,
                                2,
                                "Instrument: DMM / Detector",
                            );
                            ui.selectable_value(
                                &mut app.gpib_target_filter,
                                3,
                                "Instrument: MIL 6010B (DCC)",
                            );
                        });
                }
            }

            crate::theme::combo_box("gpib_dir_flt")
                .selected_text(match app.gpib_dir_filter {
                    1 => "Direction: TX Only",
                    2 => "Direction: RX Only",
                    3 => "Direction: Errors / Blocked",
                    _ => "Direction: All",
                })
                .width(175.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut app.gpib_dir_filter, 0, "Direction: All");
                    ui.selectable_value(&mut app.gpib_dir_filter, 1, "Direction: TX Only");
                    ui.selectable_value(&mut app.gpib_dir_filter, 2, "Direction: RX Only");
                    ui.selectable_value(&mut app.gpib_dir_filter, 3, "Direction: Errors / Blocked");
                });

            ui.add(
                egui::TextEdit::singleline(&mut app.gpib_search)
                    .hint_text("Filter host / PAD / payload...")
                    .desired_width(165.0),
            );

            ui.separator();
            if ui
                .checkbox(&mut app.journal_enabled, "Record .jsonl:")
                .changed()
            {
                let path = app
                    .journal_enabled
                    .then(|| PathBuf::from(app.journal_path.trim()));
                let _ = app
                    .channels
                    .cmd_tx
                    .send(EngineCommand::SetJournalPath { path });
            }
            ui.add(egui::TextEdit::singleline(&mut app.journal_path).desired_width(165.0));
        });

        ui.add_space(6.0);

        let needle = app.gpib_search.trim().to_ascii_lowercase();
        let slot_filter_lbl = if app.flavor == AppFlavor::Study3458a && app.gpib_target_filter > 0 {
            app.cal72_slots
                .get(app.gpib_target_filter - 1)
                .map(|s| s.label.to_ascii_lowercase())
        } else {
            None
        };

        let mut locked_max_seq: Option<u64> = ui.ctx().data(|d| d.get_temp(lock_seq_id));
        if app.bus_events.is_empty() {
            locked_max_seq = None;
            ui.ctx().data_mut(|d| d.remove::<u64>(lock_seq_id));
        }
        let pending_new_cnt: usize = locked_max_seq.map_or(0, |max_s| {
            app.bus_events
                .iter()
                .take_while(|ev| ev.seq > max_s)
                .count()
        });
        if locked_max_seq.is_some() {
            ui.horizontal_wrapped(|ui| {
                draw_pill(
                    ui,
                    &format!("SCROLL LOCKED (+{pending_new_cnt} new)"),
                    Color32::WHITE,
                    pal.weak,
                );
                if ui
                    .button("Jump to Latest (Resume Autoscroll)")
                    .clicked()
                {
                    locked_max_seq = None;
                    ui.ctx().data_mut(|d| {
                        d.remove::<u64>(lock_seq_id);
                        d.insert_temp(reset_scroll_id, true);
                    });
                }
                ui.label(
                    RichText::new(
                        "View is frozen at your scroll position while live capture continues in background. Scroll to top or click Clear Trace to resume live autoscroll.",
                    )
                    .size(11.5)
                    .color(pal.text_secondary),
                );
            });
            ui.add_space(4.0);
        }

        let is_filtered = !needle.is_empty()
            || app.gpib_target_filter != 0
            || app.gpib_dir_filter != 0
            || locked_max_seq.is_some();

        let filter_cache_key = egui::Id::new((
            app.bus_events.len(),
            app.bus_events.front().map(|e| e.seq),
            app.bus_events.back().map(|e| e.seq),
            app.flavor as u8,
            app.gpib_target_filter,
            app.gpib_dir_filter,
            locked_max_seq,
            &needle,
            &slot_filter_lbl,
        ))
        .value();
        let cache_id = egui::Id::new("gpib_bus_trace_filter_cache");
        let cached = ui
            .ctx()
            .data_mut(|d| d.get_temp::<CachedBusTraceFilter>(cache_id))
            .filter(|c| c.key == filter_cache_key);

        let (filtered, ids_arc) = if let Some(hit) = cached {
            (hit.filtered, hit.ids)
        } else {
            let filt_vec: Vec<usize> = if is_filtered {
                app.bus_events
                    .iter()
                    .enumerate()
                    .filter(|(_, ev)| {
                        let (inst_lbl, gw_lbl, bus_lbl, pad_lbl) = ev.display_address_columns();
                        let tgt_ok = match app.flavor {
                            AppFlavor::Study3458a => match &slot_filter_lbl {
                                Some(want) => contains_ascii_case_insensitive(&inst_lbl, want),
                                None => true,
                            },
                            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                                match app.gpib_target_filter {
                                    1 => {
                                        contains_ascii_case_insensitive(&inst_lbl, "5700")
                                            || contains_ascii_case_insensitive(&inst_lbl, "5720")
                                            || contains_ascii_case_insensitive(&inst_lbl, "5730")
                                            || contains_ascii_case_insensitive(&inst_lbl, "4708")
                                            || contains_ascii_case_insensitive(&inst_lbl, "4808")
                                            || contains_ascii_case_insensitive(&inst_lbl, "datron")
                                            || contains_ascii_case_insensitive(&inst_lbl, "cal")
                                    }
                                    2 => {
                                        contains_ascii_case_insensitive(&inst_lbl, "3458")
                                            || contains_ascii_case_insensitive(&inst_lbl, "meter")
                                            || contains_ascii_case_insensitive(&inst_lbl, "dmm")
                                            || contains_ascii_case_insensitive(
                                                &inst_lbl, "detector",
                                            )
                                            || contains_ascii_case_insensitive(&inst_lbl, "1281")
                                            || contains_ascii_case_insensitive(&inst_lbl, "1271")
                                            || contains_ascii_case_insensitive(&inst_lbl, "4950")
                                            || contains_ascii_case_insensitive(&inst_lbl, "8508")
                                            || contains_ascii_case_insensitive(&inst_lbl, "2002")
                                            || contains_ascii_case_insensitive(&inst_lbl, "2001")
                                            || contains_ascii_case_insensitive(&inst_lbl, "2182")
                                            || contains_ascii_case_insensitive(&inst_lbl, "182")
                                            || contains_ascii_case_insensitive(&inst_lbl, "34420")
                                            || contains_ascii_case_insensitive(&inst_lbl, "5790")
                                            || contains_ascii_case_insensitive(&inst_lbl, "sdm")
                                    }
                                    3 => {
                                        contains_ascii_case_insensitive(&inst_lbl, "6010")
                                            || contains_ascii_case_insensitive(&inst_lbl, "dcc")
                                            || contains_ascii_case_insensitive(&inst_lbl, "bridge")
                                    }
                                    _ => true,
                                }
                            }
                        };
                        let dir_ok = match app.gpib_dir_filter {
                            1 => ev.direction == BusDirection::Tx,
                            2 => ev.direction == BusDirection::Rx,
                            3 => matches!(
                                ev.direction,
                                BusDirection::GateRefused | BusDirection::Error
                            ),
                            _ => true,
                        };
                        let txt_ok = needle.is_empty()
                            || contains_ascii_case_insensitive(&ev.payload, &needle)
                            || contains_ascii_case_insensitive(&ev.target, &needle)
                            || contains_ascii_case_insensitive(&inst_lbl, &needle)
                            || contains_ascii_case_insensitive(&gw_lbl, &needle)
                            || contains_ascii_case_insensitive(&bus_lbl, &needle)
                            || contains_ascii_case_insensitive(&pad_lbl, &needle);
                        let seq_ok = locked_max_seq.map_or(true, |max_s| ev.seq <= max_s);
                        seq_ok && tgt_ok && dir_ok && txt_ok
                    })
                    .map(|(i, _)| i)
                    .collect()
            } else {
                (0..app.bus_events.len()).collect()
            };
            let ids_vec: Vec<u64> = filt_vec.iter().map(|&i| app.bus_events[i].seq).collect();
            let f_arc = std::sync::Arc::new(filt_vec);
            let i_arc = std::sync::Arc::new(ids_vec);
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    cache_id,
                    CachedBusTraceFilter {
                        key: filter_cache_key,
                        filtered: std::sync::Arc::clone(&f_arc),
                        ids: std::sync::Arc::clone(&i_arc),
                    },
                );
            });
            (f_arc, i_arc)
        };
        const HEADERS: &[&str] = &[
            "Seq #",
            "Timestamp",
            "Instrument",
            "Gateway / Host",
            "Interface / Bus",
            "PAD",
            "Direction",
            "Duration",
            "ASCII / SCPI / HPL Payload",
        ];

        let mut grid = crate::grid::Grid::new_shared(
            ui,
            "gpib_bus_trace",
            HEADERS,
            std::sync::Arc::clone(&ids_arc),
            |r, c| {
                if let Some(&idx) = filtered.get(r) {
                    if let Some(ev) = app.bus_events.get(idx) {
                        Self::format_bus_event_cell(ev, c)
                    } else {
                        crate::grid::Cell::empty("")
                    }
                } else {
                    crate::grid::Cell::empty("")
                }
            },
        );

        grid.toolbar(ui);

        let did_reset_scroll = ui.ctx().data_mut(|d| {
            let v = d.get_temp::<bool>(reset_scroll_id).unwrap_or(false);
            if v {
                d.remove::<bool>(reset_scroll_id);
            }
            v
        });

        let scroll_out = crate::theme::show_bidirectional_table(
            ui,
            "gpib_bus_trace_hscroll",
            42.0,
            80.0,
            None,
            |ui, trace_tbl_h| {
                let mut table = TableBuilder::new(ui)
                    .id_salt("gpib_bus_trace_tbl")
                    .striped(true)
                    .resizable(true)
                    .min_scrolled_height(80.0)
                    .max_scroll_height(trace_tbl_h)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center));

                if did_reset_scroll {
                    table = table.vertical_scroll_offset(0.0);
                } else if let Some(target) = grid.scroll_target() {
                    table = table.scroll_to_row(target, None);
                }

                table
                    .column(Column::initial(52.0))
                    .column(Column::initial(90.0))
                    .column(Column::initial(138.0))
                    .column(Column::initial(126.0))
                    .column(Column::initial(78.0))
                    .column(Column::initial(48.0))
                    .column(Column::initial(88.0))
                    .column(Column::initial(74.0))
                    .column(Column::remainder().at_least(220.0))
                    .header(26.0, |mut h| {
                        for (c, col) in HEADERS.iter().enumerate() {
                            let resp = grid.column(&mut h, true, |ui| {
                                ui.label(RichText::new(*col).strong().color(pal.text_secondary));
                            });
                            grid.header(&resp, c);
                        }
                    })
                    .body(|body| {
                        body.rows(24.0, filtered.len(), |mut row| {
                            let r = row.index();
                            row.set_selected(grid.selected_row(r) || grid.is_all_selected());
                            let ev = &app.bus_events[filtered[r]];
                            let (inst_lbl, gw_lbl, bus_lbl, pad_lbl) = ev.display_address_columns();
                            let payload_up = ev.payload.to_ascii_uppercase();
                            let row_severity = pandora_instruments::classify_bus_payload_severity(
                                matches!(
                                    ev.direction,
                                    BusDirection::Error | BusDirection::GateRefused
                                ),
                                &ev.payload,
                            );
                            let is_info_notice_row = matches!(
                                row_severity,
                                Some(pandora_instruments::DiagnosticSeverity::Info)
                            );
                            let is_err_row = matches!(
                                row_severity,
                                Some(pandora_instruments::DiagnosticSeverity::Fault)
                            );
                            let err_row_col = if pal.is_dark {
                                Color32::from_rgb(255, 138, 138)
                            } else {
                                Color32::from_rgb(200, 38, 38)
                            };
                            let info_row_col = pal.accent;
                            // Distinct per-device hue tint & accent color for rapid multi-instrument visual scanning.
                            let dev_hash = {
                                let mut h: usize = 5381;
                                for b in inst_lbl.bytes().chain(pad_lbl.bytes()) {
                                    h = h.wrapping_mul(33).wrapping_add(b as usize);
                                }
                                h
                            };
                            let (dev_bg_tint, dev_accent) = if pal.is_dark {
                                const DARK_HUES: &[([u8; 4], Color32)] = &[
                                    ([59, 130, 246, 30], Color32::from_rgb(96, 165, 250)),
                                    ([16, 185, 129, 30], Color32::from_rgb(52, 211, 153)),
                                    ([245, 158, 11, 30], Color32::from_rgb(251, 191, 36)),
                                    ([168, 85, 247, 30], Color32::from_rgb(192, 132, 252)),
                                    ([6, 182, 212, 30], Color32::from_rgb(34, 211, 238)),
                                    ([236, 72, 153, 30], Color32::from_rgb(244, 114, 182)),
                                    ([132, 204, 22, 30], Color32::from_rgb(163, 230, 53)),
                                    ([249, 115, 22, 30], Color32::from_rgb(251, 146, 60)),
                                ];
                                let ([r, g, b, a], acc) = DARK_HUES[dev_hash % DARK_HUES.len()];
                                (Color32::from_rgba_unmultiplied(r, g, b, a), acc)
                            } else {
                                const LIGHT_HUES: &[([u8; 4], Color32)] = &[
                                    ([59, 130, 246, 26], Color32::from_rgb(29, 78, 216)),
                                    ([16, 185, 129, 26], Color32::from_rgb(4, 120, 87)),
                                    ([245, 158, 11, 28], Color32::from_rgb(161, 72, 6)),
                                    ([168, 85, 247, 24], Color32::from_rgb(107, 33, 168)),
                                    ([6, 182, 212, 26], Color32::from_rgb(14, 116, 144)),
                                    ([236, 72, 153, 24], Color32::from_rgb(157, 23, 77)),
                                    ([101, 163, 13, 26], Color32::from_rgb(63, 98, 18)),
                                    ([234, 88, 12, 26], Color32::from_rgb(154, 52, 18)),
                                ];
                                let ([r, g, b, a], acc) = LIGHT_HUES[dev_hash % LIGHT_HUES.len()];
                                (Color32::from_rgba_unmultiplied(r, g, b, a), acc)
                            };
                            let sep_col = if pal.is_dark {
                                Color32::from_rgba_unmultiplied(148, 163, 184, 48)
                            } else {
                                Color32::from_rgba_unmultiplied(100, 116, 139, 64)
                            };
                            let base_text_col = if is_err_row {
                                err_row_col
                            } else if is_info_notice_row {
                                info_row_col
                            } else {
                                pal.text_primary
                            };
                            let accent_stroke = egui::Stroke::new(3.0_f32, dev_accent);
                            let sep_stroke = egui::Stroke::new(1.0_f32, sep_col);

                            let resp0 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(accent_stroke),
                                |ui| {
                                    ui.label(
                                        RichText::new(format!("#{}", ev.seq))
                                            .monospace()
                                            .color(base_text_col),
                                    );
                                },
                            );
                            grid.cell(&resp0, r, 0);

                            let resp1 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(sep_stroke),
                                |ui| {
                                    ui.label(
                                        RichText::new(
                                            ev.timestamp.format("%H:%M:%S%.3f").to_string(),
                                        )
                                        .monospace()
                                        .color(base_text_col),
                                    );
                                },
                            );
                            grid.cell(&resp1, r, 1);

                            let resp2 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(sep_stroke),
                                |ui| {
                                    ui.label(
                                        RichText::new(inst_lbl).strong().size(12.2).color(
                                            if is_err_row { err_row_col } else { dev_accent },
                                        ),
                                    );
                                },
                            );
                            grid.cell(&resp2, r, 2);

                            let resp3 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(sep_stroke),
                                |ui| {
                                    ui.label(
                                        RichText::new(gw_lbl).monospace().color(base_text_col),
                                    );
                                },
                            );
                            grid.cell(&resp3, r, 3);

                            let resp4 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(sep_stroke),
                                |ui| {
                                    ui.label(
                                        RichText::new(bus_lbl).monospace().color(base_text_col),
                                    );
                                },
                            );
                            grid.cell(&resp4, r, 4);

                            let resp5 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(sep_stroke),
                                |ui| {
                                    ui.label(
                                        RichText::new(pad_lbl).monospace().strong().color(
                                            if is_err_row { err_row_col } else { dev_accent },
                                        ),
                                    );
                                },
                            );
                            grid.cell(&resp5, r, 5);

                            let resp6 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(sep_stroke),
                                |ui| {
                                    let col = if is_err_row {
                                        err_row_col
                                    } else {
                                        pal.bus_dir_color(ev.direction)
                                    };
                                    ui.label(
                                        RichText::new(format!("{:?}", ev.direction))
                                            .monospace()
                                            .strong()
                                            .color(col),
                                    );
                                },
                            );
                            grid.cell(&resp6, r, 6);

                            let resp7 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(sep_stroke),
                                |ui| {
                                    ui.label(
                                        RichText::new(format_elapsed_us(ev.elapsed_us))
                                            .monospace()
                                            .color(base_text_col),
                                    );
                                },
                            );
                            grid.cell(&resp7, r, 7);

                            let resp8 = grid.column_with_bg(
                                &mut row,
                                false,
                                Some(dev_bg_tint),
                                Some(sep_stroke),
                                |ui| {
                                    let clean =
                                        ev.payload.replace('\n', "\\n").replace('\r', "\\r");
                                    let decorated = if is_info_notice_row {
                                        format!("[INFO] {clean}")
                                    } else {
                                        clean
                                    };
                                    let text = if ev.eoi {
                                        format!("{decorated}   [EOI]")
                                    } else {
                                        decorated
                                    };
                                    let cmd_trim = payload_up.trim();
                                    let highlight_col = if is_err_row {
                                        Some(err_row_col)
                                    } else if is_info_notice_row {
                                        Some(info_row_col)
                                    } else if cmd_trim.starts_with("OPER")
                                        || cmd_trim.contains("; OPER")
                                    {
                                        Some(if pal.is_dark {
                                            Color32::from_rgb(74, 222, 128)
                                        } else {
                                            Color32::from_rgb(21, 128, 61)
                                        })
                                    } else if cmd_trim.starts_with("STBY")
                                        || cmd_trim.contains("; STBY")
                                    {
                                        Some(if pal.is_dark {
                                            Color32::from_rgb(251, 191, 36)
                                        } else {
                                            Color32::from_rgb(161, 72, 6)
                                        })
                                    } else if cmd_trim.starts_with("OUT?")
                                        || cmd_trim.starts_with("OUT ")
                                        || cmd_trim.contains("; OUT?")
                                        || cmd_trim.contains("; OUT ")
                                    {
                                        Some(if pal.is_dark {
                                            Color32::from_rgb(56, 189, 248)
                                        } else {
                                            Color32::from_rgb(3, 105, 161)
                                        })
                                    } else {
                                        None
                                    };
                                    if let Some(col) = highlight_col {
                                        ui.label(
                                            RichText::new(text).monospace().strong().color(col),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new(text).monospace().color(pal.text_primary),
                                        );
                                    }
                                },
                            );
                            grid.cell(&resp8, r, 8);
                        });
                    })
            },
        );

        // Update scroll-lock state: if the user scrolled away from row 0 (even 1 line manually),
        // freeze the view's max sequence number so background frames don't shift visible rows.
        // Clearing the trace or scrolling back to row 0 automatically restores live autoscroll.
        if !did_reset_scroll && !filtered.is_empty() && grid.visible_min_row != usize::MAX {
            if grid.visible_min_row > 0 {
                if locked_max_seq.is_none() {
                    if let Some(top_ev) = app.bus_events.front() {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(lock_seq_id, top_ev.seq));
                    }
                }
            } else if locked_max_seq.is_some() {
                ui.ctx().data_mut(|d| d.remove::<u64>(lock_seq_id));
            }
        }

        let _ = crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);
    }

    pub(crate) fn format_bus_event_cell(
        ev: &pandora_transport::BusEvent,
        col: usize,
    ) -> crate::grid::Cell {
        match col {
            0 => crate::grid::Cell::number(format!("#{}", ev.seq), ev.seq as f64, ""),
            1 => crate::grid::Cell::text(ev.timestamp.format("%H:%M:%S%.3f").to_string()),
            2 => {
                let (inst, _, _, _) = ev.display_address_columns();
                crate::grid::Cell::text(inst)
            }
            3 => {
                let (_, gw, _, _) = ev.display_address_columns();
                crate::grid::Cell::text(gw)
            }
            4 => {
                let (_, _, bus, _) = ev.display_address_columns();
                crate::grid::Cell::text(bus)
            }
            5 => {
                let (_, _, _, pad) = ev.display_address_columns();
                crate::grid::Cell::text(pad)
            }
            6 => crate::grid::Cell::text(format!("{:?}", ev.direction)),
            7 => crate::grid::Cell::number(
                format_elapsed_us(ev.elapsed_us),
                ev.elapsed_us as f64,
                "µs",
            ),
            8 => {
                let clean = ev.payload.replace('\n', "\\n").replace('\r', "\\r");
                let text = if ev.eoi {
                    format!("{clean}   [EOI]")
                } else {
                    clean
                };
                crate::grid::Cell::text(text)
            }
            _ => crate::grid::Cell::empty(""),
        }
    }

    fn show_bus_scanner(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Preselected GPIB Gateway / Interface:").strong());
            let b_names = [
                "VISA",
                "Prologix TCP",
                "Prologix USB",
                "VXI-11 LAN",
                "Simulated",
            ];
            let cur_b = app.gpib_scan_template_form.backend_idx.min(4);
            crate::theme::combo_box("gpib_scan_bk")
                .selected_text(b_names[cur_b])
                .width(125.0)
                .show_ui(ui, |ui| {
                    for (bi, b_lbl) in b_names.iter().enumerate() {
                        ui.selectable_value(
                            &mut app.gpib_scan_template_form.backend_idx,
                            bi,
                            *b_lbl,
                        );
                    }
                });
            match app.gpib_scan_template_form.backend_idx {
                0 => {
                    ui.label("VISA Template:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.gpib_scan_template_form.visa_resource)
                            .hint_text("GPIB0::22::INSTR or TCPIP0::host::gpib0,22::INSTR")
                            .desired_width(240.0),
                    );
                }
                1 => {
                    ui.label("Host:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.gpib_scan_template_form.prologix_host)
                            .desired_width(130.0),
                    );
                    ui.label("Port:");
                    ui.add(
                        egui::DragValue::new(&mut app.gpib_scan_template_form.prologix_port)
                            .range(1..=65535),
                    );
                }
                2 => {
                    ui.label("Serial Port:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.gpib_scan_template_form.usb_port_name)
                            .desired_width(105.0),
                    );
                }
                3 => {
                    ui.label("VXI-11 Host:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.gpib_scan_template_form.vxi11_host)
                            .hint_text("e.g. vxi11-gateway.local")
                            .desired_width(145.0),
                    );
                    ui.label("Bus:");
                    ui.add(
                        egui::TextEdit::singleline(
                            &mut app.gpib_scan_template_form.vxi11_interface,
                        )
                        .hint_text("gpib0")
                        .desired_width(68.0),
                    );
                }
                _ => {
                    ui.label("Simulated Bus (PADs 2, 6, 22, 23)");
                }
            }
            if ui
                .button("Copy Active Gateway")
                .on_hover_text(
                    "Copies the gateway/interface settings from your primary configured instrument",
                )
                .clicked()
            {
                app.gpib_scan_template_form = if app.flavor == AppFlavor::Study3458a {
                    app.cal72_slots
                        .first()
                        .map(|s| s.ep_form.clone())
                        .unwrap_or_else(|| app.meter_ep_form.clone())
                } else {
                    app.meter_ep_form.clone()
                };
            }
        });

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("PAD Range: 1 ..");
            ui.add(egui::DragValue::new(&mut app.gpib_scan_max_pad).range(1..=30));
            ui.checkbox(
                &mut app.gpib_scan_probe_idn,
                "Interrogate non-3458A devices with *IDN? if ID? does not return HP3458A",
            );

            if app.gpib_scan_running {
                let (cur, max) = app.gpib_scan_progress;
                ui.add(
                    egui::ProgressBar::new(if max > 0 {
                        cur as f32 / max as f32
                    } else {
                        0.0
                    })
                    .desired_width(180.0)
                    .text(format!("Scanning PAD {cur}/{max}")),
                );
            } else {
                let scan_btn = egui::Button::new(
                    RichText::new("Scan GPIB Bus (1.5 s timeout)")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.accent);
                if ui
                    .add(scan_btn)
                    .on_hover_text(
                        "Probes PADs 1..Max with a strict 1.5-second timeout per address (passive serial poll, then END ALWAYS; ID? and optional *IDN?)",
                    )
                    .clicked()
                {
                    let max_pad = app.gpib_scan_max_pad.clamp(1, 30);
                    let _ = app.channels.cmd_tx.send(EngineCommand::ScanGpibBus {
                        template_endpoint: app.gpib_scan_template_form.to_endpoint(),
                        start_pad: 1,
                        end_pad: max_pad,
                        probe_idn: app.gpib_scan_probe_idn,
                        timeout_ms: 1_500,
                    });
                    app.gpib_scan_hits.clear();
                    app.gpib_scan_running = true;
                    app.gpib_scan_progress = (1, max_pad);
                }
                let clr_scan_btn = egui::Button::new(
                    RichText::new("Clear Interfaces")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(Color32::from_rgb(180, 83, 9));
                if ui
                    .add(clr_scan_btn)
                    .on_hover_text(
                        "Issues IEEE-488 Device/Interface Clear (device_abort + device_clear / ++ifc + ++clr / viClear) on the selected gateway and ALL enabled bench interfaces",
                    )
                    .clicked()
                {
                    app.sync_config_from_forms();
                    let _ = app.channels.cmd_tx.send(EngineCommand::ClearBusInterfaces {
                        config: app.config.clone(),
                        extra_endpoint: Some(app.gpib_scan_template_form.to_endpoint()),
                    });
                }
            }
        });

        ui.add_space(8.0);
        crate::theme::show_bidirectional_table(
            ui,
            "gpib_scanner_hits_hscroll",
            42.0,
            80.0,
            None,
            |ui, scan_tbl_h| {
                TableBuilder::new(ui)
                    .id_salt("gpib_scanner_hits_tbl")
                    .striped(true)
                    .resizable(true)
                    .min_scrolled_height(80.0)
                    .max_scroll_height(scan_tbl_h)
                    .column(Column::initial(56.0).at_least(48.0))
                    .column(Column::initial(155.0).at_least(120.0))
                    .column(Column::remainder().at_least(240.0))
                    .column(Column::initial(140.0).at_least(100.0))
                    .column(Column::initial(95.0).at_least(75.0))
                    .column(Column::initial(80.0).at_least(68.0))
                    .column(Column::initial(260.0).at_least(210.0))
            .header(24.0, |mut h| {
                for col in [
                    "PAD",
                    "Detected Type",
                    "ID? / *IDN? / V3= Reply",
                    "REV / FW",
                    "TEMP?",
                    "Latency",
                    "Quick Assign",
                ] {
                    h.col(|ui| {
                        ui.label(RichText::new(col).strong().color(pal.text_secondary));
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, app.gpib_scan_hits.len(), |mut row| {
                    let row_idx = row.index();
                    let hit = app.gpib_scan_hits[row_idx].clone();
                    row.col(|ui| {
                        ui.label(
                            RichText::new(format!("PAD {}", hit.pad))
                                .monospace()
                                .strong()
                                .color(pal.accent_fg()),
                        );
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(hit.kind.label()).strong());
                    });
                    row.col(|ui| {
                        ui.monospace(&hit.id_string);
                    });
                    row.col(|ui| {
                        ui.monospace(&hit.firmware_or_rev);
                    });
                    row.col(|ui| {
                        if let Some(t) = hit.temp_c {
                            ui.monospace(format!("{t:.1} °C"));
                        } else {
                            ui.label("—");
                        }
                    });
                    row.col(|ui| {
                        ui.monospace(format!("{} ms", hit.response_ms));
                    });
                    row.col(|ui| {
                        ui.horizontal(|ui| {
                            if app.flavor == AppFlavor::Study3458a {
                                let btn = egui::Button::new(
                                    RichText::new("+ Assign Slot & Return")
                                        .strong()
                                        .color(pal.text_primary),
                                );
                                if ui.add(btn).clicked() {
                                    let lbl = format!("3458A PAD {}", hit.pad);
                                    if let Some(slot) =
                                        app.cal72_slots.iter_mut().find(|s| !s.enabled)
                                    {
                                        slot.ep_form =
                                            EndpointFormState::from_endpoint(&hit.endpoint);
                                        slot.label = lbl.clone();
                                        slot.enabled = true;
                                    } else {
                                        let slot_id = format!("pad_{}", hit.pad);
                                        let s = crate::app::Cal72SlotUiState {
                                            slot_id: slot_id.clone(),
                                            label: lbl.clone(),
                                            enabled: true,
                                            visible_on_plot: true,
                                            ep_form: EndpointFormState::from_endpoint(
                                                &hit.endpoint,
                                            ),
                                            csv_path: None,
                                            samples: Vec::new(),
                                            analysis: pandora_core::analyze_slot_with_limit(
                                                &slot_id,
                                                &[],
                                                0.055,
                                            ),
                                            confirm_reset_armed: false,
                                            blank_display: false,
                                            keep_display_name: false,
                                            display_state: None,
                                            display_pending: false,
                                            epoch_origin_idx: None,
                                            epoch_origin_utc: app.cal72_epoch_origin_utc,
                                            cached_available_constants: Vec::new(),
                                            cached_epoch_samples: Vec::new(),
                                            last_fault: None,
                                        };
                                        app.cal72_slots.push(s);
                                    }
                                    app.gpib_scanner_last_assigned =
                                        Some(format!("Assigned {lbl}"));
                                    app.persist_local_state();
                                    app.return_from_gpib_scanner();
                                }
                            } else {
                                let cal_btn = egui::Button::new(
                                    RichText::new("Use as Calibrator").size(12.0),
                                );
                                if ui.add(cal_btn).clicked() {
                                    app.cal_ep_form =
                                        EndpointFormState::from_endpoint(&hit.endpoint);
                                    app.sync_config_from_forms();
                                    app.persist_local_state();
                                    app.gpib_scanner_last_assigned = Some(format!(
                                        "PAD {} -> Source Calibrator",
                                        hit.pad
                                    ));
                                    if app.gpib_scanner_return_target.is_some() {
                                        app.return_from_gpib_scanner();
                                    }
                                }

                                let dmm_btn =
                                    egui::Button::new(RichText::new("Use as DMM").size(12.0));
                                if ui.add(dmm_btn).clicked() {
                                    app.meter_ep_form =
                                        EndpointFormState::from_endpoint(&hit.endpoint);
                                    app.config.set_reference_dmm_enabled(true);
                                    app.sync_config_from_forms();
                                    app.persist_local_state();
                                    app.gpib_scanner_last_assigned = Some(format!(
                                        "PAD {} -> Reference",
                                        hit.pad
                                    ));
                                    if app.gpib_scanner_return_target.is_some() {
                                        app.return_from_gpib_scanner();
                                    }
                                }

                                if app.flavor != AppFlavor::Datron4708 {
                                    let m90_btn = egui::Button::new(
                                        RichText::new("Use as 5790A").size(12.0),
                                    );
                                    if ui.add(m90_btn).clicked() {
                                        app.meter_5790a_form =
                                            EndpointFormState::from_endpoint(&hit.endpoint);
                                        app.config.set_ac_transfer_standard_enabled(true, Some(hit.endpoint.clone()));
                                        app.sync_config_from_forms();
                                        app.persist_local_state();
                                        app.gpib_scanner_last_assigned = Some(format!(
                                            "PAD {} -> Fluke 5790A",
                                            hit.pad
                                        ));
                                        if app.gpib_scanner_return_target.is_some() {
                                            app.return_from_gpib_scanner();
                                        }
                                    }
                                }

                                if ui
                                    .button("Console")
                                    .on_hover_text("Select this GPIB device in the GPIB Command & Query Console below")
                                    .clicked()
                                {
                                    app.console_custom_ep =
                                        EndpointFormState::from_endpoint(&hit.endpoint);
                                    app.console_cal_target_idx = 4 + row_idx;
                                }
                            }
                        });
                    });
                });
            });
            },
        );
    }

    pub(crate) fn format_activity_log_cell(
        (ts, lvl, msg): &(chrono::DateTime<chrono::Utc>, LogLevel, String),
        col: usize,
    ) -> crate::grid::Cell {
        match col {
            0 => crate::grid::Cell::text(ts.format("%H:%M:%S%.3f").to_string()),
            1 => {
                let lbl = match lvl {
                    LogLevel::Info => "INFO",
                    LogLevel::Success => "OK",
                    LogLevel::Warn => "WARN",
                    LogLevel::Error => "ERROR",
                };
                crate::grid::Cell::text(lbl)
            }
            2 => crate::grid::Cell::text(msg),
            _ => crate::grid::Cell::empty(""),
        }
    }

    pub(crate) fn activity_log_entry_id(
        idx: usize,
        ts: &chrono::DateTime<chrono::Utc>,
        lvl: LogLevel,
        msg: &str,
    ) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&ts.timestamp_micros(), &mut hasher);
        std::hash::Hash::hash(&(lvl as u8), &mut hasher);
        std::hash::Hash::hash(msg, &mut hasher);
        let h = std::hash::Hasher::finish(&hasher);
        h ^ ((idx as u64).wrapping_mul(0x517c_c1b7_2722_0a95))
    }

    fn show_activity_log(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let act_reset_scroll_id = egui::Id::new("gpib_activity_log_reset_scroll");
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Session Activity, Backup & Fault History")
                    .strong()
                    .color(pal.table_chart_title),
            );
            if ui.button("Save Debug Log (.log)").clicked() {
                let _ = app.save_diagnostic_log_file();
            }
            if ui.button("Clear Log").clicked() {
                app.activity_log.clear();
                ui.ctx()
                    .data_mut(|d| d.insert_temp(act_reset_scroll_id, true));
            }
        });
        ui.add_space(6.0);

        const HEADERS: &[&str] = &["UTC Time", "Level", "Event Detail"];

        let act_key = egui::Id::new((
            app.activity_log.len(),
            app.activity_log
                .front()
                .map(|(ts, lvl, msg)| (ts.timestamp_micros(), *lvl as u8, msg.len())),
            app.activity_log
                .back()
                .map(|(ts, lvl, msg)| (ts.timestamp_micros(), *lvl as u8, msg.len())),
        ))
        .value();
        let act_cache_id = egui::Id::new("gpib_activity_log_ids_cache");
        let ids_arc: std::sync::Arc<Vec<u64>> = if let Some(hit) = ui
            .ctx()
            .data_mut(|d| d.get_temp::<CachedActivityIds>(act_cache_id))
            .filter(|c| c.key == act_key)
        {
            std::sync::Arc::clone(&hit.ids)
        } else {
            let built: Vec<u64> = app
                .activity_log
                .iter()
                .enumerate()
                .map(|(i, (ts, lvl, msg))| {
                    Self::activity_log_entry_id(app.activity_log.len() - 1 - i, ts, *lvl, msg)
                })
                .collect();
            let arc = std::sync::Arc::new(built);
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    act_cache_id,
                    CachedActivityIds {
                        key: act_key,
                        ids: std::sync::Arc::clone(&arc),
                    },
                );
            });
            arc
        };

        let mut grid =
            crate::grid::Grid::new_shared(ui, "gpib_activity_log", HEADERS, ids_arc, |r, c| {
                if let Some(entry) = app.activity_log.get(r) {
                    Self::format_activity_log_cell(entry, c)
                } else {
                    crate::grid::Cell::empty("")
                }
            });

        grid.toolbar(ui);

        let act_did_reset_scroll = ui.ctx().data_mut(|d| {
            let v = d.get_temp::<bool>(act_reset_scroll_id).unwrap_or(false);
            if v {
                d.remove::<bool>(act_reset_scroll_id);
            }
            v
        });

        let scroll_out = crate::theme::show_bidirectional_table(
            ui,
            "gpib_activity_log_hscroll",
            42.0,
            80.0,
            None,
            |ui, trace_tbl_h| {
                let mut table = TableBuilder::new(ui)
                    .id_salt("gpib_activity_log_tbl")
                    .striped(true)
                    .resizable(true)
                    .min_scrolled_height(80.0)
                    .max_scroll_height(trace_tbl_h)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center));

                if act_did_reset_scroll {
                    table = table.vertical_scroll_offset(0.0);
                } else if let Some(target) = grid.scroll_target() {
                    table = table.scroll_to_row(target, None);
                }

                table
                    .column(Column::initial(105.0))
                    .column(Column::initial(85.0))
                    .column(Column::remainder().at_least(260.0))
                    .header(26.0, |mut h| {
                        for (c, title) in HEADERS.iter().enumerate() {
                            let resp = grid.column(&mut h, true, |ui| {
                                ui.label(RichText::new(*title).strong().color(pal.text_secondary));
                            });
                            grid.header(&resp, c);
                        }
                    })
                    .body(|body| {
                        body.rows(24.0, app.activity_log.len(), |mut row| {
                            let r = row.index();
                            row.set_selected(grid.selected_row(r) || grid.is_all_selected());
                            let (ts, lvl, msg) = &app.activity_log[r];

                            let resp0 = grid.column(&mut row, false, |ui| {
                                ui.monospace(ts.format("%H:%M:%S%.3f").to_string());
                            });
                            grid.cell(&resp0, r, 0);

                            let resp1 = grid.column(&mut row, false, |ui| {
                                let (lbl, col) = match lvl {
                                    LogLevel::Info => ("INFO", pal.pass),
                                    LogLevel::Success => ("OK", pal.good),
                                    LogLevel::Warn => ("WARN", pal.weak),
                                    LogLevel::Error => ("ERROR", pal.bad),
                                };
                                draw_pill(ui, lbl, Color32::WHITE, col);
                            });
                            grid.cell(&resp1, r, 1);

                            let resp2 = grid.column(&mut row, false, |ui| {
                                let msg_up = msg.to_ascii_uppercase();
                                if *lvl == LogLevel::Error
                                    || msg_up.contains("FAULT")
                                    || msg_up.contains("ERROR")
                                {
                                    let col = if pal.is_dark {
                                        Color32::from_rgb(255, 138, 138)
                                    } else {
                                        Color32::from_rgb(200, 38, 38)
                                    };
                                    ui.label(RichText::new(msg).color(col));
                                } else {
                                    ui.label(msg);
                                }
                            });
                            grid.cell(&resp2, r, 2);
                        });
                    })
            },
        );

        let _ = crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_activity_log_cell() {
        let ts = chrono::DateTime::from_timestamp(1_700_000_000, 123_000_000).unwrap();
        let entry = (ts, LogLevel::Success, "Cal complete".to_string());

        assert_eq!(
            GpibMonitor::format_activity_log_cell(&entry, 0).display,
            "22:13:20.123"
        );
        assert_eq!(
            GpibMonitor::format_activity_log_cell(&entry, 1).display,
            "OK"
        );
        assert_eq!(
            GpibMonitor::format_activity_log_cell(&entry, 2).display,
            "Cal complete"
        );
        assert_eq!(
            GpibMonitor::format_activity_log_cell(&entry, 99).display,
            ""
        );
    }

    #[test]
    fn test_activity_log_ids_stability() {
        let ts1 = chrono::DateTime::from_timestamp(1_700_000_000, 100_000_000).unwrap();
        let ts2 = chrono::DateTime::from_timestamp(1_700_000_001, 200_000_000).unwrap();

        let id0 = GpibMonitor::activity_log_entry_id(0, &ts1, LogLevel::Info, "Msg 1");
        let id1 = GpibMonitor::activity_log_entry_id(1, &ts2, LogLevel::Warn, "Msg 2");

        assert_ne!(id0, id1, "Distinct log entries must have distinct IDs");

        let id0_recheck = GpibMonitor::activity_log_entry_id(0, &ts1, LogLevel::Info, "Msg 1");
        assert_eq!(
            id0, id0_recheck,
            "Entry ID must be deterministic across frames and additions"
        );
    }
}
