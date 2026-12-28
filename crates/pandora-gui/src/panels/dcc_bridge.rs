//! Dedicated Measurements International Model 6010B Direct Current Comparator (DCC)
//! Resistance Bridge Workspace Tab (`WorkspaceTab::DccBridge`).

use crate::app::{Cal5700App, EndpointFormState};
use crate::theme::{card_frame, draw_pill, Palette};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use pandora_core::EngineCommand;

pub struct DccBridgePanel;

impl DccBridgePanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("MIL 6010B DCC Resistance Bridge")
                    .size(19.0)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(8.0);
            if app.mil6010b_running {
                draw_pill(ui, "MEASURING", Color32::WHITE, pal.accent);
            } else if app.mil6010b_state.connected {
                draw_pill(ui, "STANDBY / READY", Color32::WHITE, pal.good);
            } else {
                draw_pill(ui, "IDLE", pal.text_primary, pal.card_alt_bg);
            }
            if app.config.mil6010b_in_main_sequencer {
                draw_pill(
                    ui,
                    "Also Exposed in Main Sequencer (Option A)",
                    Color32::WHITE,
                    Color32::from_rgb(14, 116, 144),
                );
            }
        });
        ui.label(
            RichText::new(
                "Dedicated Direct Current Comparator (DCC) ratio & resistance bridge control (`S`, `Q`, `I`, `T`, `A`, `B`, `M`, `J`). To also test MIL 6010B inside the Main Sequencer, enable the toggle in the Options drawer.",
            )
            .size(12.2)
            .color(pal.text_muted),
        );
        ui.add_space(10.0);

        // Two-column top layout: Connection & Bridge Setup
        ui.columns(2, |cols| {
            // Card 1: MIL 6010B Endpoint & Quick Bus Actions
            card_frame(pal).show(&mut cols[0], |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("1. MIL 6010B Connection (Default GPIB PAD 15)")
                        .size(14.5)
                        .strong(),
                );
                ui.add_space(6.0);

                let backends = [
                    "VISA (NI/Keysight)",
                    "Prologix Ethernet",
                    "Prologix USB",
                    "VXI-11 LAN (E5810A)",
                    "Simulated (MIL 6010B)",
                    "LXI Raw TCP",
                    "LXI VXI-11",
                ];
                let idx = app.mil6010b_ep_form.backend_idx.min(backends.len() - 1);
                egui::ComboBox::from_id_salt("mil6010b_backend_combo")
                    .selected_text(backends[idx])
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for (i, label) in backends.iter().enumerate() {
                            if ui
                                .selectable_value(&mut app.mil6010b_ep_form.backend_idx, i, *label)
                                .changed()
                                && i == 4
                            {
                                app.mil6010b_ep_form.sim_profile = "mil6010b".to_string();
                                app.mil6010b_ep_form.sim_pad =
                                    pandora_instruments::MIL6010B_DEFAULT_GPIB_PAD;
                            }
                        }
                    });
                ui.add_space(6.0);

                egui::Grid::new("mil6010b_ep_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| match app.mil6010b_ep_form.backend_idx {
                        0 => {
                            ui.label("VISA Resource:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.mil6010b_ep_form.visa_resource)
                                    .desired_width(210.0),
                            );
                            ui.end_row();
                        }
                        1 => {
                            ui.label("Host / IP:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.mil6010b_ep_form.prologix_host)
                                    .desired_width(170.0),
                            );
                            ui.end_row();
                            ui.label("Port / GPIB PAD:");
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::DragValue::new(&mut app.mil6010b_ep_form.prologix_port)
                                        .range(1..=65535),
                                );
                                ui.label("PAD:");
                                ui.add(
                                    egui::DragValue::new(&mut app.mil6010b_ep_form.prologix_pad)
                                        .range(0..=30),
                                );
                            });
                            ui.end_row();
                        }
                        2 => {
                            ui.label("Serial Port:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.mil6010b_ep_form.usb_port_name)
                                    .desired_width(150.0),
                            );
                            ui.end_row();
                            ui.label("GPIB PAD:");
                            ui.add(
                                egui::DragValue::new(&mut app.mil6010b_ep_form.usb_pad)
                                    .range(0..=30),
                            );
                            ui.end_row();
                        }
                        3 => {
                            ui.label("VXI-11 Host:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.mil6010b_ep_form.vxi11_host)
                                    .desired_width(170.0),
                            );
                            ui.end_row();
                            ui.label("Interface / PAD:");
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(
                                        &mut app.mil6010b_ep_form.vxi11_interface,
                                    )
                                    .desired_width(80.0),
                                );
                                ui.label("PAD:");
                                ui.add(
                                    egui::DragValue::new(&mut app.mil6010b_ep_form.vxi11_pad)
                                        .range(0..=30),
                                );
                            });
                            ui.end_row();
                        }
                        4 => {
                            ui.label("Sim Profile:");
                            ui.label(
                                RichText::new("Simulated MIL 6010B DCC Bridge (PAD 15)")
                                    .color(pal.accent),
                            );
                            ui.end_row();
                        }
                        _ => {
                            ui.label("LXI Host / Port:");
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.mil6010b_ep_form.lxi_host)
                                        .desired_width(140.0),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut app.mil6010b_ep_form.lxi_port)
                                        .range(1..=65535),
                                );
                            });
                            ui.end_row();
                        }
                    });

                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!app.mil6010b_running, egui::Button::new("Query Status (Q)"))
                        .clicked()
                    {
                        let ep = app.mil6010b_ep_form.to_endpoint();
                        app.config.mil6010b_endpoint = Some(ep.clone());
                        let _ = app
                            .channels
                            .cmd_tx
                            .send(EngineCommand::QueryMil6010bStatus { endpoint: ep });
                    }
                    if ui
                        .add_enabled(!app.mil6010b_running, egui::Button::new("Standby (S)"))
                        .clicked()
                    {
                        let ep = app.mil6010b_ep_form.to_endpoint();
                        app.config.mil6010b_endpoint = Some(ep.clone());
                        let _ = app
                            .channels
                            .cmd_tx
                            .send(EngineCommand::StandbyMil6010b { endpoint: ep });
                    }
                    if ui.button("Use Simulated 6010B").clicked() {
                        app.mil6010b_ep_form = EndpointFormState::default_mil6010b(true);
                        app.config.mil6010b_endpoint = Some(app.mil6010b_ep_form.to_endpoint());
                    }
                });
                if !app.mil6010b_state.status_raw.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "Last Status (Q): `{}`",
                            app.mil6010b_state.status_raw
                        ))
                        .size(12.0)
                        .color(pal.text_secondary),
                    );
                }
                if let Some(ref msg) = app.mil6010b_last_status {
                    ui.add_space(2.0);
                    ui.label(RichText::new(msg).size(11.8).color(pal.text_muted));
                }
            });

            // Card 2: Bridge Measurement Parameters
            card_frame(pal).show(&mut cols[1], |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("2. Bridge Measurement Parameters")
                        .size(14.5)
                        .strong(),
                );
                ui.add_space(6.0);
                let cfg = &mut app.config.mil6010b_config;
                egui::Grid::new("mil6010b_cfg_grid")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Reference Standard Rs (A):");
                        ui.add(
                            egui::DragValue::new(&mut cfg.rs_ohms)
                                .speed(1e-4)
                                .range(1e-4..=1e9)
                                .fixed_decimals(6)
                                .suffix(" Ω"),
                        );
                        ui.end_row();

                        ui.label("Unknown Nominal Rx (B):");
                        ui.add(
                            egui::DragValue::new(&mut cfg.rx_nominal_ohms)
                                .speed(1e-4)
                                .range(1e-4..=1e9)
                                .fixed_decimals(6)
                                .suffix(" Ω"),
                        );
                        ui.end_row();

                        ui.label("Test Current Ix (I):");
                        ui.add(
                            egui::DragValue::new(&mut cfg.ix_ma)
                                .speed(0.1)
                                .range(
                                    pandora_instruments::MIL6010B_MIN_IX_MA
                                        ..=pandora_instruments::MIL6010B_MAX_IX_MA,
                                )
                                .fixed_decimals(3)
                                .suffix(" mA"),
                        );
                        ui.end_row();

                        ui.label("Reversal Period T (T):");
                        ui.add(
                            egui::DragValue::new(&mut cfg.reversal_time_secs)
                                .range(2..=999)
                                .suffix(" s"),
                        );
                        ui.end_row();

                        ui.label("Measurement / Stats Count (M / J):");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut cfg.meas_count)
                                    .range(1..=100_000)
                                    .prefix("M="),
                            );
                            ui.add(
                                egui::DragValue::new(&mut cfg.stat_count)
                                    .range(1..=100_000)
                                    .prefix("J="),
                            );
                        });
                        ui.end_row();

                        ui.label("Samples to Acquire:");
                        ui.add(
                            egui::DragValue::new(&mut app.mil6010b_target_samples)
                                .range(1..=10_000),
                        );
                        ui.end_row();
                    });

                ui.add_space(4.0);
                ui.checkbox(
                    &mut cfg.output_is_ratio,
                    "Bridge outputs Rx / Rs Ratio (uncheck for direct Rx Ω output)",
                );
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    let start_btn = egui::Button::new(
                        RichText::new("Start DCC Bridge Run")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.accent)
                    .min_size(egui::vec2(170.0, 34.0));
                    if ui.add_enabled(!app.mil6010b_running, start_btn).clicked() {
                        let ep = app.mil6010b_ep_form.to_endpoint();
                        app.config.mil6010b_endpoint = Some(ep.clone());
                        app.mil6010b_samples.clear();
                        app.mil6010b_running = true;
                        app.mil6010b_last_status =
                            Some("Starting MIL 6010B measurement batch...".to_string());
                        let _ = app.channels.cmd_tx.send(EngineCommand::StartMil6010bRun {
                            endpoint: ep,
                            bridge_config: app.config.mil6010b_config.clone(),
                            target_samples: app.mil6010b_target_samples,
                        });
                    }
                    let stop_btn = egui::Button::new(
                        RichText::new("Stop & Standby")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.hv_danger)
                    .min_size(egui::vec2(130.0, 34.0));
                    if ui.add_enabled(app.mil6010b_running, stop_btn).clicked() {
                        let _ = app.channels.cmd_tx.send(EngineCommand::EmergencyStandby);
                    }
                });
            });
        });

        ui.add_space(10.0);

        // Live VFD-Style Readout & Rolling Statistics Card
        Frame::NONE
            .fill(if pal.is_dark {
                Color32::from_rgb(12, 18, 28)
            } else {
                Color32::from_rgb(241, 245, 249)
            })
            .stroke(Stroke::new(1.2_f32, pal.border_strong))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let st = &app.mil6010b_state;
                ui.columns(2, |cols| {
                    // Left: Primary Reading
                    if let Some(ref rdg) = st.latest_reading {
                        cols[0].label(
                            RichText::new(format!("{:.8} Ω", rdg.rx_ohms))
                                .size(28.0)
                                .monospace()
                                .strong()
                                .color(pal.good),
                        );
                        cols[0].label(
                            RichText::new(format!(
                                "Ratio Rx/Rs: {:.9}   •   Dev: {:+.3} ppm   •   Sample #{}/{}",
                                rdg.ratio,
                                rdg.deviation_ppm,
                                rdg.sample_index,
                                app.mil6010b_target_samples
                            ))
                            .size(12.5)
                            .monospace()
                            .color(pal.text_secondary),
                        );
                    } else {
                        cols[0].label(
                            RichText::new("— . — — — — — —  Ω")
                                .size(26.0)
                                .monospace()
                                .color(pal.text_muted),
                        );
                        cols[0].label(
                            RichText::new("No MIL 6010B samples acquired yet")
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                    }

                    // Right: Rolling Statistics
                    egui::Grid::new("mil6010b_stats_grid")
                        .num_columns(3)
                        .spacing([14.0, 4.0])
                        .show(&mut cols[1], |ui| {
                            let fmt_opt = |v: Option<f64>, dec: usize, unit: &str| match v {
                                Some(x) => format!("{x:.dec$} {unit}"),
                                None => "—".to_string(),
                            };
                            ui.label(RichText::new("MEAN").size(11.5).color(pal.text_muted));
                            ui.label(
                                RichText::new(fmt_opt(st.rolling_mean_ohms, 8, "Ω")).monospace(),
                            );
                            ui.label(
                                RichText::new(fmt_opt(st.rolling_mean_ppm, 3, "ppm")).monospace(),
                            );
                            ui.end_row();

                            ui.label(RichText::new("MEDIAN").size(11.5).color(pal.text_muted));
                            ui.label(
                                RichText::new(fmt_opt(st.rolling_median_ohms, 8, "Ω")).monospace(),
                            );
                            ui.label("");
                            ui.end_row();

                            ui.label(RichText::new("STDDEV").size(11.5).color(pal.text_muted));
                            ui.label(
                                RichText::new(fmt_opt(st.rolling_stdev_ohms, 9, "Ω")).monospace(),
                            );
                            ui.label(
                                RichText::new(fmt_opt(st.rolling_stdev_ppm, 3, "ppm")).monospace(),
                            );
                            ui.end_row();

                            ui.label(RichText::new("MIN / MAX").size(11.5).color(pal.text_muted));
                            ui.label(
                                RichText::new(fmt_opt(st.rolling_min_ohms, 8, "Ω")).monospace(),
                            );
                            ui.label(
                                RichText::new(fmt_opt(st.rolling_max_ohms, 8, "Ω")).monospace(),
                            );
                            ui.end_row();
                        });
                });
            });

        ui.add_space(10.0);

        // Sample Table & CSV Export
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Acquired DCC Bridge Samples ({})",
                        app.mil6010b_samples.len()
                    ))
                    .size(14.0)
                    .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !app.mil6010b_samples.is_empty(),
                            egui::Button::new("Export CSV"),
                        )
                        .clicked()
                    {
                        let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
                        let out_path = app
                            .config
                            .output_dir
                            .join(format!("mil6010b_dcc_{ts}.csv"));
                        let _ = std::fs::create_dir_all(&app.config.output_dir);
                        let mut csv = String::from(
                            "sample_index,timestamp_utc,raw_reply,ratio_rx_rs,rx_ohms,deviation_ppm\n",
                        );
                        for s in &app.mil6010b_samples {
                            csv.push_str(&format!(
                                "{},{},\"{}\",{:.10},{:.10},{:.4}\n",
                                s.sample_index,
                                s.timestamp.to_rfc3339(),
                                s.raw_reply,
                                s.ratio,
                                s.rx_ohms,
                                s.deviation_ppm
                            ));
                        }
                        match std::fs::write(&out_path, csv) {
                            Ok(()) => {
                                app.mil6010b_last_status =
                                    Some(format!("Exported CSV -> {}", out_path.display()));
                            }
                            Err(e) => {
                                app.mil6010b_last_status = Some(format!("CSV export failed: {e}"));
                            }
                        }
                    }
                    if ui
                        .add_enabled(
                            !app.mil6010b_samples.is_empty() && !app.mil6010b_running,
                            egui::Button::new("Clear Table"),
                        )
                        .clicked()
                    {
                        app.mil6010b_samples.clear();
                    }
                });
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    egui::Grid::new("mil6010b_samples_table")
                        .striped(true)
                        .num_columns(5)
                        .spacing([16.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("#").strong());
                            ui.label(RichText::new("UTC Time").strong());
                            ui.label(RichText::new("Ratio (Rx/Rs)").strong());
                            ui.label(RichText::new("Rx (Ω)").strong());
                            ui.label(RichText::new("Dev (ppm)").strong());
                            ui.end_row();
                            for s in app.mil6010b_samples.iter().rev().take(200) {
                                ui.label(RichText::new(s.sample_index.to_string()).monospace());
                                ui.label(
                                    RichText::new(s.timestamp.format("%H:%M:%S").to_string())
                                        .monospace(),
                                );
                                ui.label(RichText::new(format!("{:.9}", s.ratio)).monospace());
                                ui.label(RichText::new(format!("{:.8}", s.rx_ohms)).monospace());
                                ui.label(
                                    RichText::new(format!("{:+.3}", s.deviation_ppm)).monospace(),
                                );
                                ui.end_row();
                            }
                        });
                });
        });
    }
}
