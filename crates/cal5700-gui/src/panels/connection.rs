//! Workspace 1: Bench Connection & Gateway Setup.
//! Clean two-card instrument configuration with Quick-Start Presets, Host VISA Discovery,
//! and optional Virtual Bench Simulation controls.

use crate::app::{Cal5700App, EndpointFormState, WorkspaceTab};
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::manual_specs::Meter3458ARefTier;
use cal5700_core::EngineCommand;
use cal5700_instruments::MeterOcompMode;
use cal5700_transport::{DiscoveredResource, EndpointConfig};
use eframe::egui::{self, Color32, RichText};

pub struct ConnectionPanel;

const BACKEND_CHOICES: [(&str, &str); 5] = [
    (
        "Host VISA (Default — visa64.dll)",
        "Uses installed NI-VISA or Keysight VISA runtime on this PC (GPIB cards, USB-GPIB, VXI-11).",
    ),
    (
        "Prologix Ethernet (TCP)",
        "Direct TCP socket to Prologix GPIB-ETHERNET controller (++auto 0 multiplexed).",
    ),
    (
        "Prologix USB / AR488 (Serial COM)",
        "Direct USB virtual COM port adapter speaking Prologix commands (++auto 0).",
    ),
    (
        "VXI-11 LAN Gateway (E5810A / E2050A)",
        "Pure-Rust ONC-RPC client direct to a LAN/GPIB gateway without requiring VISA.",
    ),
    (
        "Simulated Virtual Bench (Offline)",
        "Built-in behavioral calibrator and reference DMM model for testing workflows and graphing offline.",
    ),
];

