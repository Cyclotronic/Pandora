//! Workspace 1: Bench Connection & Gateway Setup.
//! Clean two-card primary instrument configuration (Source Calibrator + Reference Multimeter)
//! with inline Virtual Bench simulator profiles/options, a collapsible Optional Instruments &
//! Metrology Settings section, and the Connect & Verify bar.

use crate::app::{Cal5700App, EndpointFormState, GpibScannerReturnTarget, WorkspaceTab};
use crate::theme::{card_frame, draw_pill, Palette};
use crate::AppFlavor;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use pandora_core::manual_specs::Meter3458ARefTier;
use pandora_core::{CalibratorFamily, EngineCommand};
use pandora_instruments::MeterOcompMode;
use pandora_transport::{DiscoveredResource, EndpointConfig, LxiTerminator};

pub struct ConnectionPanel;

const BACKEND_CHOICES: [(&str, &str); 7] = [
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
    (
        "LXI Raw TCP Socket (Port 5025)",
        "Direct pure-Rust TCP SCPI socket (default port 5025) for LAN-attached LXI instruments without VISA.",
    ),
    (
        "LXI VXI-11 Direct (inst0)",
        "Pure-Rust ONC-RPC / VXI-11 direct to a LAN-attached LXI instrument (default device inst0) without VISA.",
    ),
];

const FLUKE_SIM_PROFILES: [(&str, &str, CalibratorFamily); 3] = [
    (
        "fluke5720a",
        "Fluke 5720A Series II (+ 5725A Amplifier)",
        CalibratorFamily::Fluke5720A,
    ),
    (
        "fluke5700a",
        "Fluke 5700A Multifunction Calibrator (+ 5725A)",
        CalibratorFamily::Fluke5700A,
    ),
    (
        "fluke5730a",
        "Fluke 5730A High-Performance Calibrator (+ 5725A)",
        CalibratorFamily::Fluke5730A,
    ),
];

const DATRON_SIM_PROFILES: [(&str, &str, CalibratorFamily); 2] = [
    (
        "4808",
        "Datron / Wavetek 4808 Multifunction Standard",
        CalibratorFamily::Datron4808,
    ),
    (
        "4708",
        "Datron 4708 Autocal Multifunction Standard",
        CalibratorFamily::Datron4708,
    ),
];

const HP3458A_SIM_PROFILES: [(&str, &str); 4] = [
    ("hp3458a_ref", "Reference Grade Opt 002 (+0.015 ppm/day)"),
    ("hp3458a_good", "Healthy Standard A3 (-0.042 ppm/day)"),
    ("hp3458a_sn18a", "SN 3458A-18A U180 Drift (+0.68 ppm/day)"),
    (
        "hp3458a_tempco",
        "Elevated Thermal Sensitivity (-0.62 ppm/°C)",
    ),
];

enum InlineSimSection {
    Calibrator { is_datron: bool },
    Meter3458A,
    Meter5790A,
}

