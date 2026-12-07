//! Live GPIB Bus Monitor, Activity/Fault Log & Safe Read-Only Query Console.
//! Displays explicit `Instrument`, `Gateway / Host`, `GPIB / Bus`, and `PAD` columns for every
//! IEEE-488 frame, and provides direct target/gateway/PAD selection in both `3458aStudy` and `57xxCal`.

use crate::app::{Cal5700App, DriftLabSubView};
use crate::theme::{card_frame, draw_pill, Palette};
use crate::AppFlavor;
use cal5700_core::{EngineCommand, LogLevel};
use cal5700_transport::{BusDirection, EndpointConfig};
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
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

impl GpibMonitor {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.heading("GPIB Bus Monitor & Diagnostic Console");
                ui.label(
                    RichText::new(
                        "Inspect every IEEE-488 command/response frame with explicit gateway, bus, and PAD addressing, or send read-only queries.",
                    )
                    .color(pal.text_secondary),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                ui.selectable_value(
                    &mut app.monitor_subtab,
                    1,
                    format!("Activity & Fault Log ({})", app.activity_log.len()),
                );
                ui.selectable_value(
                    &mut app.monitor_subtab,
                    0,
                    format!("Live GPIB Bus Trace ({})", app.bus_events.len()),
                );
            });
        });

        if let Some(ref saved_path) = app.last_saved_debug_log {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                draw_pill(ui, "LOG SAVED", Color32::WHITE, pal.good);
                ui.monospace(saved_path.display().to_string());
            });
        }

        ui.add_space(8.0);

        let custom_target_open =
            app.flavor == AppFlavor::Study3458a && app.console_study_slot_idx == usize::MAX;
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

    fn dispatch_console_query(app: &mut Cal5700App) {
        match app.flavor {
            AppFlavor::Study3458a => {
                let (endpoint, label) = Self::resolve_study_console_target(app);
                let _ = app
                    .channels
                    .cmd_tx
                    .send(EngineCommand::ManualEndpointQuery {
                        endpoint,
                        label,
                        is_3458a: true,
                        query: app.console_query.clone(),
                    });
            }
            AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                app.sync_config_from_forms();
                let _ = app
                    .channels
                    .cmd_tx
                    .send(EngineCommand::ManualReadOnlyQuery {
                        config: app.config.clone(),
                        target_is_meter: app.console_target_is_meter,
                        query: app.console_query.clone(),
                    });
            }
        }
    }

    fn show_query_console_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Safe Read-Only Query Console").strong());
                draw_pill(
                    ui,
                    "WriteGateMode::ReadOnly Enforced",
                    pal.good,
                    pal.accent_soft_bg,
                );

                ui.label(RichText::new("Quick Presets:").size(12.3).color(pal.text_muted));
                let is_3458a_mode =
                    app.flavor == AppFlavor::Study3458a || app.console_target_is_meter;
                let presets: &[(&str, &str)] = if is_3458a_mode {
                    &[
                        ("ID?", "ID?"),
                        ("REV?", "REV?"),
                        ("TEMP?", "TEMP?"),
                        ("CAL? 72", "CAL? 72"),
                        ("CAL? 2,1", "CAL? 2,1"),
                        ("CAL? 1,1", "CAL? 1,1"),
                        ("CALNUM?", "CALNUM?"),
                        ("ERRSTR?", "ERRSTR?"),
                    ]
                } else if app.flavor == AppFlavor::Datron4708 {
                    &[
                        ("V3= (FW ID)", "V3="),
                        ("V2= (Status)", "V2="),
                        ("V0= (Output)", "V0="),
                        ("V1= (Freq)", "V1="),
                        ("P1= (90d Spec)", "P1="),
                        ("X8= (Stamp)", "X8="),
                        ("X0= (Zero)", "X0="),
                        ("X1= (Gain)", "X1="),
                    ]
                } else {
                    &[
                        ("*IDN?", "*IDN?"),
                        ("ISR?", "ISR?"),
                        ("OUT?", "OUT?"),
                        ("RANGE?", "RANGE?"),
                        ("UNCERT?", "UNCERT?"),
                        ("FAULT?", "FAULT?"),
                    ]
                };
                for &(lbl, cmd) in presets {
                    if ui.small_button(lbl).clicked() {
                        app.console_query = cmd.to_string();
                        Self::dispatch_console_query(app);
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
                        egui::ComboBox::from_id_salt("gpib_q_study_tgt")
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
                                .small_button("Edit Addresses")
                                .on_hover_text("Open '2. Meters & Schedule' to edit slot gateways and PADs")
                                .clicked()
                        {
                            app.drift_subview = DriftLabSubView::SetupAndSchedule;
                        }
                    }
                    AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                        let cal_bus = app.cal_ep_form.to_endpoint().bus_summary();
                        let mtr_bus = app.meter_ep_form.to_endpoint().bus_summary();
                        let cal_name = if app.flavor == AppFlavor::Datron4708 {
                            "Datron 4708/4808"
                        } else {
                            "Fluke 5700/5720A"
                        };
                        let cur_lbl = if app.console_target_is_meter {
                            format!("HP 3458A  [{mtr_bus}]")
                        } else {
                            format!("{cal_name}  [{cal_bus}]")
                        };
                        egui::ComboBox::from_id_salt("gpib_q_tgt")
                            .selected_text(cur_lbl)
                            .width(305.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut app.console_target_is_meter,
                                    false,
                                    format!("{cal_name}  —  {cal_bus}"),
                                );
                                ui.selectable_value(
                                    &mut app.console_target_is_meter,
                                    true,
                                    format!("HP 3458A (HPL)  —  {mtr_bus}"),
                                );
                            });
                    }
                }

                let resp = ui.add(
                    egui::TextEdit::singleline(&mut app.console_query)
                        .hint_text("Enter read-only query, e.g. ID?, TEMP?, CAL? 72")
                        .desired_width(215.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let send_btn =
                    egui::Button::new(RichText::new("Send Query").strong().color(Color32::WHITE))
                        .fill(pal.accent);
                if ui.add(send_btn).clicked() || enter {
                    Self::dispatch_console_query(app);
                }

                match &app.console_last_reply {
                    Some(Ok(r)) => {
                        ui.label(
                            RichText::new(format!("Reply:  {r}"))
                                .monospace()
                                .strong()
                                .color(pal.good),
                        );
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("Blocked / Error: {e}")).color(pal.bad));
                    }
                    None => {
                        ui.label(
                            RichText::new(
                                "State-changing commands (ACAL, CAL, OPER, OUT, CAL_STORE) are blocked here.",
                            )
                            .size(11.8)
                            .color(pal.text_muted),
                        );
                    }
                }
            });

            if app.flavor == AppFlavor::Study3458a && app.console_study_slot_idx == usize::MAX {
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
                    egui::ComboBox::from_id_salt("gpib_custom_bk")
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
                                    .hint_text("192.168.1.12")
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
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut app.gpib_paused, "Pause Capture");
            if ui.button("Clear Trace").clicked() {
                app.bus_events.clear();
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
                    egui::ComboBox::from_id_salt("gpib_tgt_flt_study")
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
                AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    egui::ComboBox::from_id_salt("gpib_tgt_flt")
                        .selected_text(match app.gpib_target_filter {
                            1 => "Instrument: Calibrator",
                            2 => "Instrument: HP 3458A",
                            _ => "Instrument: All",
                        })
                        .width(165.0)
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
                                "Instrument: HP 3458A",
                            );
                        });
                }
            }

            egui::ComboBox::from_id_salt("gpib_dir_flt")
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

        let filtered: Vec<usize> = app
            .bus_events
            .iter()
            .enumerate()
            .filter(|(_, ev)| {
                let (inst_lbl, gw_lbl, bus_lbl, pad_lbl) = ev.display_address_columns();
                let tgt_ok = match app.flavor {
                    AppFlavor::Study3458a => match &slot_filter_lbl {
                        Some(want) => inst_lbl.to_ascii_lowercase().contains(want),
                        None => true,
                    },
                    AppFlavor::Cal57xx | AppFlavor::Datron4708 => match app.gpib_target_filter {
                        1 => {
                            let l = inst_lbl.to_ascii_lowercase();
                            l.contains("5700")
                                || l.contains("5720")
                                || l.contains("5730")
                                || l.contains("4708")
                                || l.contains("4808")
                                || l.contains("datron")
                                || l.contains("cal")
                        }
                        2 => {
                            let l = inst_lbl.to_ascii_lowercase();
                            l.contains("3458") || l.contains("meter")
                        }
                        _ => true,
                    },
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
                    || ev.payload.to_ascii_lowercase().contains(&needle)
                    || ev.target.to_ascii_lowercase().contains(&needle)
                    || inst_lbl.to_ascii_lowercase().contains(&needle)
                    || gw_lbl.to_ascii_lowercase().contains(&needle)
                    || bus_lbl.to_ascii_lowercase().contains(&needle)
                    || pad_lbl.to_ascii_lowercase().contains(&needle);
                tgt_ok && dir_ok && txt_ok
            })
            .map(|(i, _)| i)
            .collect();

        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(52.0))
            .column(Column::initial(90.0))
            .column(Column::initial(138.0))
            .column(Column::initial(126.0))
            .column(Column::initial(78.0))
            .column(Column::initial(48.0))
            .column(Column::initial(88.0))
            .column(Column::initial(74.0))
            .column(Column::remainder())
            .header(26.0, |mut h| {
                for col in [
                    "Seq #",
                    "Timestamp",
                    "Instrument",
                    "Gateway / Host",
                    "GPIB / Bus",
                    "PAD",
                    "Direction",
                    "Duration",
                    "ASCII / SCPI / HPL Payload",
                ] {
                    h.col(|ui| {
                        ui.label(RichText::new(col).strong().color(pal.text_secondary));
                    });
                }
            })
            .body(|body| {
                body.rows(24.0, filtered.len(), |mut row| {
                    let ev = &app.bus_events[filtered[row.index()]];
                    let (inst_lbl, gw_lbl, bus_lbl, pad_lbl) = ev.display_address_columns();
                    row.col(|ui| {
                        ui.monospace(format!("#{}", ev.seq));
                    });
                    row.col(|ui| {
                        ui.monospace(ev.timestamp.format("%H:%M:%S%.3f").to_string());
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(inst_lbl).strong().size(12.2));
                    });
                    row.col(|ui| {
                        ui.monospace(gw_lbl);
                    });
                    row.col(|ui| {
                        ui.monospace(bus_lbl);
                    });
                    row.col(|ui| {
                        ui.label(
                            RichText::new(pad_lbl)
                                .monospace()
                                .strong()
                                .color(pal.accent_fg()),
                        );
                    });
                    row.col(|ui| {
                        let col = pal.bus_dir_color(ev.direction);
                        ui.label(
                            RichText::new(format!("{:?}", ev.direction))
                                .monospace()
                                .strong()
                                .color(col),
                        );
                    });
                    row.col(|ui| {
                        ui.monospace(format_elapsed_us(ev.elapsed_us));
                    });
                    row.col(|ui| {
                        let clean = ev.payload.replace('\n', "\\n").replace('\r', "\\r");
                        ui.monospace(if ev.eoi {
                            format!("{clean}   [EOI]")
                        } else {
                            clean
                        });
                    });
                });
            });
    }

    fn show_activity_log(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Session Activity, Backup & Fault History").strong());
            if ui.button("Save Debug Log (.log)").clicked() {
                let _ = app.save_diagnostic_log_file();
            }
            if ui.button("Clear Log").clicked() {
                app.activity_log.clear();
            }
        });
        ui.add_space(6.0);

        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(105.0))
            .column(Column::initial(85.0))
            .column(Column::remainder())
            .header(26.0, |mut h| {
                for col in ["UTC Time", "Level", "Event Detail"] {
                    h.col(|ui| {
                        ui.label(RichText::new(col).strong().color(pal.text_secondary));
                    });
                }
            })
            .body(|body| {
                body.rows(24.0, app.activity_log.len(), |mut row| {
                    let (ts, lvl, msg) = &app.activity_log[row.index()];
                    row.col(|ui| {
                        ui.monospace(ts.format("%H:%M:%S%.3f").to_string());
                    });
                    row.col(|ui| {
                        let (lbl, col) = match lvl {
                            LogLevel::Info => ("INFO", pal.pass),
                            LogLevel::Success => ("OK", pal.good),
                            LogLevel::Warn => ("WARN", pal.weak),
                            LogLevel::Error => ("ERROR", pal.bad),
                        };
                        draw_pill(ui, lbl, Color32::WHITE, col);
                    });
                    row.col(|ui| {
                        ui.label(msg);
                    });
                });
            });
    }
}
