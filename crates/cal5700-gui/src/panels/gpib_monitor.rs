//! Workspace 5: Live GPIB Bus Monitor, Activity/Fault Log & Safe Read-Only Query Console.

use crate::app::Cal5700App;
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::{EngineCommand, LogLevel};
use cal5700_transport::BusDirection;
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
                        "Inspect every IEEE-488 command/response frame with microsecond timing, or issue read-only diagnostic queries.",
                    )
                    .color(pal.text_secondary),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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

        ui.add_space(10.0);

        let bottom_console_h = 104.0_f32;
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

        // Bottom Safe Read-Only Query Console Card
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

                ui.label(RichText::new("Quick Presets:").size(12.5).color(pal.text_muted));
                let presets: &[(&str, &str)] = if app.console_target_is_meter {
                    &[
                        ("ID?", "ID?"),
                        ("REV?", "REV?"),
                        ("TEMP?", "TEMP?"),
                        ("CALNUM?", "CALNUM?"),
                        ("ERRSTR?", "ERRSTR?"),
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
                        app.sync_config_from_forms();
                        let _ = app.channels.cmd_tx.send(EngineCommand::ManualReadOnlyQuery {
                            config: app.config.clone(),
                            target_is_meter: app.console_target_is_meter,
                            query: app.console_query.clone(),
                        });
                    }
                }
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("gpib_q_tgt")
                    .selected_text(if app.console_target_is_meter {
                        "Target: HP 3458A (HPL)"
                    } else {
                        "Target: Fluke 5700/5720A"
                    })
                    .width(195.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut app.console_target_is_meter,
                            false,
                            "Target: Fluke 5700/5720A",
                        );
                        ui.selectable_value(
                            &mut app.console_target_is_meter,
                            true,
                            "Target: HP 3458A (HPL)",
                        );
                    });

                let resp = ui.add(
                    egui::TextEdit::singleline(&mut app.console_query)
                        .hint_text("Enter read-only query, e.g. *IDN? or TEMP?")
                        .desired_width(240.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let send_btn = egui::Button::new(
                    RichText::new("Send Query").strong().color(Color32::WHITE),
                )
                .fill(pal.accent);
                if ui.add(send_btn).clicked() || enter {
                    app.sync_config_from_forms();
                    let _ = app.channels.cmd_tx.send(EngineCommand::ManualReadOnlyQuery {
                        config: app.config.clone(),
                        target_is_meter: app.console_target_is_meter,
                        query: app.console_query.clone(),
                    });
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
                                "State-changing commands (OPER, OUT, CAL_STORE, ACAL) are blocked automatically here.",
                            )
                            .size(12.0)
                            .color(pal.text_muted),
                        );
                    }
                }
            });
        });
    }

    fn show_bus_trace(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut app.gpib_paused, "Pause Capture");
            if ui.button("Clear Trace").clicked() {
                app.bus_events.clear();
            }

            ui.separator();
            egui::ComboBox::from_id_salt("gpib_tgt_flt")
                .selected_text(match app.gpib_target_filter {
                    1 => "Instrument: Calibrator",
                    2 => "Instrument: HP 3458A",
                    _ => "Instrument: All",
                })
                .width(165.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut app.gpib_target_filter, 0, "Instrument: All");
                    ui.selectable_value(&mut app.gpib_target_filter, 1, "Instrument: Calibrator");
                    ui.selectable_value(&mut app.gpib_target_filter, 2, "Instrument: HP 3458A");
                });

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
                    .hint_text("Filter payload...")
                    .desired_width(140.0),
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
            ui.add(egui::TextEdit::singleline(&mut app.journal_path).desired_width(170.0));
        });

        ui.add_space(6.0);

        let needle = app.gpib_search.trim().to_ascii_lowercase();
        let filtered: Vec<usize> = app
            .bus_events
            .iter()
            .enumerate()
            .filter(|(_, ev)| {
                let tgt_ok = match app.gpib_target_filter {
                    1 => {
                        ev.target.contains("5700")
                            || ev.target.contains("5720")
                            || ev.target.contains("5730")
                            || ev.target.contains("cal")
                    }
                    2 => ev.target.contains("3458") || ev.target.contains("meter"),
                    _ => true,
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
                    || ev.target.to_ascii_lowercase().contains(&needle);
                tgt_ok && dir_ok && txt_ok
            })
            .map(|(i, _)| i)
            .collect();

        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(58.0))
            .column(Column::initial(98.0))
            .column(Column::initial(78.0))
            .column(Column::initial(104.0))
            .column(Column::initial(102.0))
            .column(Column::initial(78.0))
            .column(Column::remainder())
            .header(26.0, |mut h| {
                for col in [
                    "Seq #",
                    "Timestamp",
                    "Backend",
                    "Instrument",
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
                    row.col(|ui| {
                        ui.monospace(format!("#{}", ev.seq));
                    });
                    row.col(|ui| {
                        ui.monospace(ev.timestamp.format("%H:%M:%S%.3f").to_string());
                    });
                    row.col(|ui| {
                        ui.monospace(&ev.backend);
                    });
                    row.col(|ui| {
                        ui.monospace(&ev.target);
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