enum EndpointCardAction {
    Validate { identify_display: bool },
    RestoreDisplay,
}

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
        enabled_opt: Option<(&mut bool, &str)>,
        user_tag: &mut String,
        user_tag_hint: &str,
        keep_display_name: &mut bool,
        probe_kind: pandora_instruments::InstrumentProbeKind,
        validation_result: Option<&pandora_instruments::InstrumentValidationResult>,
        validation_pending: bool,
        card_action: &mut Option<EndpointCardAction>,
        form: &mut EndpointFormState,
        discovered_visa: &[DiscoveredResource],
        inline_sim: InlineSimSection,
        cal_family: &mut CalibratorFamily,
        sim_knobs: &mut pandora_core::SimKnobs,
        auto_confirm_gates_in_sim: &mut bool,
        sim_knobs_dirty: &mut bool,
    ) -> bool {
        let mut meta_changed = false;
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let is_enabled = enabled_opt.as_ref().map_or(true, |(flag, _)| **flag);
            let (badge, badge_fg, badge_bg) = if !is_enabled {
                ("Disabled (5790A Mode)", pal.text_muted, pal.card_alt_bg)
            } else {
                match &connected_badge {
                    Some(lbl) => (lbl.as_str(), Color32::WHITE, pal.good),
                    None => ("Not Polled", pal.text_muted, pal.card_alt_bg),
                }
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

            if let Some((flag, toggle_lbl)) = enabled_opt {
                ui.add_space(6.0);
                if ui
                    .checkbox(flag, RichText::new(toggle_lbl).size(13.0).strong())
                    .changed()
                {
                    meta_changed = true;
                }
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("User tag:").size(12.5).strong());
                let tag_resp = ui.add(
                    egui::TextEdit::singleline(user_tag)
                        .hint_text(user_tag_hint)
                        .desired_width((ui.available_width() - 4.0).max(120.0)),
                );
                if tag_resp.lost_focus() || tag_resp.changed() {
                    meta_changed = true;
                }
            });

            if !is_enabled {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "HP 3458A disabled — Fluke 5790A AC/DC Transfer Mode active (DCV >= 600 µV, ACV, ACI; OHM / OHM 2W unavailable).",
                    )
                    .size(12.0)
                    .color(pal.text_muted),
                );
                return;
            }

            ui.add_space(8.0);
            ui.label(RichText::new("Transport Backend").strong());
            let idx = form.backend_idx.min(6);
            egui::ComboBox::from_id_salt(format!("{id_prefix}_backend"))
                .selected_text(BACKEND_CHOICES[idx].0)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (i, (name, _desc)) in BACKEND_CHOICES.iter().enumerate() {
                        if ui.selectable_value(&mut form.backend_idx, i, *name).changed() {
                            meta_changed = true;
                        }
                    }
                });
            ui.label(
                RichText::new(BACKEND_CHOICES[form.backend_idx.min(6)].1)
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
                                            meta_changed = true;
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
                5 => {
                    egui::Grid::new(format!("{id_prefix}_lxi_raw_grid"))
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("LXI Instrument Host / IP:");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.lxi_host)
                                    .hint_text("192.0.2.10 or instrument.local")
                                    .desired_width(180.0),
                            );
                            ui.end_row();

                            ui.label("TCP Socket Port:");
                            ui.add(egui::DragValue::new(&mut form.lxi_port).range(1..=65535));
                            ui.end_row();

                            ui.label("Line Terminator:");
                            egui::ComboBox::from_id_salt(format!("{id_prefix}_lxi_term"))
                                .selected_text(form.lxi_terminator.display_label())
                                .width(140.0)
                                .show_ui(ui, |ui| {
                                    for term in LxiTerminator::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut form.lxi_terminator,
                                                term,
                                                term.display_label(),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    }
                                });
                            ui.end_row();
                        });
                }
                6 => {
                    egui::Grid::new(format!("{id_prefix}_lxi_vxi11_grid"))
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("LXI Instrument Host / IP:");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.lxi_host)
                                    .hint_text("192.0.2.10 or instrument.local")
                                    .desired_width(180.0),
                            );
                            ui.end_row();

                            ui.label("VXI-11 Device Name:");
                            ui.add(
                                egui::TextEdit::singleline(&mut form.lxi_vxi11_device)
                                    .hint_text("inst0")
                                    .desired_width(120.0),
                            );
                            ui.end_row();
                        });
                }
                _ => {
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match inline_sim {
                                InlineSimSection::Calibrator { is_datron } => {
                                    ui.label(
                                        RichText::new("Virtual Calibrator Profile & Simulation Options")
                                            .size(13.0)
                                            .strong()
                                            .color(pal.accent_fg()),
                                    );
                                    ui.add_space(4.0);
                                    egui::Grid::new(format!("{id_prefix}_sim_cal_grid"))
                                        .num_columns(2)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.label("Simulated Model:");
                                            if is_datron {
                                                let cur_desc = DATRON_SIM_PROFILES
                                                    .iter()
                                                    .find(|(k, _, _)| {
                                                        form.sim_profile.to_ascii_lowercase().contains(k)
                                                    })
                                                    .map(|(_, d, _)| *d)
                                                    .unwrap_or(DATRON_SIM_PROFILES[0].1);
                                                egui::ComboBox::from_id_salt(format!("{id_prefix}_sim_prof_cb"))
                                                    .selected_text(cur_desc)
                                                    .width((ui.available_width() - 8.0).max(160.0))
                                                    .show_ui(ui, |ui| {
                                                        for (k, desc, fam) in DATRON_SIM_PROFILES {
                                                            let is_sel = form
                                                                .sim_profile
                                                                .eq_ignore_ascii_case(k);
                                                            if ui.selectable_label(is_sel, desc).clicked() {
                                                                form.sim_profile = k.to_string();
                                                                *cal_family = fam;
                                                                meta_changed = true;
                                                            }
                                                        }
                                                    });
                                            } else {
                                                let cur_desc = FLUKE_SIM_PROFILES
                                                    .iter()
                                                    .find(|(k, _, _)| {
                                                        let p = form.sim_profile.to_ascii_lowercase();
                                                        p.contains(&k.replace("fluke", ""))
                                                    })
                                                    .map(|(_, d, _)| *d)
                                                    .unwrap_or(FLUKE_SIM_PROFILES[0].1);
                                                egui::ComboBox::from_id_salt(format!("{id_prefix}_sim_prof_cb"))
                                                    .selected_text(cur_desc)
                                                    .width((ui.available_width() - 8.0).max(160.0))
                                                    .show_ui(ui, |ui| {
                                                        for (k, desc, fam) in FLUKE_SIM_PROFILES {
                                                            let is_sel = form
                                                                .sim_profile
                                                                .eq_ignore_ascii_case(k);
                                                            if ui.selectable_label(is_sel, desc).clicked() {
                                                                form.sim_profile = k.to_string();
                                                                *cal_family = fam;
                                                                meta_changed = true;
                                                            }
                                                        }
                                                    });
                                            }
                                            ui.end_row();

                                            ui.label("Simulated GPIB PAD:");
                                            if ui
                                                .add(egui::DragValue::new(&mut form.sim_pad).range(0..=30))
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.end_row();
                                        });

                                    ui.add_space(6.0);
                                    let cal_sw_lbl = if is_datron {
                                        "Rear CALIBRATION ENABLE Key (W1) = ENABLE"
                                    } else {
                                        "Rear CALIBRATION Switch = ENABLE"
                                    };
                                    if ui
                                        .checkbox(&mut sim_knobs.cal_switch_enabled, cal_sw_lbl)
                                        .changed()
                                    {
                                        *sim_knobs_dirty = true;
                                    }
                                    if ui
                                        .checkbox(
                                            &mut sim_knobs.fast_settle,
                                            "Fast Settling (skip multi-second delays)",
                                        )
                                        .changed()
                                    {
                                        *sim_knobs_dirty = true;
                                    }
                                    if ui
                                        .checkbox(
                                            auto_confirm_gates_in_sim,
                                            "Auto-Confirm Wiring Prompts in Simulation",
                                        )
                                        .changed()
                                    {
                                        meta_changed = true;
                                    }
                                    if ui
                                        .add(
                                            egui::Slider::new(
                                                &mut sim_knobs.ambient_temp_c,
                                                18.0..=30.0,
                                            )
                                            .text("Simulated Lab Temp (°C)"),
                                        )
                                        .changed()
                                    {
                                        *sim_knobs_dirty = true;
                                    }
                                }
                                InlineSimSection::Meter3458A => {
                                    ui.label(
                                        RichText::new("Virtual 3458A Profile & Impairment Options")
                                            .size(13.0)
                                            .strong()
                                            .color(pal.accent_fg()),
                                    );
                                    ui.add_space(4.0);
                                    egui::Grid::new(format!("{id_prefix}_sim_dmm_grid"))
                                        .num_columns(2)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.label("Simulated 3458A Profile:");
                                            let cur_desc = HP3458A_SIM_PROFILES
                                                .iter()
                                                .find(|(k, _)| form.sim_profile.eq_ignore_ascii_case(k))
                                                .map(|(_, d)| *d)
                                                .unwrap_or(HP3458A_SIM_PROFILES[0].1);
                                            egui::ComboBox::from_id_salt(format!("{id_prefix}_sim_dmm_cb"))
                                                .selected_text(cur_desc)
                                                .width((ui.available_width() - 8.0).max(160.0))
                                                .show_ui(ui, |ui| {
                                                    for (k, desc) in HP3458A_SIM_PROFILES {
                                                        let is_sel = form
                                                            .sim_profile
                                                            .eq_ignore_ascii_case(k);
                                                        if ui.selectable_label(is_sel, desc).clicked() {
                                                            form.sim_profile = k.to_string();
                                                            meta_changed = true;
                                                        }
                                                    }
                                                });
                                            ui.end_row();

                                            ui.label("Simulated GPIB PAD:");
                                            if ui
                                                .add(egui::DragValue::new(&mut form.sim_pad).range(0..=30))
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.end_row();
                                        });

                                    ui.add_space(6.0);
                                    if ui
                                        .add(
                                            egui::Slider::new(
                                                &mut sim_knobs.inject_linear_drift_ppm_per_read,
                                                -2.0..=2.0,
                                            )
                                            .text("Inject Linear Drift (ppm/sample)"),
                                        )
                                        .changed()
                                    {
                                        *sim_knobs_dirty = true;
                                    }
                                    let mut out_on = sim_knobs.inject_outlier_every_n.is_some();
                                    if ui
                                        .checkbox(&mut out_on, "Inject >2.5σ Outlier Spike")
                                        .changed()
                                    {
                                        sim_knobs.inject_outlier_every_n = out_on.then_some(6);
                                        *sim_knobs_dirty = true;
                                    }
                                }
                                InlineSimSection::Meter5790A => {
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
                                            ui.add(
                                                egui::DragValue::new(&mut form.sim_pad).range(0..=30),
                                            );
                                            ui.end_row();
                                        });
                                }
                            }
                        });
                }
            }

            // Non-disruptive Test / Validate Configuration & Front-Panel Display Label controls
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            let caps = probe_kind.capabilities();
            ui.horizontal_wrapped(|ui| {
                let test_lbl = if validation_pending {
                    "Validating..."
                } else {
                    "Test / Validate"
                };
                if ui
                    .add_enabled(
                        !validation_pending,
                        egui::Button::new(RichText::new(test_lbl).size(12.2).strong()),
                    )
                    .on_hover_text(
                        "Non-disruptive ReadOnly probe: verifies link health, model ID, serial number, and last calibration date without enabling outputs or altering calibration state.",
                    )
                    .clicked()
                {
                    *card_action = Some(EndpointCardAction::Validate {
                        identify_display: false,
                    });
                }

                if caps.supports_display_text {
                    let has_tag = !user_tag.trim().is_empty();
                    if ui
                        .add_enabled(
                            !validation_pending && has_tag,
                            egui::Button::new(RichText::new("Identify on Display").size(12.2)),
                        )
                        .on_hover_text(if has_tag {
                            format!(
                                "Validate and write User tag (max {} ASCII chars) to this instrument's front-panel display.",
                                caps.max_display_chars
                            )
                        } else {
                            "Enter a User tag above to write a label to the instrument's front-panel display.".to_string()
                        })
                        .clicked()
                    {
                        *card_action = Some(EndpointCardAction::Validate {
                            identify_display: true,
                        });
                    }
                    if ui
                        .add_enabled(
                            !validation_pending,
                            egui::Button::new(RichText::new("Restore Display").size(12.2)),
                        )
                        .on_hover_text("Restore normal front-panel readings (DISP ON / clear custom display text).")
                        .clicked()
                    {
                        *card_action = Some(EndpointCardAction::RestoreDisplay);
                    }
                } else {
                    ui.label(
                        RichText::new("Display text: N/A on this model")
                            .size(11.5)
                            .color(pal.text_muted),
                    );
                }
            });

            if caps.supports_display_text {
                ui.add_space(4.0);
                if ui
                    .checkbox(
                        keep_display_name,
                        RichText::new("Keep display name on front panel while active")
                            .size(12.0),
                    )
                    .on_hover_text(
                        "Persisted per-instrument option: shows the configured User tag on the front panel while connected/active, and restores normal display (DISP ON) on Stop, Disconnect, or Local Release.",
                    )
                    .changed()
                {
                    meta_changed = true;
                }
            }

            if let Some(res) = validation_result {
                ui.add_space(6.0);
                let (bg, border, pill_txt, pill_bg) = if res.ok {
                    (pal.card_alt_bg, pal.good, "VALIDATED", pal.good)
                } else {
                    (pal.card_alt_bg, pal.bad, "FAILED", pal.bad)
                };
                Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            draw_pill(ui, pill_txt, Color32::WHITE, pill_bg);
                            ui.label(
                                RichText::new(res.summary_line())
                                    .size(11.8)
                                    .color(pal.text_primary),
                            );
                        });
                        for w in &res.warnings {
                            ui.label(
                                RichText::new(format!("Note: {w}"))
                                    .size(11.2)
                                    .color(pal.text_muted),
                            );
                        }
                    });
            }
        });
        meta_changed
    }

    fn show_lan_thp_sensor_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) -> bool {
        let latest_env = app
            .live_post_samples
            .last()
            .or_else(|| app.live_pre_samples.last())
            .and_then(|s| Some((s.env_temp_c?, s.env_rh_pct?, s.env_pressure_hpa?)))
            .or_else(|| {
                app.completed_results
                    .last()
                    .and_then(|r| Some((r.env_temp_c?, r.env_rh_pct?, r.env_pressure_hpa?)))
            });

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let sensor_badge = app.config.lab_config.sensors.summary_badge();
            let (pill_txt, pill_fg, pill_bg) = if !app.config.lab_config.sensors.is_active()
                && !app.config.env_sensor.enabled
            {
                ("Disabled".to_string(), pal.text_muted, pal.card_alt_bg)
            } else if let Some((t, rh, p)) = latest_env {
                (
                    format!("{t:.2}°C • {rh:.1}%RH • {p:.1} hPa"),
                    Color32::WHITE,
                    pal.good,
                )
            } else {
                (sensor_badge, pal.accent_fg(), pal.accent_soft_bg)
            };

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Laboratory Environment & Sensors")
                        .size(15.0)
                        .strong(),
                );
                draw_pill(ui, &pill_txt, pill_fg, pill_bg);
                if let Some(id_line) = app.config.lab_config.identity.format_report_line() {
                    ui.label(RichText::new(id_line).size(12.0).color(pal.text_muted));
                }
                if ui
                    .button("Configure in Lab Configuration...")
                    .on_hover_text(
                        "Edit Lab Identity, T/RH/P Sensors, Optional Weather, and Report/Graph Inclusion in the unified Lab Configuration panel",
                    )
                    .clicked()
                {
                    app.lab_config_ui.open = true;
                }
            });
        });
        false
    }

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Connect the Bench").size(28.0).strong());
                ui.label("Select the required Source Calibrator and Reference Multimeter, then verify their connections.");
                ui.add_space(12.0);
                let cal_badge = app.calibrator_state.as_ref().map(|s| {
                    if matches!(
                        s.state_certainty,
                        pandora_instruments::HardwareStateCertainty::Unknown { .. }
                    ) {
                        "State Unknown".to_string()
                    } else if s.serial.starts_with("Datron") {
                        format!("Connected • {}", s.serial)
                    } else {
                        format!("Connected • SN {}", s.serial)
                    }
                });
                let meter_badge = app.meter_state.as_ref().map(|s| {
                    if matches!(
                        s.state_certainty,
                        pandora_instruments::HardwareStateCertainty::Unknown { .. }
                    ) {
                        "State Unknown".to_string()
                    } else {
                        format!("Connected • {}", s.id_string)
                    }
                });

                let cal_form_before = app.cal_ep_form.clone();
                let meter_form_before = app.meter_ep_form.clone();
                let m5790a_form_before = app.meter_5790a_form.clone();
                let m3458a_en_before = app.config.meter_3458a_enabled;
                let mut meta_changed = false;
                let mut sim_knobs_dirty = false;

                if app.flavor == AppFlavor::Calibration {
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            draw_pill(ui, "ACTIVE CALIBRATOR", Color32::WHITE, pal.accent);
                            let mut selected_fam = app.config.calibrator_family;
                            egui::ComboBox::from_id_salt("conn_active_calibrator_sel")
                                .selected_text(selected_fam.label())
                                .width(230.0)
                                .show_ui(ui, |ui| {
                                    for fam in [
                                        CalibratorFamily::Fluke5700A,
                                        CalibratorFamily::Fluke5720A,
                                        CalibratorFamily::Fluke5730A,
                                        CalibratorFamily::Datron4708,
                                        CalibratorFamily::Datron4808,
                                    ] {
                                        ui.selectable_value(&mut selected_fam, fam, fam.label());
                                    }
                                });
                            if selected_fam != app.config.calibrator_family {
                                app.switch_calibrator_family(selected_fam);
                            }
                        });
                        ui.label(
                            RichText::new(
                                "Per-model GPIB endpoints, options, and custom test points are stored independently in Pandora-Calibration.local.json. Switching disarms write-gates and never probes hardware until you click Connect / Validate.",
                            )
                            .size(11.8)
                            .color(pal.text_muted),
                        );
                    });
                    ui.add_space(8.0);
                }
                let is_datron = app.is_datron_active();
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

                // 1. Primary Required Instruments (Source Calibrator + Reference Multimeter)
                let cal_probe_kind = if is_datron {
                    pandora_instruments::InstrumentProbeKind::Datron4708
                } else {
                    pandora_instruments::InstrumentProbeKind::Fluke57xx
                };
                let mut cal_action: Option<EndpointCardAction> = None;
                let mut dmm_action: Option<EndpointCardAction> = None;
                let cal_val_res = app.validation_results.get("cal").cloned();
                let cal_val_pending = app.validation_pending.contains("cal");
                let dmm_val_res = app.validation_results.get("dmm").cloned();
                let dmm_val_pending = app.validation_pending.contains("dmm");

                ui.columns(2, |cols| {
                    meta_changed |= Self::show_endpoint_card(
                        &mut cols[0],
                        pal,
                        "cal",
                        "Source Calibrator (UUT)",
                        cal_sub,
                        cal_visa_hint,
                        cal_badge,
                        None,
                        &mut app.config.user_tags.calibrator,
                        "e.g. Lab Calibrator #1 / Asset ID",
                        &mut app.config.keep_display_name.calibrator,
                        cal_probe_kind,
                        cal_val_res.as_ref(),
                        cal_val_pending,
                        &mut cal_action,
                        &mut app.cal_ep_form,
                        &app.discovered_visa,
                        InlineSimSection::Calibrator { is_datron },
                        &mut app.config.calibrator_family,
                        &mut app.sim_knobs,
                        &mut app.config.auto_confirm_gates_in_sim,
                        &mut sim_knobs_dirty,
                    );
                    cols[1].vertical(|ui| {
                        let is_1271 = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Datron1271;
                        let is_1281 = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Datron1281;
                        let is_4950 = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Datron4950;
                        let is_8508a = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Fluke8508a;
                        let is_2001 = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Keithley2001;
                        let is_2002 = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Keithley2002;
                        let is_34420a = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Hp34420a;
                        let is_182 = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Keithley182;
                        let is_2182 = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::Keithley2182;
                        let is_sdm3065x = app.config.primary_dmm
                            == pandora_core::PrimaryReferenceDmm::SiglentSdm3065x;
                        let dmm_probe_kind = match app.config.primary_dmm {
                            pandora_core::PrimaryReferenceDmm::Datron1271 => {
                                pandora_instruments::InstrumentProbeKind::Datron1271
                            }
                            pandora_core::PrimaryReferenceDmm::Datron1281 => {
                                pandora_instruments::InstrumentProbeKind::Datron1281
                            }
                            pandora_core::PrimaryReferenceDmm::Datron4950 => {
                                pandora_instruments::InstrumentProbeKind::Datron4950
                            }
                            pandora_core::PrimaryReferenceDmm::Fluke8508a => {
                                pandora_instruments::InstrumentProbeKind::Fluke8508a
                            }
                            pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                                pandora_instruments::InstrumentProbeKind::Keithley2001
                            }
                            pandora_core::PrimaryReferenceDmm::Keithley2002 => {
                                pandora_instruments::InstrumentProbeKind::Keithley2002
                            }
                            pandora_core::PrimaryReferenceDmm::Hp34420a => {
                                pandora_instruments::InstrumentProbeKind::Hp34420a
                            }
                            pandora_core::PrimaryReferenceDmm::Keithley182 => {
                                pandora_instruments::InstrumentProbeKind::Keithley182
                            }
                            pandora_core::PrimaryReferenceDmm::Keithley2182 => {
                                pandora_instruments::InstrumentProbeKind::Keithley2182
                            }
                            pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => {
                                pandora_instruments::InstrumentProbeKind::SiglentSdm3065x
                            }
                            pandora_core::PrimaryReferenceDmm::Hp3458A => {
                                pandora_instruments::InstrumentProbeKind::Hp3458A
                            }
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Primary DMM:").strong().size(12.0));
                            let prev_dmm = app.config.primary_dmm;
                            egui::ComboBox::from_id_salt("bench_primary_dmm_sel")
                                .selected_text(app.config.primary_dmm.label())
                                .width(210.0)
                                .show_ui(ui, |ui| {
                                    for dmm in pandora_core::PrimaryReferenceDmm::ALL {
                                        ui.selectable_value(
                                            &mut app.config.primary_dmm,
                                            dmm,
                                            dmm.label(),
                                        );
                                    }
                                });
                            if app.config.primary_dmm != prev_dmm {
                                meta_changed = true;
                                app.config.custom_points =
                                    pandora_core::expand_zero_ohm_points_for_dmm(
                                        std::mem::take(&mut app.config.custom_points),
                                        app.config.primary_dmm,
                                    );
                                pandora_core::apply_optimal_dmm_ranges_to_points(
                                    &mut app.config.custom_points,
                                    app.config.primary_dmm,
                                );
                                if let Some((lo, hi, def)) =
                                    pandora_core::dmm_nplc_bounds(app.config.primary_dmm)
                                {
                                    app.config.nplc = app.config.nplc.clamp(lo, hi);
                                    if !app.config.nplc.is_finite() {
                                        app.config.nplc = def;
                                    }
                                }
                                match app.config.primary_dmm {
                                    pandora_core::PrimaryReferenceDmm::Datron1271 => {
                                        app.meter_ep_form.sim_profile = "datron1271".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Datron1271;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Datron1281 => {
                                        app.meter_ep_form.sim_profile = "datron1281".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Datron1281;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Datron4950 => {
                                        app.meter_ep_form.sim_profile = "datron4950".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Datron4950;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Fluke8508a => {
                                        app.meter_ep_form.sim_profile = "fluke8508a".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Fluke8508a;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                                        app.meter_ep_form.sim_profile = "keithley2001".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Keithley2001;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Keithley2002 => {
                                        app.meter_ep_form.sim_profile = "keithley2002".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Keithley2002;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Hp34420a => {
                                        app.meter_ep_form.sim_profile = "hp34420a".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Hp34420a;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Keithley182 => {
                                        app.meter_ep_form.sim_profile = "keithley182".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Keithley182;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Keithley2182 => {
                                        app.meter_ep_form.sim_profile = "keithley2182a".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Keithley2182A;
                                    }
                                    pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => {
                                        app.meter_ep_form.sim_profile =
                                            "siglent_sdm3065x".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::SiglentSdm3065x;
                                    }
                                    pandora_core::PrimaryReferenceDmm::Hp3458A => {
                                        app.meter_ep_form.sim_profile = "hp3458a".to_string();
                                        app.config.uncertainty_budget.reference_instrument =
                                            pandora_core::uncertainty_budget::ReferenceInstrumentKind::Hp3458A;
                                    }
                                }
                            }
                        });
                        meta_changed |= Self::show_endpoint_card(
                            ui,
                            pal,
                            "dmm",
                            "Reference Multimeter",
                            if is_1271 {
                                "Datron / Wavetek 1271 (IEEE-488.2 • High-Res ACV & Front/Rear)"
                            } else if is_1281 {
                                "Datron / Wavetek 1281 (IEEE-488.2 • High-Res ACV & Rear/Ratio)"
                            } else if is_4950 {
                                "Datron / Wavetek 4950 (IEEE-488.2 • Multifunction Transfer Standard)"
                            } else if is_8508a {
                                "Fluke 8508A (IEEE-488.2 • 8½-Digit Reference DMM, High-Res ACV & Opt 01 Ratio)"
                            } else if is_2001 {
                                "Keithley Model 2001 (7½-Digit SCPI • B-FW 1801 Preamp)"
                            } else if is_2002 {
                                "Keithley Model 2002 (8½-Digit SCPI • OCOMP & Sync Autozero)"
                            } else if is_34420a {
                                "HP / Agilent 34420A (7½-Digit Nanovolt / Micro-Ohm Meter)"
                            } else if is_182 {
                                "Keithley Model 182 / 182-M (6½-Digit DDC Nanovoltmeter, ±40 V Max)"
                            } else if is_2182 {
                                "Keithley Model 2182 / 2182A (7½-Digit Dual-Channel Nanovoltmeter)"
                            } else if is_sdm3065x {
                                "Siglent SDM3065X / SDM3065X-SC (6½-Digit SCPI • LAN/VXI-11/USBTMC)"
                            } else {
                                "HP / Agilent / Keysight 3458A (HPL Protocol)"
                            },
                            if is_1271 || is_1281 || is_4950 || is_2001 || is_2002 {
                                "e.g. GPIB0::16::INSTR"
                            } else if is_sdm3065x {
                                "e.g. TCPIP0::192.0.2.50::inst0::INSTR or LXI :5025"
                            } else if is_34420a {
                                "e.g. GPIB0::23::INSTR"
                            } else if is_182 {
                                "e.g. GPIB0::12::INSTR"
                            } else if is_2182 {
                                "e.g. GPIB0::7::INSTR"
                            } else {
                                "e.g. GPIB0::22::INSTR"
                            },
                            meter_badge,
                            Some((
                                &mut app.config.meter_3458a_enabled,
                                if is_1271 {
                                    "Enable Datron 1271 Reference Meter"
                                } else if is_1281 {
                                    "Enable Datron 1281 Reference Meter"
                                } else if is_4950 {
                                    "Enable Datron 4950 Transfer Standard"
                                } else if is_8508a {
                                    "Enable Fluke 8508A Reference Meter"
                                } else if is_2001 {
                                    "Enable Keithley 2001 Reference Meter"
                                } else if is_2002 {
                                    "Enable Keithley 2002 Reference Meter"
                                } else if is_34420a {
                                    "Enable HP 34420A Nanovoltmeter"
                                } else if is_182 {
                                    "Enable Keithley 182 Nanovoltmeter"
                                } else if is_2182 {
                                    "Enable Keithley 2182 / 2182A Nanovoltmeter"
                                } else if is_sdm3065x {
                                    "Enable Siglent SDM3065X Reference Meter"
                                } else {
                                    "Enable HP 3458A Reference Meter"
                                },
                            )),
                            &mut app.config.user_tags.meter_3458a,
                            if is_1281 {
                                "e.g. Primary Datron 1281"
                            } else if is_4950 {
                                "e.g. Primary Datron 4950 MTS"
                            } else if is_8508a {
                                "e.g. Primary Fluke 8508A-01"
                            } else if is_2001 {
                                "e.g. Keithley 2001 (B17 + 1801)"
                            } else if is_2002 {
                                "e.g. Primary Keithley 2002 (MEM2)"
                            } else if is_34420a {
                                "e.g. Bench 34420A Nanovoltmeter"
                            } else if is_182 {
                                "e.g. Bench Keithley 182-M"
                            } else if is_2182 {
                                "e.g. Bench Keithley 2182A"
                            } else {
                                "e.g. Primary 3458A Opt 002"
                            },
                            &mut app.config.keep_display_name.meter_3458a,
                            dmm_probe_kind,
                            dmm_val_res.as_ref(),
                            dmm_val_pending,
                            &mut dmm_action,
                            &mut app.meter_ep_form,
                            &app.discovered_visa,
                            InlineSimSection::Meter3458A,
                            &mut app.config.calibrator_family,
                            &mut app.sim_knobs,
                            &mut app.config.auto_confirm_gates_in_sim,
                            &mut sim_knobs_dirty,
                        );
                        if is_1271 && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Datron 1271 Advanced Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("Input Terminals:");
                                        egui::ComboBox::from_id_salt("d1271_input_term")
                                            .selected_text(
                                                app.config.datron1271_input_terminal.label(),
                                            )
                                            .width(135.0)
                                            .show_ui(ui, |ui| {
                                                for term in pandora_instruments::Datron1271InputTerminal::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron1271_input_terminal,
                                                            term,
                                                            term.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        ui.label("Resolution:");
                                        egui::ComboBox::from_id_salt("d1271_resl")
                                            .selected_text(
                                                app.config.datron1271_resolution.short_label(),
                                            )
                                            .width(72.0)
                                            .show_ui(ui, |ui| {
                                                for res in pandora_instruments::Datron1271Resolution::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron1271_resolution,
                                                            res,
                                                            res.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron1271_acv_hires,
                                                "High-Res ACV (6½d, FAST_OFF)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        egui::ComboBox::from_id_salt("d1271_ac_coup")
                                            .selected_text(
                                                app.config.datron1271_acv_coupling.command_token(),
                                            )
                                            .width(72.0)
                                            .show_ui(ui, |ui| {
                                                for c in pandora_instruments::Datron1271Coupling::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron1271_acv_coupling,
                                                            c,
                                                            c.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        egui::ComboBox::from_id_salt("d1271_ac_filt")
                                            .selected_text(app.config.datron1271_acv_filter.label())
                                            .width(120.0)
                                            .show_ui(ui, |ui| {
                                                for f in pandora_instruments::Datron1271AcFilterBand::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron1271_acv_filter,
                                                            f,
                                                            f.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron1271_true_ohms,
                                                "True-Ohms",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        let mut ext_grd = app.config.datron1271_guard_mode
                                            == pandora_instruments::Datron1271GuardMode::External;
                                        if ui.checkbox(&mut ext_grd, "Ext Guard").changed() {
                                            app.config.datron1271_guard_mode = if ext_grd {
                                                pandora_instruments::Datron1271GuardMode::External
                                            } else {
                                                pandora_instruments::Datron1271GuardMode::Internal
                                            };
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron1271_selfcorr,
                                                "SelfCorr",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                });
                        }
                        if is_4950 && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Datron 4950 Transfer Standard Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new("Input:").size(11.0));
                                        egui::ComboBox::from_id_salt("d4950_input_term")
                                            .selected_text(
                                                app.config.datron4950_input_terminal.label(),
                                            )
                                            .width(120.0)
                                            .show_ui(ui, |ui| {
                                                for term in
                                                    pandora_instruments::Datron4950InputTerminal::ALL
                                                {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app
                                                                .config
                                                                .datron4950_input_terminal,
                                                            term,
                                                            term.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        ui.label(RichText::new("Res:").size(11.0));
                                        egui::ComboBox::from_id_salt("d4950_res")
                                            .selected_text(
                                                app.config.datron4950_resolution.short_label(),
                                            )
                                            .width(58.0)
                                            .show_ui(ui, |ui| {
                                                for res in
                                                    pandora_instruments::Datron4950Resolution::ALL
                                                {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron4950_resolution,
                                                            res,
                                                            res.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron4950_acv_hires,
                                                "High-Res ACV (6½d)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        egui::ComboBox::from_id_salt("d4950_ac_coup")
                                            .selected_text(
                                                app.config.datron4950_acv_coupling.command_token(),
                                            )
                                            .width(72.0)
                                            .show_ui(ui, |ui| {
                                                for c in
                                                    pandora_instruments::Datron4950Coupling::ALL
                                                {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron4950_acv_coupling,
                                                            c,
                                                            c.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        egui::ComboBox::from_id_salt("d4950_ac_filt")
                                            .selected_text(app.config.datron4950_acv_filter.label())
                                            .width(120.0)
                                            .show_ui(ui, |ui| {
                                                for f in
                                                    pandora_instruments::Datron4950AcFilterBand::ALL
                                                {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron4950_acv_filter,
                                                            f,
                                                            f.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron4950_true_ohms,
                                                "True-Ohms",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron4950_shunt_4953,
                                                "4953 10A Shunt",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron4950_selfcorr,
                                                "SelfCorr",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        let mut ext_grd = app.config.datron4950_guard_mode
                                            == pandora_instruments::Datron4950GuardMode::External;
                                        if ui.checkbox(&mut ext_grd, "Ext Guard").changed() {
                                            app.config.datron4950_guard_mode = if ext_grd {
                                                pandora_instruments::Datron4950GuardMode::External
                                            } else {
                                                pandora_instruments::Datron4950GuardMode::Internal
                                            };
                                            meta_changed = true;
                                        }
                                    });
                                });
                        }
                        if is_8508a && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Fluke 8508A Advanced Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("Input Routing:");
                                        egui::ComboBox::from_id_salt("f8508a_input_term")
                                            .selected_text(
                                                app.config.fluke8508a_input_terminal.label(),
                                            )
                                            .width(165.0)
                                            .show_ui(ui, |ui| {
                                                for term in pandora_instruments::Fluke8508aInputTerminal::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.fluke8508a_input_terminal,
                                                            term,
                                                            term.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        ui.label("Resolution:");
                                        egui::ComboBox::from_id_salt("f8508a_resl")
                                            .selected_text(
                                                app.config.fluke8508a_resolution.short_label(),
                                            )
                                            .width(72.0)
                                            .show_ui(ui, |ui| {
                                                for res in pandora_instruments::Fluke8508aResolution::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.fluke8508a_resolution,
                                                            res,
                                                            res.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.fluke8508a_acv_hires,
                                                "High-Res ACV (6½d, FAST_OFF)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        egui::ComboBox::from_id_salt("f8508a_ac_coup")
                                            .selected_text(
                                                app.config.fluke8508a_acv_coupling.command_token(),
                                            )
                                            .width(72.0)
                                            .show_ui(ui, |ui| {
                                                for c in pandora_instruments::Fluke8508aCoupling::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.fluke8508a_acv_coupling,
                                                            c,
                                                            c.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        egui::ComboBox::from_id_salt("f8508a_ac_filt")
                                            .selected_text(app.config.fluke8508a_acv_filter.label())
                                            .width(120.0)
                                            .show_ui(ui, |ui| {
                                                for f in pandora_instruments::Fluke8508aAcFilterBand::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.fluke8508a_acv_filter,
                                                            f,
                                                            f.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.fluke8508a_true_ohms,
                                                "True-Ohms",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        let mut ext_grd = app.config.fluke8508a_guard_mode
                                            == pandora_instruments::Fluke8508aGuardMode::External;
                                        if ui.checkbox(&mut ext_grd, "Ext Guard").changed() {
                                            app.config.fluke8508a_guard_mode = if ext_grd {
                                                pandora_instruments::Fluke8508aGuardMode::External
                                            } else {
                                                pandora_instruments::Fluke8508aGuardMode::Internal
                                            };
                                            meta_changed = true;
                                        }
                                    });
                                });
                        }
                        if is_1281 && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Datron 1281 Advanced Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("Input / Ratio:");
                                        egui::ComboBox::from_id_salt("d1281_input_term")
                                            .selected_text(
                                                app.config.datron1281_input_terminal.label(),
                                            )
                                            .width(145.0)
                                            .show_ui(ui, |ui| {
                                                for term in pandora_instruments::Datron1281InputTerminal::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron1281_input_terminal,
                                                            term,
                                                            term.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        ui.label("Resolution:");
                                        egui::ComboBox::from_id_salt("d1281_resl")
                                            .selected_text(
                                                app.config.datron1281_resolution.short_label(),
                                            )
                                            .width(72.0)
                                            .show_ui(ui, |ui| {
                                                for res in pandora_instruments::Datron1281Resolution::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron1281_resolution,
                                                            res,
                                                            res.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron1281_acv_hires,
                                                "High-Res ACV (6½d, FAST_OFF)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        egui::ComboBox::from_id_salt("d1281_ac_coup")
                                            .selected_text(
                                                app.config.datron1281_acv_coupling.command_token(),
                                            )
                                            .width(72.0)
                                            .show_ui(ui, |ui| {
                                                for c in pandora_instruments::Datron1281Coupling::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron1281_acv_coupling,
                                                            c,
                                                            c.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        egui::ComboBox::from_id_salt("d1281_ac_filt")
                                            .selected_text(app.config.datron1281_acv_filter.label())
                                            .width(120.0)
                                            .show_ui(ui, |ui| {
                                                for f in pandora_instruments::Datron1281AcFilterBand::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.datron1281_acv_filter,
                                                            f,
                                                            f.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron1281_true_ohms,
                                                "True-Ohms",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        let mut ext_grd = app.config.datron1281_guard_mode
                                            == pandora_instruments::Datron1281GuardMode::External;
                                        if ui.checkbox(&mut ext_grd, "Ext Guard").changed() {
                                            app.config.datron1281_guard_mode = if ext_grd {
                                                pandora_instruments::Datron1281GuardMode::External
                                            } else {
                                                pandora_instruments::Datron1281GuardMode::Internal
                                            };
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.datron1281_selfcorr,
                                                "SelfCorr",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                });
                        }
                        if is_2001 && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    let b_fw_unlocked = app
                                        .meter_2001_state
                                        .as_ref()
                                        .map(|s| s.preamp_1801_firmware_supported)
                                        .unwrap_or(false);
                                    ui.label(
                                        RichText::new("Keithley 2001 & Model 1801 Preamp Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("NPLC:");
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut app.config.keithley2001_nplc)
                                                    .range(0.01..=10.0)
                                                    .speed(0.1)
                                                    .max_decimals(2),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley2001_ocomp,
                                                "OCOMP (<= 20 kOhm)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add_enabled_ui(b_fw_unlocked, |ui| {
                                            if ui
                                                .checkbox(
                                                    &mut app.config.keithley2001_preamp_1801,
                                                    "Model 1801 Preamp",
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            egui::ComboBox::from_id_salt("k1801_filt")
                                                .selected_text(
                                                    app.config.keithley2001_preamp_filter.label(),
                                                )
                                                .width(125.0)
                                                .show_ui(ui, |ui| {
                                                    for spd in
                                                        pandora_instruments::Keithley1801FilterSpeed::ALL
                                                    {
                                                        if ui
                                                            .selectable_value(
                                                                &mut app.config.keithley2001_preamp_filter,
                                                                spd,
                                                                spd.label(),
                                                            )
                                                            .changed()
                                                        {
                                                            meta_changed = true;
                                                        }
                                                    }
                                                });
                                        });
                                        let fw_note = match app.meter_2001_state.as_ref() {
                                            Some(s) if s.preamp_1801_firmware_supported => format!(
                                                "Unlocked (FW {})",
                                                s.identity.firmware_display_str()
                                            ),
                                            Some(s) => format!(
                                                "Locked: FW {} (B-series required)",
                                                s.identity.firmware_display_str()
                                            ),
                                            None => "Connect B-series FW to unlock 1801".to_string(),
                                        };
                                        ui.label(
                                            RichText::new(fw_note).size(11.0).color(pal.text_muted),
                                        );
                                    });
                                });
                        }
                        if is_2002 && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Keithley 2002 8½-Digit DMM Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("NPLC:");
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut app.config.keithley2002_nplc)
                                                    .range(0.01..=50.0)
                                                    .speed(0.1)
                                                    .max_decimals(2),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley2002_ocomp,
                                                "OCOMP (<= 200 kOhm)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley2002_line_sync,
                                                "Line Sync",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("Autozero:");
                                        let az_label = match app.config.keithley2002_autozero_type {
                                            pandora_instruments::Keithley2002AutozeroType::Normal => {
                                                "Normal"
                                            }
                                            pandora_instruments::Keithley2002AutozeroType::Synchronous => {
                                                "Synchronous"
                                            }
                                        };
                                        egui::ComboBox::from_id_salt("k2002_az_type")
                                            .selected_text(az_label)
                                            .width(120.0)
                                            .show_ui(ui, |ui| {
                                                if ui
                                                    .selectable_value(
                                                        &mut app.config.keithley2002_autozero_type,
                                                        pandora_instruments::Keithley2002AutozeroType::Normal,
                                                        "Normal",
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                if ui
                                                    .selectable_value(
                                                        &mut app.config.keithley2002_autozero_type,
                                                        pandora_instruments::Keithley2002AutozeroType::Synchronous,
                                                        "Synchronous",
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            });
                                        let info_note = match app.meter_2002_state.as_ref() {
                                            Some(s) => format!(
                                                "FW {} • {}",
                                                s.identity.firmware_display_str(),
                                                s.options.memory.label()
                                            ),
                                            None => "Connect to inspect FW & *OPT? memory/scanner"
                                                .to_string(),
                                        };
                                        ui.label(
                                            RichText::new(info_note)
                                                .size(11.0)
                                                .color(pal.text_muted),
                                        );
                                    });
                                });
                        }
                        if is_34420a && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("HP / Agilent 34420A Nanovoltmeter Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("Channel / Mode:");
                                        egui::ComboBox::from_id_salt("hp34420a_func")
                                            .selected_text(app.config.hp34420a_function.label())
                                            .width(180.0)
                                            .show_ui(ui, |ui| {
                                                for func in pandora_instruments::Hp34420aFunction::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.hp34420a_function,
                                                            func,
                                                            func.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        ui.label("NPLC:");
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut app.config.hp34420a_nplc)
                                                    .range(0.02..=200.0)
                                                    .speed(0.5),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.hp34420a_filter_enabled,
                                                "Input Filter",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if app.config.hp34420a_filter_enabled {
                                            egui::ComboBox::from_id_salt("hp34420a_filt_type")
                                                .selected_text(
                                                    app.config.hp34420a_filter_type.label(),
                                                )
                                                .width(120.0)
                                                .show_ui(ui, |ui| {
                                                    for ft in [
                                                        pandora_instruments::Hp34420aFilterType::Analog,
                                                        pandora_instruments::Hp34420aFilterType::Digital,
                                                        pandora_instruments::Hp34420aFilterType::Both,
                                                    ] {
                                                        if ui
                                                            .selectable_value(
                                                                &mut app.config.hp34420a_filter_type,
                                                                ft,
                                                                ft.label(),
                                                            )
                                                            .changed()
                                                        {
                                                            meta_changed = true;
                                                        }
                                                    }
                                                });
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.hp34420a_zero_null_enabled,
                                                "Zero-Point Null",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.hp34420a_polarity_reversal,
                                                "Thermal EMF Reversal (±V)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                });
                        }
                        if is_182 && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Keithley 182 / 182-M Nanovoltmeter Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("Resolution:");
                                        egui::ComboBox::from_id_salt("k182_res")
                                            .selected_text(app.config.keithley182_resolution.label())
                                            .width(125.0)
                                            .show_ui(ui, |ui| {
                                                for res in pandora_instruments::Keithley182Resolution::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.keithley182_resolution,
                                                            res,
                                                            res.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        ui.label("Integration:");
                                        egui::ComboBox::from_id_salt("k182_speed")
                                            .selected_text(
                                                app.config.keithley182_integration_rate.label(),
                                            )
                                            .width(150.0)
                                            .show_ui(ui, |ui| {
                                                for rate in pandora_instruments::Keithley182IntegrationRate::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.keithley182_integration_rate,
                                                            rate,
                                                            rate.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        ui.label("Digital Filter:");
                                        egui::ComboBox::from_id_salt("k182_dfilt")
                                            .selected_text(
                                                app.config.keithley182_digital_filter.label(),
                                            )
                                            .width(110.0)
                                            .show_ui(ui, |ui| {
                                                for df in pandora_instruments::Keithley182DigitalFilter::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.keithley182_digital_filter,
                                                            df,
                                                            df.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley182_analog_filter,
                                                "Analog Filter (O1)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley182_rel_enabled,
                                                "Zero-Point Null (REL / Z1)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley182_polarity_reversal,
                                                "Thermal EMF Reversal (±V)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                });
                        }
                        if is_2182 && app.config.meter_3458a_enabled {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Keithley 2182 / 2182A Nanovoltmeter Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("Channel:");
                                        egui::ComboBox::from_id_salt("k2182_ch")
                                            .selected_text(app.config.keithley2182_channel.label())
                                            .width(155.0)
                                            .show_ui(ui, |ui| {
                                                for ch in [
                                                    pandora_instruments::Keithley2182Channel::Ch1,
                                                    pandora_instruments::Keithley2182Channel::Ch2,
                                                ] {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.keithley2182_channel,
                                                            ch,
                                                            ch.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley2182_analog_filter,
                                                "Analog Filter (LPAS)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley2182_digital_filter,
                                                "Digital Filter (DFIL)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley2182_rel_enabled,
                                                "Zero-Point Null (REL)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.keithley2182_polarity_reversal,
                                                "Thermal EMF Reversal (±V)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                });
                        }
                        if app.config.meter_3458a_enabled && is_sdm3065x {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Siglent SDM3065X SCPI Controls")
                                            .strong()
                                            .size(12.0),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("NPLC:");
                                        egui::ComboBox::from_id_salt("sdm3065x_nplc")
                                            .selected_text(format!(
                                                "{} PLC",
                                                pandora_instruments::snap_sdm3065x_nplc(
                                                    app.config.siglent_sdm3065x_nplc
                                                )
                                            ))
                                            .width(95.0)
                                            .show_ui(ui, |ui| {
                                                for &nplc in
                                                    &pandora_instruments::SDM3065X_VALID_NPLC
                                                {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.siglent_sdm3065x_nplc,
                                                            nplc,
                                                            format!("{nplc} PLC"),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                            });
                                        if ui
                                            .checkbox(
                                                &mut app.config.siglent_sdm3065x_autozero,
                                                "Auto-Zero (ZERO:AUTO ON)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui
                                            .checkbox(
                                                &mut app.config.siglent_sdm3065x_high_z_10g,
                                                "High-Z >10 GΩ (200 mV / 2 V)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    });
                                });
                        }
                        if app.config.meter_3458a_enabled
                            && (is_34420a
                                || is_182
                                || is_2182
                                || app.config.precision_divider.enabled)
                        {
                            ui.add_space(4.0);
                            egui::Frame::group(ui.style())
                                .fill(pal.card_bg)
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut app.config.precision_divider.enabled,
                                                "External Precision Divider (< 100 mV Extended Calibration)",
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        if ui.small_button("Keithley 262 Preset").clicked() {
                                            let en = app.config.precision_divider.enabled;
                                            app.config.precision_divider =
                                                pandora_core::PrecisionDividerProfile::keithley_262_preset();
                                            app.config.precision_divider.enabled = en;
                                            meta_changed = true;
                                        }
                                        if ui.small_button("Custom DIY").clicked() {
                                            let en = app.config.precision_divider.enabled;
                                            app.config.precision_divider =
                                                pandora_core::PrecisionDividerProfile::custom_diy_preset(
                                                    "DIY",
                                                    "Precision Divider",
                                                    100.0,
                                                    100.0,
                                                    15.0,
                                                    10.0,
                                                );
                                            app.config.precision_divider.enabled = en;
                                            meta_changed = true;
                                        }
                                    });
                                    if app.config.precision_divider.enabled {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label("Make:");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut app.config.precision_divider.metadata.make,
                                                    )
                                                    .desired_width(80.0),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.label("Model:");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut app.config.precision_divider.metadata.model,
                                                    )
                                                    .desired_width(70.0),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.label("S/N:");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut app
                                                            .config
                                                            .precision_divider
                                                            .metadata
                                                            .serial_number,
                                                    )
                                                    .desired_width(85.0),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                        });
                                        if !app.config.precision_divider.taps.is_empty() {
                                            let idx = app
                                                .config
                                                .precision_divider
                                                .selected_tap_index
                                                .min(app.config.precision_divider.taps.len() - 1);
                                            app.config.precision_divider.selected_tap_index = idx;
                                            let tap_lbl =
                                                app.config.precision_divider.taps[idx].label.clone();
                                            ui.horizontal_wrapped(|ui| {
                                                ui.label("Active Tap:");
                                                egui::ComboBox::from_id_salt("prec_div_tap")
                                                    .selected_text(tap_lbl)
                                                    .width(135.0)
                                                    .show_ui(ui, |ui| {
                                                        for (i, t) in app
                                                            .config
                                                            .precision_divider
                                                            .taps
                                                            .iter()
                                                            .enumerate()
                                                        {
                                                            if ui
                                                                .selectable_value(
                                                                    &mut app
                                                                        .config
                                                                        .precision_divider
                                                                        .selected_tap_index,
                                                                    i,
                                                                    &t.label,
                                                                )
                                                                .changed()
                                                            {
                                                                meta_changed = true;
                                                            }
                                                        }
                                                    });
                                                let tap = &mut app.config.precision_divider.taps[idx];
                                                ui.label("K_actual:");
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(&mut tap.actual_ratio)
                                                            .range(1.0..=1_000_000.0)
                                                            .speed(0.001),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                ui.label("±ppm:");
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(
                                                            &mut tap.ratio_uncertainty_ppm,
                                                        )
                                                        .range(0.0..=10_000.0)
                                                        .speed(0.5),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            });
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            if ui
                                                .checkbox(
                                                    &mut app
                                                        .config
                                                        .precision_divider
                                                        .polarity_reversal_enabled,
                                                    "Polarity Reversal (±V)",
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            if ui
                                                .checkbox(
                                                    &mut app
                                                        .config
                                                        .precision_divider
                                                        .zero_nulling_enabled,
                                                    "Zero-Point Nulling",
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.label("Notes:");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut app
                                                            .config
                                                            .precision_divider
                                                            .metadata
                                                            .notes,
                                                    )
                                                    .desired_width(180.0),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                        });
                                    }
                                });
                        }
                    });
                });
                if let Some(act) = cal_action {
                    app.validation_pending.insert("cal".to_string());
                    let ep = app.cal_ep_form.to_endpoint();
                    let tmo = app.config.io_timeout_secs.clamp(2, 30);
                    match act {
                        EndpointCardAction::Validate { identify_display } => {
                            let lbl = identify_display
                                .then(|| app.config.user_tags.calibrator.clone())
                                .filter(|s| !s.trim().is_empty());
                            let _ = app.channels.cmd_tx.send(EngineCommand::ValidateInstrument {
                                target_key: "cal".to_string(),
                                kind: cal_probe_kind,
                                endpoint: ep,
                                display_label: lbl,
                                timeout_secs: tmo,
                            });
                        }
                        EndpointCardAction::RestoreDisplay => {
                            let _ = app
                                .channels
                                .cmd_tx
                                .send(EngineCommand::RestoreInstrumentDisplay {
                                    target_key: "cal".to_string(),
                                    kind: cal_probe_kind,
                                    endpoint: ep,
                                    timeout_secs: tmo,
                                });
                        }
                    }
                }
                if let Some(act) = dmm_action {
                    app.validation_pending.insert("dmm".to_string());
                    let ep = app.meter_ep_form.to_endpoint();
                    let tmo = app.config.io_timeout_secs.clamp(2, 30);
                    let probe_kind = match app.config.primary_dmm {
                        pandora_core::PrimaryReferenceDmm::Datron1271 => {
                            pandora_instruments::InstrumentProbeKind::Datron1271
                        }
                        pandora_core::PrimaryReferenceDmm::Datron1281 => {
                            pandora_instruments::InstrumentProbeKind::Datron1281
                        }
                        pandora_core::PrimaryReferenceDmm::Datron4950 => {
                            pandora_instruments::InstrumentProbeKind::Datron4950
                        }
                        pandora_core::PrimaryReferenceDmm::Fluke8508a => {
                            pandora_instruments::InstrumentProbeKind::Fluke8508a
                        }
                        pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                            pandora_instruments::InstrumentProbeKind::Keithley2001
                        }
                        pandora_core::PrimaryReferenceDmm::Keithley2002 => {
                            pandora_instruments::InstrumentProbeKind::Keithley2002
                        }
                        pandora_core::PrimaryReferenceDmm::Hp34420a => {
                            pandora_instruments::InstrumentProbeKind::Hp34420a
                        }
                        pandora_core::PrimaryReferenceDmm::Keithley182 => {
                            pandora_instruments::InstrumentProbeKind::Keithley182
                        }
                        pandora_core::PrimaryReferenceDmm::Keithley2182 => {
                            pandora_instruments::InstrumentProbeKind::Keithley2182
                        }
                        pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => {
                            pandora_instruments::InstrumentProbeKind::SiglentSdm3065x
                        }
                        pandora_core::PrimaryReferenceDmm::Hp3458A => {
                            pandora_instruments::InstrumentProbeKind::Hp3458A
                        }
                    };
                    match act {
                        EndpointCardAction::Validate { identify_display } => {
                            let lbl = identify_display
                                .then(|| app.config.user_tags.meter_3458a.clone())
                                .filter(|s| !s.trim().is_empty());
                            let _ = app.channels.cmd_tx.send(EngineCommand::ValidateInstrument {
                                target_key: "dmm".to_string(),
                                kind: probe_kind,
                                endpoint: ep,
                                display_label: lbl,
                                timeout_secs: tmo,
                            });
                        }
                        EndpointCardAction::RestoreDisplay => {
                            let _ = app
                                .channels
                                .cmd_tx
                                .send(EngineCommand::RestoreInstrumentDisplay {
                                    target_key: "dmm".to_string(),
                                    kind: probe_kind,
                                    endpoint: ep,
                                    timeout_secs: tmo,
                                });
                        }
                    }
                }
                if m3458a_en_before && !app.config.meter_3458a_enabled && app.meter_5790a_enabled {
                    app.active_meter_bezel_5790a = true;
                }
                if !app.config.meter_3458a_enabled && !app.meter_5790a_enabled {
                    app.active_meter_bezel_5790a = false;
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Calibrator-only mode (HP 3458A and Fluke 5790A disabled) — suitable for calibrator diagnostics, self-tests, and calibration backups without reference meters.",
                        )
                        .size(12.2)
                        .color(pal.text_muted),
                    );
                }

                app.config.sim_fast_settle = app.sim_knobs.fast_settle;
                if sim_knobs_dirty {
                    let _ = app.channels.cmd_tx.send(EngineCommand::UpdateSimKnobs {
                        knobs: app.sim_knobs,
                    });
                }

                ui.add_space(10.0);

                // 2. Chevron Collapsible Optional Configurations (Fluke 5790A/B, Datron Options, LAN THP Sensor, HP 3458A Metrology Settings)
                let mut active_opt_tags = Vec::new();
                if app.meter_5790a_enabled
                    || app.config.use_5790a_for_acv
                    || app.config.use_5790a_for_aci
                {
                    active_opt_tags.push("5790A Enabled");
                }
                if app.config.env_sensor.enabled {
                    active_opt_tags.push("LAN THP Enabled");
                }
                let opt_header = if active_opt_tags.is_empty() {
                    if is_datron {
                        "Optional Configurations (Fluke 5790A/B AC Standard, Datron Options, LAN THP Sensor & HP 3458A Metrology Settings)".to_string()
                    } else {
                        "Optional Configurations (Fluke 5790A/B AC Standard, LAN THP Sensor & HP 3458A Metrology Settings)".to_string()
                    }
                } else {
                    format!(
                        "Optional Configurations  [{}]",
                        active_opt_tags.join(" • ")
                    )
                };

                egui::CollapsingHeader::new(RichText::new(opt_header).size(14.5).strong())
                    .id_salt("conn_optional_configs_drawer")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        card_frame(pal).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .checkbox(
                                        &mut app.meter_5790a_enabled,
                                        RichText::new(
                                            "Fluke 5790A / 5790B AC Measurement Standard (Optional / Alternate ACV & ACI)",
                                        )
                                        .size(15.0)
                                        .strong(),
                                    )
                                    .changed()
                                {
                                    meta_changed = true;
                                    if !app.meter_5790a_enabled {
                                        app.config.use_5790a_for_acv = false;
                                        app.config.use_5790a_for_aci = false;
                                        app.active_meter_bezel_5790a = false;
                                    }
                                }
                                if app.meter_5790a_enabled
                                    || app.config.use_5790a_for_acv
                                    || app.config.use_5790a_for_aci
                                {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new("Model:").strong());
                                    egui::ComboBox::from_id_salt("conn_5790_model_sel")
                                        .selected_text(app.config.fluke_5790_model.display_name())
                                        .width(120.0)
                                        .show_ui(ui, |ui| {
                                            for m in pandora_instruments::Fluke5790Model::ALL {
                                                if ui
                                                    .selectable_value(
                                                        &mut app.config.fluke_5790_model,
                                                        m,
                                                        m.display_name(),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            }
                                        });
                                }
                            });
                            ui.label(
                                RichText::new(
                                    "Enable when a physical or simulated Fluke 5790A or 5790B is attached on the bus (auto-detected from *IDN? on connect). Left unchecked, Pandora skips connecting to 5790A.",
                                )
                                .size(12.2)
                                .color(pal.text_muted),
                            );
                        });
                        if app.meter_5790a_enabled
                            || app.config.use_5790a_for_acv
                            || app.config.use_5790a_for_aci
                        {
                            ui.add_space(6.0);
                            let m5790a_badge = app.meter_5790a_state.as_ref().map(|s| {
                                if matches!(
                                    s.state_certainty,
                                    pandora_instruments::HardwareStateCertainty::Unknown { .. }
                                ) {
                                    "State Unknown".to_string()
                                } else {
                                    format!("Connected • SN {}", s.serial)
                                }
                            });
                            let mut dummy_sim_dirty = false;
                            let mut m5790_action: Option<EndpointCardAction> = None;
                            let m5790_val_res = app.validation_results.get("dmm_5790a").cloned();
                            let m5790_val_pending = app.validation_pending.contains("dmm_5790a");
                            meta_changed |= Self::show_endpoint_card(
                                ui,
                                pal,
                                "dmm_5790a",
                                "Fluke 5790A / 5790B AC Measurement Standard",
                                "Fluke 5790A / 5790B AC/DC Transfer Standard (Alternate ACV, ACI, & DCV >= 600 µV)",
                                "e.g. GPIB0::6::INSTR",
                                m5790a_badge,
                                None,
                                &mut app.config.user_tags.meter_5790a,
                                "e.g. Lab 5790A AC Standard",
                                &mut app.config.keep_display_name.meter_5790a,
                                pandora_instruments::InstrumentProbeKind::Fluke5790A,
                                m5790_val_res.as_ref(),
                                m5790_val_pending,
                                &mut m5790_action,
                                &mut app.meter_5790a_form,
                                &app.discovered_visa,
                                InlineSimSection::Meter5790A,
                                &mut app.config.calibrator_family,
                                &mut app.sim_knobs,
                                &mut app.config.auto_confirm_gates_in_sim,
                                &mut dummy_sim_dirty,
                            );
                            if let Some(act) = m5790_action {
                                app.validation_pending.insert("dmm_5790a".to_string());
                                let ep = app.meter_5790a_form.to_endpoint();
                                let tmo = app.config.io_timeout_secs.clamp(2, 30);
                                match act {
                                    EndpointCardAction::Validate { identify_display } => {
                                        let lbl = identify_display
                                            .then(|| app.config.user_tags.meter_5790a.clone())
                                            .filter(|s| !s.trim().is_empty());
                                        let _ = app.channels.cmd_tx.send(
                                            EngineCommand::ValidateInstrument {
                                                target_key: "dmm_5790a".to_string(),
                                                kind: pandora_instruments::InstrumentProbeKind::Fluke5790A,
                                                endpoint: ep,
                                                display_label: lbl,
                                                timeout_secs: tmo,
                                            },
                                        );
                                    }
                                    EndpointCardAction::RestoreDisplay => {
                                        let _ = app.channels.cmd_tx.send(
                                            EngineCommand::RestoreInstrumentDisplay {
                                                target_key: "dmm_5790a".to_string(),
                                                kind: pandora_instruments::InstrumentProbeKind::Fluke5790A,
                                                endpoint: ep,
                                                timeout_secs: tmo,
                                            },
                                        );
                                    }
                                }
                            }
                        }
                        ui.add_space(8.0);
                        if is_datron {
                            card_frame(pal).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new("Datron Model & Installed Options")
                                        .size(15.0)
                                        .strong(),
                                );
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("Hardware Model:");
                                    let mut picked = app.config.calibrator_family;
                                    egui::ComboBox::from_id_salt("conn_datron_hw_model_sel")
                                        .selected_text(match picked {
                                            CalibratorFamily::Datron4708 => "Datron 4708",
                                            _ => "Datron / Wavetek 4808",
                                        })
                                        .width(210.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut picked,
                                                CalibratorFamily::Datron4808,
                                                "Datron / Wavetek 4808",
                                            );
                                            ui.selectable_value(
                                                &mut picked,
                                                CalibratorFamily::Datron4708,
                                                "Datron 4708",
                                            );
                                        });
                                    if picked != app.config.calibrator_family {
                                        app.switch_calibrator_family(picked);
                                        meta_changed = true;
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    meta_changed |= ui
                                        .checkbox(&mut app.config.datron_opt_20_acv, "Opt 20 (ACV)")
                                        .changed();
                                    meta_changed |= ui
                                        .checkbox(
                                            &mut app.config.datron_opt_30_hv_1000v,
                                            "Opt 30 (1000 V)",
                                        )
                                        .changed();
                                    meta_changed |= ui
                                        .checkbox(
                                            &mut app.config.datron_opt_40_current,
                                            "Opt 40 (Current)",
                                        )
                                        .changed();
                                    meta_changed |= ui
                                        .checkbox(
                                            &mut app.config.datron_opt_50_resistance,
                                            "Opt 50 (Resistance)",
                                        )
                                        .changed();
                                    meta_changed |= ui
                                        .checkbox(
                                            &mut app.config.datron_opt_60_current_10a,
                                            "Opt 60 (10 A / 4600)",
                                        )
                                        .changed();
                                    meta_changed |= ui
                                        .checkbox(
                                            &mut app.config.datron_opt_70_wideband,
                                            "Opt 70 (Wideband)",
                                        )
                                        .changed();
                                });
                            });
                            ui.add_space(8.0);
                        }

                        meta_changed |= Self::show_lan_thp_sensor_card(app, ui, pal);
                        ui.add_space(8.0);

                        card_frame(pal).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let dmm_kind = app.config.primary_dmm;
                            ui.label(
                                RichText::new(format!("{} Metrology Settings", dmm_kind.label()))
                                    .size(15.0)
                                    .strong(),
                            );
                            ui.add_space(6.0);
                            ui.add_enabled_ui(app.config.meter_3458a_enabled, |ui| {
                                egui::Grid::new("conn_3458a_settings_grid")
                                    .num_columns(2)
                                    .spacing([12.0, 7.0])
                                    .show(ui, |ui| match dmm_kind {
                                        pandora_core::PrimaryReferenceDmm::Hp3458A => {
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
                                                        if ui
                                                            .selectable_value(
                                                                &mut app.config.meter_ref_tier,
                                                                tier,
                                                                tier.label(),
                                                            )
                                                            .changed()
                                                        {
                                                            meta_changed = true;
                                                        }
                                                    }
                                                });
                                            ui.end_row();

                                            ui.label("4W Ohms OCOMP & DELAY:");
                                            ui.horizontal(|ui| {
                                                for m in MeterOcompMode::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut app.config.meter_ocomp_mode,
                                                            m,
                                                            m.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        meta_changed = true;
                                                    }
                                                }
                                                if ui
                                                    .add_enabled(
                                                        app.config.meter_ocomp_mode
                                                            != MeterOcompMode::Off,
                                                        egui::DragValue::new(
                                                            &mut app.config.meter_ocomp_delay_secs,
                                                        )
                                                        .speed(0.05)
                                                        .range(
                                                            crate::limits::OCOMP_DELAY_MIN_SECS
                                                                ..=crate::limits::OCOMP_DELAY_MAX_SECS,
                                                        )
                                                        .fixed_decimals(2)
                                                        .prefix("DELAY ")
                                                        .suffix(" s"),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            });
                                            ui.end_row();

                                            ui.label("Front Panel VFD:");
                                            let hw_vfd = app.meter_vfd_state.or_else(|| {
                                                app.meter_state
                                                    .as_ref()
                                                    .and_then(|m| m.display_state)
                                            });
                                            if crate::theme::draw_vfd_toggle(
                                                ui,
                                                pal,
                                                &mut app.config.meter_3458a_blank_display,
                                                hw_vfd,
                                                app.meter_vfd_pending,
                                                app.phase_status.3,
                                                "Toggle the HP 3458A front-panel VFD between ON (`DISP ON`) and OFF (`DISP OFF,' '`). Verified live via `DISP?`; automatically restores `DISP ON` on Stop, Abort, Disconnect, and Release to Local.",
                                            )
                                            .is_some()
                                            {
                                                meta_changed = true;
                                                app.meter_vfd_pending = true;
                                                let _ = app.channels.cmd_tx.send(
                                                    EngineCommand::SetMeter3458ADisplayBlank {
                                                        endpoint: app.meter_ep_form.to_endpoint(),
                                                        blank_display: app
                                                            .config
                                                            .meter_3458a_blank_display,
                                                    },
                                                );
                                            }
                                            ui.end_row();
                                        }
                                        pandora_core::PrimaryReferenceDmm::Keithley2002 => {
                                            ui.label("Integration (NPLC):");
                                            if ui
                                                .add(
                                                    egui::DragValue::new(
                                                        &mut app.config.keithley2002_nplc,
                                                    )
                                                    .speed(0.5)
                                                    .range(0.01..=50.0)
                                                    .fixed_decimals(2)
                                                    .suffix(" NPLC (0.01..50)"),
                                                )
                                                .changed()
                                            {
                                                app.config.nplc = app.config.keithley2002_nplc;
                                                meta_changed = true;
                                            }
                                            ui.end_row();

                                            ui.label("AutoZero & Line Sync:");
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .selectable_value(
                                                        &mut app.config.keithley2002_autozero_type,
                                                        pandora_instruments::Keithley2002AutozeroType::Synchronous,
                                                        "SYNC",
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                if ui
                                                    .selectable_value(
                                                        &mut app.config.keithley2002_autozero_type,
                                                        pandora_instruments::Keithley2002AutozeroType::Normal,
                                                        "NORM",
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                if ui
                                                    .checkbox(
                                                        &mut app.config.keithley2002_line_sync,
                                                        "LSYN",
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                if ui
                                                    .checkbox(
                                                        &mut app.config.keithley2002_ocomp,
                                                        "OCOMP (≤200kΩ)",
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            });
                                            ui.end_row();

                                            ui.label("Front Panel VFD:");
                                            let hw_vfd = app.meter_vfd_state.or_else(|| {
                                                app.meter_2002_state.as_ref().map(|s| {
                                                    if s.display_enabled {
                                                        pandora_instruments::Hp3458ADisplayState::On
                                                    } else {
                                                        pandora_instruments::Hp3458ADisplayState::Off
                                                    }
                                                })
                                            });
                                            if crate::theme::draw_vfd_toggle(
                                                ui,
                                                pal,
                                                &mut app.config.meter_3458a_blank_display,
                                                hw_vfd,
                                                app.meter_vfd_pending,
                                                app.phase_status.3,
                                                "Toggle Keithley 2002 VFD via `:DISP:ENAB ON` / `:DISP:ENAB OFF`.",
                                            )
                                            .is_some()
                                            {
                                                meta_changed = true;
                                                app.meter_vfd_pending = true;
                                                let _ = app.channels.cmd_tx.send(
                                                    EngineCommand::SetMeter3458ADisplayBlank {
                                                        endpoint: app.meter_ep_form.to_endpoint(),
                                                        blank_display: app
                                                            .config
                                                            .meter_3458a_blank_display,
                                                    },
                                                );
                                            }
                                            ui.end_row();
                                        }
                                        pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                                            ui.label("Integration (NPLC):");
                                            if ui
                                                .add(
                                                    egui::DragValue::new(
                                                        &mut app.config.keithley2001_nplc,
                                                    )
                                                    .speed(0.5)
                                                    .range(0.01..=10.0)
                                                    .fixed_decimals(2)
                                                    .suffix(" NPLC (0.01..10)"),
                                                )
                                                .changed()
                                            {
                                                app.config.nplc = app.config.keithley2001_nplc;
                                                meta_changed = true;
                                            }
                                            ui.end_row();

                                            ui.label("Ohms & 1801 Preamp:");
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .checkbox(
                                                        &mut app.config.keithley2001_ocomp,
                                                        "OCOMP (≤20kΩ)",
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                if ui
                                                    .checkbox(
                                                        &mut app.config.keithley2001_preamp_1801,
                                                        "1801 Preamp (B-fw)",
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            });
                                            ui.end_row();
                                        }
                                        _ => {
                                            ui.label("Active Profile:");
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} native protocol active (see Reference Measurement & Bus Timing in 2. Calibration Settings)",
                                                    dmm_kind.label()
                                                ))
                                                .size(12.0)
                                                .color(pal.text_muted),
                                            );
                                            ui.end_row();
                                        }
                                    });
                            });
                        });
                    });

                if app.cal_ep_form != cal_form_before {
                    if let Some(ref mut cs) = app.calibrator_state {
                        cs.state_certainty =
                            pandora_instruments::HardwareStateCertainty::Unknown {
                                reason: "Endpoint modified — Poll Bench to verify".into(),
                            };
                    } else {
                        app.calibrator_unknown_reason =
                            Some("Endpoint modified — Poll Bench to verify".into());
                    }
                }
                if app.meter_ep_form != meter_form_before {
                    if let Some(ref mut ms) = app.meter_state {
                        ms.state_certainty =
                            pandora_instruments::HardwareStateCertainty::Unknown {
                                reason: "Endpoint modified — Poll Bench to verify".into(),
                            };
                    }
                }
                if app.meter_5790a_form != m5790a_form_before {
                    if let Some(ref mut fs) = app.meter_5790a_state {
                        fs.state_certainty =
                            pandora_instruments::HardwareStateCertainty::Unknown {
                                reason: "Endpoint modified — Poll Bench to verify".into(),
                            };
                    }
                }

                app.sync_config_from_forms();
                if meta_changed {
                    app.persist_local_state();
                }

                let endpoint_conflicts = app.config.duplicate_endpoint_conflicts();
                let has_endpoint_conflict = !endpoint_conflicts.is_empty();
                if has_endpoint_conflict {
                    ui.add_space(10.0);
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(220, 38, 38, 28))
                        .stroke(Stroke::new(1.5_f32, pal.hv_danger))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Duplicate Instrument Connection Endpoint")
                                    .size(14.5)
                                    .strong()
                                    .color(pal.hv_danger),
                            );
                            for c in &endpoint_conflicts {
                                ui.label(
                                    RichText::new(&c.message)
                                        .size(12.5)
                                        .color(pal.text_primary),
                                );
                            }
                        });
                }

                ui.add_space(12.0);

                // 3. Connect & Verify Action Bar
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let connect_lbl = if app.config.meter_3458a_enabled {
                            if app.meter_5790a_enabled {
                                "Connect & Verify All Instruments"
                            } else {
                                "Connect & Verify Both Instruments"
                            }
                        } else if app.meter_5790a_enabled {
                            "Connect & Verify Calibrator + 5790A"
                        } else {
                            "Connect & Verify Calibrator Only"
                        };
                        let connect_btn = egui::Button::new(
                            RichText::new(connect_lbl)
                                .size(15.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(if has_endpoint_conflict {
                            pal.border
                        } else {
                            pal.accent
                        })
                        .min_size(egui::vec2(280.0, 42.0));

                        if ui
                            .add_enabled(!has_endpoint_conflict, connect_btn)
                            .on_disabled_hover_text(
                                "Resolve duplicate instrument connection endpoints before connecting",
                            )
                            .clicked()
                        {
                            app.sync_config_from_forms();
                            app.persist_local_state();
                            let _ = app.channels.cmd_tx.send(EngineCommand::ConnectAndPoll {
                                config: app.config.clone(),
                            });
                        }

                        let precheck_btn = egui::Button::new(
                            RichText::new("Pre-Check Handshake & Bus Latency").size(14.5),
                        )
                        .min_size(egui::vec2(255.0, 42.0));
                        if ui
                            .add_enabled(!has_endpoint_conflict, precheck_btn)
                            .on_disabled_hover_text(
                                "Resolve duplicate instrument connection endpoints before running pre-check",
                            )
                            .clicked()
                        {
                            app.sync_config_from_forms();
                            let _ = app.channels.cmd_tx.send(EngineCommand::PrecheckBench {
                                config: app.config.clone(),
                            });
                        }

                        let scanner_btn = egui::Button::new(
                            RichText::new("Scan GPIB Bus...").size(14.5).strong(),
                        )
                        .min_size(egui::vec2(175.0, 42.0));
                        if ui
                            .add(scanner_btn)
                            .on_hover_text(
                                "Discover GPIB instruments (PAD 1..30) on your selected gateway and assign them back to Source Calibrator or Reference Multimeter",
                            )
                            .clicked()
                        {
                            app.open_gpib_bus_scanner(GpibScannerReturnTarget::BenchConnection);
                        }

                        let meter_ready = if app.config.meter_3458a_enabled {
                            app.meter_state.as_ref().is_some_and(|m| {
                                m.state_certainty
                                    == pandora_instruments::HardwareStateCertainty::Verified
                            })
                        } else if app.meter_5790a_enabled {
                            app.meter_5790a_state.as_ref().is_some_and(|m| {
                                m.state_certainty
                                    == pandora_instruments::HardwareStateCertainty::Verified
                            })
                        } else {
                            true
                        };
                        let cal_ready = app.calibrator_state.as_ref().is_some_and(|c| {
                            c.state_certainty
                                == pandora_instruments::HardwareStateCertainty::Verified
                        });
                        if cal_ready && meter_ready {
                            let next_btn = egui::Button::new(
                                RichText::new("Continue to Calibration Settings  ->")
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
                            let mut tmo_s: f64 =
                                (app.config.effective_io_timeout_ms() as f64) / 1000.0;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut tmo_s)
                                        .speed(0.5)
                                        .range(1.0..=4_294_967.0)
                                        .max_decimals(3)
                                        .suffix(" s"),
                                )
                                .on_hover_text(
                                    "Per-command GPIB I/O timeout in seconds (1.0 .. 4,294,967.0 s)",
                                )
                                .changed()
                            {
                                let tmo_ms = (tmo_s * 1000.0)
                                    .round()
                                    .clamp(1_000.0, u32::MAX as f64)
                                    as u32;
                                app.config.io_timeout_ms = Some(tmo_ms);
                                app.config.io_timeout_secs = ((tmo_ms as u64) / 1_000).max(1);
                            }
                            ui.label(
                                RichText::new(if is_datron {
                                    "Read-only check (Datron: K0=, L0=, Q2=, V3=, V2=, X8=; Reference DMM identity & status)."
                                } else {
                                    "Read-only check (*IDN?, *OPT?, ISR?, ID?, FUNC?, TEMP?)."
                                })
                                .color(pal.text_muted),
                            );
                        }
                    });

                    if let Some((ok, ref lines)) = app.precheck_summary.clone() {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            draw_pill(
                                ui,
                                if ok { "PRE-CHECK PASS" } else { "PRE-CHECK ISSUE" },
                                Color32::WHITE,
                                if ok { pal.good } else { pal.bad },
                            );
                            if ui.small_button("Dismiss").clicked() {
                                app.precheck_summary = None;
                            }
                        });
                        for line in lines {
                            let col = if line.starts_with("[FAIL]") || line.starts_with("[WARN]") {
                                pal.bad
                            } else {
                                pal.text_secondary
                            };
                            ui.label(RichText::new(line).monospace().size(12.2).color(col));
                        }
                    }
                });

                ui.add_space(10.0);
                egui::CollapsingHeader::new(
                    RichText::new("Saved Bench Setups & Host VISA Discovery")
                        .size(14.0)
                        .strong(),
                )
                .id_salt("conn_saved_setups_drawer")
                .default_open(false)
                .show(ui, |ui| {
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Saved Bench Setups:").strong());
                            if app.profiles_store.bench_presets.is_empty() {
                                ui.label(
                                    RichText::new(
                                        "None saved yet — configure your bench above, enter a name, and click Save.",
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

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Virtual Bench (Offline)").clicked() {
                                        app.cal_ep_form = if is_datron {
                                            EndpointFormState::default_datron(true)
                                        } else {
                                            EndpointFormState::default_calibrator(true)
                                        };
                                        app.meter_ep_form = EndpointFormState::default_meter(true);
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
                                        let _ = app
                                            .channels
                                            .cmd_tx
                                            .send(EngineCommand::ScanVisaResources);
                                    }
                                },
                            );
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
                                    "Found {} VISA instrument resource(s) — select from the VISA dropdown inside either primary card above.",
                                    app.discovered_visa.len()
                                ))
                                .color(pal.good),
                            );
                        }
                    });
                });
            });
    }
}