impl ConnectionPanel {
    #[allow(clippy::too_many_arguments)]
    fn show_endpoint_card(
        ui: &mut egui::Ui,
        pal: &Palette,
        id_prefix: &str,
        title: &str,
        subtitle: &str,
        visa_hint: &str,
        connected_badge: Option<String>,
        form: &mut EndpointFormState,
        discovered_visa: &[DiscoveredResource],
    ) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (badge, badge_fg, badge_bg) = match &connected_badge {
                Some(lbl) => (lbl.as_str(), Color32::WHITE, pal.good),
                None => ("Not Polled", pal.text_muted, pal.card_alt_bg),
            };
            let width = |text: &str, size: f32| {
                ui.painter()
                    .layout_no_wrap(
                        text.to_string(),
                        egui::FontId::proportional(size),
                        pal.text_muted,
                    )
                    .size()
                    .x
            };
            // Beside the title while the title keeps its line; otherwise above it, never
            // squeezing it into broken words. 24.0 is the pill padding plus the gap.
            let beside = width(title, 16.5) + width(badge, 12.0) + 24.0 <= ui.available_width();
            if beside {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    draw_pill(ui, badge, badge_fg, badge_bg);
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.label(RichText::new(title).size(16.5).strong());
                        ui.label(RichText::new(subtitle).size(12.5).color(pal.text_muted));
                    });
                });
            } else {
                draw_pill(ui, badge, badge_fg, badge_bg);
                ui.label(RichText::new(title).size(16.5).strong());
                ui.label(RichText::new(subtitle).size(12.5).color(pal.text_muted));
            }

            ui.add_space(10.0);
            ui.label(RichText::new("Transport Backend").strong());
            let idx = form.backend_idx.min(4);
            egui::ComboBox::from_id_salt(format!("{id_prefix}_backend"))
                .selected_text(BACKEND_CHOICES[idx].0)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (i, (name, _desc)) in BACKEND_CHOICES.iter().enumerate() {
                        ui.selectable_value(&mut form.backend_idx, i, *name);
                    }
                });
            ui.label(
                RichText::new(BACKEND_CHOICES[form.backend_idx.min(4)].1)
                    .size(12.0)
                    .color(pal.text_muted),
            );

            ui.add_space(10.0);
            match form.backend_idx {
                0 => {
                    ui.label(RichText::new("VISA Resource String").strong());
                    ui.add(
                        egui::TextEdit::singleline(&mut form.visa_resource)
                            .hint_text(visa_hint)
                            .desired_width(ui.available_width()),
                    );
                    if !discovered_visa.is_empty() {
                        ui.add_space(4.0);
                        egui::ComboBox::from_id_salt(format!("{id_prefix}_visa_pick"))
                            .selected_text("Choose from discovered Host VISA instruments...")
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                for r in discovered_visa {
                                    if let EndpointConfig::Visa { ref resource } = r.endpoint {
                                        if ui.selectable_label(false, &r.label).clicked() {
                                            form.visa_resource = resource.clone();
                                        }
                                    }
                                }
                            });
                    }
                }
                1 => {
                    egui::Grid::new(format!("{id_prefix}_plx_tcp_grid"))
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Gateway Host / IP:");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.prologix_host)
                                    .desired_width(180.0),
                            );
                            ui.end_row();

                            ui.label("TCP Port:");
                            ui.add(egui::DragValue::new(&mut form.prologix_port).range(1..=65535));
                            ui.end_row();

                            ui.label("GPIB Primary Address (PAD):");
                            ui.add(egui::DragValue::new(&mut form.prologix_pad).range(0..=30));
                            ui.end_row();

                            ui.checkbox(&mut form.prologix_sad_enabled, "Secondary Address (SAD):");
                            if form.prologix_sad_enabled {
                                ui.add(
                                    egui::DragValue::new(&mut form.prologix_sad).range(96..=126),
                                );
                            } else {
                                ui.label(
                                    RichText::new("Disabled").size(12.5).color(pal.text_muted),
                                );
                            }
                            ui.end_row();
                        });
                }
                2 => {
                    egui::Grid::new(format!("{id_prefix}_plx_usb_grid"))
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Serial / COM Port:");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.usb_port_name)
                                    .desired_width(120.0),
                            );
                            ui.end_row();

                            ui.label("Baud Rate:");
                            ui.add(
                                egui::DragValue::new(&mut form.usb_baud_rate)
                                    .range(9600..=4_000_000),
                            );
                            ui.end_row();

                            ui.label("GPIB Primary Address (PAD):");
                            ui.add(egui::DragValue::new(&mut form.usb_pad).range(0..=30));
                            ui.end_row();
                        });
                }
                3 => {
                    egui::Grid::new(format!("{id_prefix}_vxi11_grid"))
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("VXI-11 Gateway Host:");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.vxi11_host)
                                    .hint_text("hostname or IP")
                                    .desired_width(180.0),
                            );
                            ui.end_row();

                            ui.label("GPIB Bus Interface:");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.vxi11_interface)
                                    .desired_width(100.0),
                            );
                            ui.end_row();

                            ui.label("GPIB Primary Address (PAD):");
                            ui.add(egui::DragValue::new(&mut form.vxi11_pad).range(0..=30));
                            ui.end_row();
                        });
                }
                _ => {
                    egui::Grid::new(format!("{id_prefix}_sim_grid"))
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Simulation Profile:");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.sim_profile)
                                    .desired_width(160.0),
                            );
                            ui.end_row();

                            ui.label("Simulated GPIB Address:");
                            ui.add(egui::DragValue::new(&mut form.sim_pad).range(0..=30));
                            ui.end_row();
                        });
                }
            }
        });
    }

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Connect the bench").size(30.0).strong());
                ui.label("Select the source and reference, then verify their connections.");
                ui.add_space(12.0);
                let cal_badge = app
                    .calibrator_state
                    .as_ref()
                    .map(|s| format!("Connected • SN {}", s.serial));
                let meter_badge = app
                    .meter_state
                    .as_ref()
                    .map(|s| format!("Connected • {}", s.id_string));

                let cal_form_before = app.cal_ep_form.clone();
                let meter_form_before = app.meter_ep_form.clone();
                let m5790a_form_before = app.meter_5790a_form.clone();

                let is_datron = app.flavor == crate::AppFlavor::Datron4708;
                let (cal_sub, cal_visa_hint) = if is_datron {
                    (
                        "Datron / Wavetek 4708 or 4808 Multifunction Standard",
                        "e.g. GPIB0::16::INSTR",
                    )
                } else {
                    (
                        "Fluke 5700A, 5720A, or 5730A (+ 5725A Amplifier)",
                        "e.g. GPIB0::4::INSTR",
                    )
                };
                ui.columns(2, |cols| {
                    Self::show_endpoint_card(
                        &mut cols[0],
                        pal,
                        "cal",
                        "1. Source Calibrator (UUT)",
                        cal_sub,
                        cal_visa_hint,
                        cal_badge,
                        &mut app.cal_ep_form,
                        &app.discovered_visa,
                    );
                    cols[1].vertical(|ui| {
                        Self::show_endpoint_card(
                            ui,
                            pal,
                            "dmm",
                            "2. Reference Multimeter",
                            "HP / Agilent / Keysight 3458A (HPL Protocol)",
                            "e.g. GPIB0::22::INSTR",
                            meter_badge,
                            &mut app.meter_ep_form,
                            &app.discovered_visa,
                        );
                    });
                });
                ui.add_space(10.0);

                if !is_datron {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut app.meter_5790a_enabled, RichText::new("3. Fluke 5790A AC Measurement Standard (Optional / Extended ACV & ACI)").strong());
                    });
                    if app.meter_5790a_enabled {
                        ui.add_space(4.0);
                        let m5790a_badge = app.meter_5790a_state.as_ref().map(|s| format!("Connected • SN {}", s.serial));
                        Self::show_endpoint_card(
                            ui,
                            pal,
                            "dmm_5790a",
                            "Fluke 5790A AC Measurement Standard",
                            "Fluke 5790A AC Voltmeter (Secondary ACV/ACI Reference)",
                            "e.g. GPIB0::6::INSTR",
                            m5790a_badge,
                            &mut app.meter_5790a_form,
                            &app.discovered_visa,
                        );
                    }
                }

                if app.cal_ep_form != cal_form_before {
                    if let Some(ref mut cs) = app.calibrator_state {
                        cs.state_certainty = cal5700_instruments::HardwareStateCertainty::Unknown { reason: "Endpoint modified — Poll Bench to verify".into() };
                    } else {
                        app.calibrator_unknown_reason = Some("Endpoint modified — Poll Bench to verify".into());
                    }
                }
                if app.meter_ep_form != meter_form_before {
                    if let Some(ref mut ms) = app.meter_state {
                        ms.state_certainty = cal5700_instruments::HardwareStateCertainty::Unknown { reason: "Endpoint modified — Poll Bench to verify".into() };
                    }
                }
                if app.meter_5790a_form != m5790a_form_before {
                    if let Some(ref mut fs) = app.meter_5790a_state {
                        fs.state_certainty = cal5700_instruments::HardwareStateCertainty::Unknown { reason: "Endpoint modified — Poll Bench to verify".into() };
                    }
                }

                ui.add_space(10.0);
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("HP 3458A Metrology Settings").size(14.5).strong());
                    ui.add_space(6.0);
                    egui::Grid::new("conn_3458a_settings_grid")
                        .num_columns(2)
                        .spacing([12.0, 7.0])
                        .show(ui, |ui| {
                            ui.label("Reference Spec Tier:");
                            egui::ComboBox::from_id_salt("conn_3458a_ref_tier")
                                .selected_text(app.config.meter_ref_tier.label())
                                .width(235.0)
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
                                });
                            ui.end_row();

                            ui.label("4W Ohms OCOMP & DELAY:");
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
                                    egui::DragValue::new(&mut app.config.meter_ocomp_delay_secs)
                                        .speed(0.05)
                                        .range(0.0..=5.0)
                                        .fixed_decimals(2)
                                        .prefix("DELAY ")
                                        .suffix(" s"),
                                );
                            });
                            ui.end_row();
                        });
                });
                app.sync_config_from_forms();

                ui.add_space(14.0);

                // Primary Connect & Verify Action Card
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let connect_btn = egui::Button::new(
                            RichText::new("Connect & Verify Both Instruments")
                                .size(15.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.accent)
                        .min_size(egui::vec2(290.0, 42.0));

                        if ui.add(connect_btn).clicked() {
                            app.sync_config_from_forms();
                            app.persist_local_state();
                            let _ = app.channels.cmd_tx.send(EngineCommand::ConnectAndPoll {
                                config: app.config.clone(),
                            });
                        }

                        let precheck_btn = egui::Button::new(
                            RichText::new("Pre-Check Handshake & Bus Latency").size(14.5)
                        ).min_size(egui::vec2(260.0, 42.0));
                        if ui.add(precheck_btn).clicked() {
                            app.sync_config_from_forms();
                            let _ = app.channels.cmd_tx.send(EngineCommand::PrecheckBench {
                                config: app.config.clone(),
                            });
                        }

                        let scanner_btn = egui::Button::new(
                            RichText::new("Open GPIB Bus Scanner...").size(14.5)
                        ).min_size(egui::vec2(200.0, 42.0));
                        if ui.add(scanner_btn).clicked() {
                            app.monitor_subtab = 1; // Index 1 is GPIB Bus Scanner
                            app.active_workspace = WorkspaceTab::GpibMonitor;
                        }

                        let any_connected =
                            app.calibrator_state.is_some() || app.meter_state.is_some() || app.meter_5790a_state.is_some();
                        let disc_btn = egui::Button::new(
                            RichText::new("Disconnect (Local)")
                                .size(14.5)
                                .strong()
                                .color(if any_connected {
                                    pal.text_primary
                                } else {
                                    pal.text_muted
                                }),
                        )
                        .min_size(egui::vec2(170.0, 42.0));
                        if ui
                            .add_enabled(any_connected, disc_btn)
                            .on_hover_text(
                                "Places calibrator in STBY, restores 3458A TARM AUTO, sends IEEE-488 GTL to unlock front panels, and closes pooled gateway handles",
                            )
                            .clicked()
                        {
                            app.sync_config_from_forms();
                            let _ = app.channels.cmd_tx.send(EngineCommand::DisconnectBench {
                                config: app.config.clone(),
                            });
                        }

                        if app.calibrator_state.is_some() && app.meter_state.is_some() {
                            let next_btn = egui::Button::new(
                                RichText::new("Continue to 2. Calibration & Verify  ->")
                                    .size(15.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.good)
                            .min_size(egui::vec2(280.0, 42.0));
                            if ui.add(next_btn).clicked() {
                                app.active_workspace = WorkspaceTab::Workflow;
                            }
                        } else {
                            ui.label(RichText::new("GPIB I/O Timeout:").strong());
                            ui.add(
                                egui::DragValue::new(&mut app.config.io_timeout_secs)
                                    .range(3..=120)
                                    .suffix(" s"),
                            );
                            ui.label(
                                RichText::new(if is_datron {
                                    "Non-invasive read-only R2D2 check (K0L0Q2=, V3=, V2=, X8=, ID?, TEMP? — never sends *IDN?)."
                                } else {
                                    "Non-invasive read-only check (*IDN?, *OPT?, ISR?, ID?, TEMP?)."
                                })
                                .color(pal.text_muted),
                            );
                        }
                    });
                });

                ui.collapsing("Saved setups and bus discovery", |ui| {
                // User-Defined Saved Bench Setups & Bus Tools
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Saved Bench Setups:").strong());
                        if app.profiles_store.bench_presets.is_empty() {
                            ui.label(
                                RichText::new(
                                    "None saved yet — configure your bench below, enter a name, and click Save.",
                                )
                                .size(12.5)
                                .color(pal.text_muted),
                            );
                        } else {
                            let names: Vec<String> = app
                                .profiles_store
                                .bench_presets
                                .iter()
                                .map(|p| p.name.clone())
                                .collect();
                            for (idx, name) in names.iter().enumerate() {
                                let is_active = app
                                    .bench_preset_name_input
                                    .trim()
                                    .eq_ignore_ascii_case(name);
                                if ui.selectable_label(is_active, name).clicked() {
                                    app.apply_saved_bench_preset(idx);
                                }
                            }
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Virtual Bench (Offline)").clicked() {
                                app.cal_ep_form = if is_datron {
                                    EndpointFormState::default_datron(true)
                                } else {
                                    EndpointFormState::default_calibrator(true)
                                };
                                app.meter_ep_form = EndpointFormState::default_meter(true);
                                app.config.auto_confirm_gates_in_sim = true;
                                app.sync_config_from_forms();
                            }
                            let factory_lbl = if is_datron {
                                "Factory Defaults (16 & 22)"
                            } else {
                                "Factory Defaults (4 & 22)"
                            };
                            if ui.button(factory_lbl).clicked() {
                                app.cal_ep_form = if is_datron {
                                    EndpointFormState::default_datron(false)
                                } else {
                                    EndpointFormState::default_calibrator(false)
                                };
                                app.meter_ep_form = EndpointFormState::default_meter(false);
                                app.sync_config_from_forms();
                            }
                            if ui.button("Scan Host VISA Bus").clicked() {
                                let _ = app.channels.cmd_tx.send(EngineCommand::ScanVisaResources);
                            }
                        });
                    });

                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Setup Name:");
                        ui.add(
                            egui::TextEdit::singleline(&mut app.bench_preset_name_input)
                                .hint_text("e.g. Lab Bench VISA or Prologix Rack")
                                .desired_width(230.0),
                        );
                        let can_save = !app.bench_preset_name_input.trim().is_empty();
                        if ui
                            .add_enabled(can_save, egui::Button::new("Save Bench Setup"))
                            .clicked()
                        {
                            app.save_current_bench_preset();
                        }
                        let entered = app.bench_preset_name_input.trim().to_string();
                        let exists = !entered.is_empty()
                            && app
                                .profiles_store
                                .bench_presets
                                .iter()
                                .any(|p| p.name.trim().eq_ignore_ascii_case(&entered));
                        if ui
                            .add_enabled(exists, egui::Button::new("Delete"))
                            .clicked()
                        {
                            app.delete_saved_bench_preset(&entered);
                        }
                        if let Some(ref note) = app.preset_status_note {
                            ui.label(RichText::new(note).size(12.0).color(pal.good));
                        }
                    });

                    if let Some(ref err) = app.visa_scan_error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("VISA Note: {err}")).color(pal.weak));
                    } else if !app.discovered_visa.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Found {} VISA instrument resource(s) — select from the dropdown below.",
                                app.discovered_visa.len()
                            ))
                            .color(pal.good),
                        );
                    }
                });

                ui.add_space(14.0);

                });
                // Optional Simulation Impairment Drawer when Simulated is active
                if app.cal_ep_form.backend_idx == 4 || app.meter_ep_form.backend_idx == 4 {
                    ui.add_space(14.0);
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Simulation Settings")
                                .size(15.5)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(
                                "Adjust virtual hardware behavior to test drift detection, 2.5σ outlier markers, and rear CAL switch locks.",
                            )
                            .size(12.5)
                            .color(pal.text_muted),
                        );
                        ui.add_space(8.0);

                        let mut changed = false;
                        ui.horizontal_wrapped(|ui| {
                            changed |= ui
                                .checkbox(
                                    &mut app.sim_knobs.fast_settle,
                                    "Fast Settling (skip multi-second delays)",
                                )
                                .changed();
                            app.config.sim_fast_settle = app.sim_knobs.fast_settle;
                            ui.checkbox(
                                &mut app.config.auto_confirm_gates_in_sim,
                                "Auto-Confirm Wiring Prompts in Simulation",
                            );
                            changed |= ui
                                .checkbox(
                                    &mut app.sim_knobs.cal_switch_enabled,
                                    "Rear CALIBRATION Switch = ENABLE",
                                )
                                .changed();
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            changed |= ui
                                .add(
                                    egui::Slider::new(&mut app.sim_knobs.ambient_temp_c, 18.0..=30.0)
                                        .text("Simulated Lab Temp (°C)"),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut app.sim_knobs.inject_linear_drift_ppm_per_read,
                                        -2.0..=2.0,
                                    )
                                    .text("Inject Linear Drift (ppm/sample)"),
                                )
                                .changed();
                            let mut out_on = app.sim_knobs.inject_outlier_every_n.is_some();
                            if ui
                                .checkbox(&mut out_on, "Inject >2.5σ Outlier Spike")
                                .changed()
                            {
                                app.sim_knobs.inject_outlier_every_n = out_on.then_some(6);
                                changed = true;
                            }
                        });
                        if changed {
                            let _ = app.channels.cmd_tx.send(EngineCommand::UpdateSimKnobs {
                                knobs: app.sim_knobs,
                            });
                        }
                    });
                }
            });
    }
}
