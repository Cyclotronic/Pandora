//! Workspace 1: Bench Connection & Gateway Setup.
//! Clean two-card primary instrument configuration (Source Calibrator + Reference Multimeter)
//! with inline Virtual Bench simulator profiles/options, a collapsible Optional Instruments &
//! Metrology Settings section, and the Connect & Verify bar.

use crate::app::{Cal5700App, EndpointFormState, GpibScannerReturnTarget, WorkspaceTab};
use crate::theme::{card_frame, draw_pill, Palette};
use crate::AppFlavor;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use pandora_core::{CalibratorFamily, EngineCommand};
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

const FLUKE_SIM_PROFILES: [(&str, &str, CalibratorFamily); 5] = [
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
    (
        "Fluke5440B",
        "Fluke 5440A/B Direct Voltage Calibrator (±1100 V DCV)",
        CalibratorFamily::Fluke5440B,
    ),
    (
        "Fluke5450A",
        "Fluke 5450A Resistance Calibrator (SHORT + 17 Cardinals)",
        CalibratorFamily::Fluke5450A,
    ),
];

const DATRON_SIM_PROFILES: [(&str, &str, CalibratorFamily); 3] = [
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
    (
        "4200A",
        "Datron / Wavetek 4200A Autocal AC Standard",
        CalibratorFamily::Datron4200A,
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
    ReferenceDmm(pandora_core::PrimaryReferenceDmm),
    Meter5790A,
}

enum EndpointCardAction {
    Validate { identify_display: bool },
    RestoreDisplay,
}

impl ConnectionPanel {
    #[allow(dead_code, clippy::too_many_arguments)]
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
        Self::show_endpoint_card_with_extras(
            ui,
            pal,
            id_prefix,
            title,
            subtitle,
            visa_hint,
            connected_badge,
            enabled_opt,
            user_tag,
            user_tag_hint,
            keep_display_name,
            probe_kind,
            validation_result,
            validation_pending,
            card_action,
            form,
            discovered_visa,
            inline_sim,
            cal_family,
            sim_knobs,
            auto_confirm_gates_in_sim,
            sim_knobs_dirty,
            0.0,
            |_| {},
            |_| {},
        )
        .0
    }

    #[allow(clippy::too_many_arguments)]
    fn show_endpoint_card_with_extras(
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
        min_content_h: f32,
        header_extra: impl FnOnce(&mut egui::Ui),
        footer_extra: impl FnOnce(&mut egui::Ui),
    ) -> (bool, f32) {
        let mut meta_changed = false;
        let mut natural_h = 0.0_f32;
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let inner = ui.vertical(|ui| {
            let is_enabled = enabled_opt.as_ref().map_or(true, |(flag, _)| **flag);
            let (badge, badge_fg, badge_bg) = if !is_enabled {
                ("Disabled", pal.text_muted, pal.card_alt_bg)
            } else {
                match &connected_badge {
                    Some(lbl) => (lbl.as_str(), Color32::WHITE, pal.good),
                    None => ("Not Polled", pal.text_muted, pal.card_alt_bg),
                }
            };
            // Generalized top instrument row: Title/Subtitle on left, Test / Validate + Status pill on right.
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).size(15.5).strong());
                    ui.label(RichText::new(subtitle).size(12.0).color(pal.text_muted));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if is_enabled {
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
                    }
                    draw_pill(ui, badge, badge_fg, badge_bg);
                });
            });

            if let Some((flag, toggle_lbl)) = enabled_opt {
                ui.add_space(4.0);
                if ui
                    .checkbox(flag, RichText::new(toggle_lbl).size(12.8).strong())
                    .changed()
                {
                    meta_changed = true;
                }
            }

            if !is_enabled {
                return;
            }

            ui.add_space(4.0);
            let backend_summary = BACKEND_CHOICES[form.backend_idx.min(6)].0;
            let tag_summary = if user_tag.trim().is_empty() {
                "No Tag".to_string()
            } else {
                user_tag.trim().to_string()
            };
            let details_hdr = format!("Details  •  {tag_summary}  •  {backend_summary}");
            egui::CollapsingHeader::new(RichText::new(details_hdr).size(12.5).strong())
                .id_salt(format!("{id_prefix}_details_collapse"))
                .default_open(id_prefix == "cal" || id_prefix == "dmm")
                .show(ui, |ui| {
            header_extra(ui);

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

            ui.add_space(8.0);
            ui.label(RichText::new("Transport Backend").strong());
            let idx = form.backend_idx.min(6);
            crate::theme::combo_box(format!("{id_prefix}_backend"))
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
                        crate::theme::combo_box(format!("{id_prefix}_visa_pick"))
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
                            crate::theme::combo_box(format!("{id_prefix}_lxi_term"))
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
                                                crate::theme::combo_box(format!("{id_prefix}_sim_prof_cb"))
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
                                                crate::theme::combo_box(format!("{id_prefix}_sim_prof_cb"))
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
                                InlineSimSection::ReferenceDmm(dmm_kind) => {
                                    let is_3458 =
                                        dmm_kind == pandora_core::PrimaryReferenceDmm::Hp3458A;
                                    ui.label(
                                        RichText::new(format!(
                                            "Virtual {} Profile & Impairment Options",
                                            dmm_kind.short_label()
                                        ))
                                        .size(13.0)
                                        .strong()
                                        .color(pal.accent_fg()),
                                    );
                                    ui.add_space(4.0);
                                    egui::Grid::new(format!("{id_prefix}_sim_dmm_grid"))
                                        .num_columns(2)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            if is_3458 {
                                                ui.label("Simulated 3458A Profile:");
                                                let cur_desc = HP3458A_SIM_PROFILES
                                                    .iter()
                                                    .find(|(k, _)| {
                                                        form.sim_profile.eq_ignore_ascii_case(k)
                                                    })
                                                    .map(|(_, d)| *d)
                                                    .unwrap_or(HP3458A_SIM_PROFILES[0].1);
                                                crate::theme::combo_box(format!(
                                                    "{id_prefix}_sim_dmm_cb"
                                                ))
                                                .selected_text(cur_desc)
                                                .width((ui.available_width() - 8.0).max(160.0))
                                                .show_ui(ui, |ui| {
                                                    for (k, desc) in HP3458A_SIM_PROFILES {
                                                        let is_sel = form
                                                            .sim_profile
                                                            .eq_ignore_ascii_case(k);
                                                        if ui
                                                            .selectable_label(is_sel, desc)
                                                            .clicked()
                                                        {
                                                            form.sim_profile = k.to_string();
                                                            meta_changed = true;
                                                        }
                                                    }
                                                });
                                                ui.end_row();
                                            } else {
                                                ui.label(format!(
                                                    "Simulated {} Profile:",
                                                    dmm_kind.short_label()
                                                ));
                                                let expected_profile =
                                                    dmm_kind.default_sim_profile();
                                                if form.sim_profile != expected_profile {
                                                    form.sim_profile =
                                                        expected_profile.to_string();
                                                    meta_changed = true;
                                                }
                                                ui.monospace(expected_profile);
                                                ui.end_row();
                                            }

                                            ui.label("Simulated GPIB PAD:");
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut form.sim_pad)
                                                        .range(0..=30),
                                                )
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

            // Front-Panel Display Label controls inside collapsible Details section
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            let caps = probe_kind.capabilities();
            ui.horizontal_wrapped(|ui| {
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

            footer_extra(ui);
                }); // end collapsible Details section
            });
            natural_h = inner.response.rect.height();
            if min_content_h > natural_h {
                ui.allocate_space(egui::vec2(0.0, min_content_h - natural_h));
            }
        });
        (meta_changed, natural_h)
    }

    #[allow(dead_code)]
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
                ui.label("Generalized bench instrument list (indexed by Footprint ID). Expand any instrument for User Tag & Transport Backend details, or click Test / Validate on the right.");
                ui.add_space(10.0);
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
                let mut switch_cal_to: Option<CalibratorFamily> = None;

                let is_datron = app.is_datron_active();
                let is_5440 = app.is_fluke_5440_active();
                let is_5450a = app.is_fluke_5450a_active();
                let (cal_sub, cal_visa_hint) = if is_datron {
                    (
                        "Datron / Wavetek 4708 or 4808 Multifunction Standard",
                        "e.g. GPIB0::16::INSTR",
                    )
                } else if is_5440 {
                    (
                        "Fluke 5440A/B Direct Voltage Calibrator (IEEE-488.1, DCV only ±1100 V)",
                        "e.g. GPIB0::3::INSTR",
                    )
                } else if is_5450a {
                    (
                        "Fluke 5450A Resistance Calibrator (IEEE-488.1, SHORT + 1 Ω..100 MΩ)",
                        "e.g. GPIB0::11::INSTR",
                    )
                } else {
                    (
                        "Fluke 5700A, 5720A, or 5730A (+ 5725A Amplifier)",
                        "e.g. GPIB0::4::INSTR",
                    )
                };

                // 1. Primary Required Instruments (Source + Multimeter)
                let cal_probe_kind = if is_datron {
                    pandora_instruments::InstrumentProbeKind::Datron4708
                } else if is_5440 {
                    pandora_instruments::InstrumentProbeKind::Fluke5440B
                } else if is_5450a {
                    pandora_instruments::InstrumentProbeKind::Fluke5450A
                } else {
                    pandora_instruments::InstrumentProbeKind::Fluke57xx
                };
                let mut cal_action: Option<EndpointCardAction> = None;
                let mut dmm_action: Option<EndpointCardAction> = None;
                let cal_val_res = app.validation_results.get("cal").cloned();
                let cal_val_pending = app.validation_pending.contains("cal");
                let dmm_val_res = app.validation_results.get("dmm").cloned();
                let dmm_val_pending = app.validation_pending.contains("dmm");
                let primary_pair_h_id = egui::Id::new("conn_source_multimeter_pair_h");
                let prev_pair_h: f32 = ui
                    .ctx()
                    .data(|d| d.get_temp::<f32>(primary_pair_h_id))
                    .unwrap_or(0.0);
                let mut right_card_h = 0.0_f32;
                let show_active_cal_picker = app.flavor == AppFlavor::Calibration;
                let cur_cal_family = app.config.calibrator_family;

                // Generalized Footprint-Indexed Instrument Rows (Instrument A, Instrument B, ...)
                // All bench instruments live on the same flat layer (no Optional Configurations drawer).
                let cal_fp_id = match app.config.calibrator_family {
                    CalibratorFamily::Fluke5700A => "FP_CAL_5700A_A",
                    CalibratorFamily::Fluke5700Aep => "FP_CAL_5700AEP_A",
                    CalibratorFamily::Fluke5720A => "FP_CAL_5720A_A",
                    CalibratorFamily::Fluke5730A => "FP_CAL_5730A_A",
                    CalibratorFamily::Datron4808 => "FP_CAL_4808_A",
                    CalibratorFamily::Datron4708 => "FP_CAL_4708_A",
                    CalibratorFamily::Datron4200A => "FP_CAL_4200A_A",
                    CalibratorFamily::Fluke5440B => "FP_CAL_5440B_A",
                    CalibratorFamily::Fluke5450A => "FP_CAL_5450A_A",
                };
                let dmm_fp_id = match app.config.primary_dmm {
                    pandora_core::PrimaryReferenceDmm::Hp3458A => "FP_DMM_3458A_A",
                    pandora_core::PrimaryReferenceDmm::Datron1281 => "FP_DMM_1281_A",
                    pandora_core::PrimaryReferenceDmm::Datron1271 => "FP_DMM_1271_A",
                    pandora_core::PrimaryReferenceDmm::Datron4950 => "FP_DMM_4950_A",
                    pandora_core::PrimaryReferenceDmm::Fluke8508a => "FP_DMM_8508A_A",
                    pandora_core::PrimaryReferenceDmm::Keithley2001 => "FP_DMM_2001_A",
                    pandora_core::PrimaryReferenceDmm::Keithley2002 => "FP_DMM_2002_A",
                    pandora_core::PrimaryReferenceDmm::Hp34420a => "FP_NVM_34420A_A",
                    pandora_core::PrimaryReferenceDmm::Keithley182 => "FP_NVM_182_A",
                    pandora_core::PrimaryReferenceDmm::Keithley2182 => "FP_NVM_2182A_A",
                    pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => "FP_DMM_SDM3065X_A",
                };
                let inst_a_role = if app.config.swap_standard_dut_roles {
                    "Standard"
                } else {
                    "DUT"
                };
                let inst_b_role = if app.config.swap_standard_dut_roles {
                    "DUT"
                } else {
                    "Standard"
                };
                let inst_a_title = format!(
                    "Instrument A ({inst_a_role})  •  {}  [{}]",
                    app.config.calibrator_family.label(),
                    cal_fp_id.strip_prefix("FP_").unwrap_or(cal_fp_id)
                );
                let inst_b_title = format!(
                    "Instrument B ({inst_b_role})  •  {}  [{}]",
                    app.config.primary_dmm.label(),
                    dmm_fp_id.strip_prefix("FP_").unwrap_or(dmm_fp_id)
                );

                // Role Assignment & IAL Instrument Management Bar
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Roles: Instrument A = {inst_a_role}  •  Instrument B = {inst_b_role}"
                        ))
                        .size(12.2)
                        .strong()
                        .color(pal.text_secondary),
                    );
                    if ui
                        .button("Swap Standard / DUT")
                        .on_hover_text(
                            "Reverse Standard and DUT roles between Instrument A and Instrument B (updates TUR calculation accordingly)",
                        )
                        .clicked()
                    {
                        app.config.swap_standard_dut_roles = !app.config.swap_standard_dut_roles;
                        meta_changed = true;
                    }
                    ui.separator();
                    let mut add_ial_meta: Option<pandora_instruments::ial::InstrumentDriverMeta> =
                        None;
                    ui.menu_button("+ Add Instrument", |ui| {
                        ui.set_min_width(240.0);
                        let mut drivers: Vec<_> = app
                            .driver_registry
                            .all()
                            .map(pandora_instruments::InstrumentDriver::metadata)
                            .filter(|m| {
                                !matches!(
                                    m.family,
                                    pandora_instruments::InstrumentFamily::Interconnect
                                        | pandora_instruments::InstrumentFamily::Interface
                                )
                            })
                            .collect();
                        drivers.sort_by(|a, b| a.model.cmp(&b.model));
                        egui::ScrollArea::vertical()
                            .max_height(320.0)
                            .show(ui, |ui| {
                                for m in drivers {
                                    let lbl = format!(
                                        "{} {} ({})",
                                        m.manufacturer,
                                        m.model,
                                        m.family.label()
                                    );
                                    if ui.button(lbl).clicked() {
                                        add_ial_meta = Some(m.clone());
                                        ui.close_menu();
                                    }
                                }
                            });
                    });
                    if let Some(meta) = add_ial_meta {
                        let fp_id = app.block_diagram.add_driver_instance(&meta);
                        app.push_log(
                            pandora_core::LogLevel::Info,
                            format!(
                                "Added {} {} ({}) to Bench Connections & Block Diagram.",
                                meta.manufacturer,
                                meta.model,
                                fp_id.as_str().strip_prefix("FP_").unwrap_or(fp_id.as_str())
                            ),
                        );
                        meta_changed = true;
                    }
                });
                ui.add_space(4.0);

                let (cal_changed, cal_h) = Self::show_endpoint_card_with_extras(
                    ui,
                    pal,
                    "cal",
                    &inst_a_title,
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
                    0.0,
                    |ui| {
                        if show_active_cal_picker {
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                draw_pill(ui, "ACTIVE CALIBRATOR", Color32::WHITE, pal.accent);
                                let mut selected_fam = cur_cal_family;
                                crate::theme::combo_box("conn_active_calibrator_sel")
                                    .selected_text(selected_fam.label())
                                    .width(230.0)
                                    .show_ui(ui, |ui| {
                                        for fam in [
                                            CalibratorFamily::Fluke5700A,
                                            CalibratorFamily::Fluke5720A,
                                            CalibratorFamily::Fluke5730A,
                                            CalibratorFamily::Fluke5440B,
                                            CalibratorFamily::Fluke5450A,
                                            CalibratorFamily::Datron4708,
                                            CalibratorFamily::Datron4808,
                                            CalibratorFamily::Datron4200A,
                                        ] {
                                            ui.selectable_value(
                                                &mut selected_fam,
                                                fam,
                                                fam.label(),
                                            );
                                        }
                                    });
                                if selected_fam != cur_cal_family {
                                    switch_cal_to = Some(selected_fam);
                                }
                            });
                            ui.label(
                                RichText::new(
                                    "Per-model GPIB endpoints, options, and custom test points are stored independently. Switching disarms write-gates and never probes hardware until you click Test / Validate.",
                                )
                                .size(11.4)
                                .color(pal.text_muted),
                            );
                        }
                    },
                    |_| {},
                );
                meta_changed |= cal_changed;
                let left_card_h = cal_h;
                ui.add_space(8.0);
                ui.vertical(|ui| {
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
                        let mut dmm_switched_to: Option<pandora_core::PrimaryReferenceDmm> = None;
                        let prev_dmm = app.config.primary_dmm;
                        let (dmm_changed, dmm_h) = Self::show_endpoint_card_with_extras(
                            ui,
                            pal,
                            "dmm",
                            &inst_b_title,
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
                            InlineSimSection::ReferenceDmm(prev_dmm),
                            &mut app.config.calibrator_family,
                            &mut app.sim_knobs,
                            &mut app.config.auto_confirm_gates_in_sim,
                            &mut sim_knobs_dirty,
                            0.0,
                            |ui| {
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("Primary DMM:").strong().size(12.2));
                                    let mut sel_dmm = prev_dmm;
                                    crate::theme::combo_box("bench_primary_dmm_sel")
                                        .selected_text(sel_dmm.label())
                                        .width(230.0)
                                        .show_ui(ui, |ui| {
                                            for dmm in pandora_core::PrimaryReferenceDmm::ALL {
                                                ui.selectable_value(&mut sel_dmm, dmm, dmm.label());
                                            }
                                        });
                                    if sel_dmm != prev_dmm {
                                        dmm_switched_to = Some(sel_dmm);
                                    }
                                });
                            },
                            |_| {},
                        );
                        meta_changed |= dmm_changed;
                        right_card_h = dmm_h;
                        if let Some(new_dmm) = dmm_switched_to {
                            app.config.primary_dmm = new_dmm;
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
                                    app.meter_ep_form.sim_profile = "siglent_sdm3065x".to_string();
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
                let _ = (prev_pair_h, left_card_h, right_card_h, primary_pair_h_id);
                if let Some(fam) = switch_cal_to {
                    app.switch_calibrator_family(fam);
                }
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
                if !app.config.meter_3458a_enabled
                    && !app.meter_5790a_enabled
                    && !app.config.mil6010b_enabled
                {
                    app.active_meter_bezel_5790a = false;
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Calibrator-only mode — suitable for calibrator diagnostics, self-tests, and calibration backups without reference meters.",
                        )
                        .size(12.2)
                        .color(pal.text_muted),
                    );
                } else if !app.config.meter_3458a_enabled && !app.meter_5790a_enabled {
                    app.active_meter_bezel_5790a = false;
                }

                app.config.sim_fast_settle = app.sim_knobs.fast_settle;
                if sim_knobs_dirty {
                    let _ = app.channels.cmd_tx.send(EngineCommand::UpdateSimKnobs {
                        knobs: app.sim_knobs,
                    });
                }

                // Disciplined Calibration Reference / DUT DMM Block (only shown in Disciplined mode)
                if app.config.operation_mode == pandora_core::OperationMode::DisciplinedCalibration {
                    ui.add_space(8.0);
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Disciplined Transfer DMM  •  {}  [DMM_DISCIPLINED_B]",
                                        app.config.disciplined_dut_dmm.label()
                                    ))
                                    .size(15.5)
                                    .strong(),
                                );
                                ui.label(
                                    RichText::new(
                                        "Additional multimeter endpoint for Disciplined Calibration (A-B-A / A-B / Synchronous Parallel)",
                                    )
                                    .size(12.0)
                                    .color(pal.text_muted),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                draw_pill(
                                    ui,
                                    if app.config.disciplined_dut_enabled {
                                        "Enabled"
                                    } else {
                                        "Disabled"
                                    },
                                    if app.config.disciplined_dut_enabled {
                                        Color32::WHITE
                                    } else {
                                        pal.text_muted
                                    },
                                    if app.config.disciplined_dut_enabled {
                                        pal.good
                                    } else {
                                        pal.card_alt_bg
                                    },
                                );
                            });
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .checkbox(
                                    &mut app.config.disciplined_dut_enabled,
                                    RichText::new("Enable Separate Disciplined DMM Endpoint")
                                        .size(12.8)
                                        .strong(),
                                )
                                .changed()
                            {
                                if !app.config.disciplined_dut_enabled {
                                    app.config.disciplined_dut_endpoint = None;
                                } else if app.config.disciplined_dut_endpoint.is_none() {
                                    app.config.disciplined_dut_endpoint = Some(
                                        pandora_transport::EndpointConfig::Simulated {
                                            profile: "3458a".to_string(),
                                            pad: 23,
                                        },
                                    );
                                }
                                meta_changed = true;
                            }
                            ui.add_space(10.0);
                            ui.label(RichText::new("Model:").strong().size(12.2));
                            crate::theme::combo_box("conn_disciplined_dut_model_cb")
                                .selected_text(app.config.disciplined_dut_dmm.label())
                                .width(200.0)
                                .show_ui(ui, |ui| {
                                    for dmm in pandora_core::PrimaryReferenceDmm::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut app.config.disciplined_dut_dmm,
                                                dmm,
                                                dmm.label(),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    }
                                });
                        });
                        if app.config.disciplined_dut_enabled {
                            ui.add_space(4.0);
                            let ep = app.config.disciplined_dut_endpoint.get_or_insert_with(|| {
                                pandora_transport::EndpointConfig::Simulated {
                                    profile: "3458a".to_string(),
                                    pad: 23,
                                }
                            });
                            let mut ep_kind = match ep {
                                pandora_transport::EndpointConfig::Visa { .. } => 0usize,
                                pandora_transport::EndpointConfig::Vxi11Lan { .. } => 1usize,
                                pandora_transport::EndpointConfig::PrologixEthernet { .. } => {
                                    2usize
                                }
                                pandora_transport::EndpointConfig::Simulated { .. } => 3usize,
                                _ => 0usize,
                            };
                            let ep_labels = [
                                "VISA (NI/Keysight)",
                                "VXI-11 LAN (E5810A)",
                                "Prologix Ethernet",
                                "Simulated",
                            ];
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Interface:").strong().size(12.2));
                                let prev_kind = ep_kind;
                                crate::theme::combo_box("conn_disciplined_ep_kind")
                                    .selected_text(ep_labels[ep_kind])
                                    .width(180.0)
                                    .show_ui(ui, |ui| {
                                        for (i, lbl) in ep_labels.iter().enumerate() {
                                            ui.selectable_value(&mut ep_kind, i, *lbl);
                                        }
                                    });
                                if ep_kind != prev_kind {
                                    *ep = match ep_kind {
                                        0 => pandora_transport::EndpointConfig::Visa {
                                            resource: "GPIB0::23::INSTR".to_string(),
                                        },
                                        1 => pandora_transport::EndpointConfig::Vxi11Lan {
                                            host: "192.0.2.10".to_string(),
                                            interface: "gpib0".to_string(),
                                            pad: 23,
                                            sad: None,
                                        },
                                        2 => pandora_transport::EndpointConfig::PrologixEthernet {
                                            host: "192.0.2.10".to_string(),
                                            port: 1234,
                                            pad: 23,
                                            sad: None,
                                        },
                                        _ => pandora_transport::EndpointConfig::Simulated {
                                            profile: "3458a".to_string(),
                                            pad: 23,
                                        },
                                    };
                                    meta_changed = true;
                                }
                                match ep {
                                    pandora_transport::EndpointConfig::Visa { resource } => {
                                        ui.label("Resource:");
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(resource)
                                                    .desired_width(180.0),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    }
                                    pandora_transport::EndpointConfig::Vxi11Lan {
                                        host,
                                        interface,
                                        pad,
                                        ..
                                    } => {
                                        ui.label("Host:");
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(host)
                                                    .desired_width(120.0),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        ui.label("Iface:");
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(interface)
                                                    .desired_width(64.0),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        ui.label("PAD:");
                                        if ui
                                            .add(egui::DragValue::new(pad).range(0..=30))
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    }
                                    pandora_transport::EndpointConfig::PrologixEthernet {
                                        host,
                                        port,
                                        pad,
                                        ..
                                    } => {
                                        ui.label("Host:");
                                        if ui
                                            .add(
                                                egui::TextEdit::singleline(host)
                                                    .desired_width(120.0),
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                        ui.label("Port:");
                                        if ui.add(egui::DragValue::new(port)).changed() {
                                            meta_changed = true;
                                        }
                                        ui.label("PAD:");
                                        if ui
                                            .add(egui::DragValue::new(pad).range(0..=30))
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    }
                                    pandora_transport::EndpointConfig::Simulated { pad, .. } => {
                                        ui.label("Sim PAD:");
                                        if ui
                                            .add(egui::DragValue::new(pad).range(0..=30))
                                            .changed()
                                        {
                                            meta_changed = true;
                                        }
                                    }
                                    _ => {}
                                }
                            });
                        }
                    });
                }

                let show_inst_c = app.config.operation_mode
                    == pandora_core::OperationMode::ExtendedCalibration
                    || app.meter_5790a_enabled
                    || app.block_diagram.bench_setup.instances.iter().any(|i| {
                        i.footprint_id.as_str() == "FP_DMM_5790A_A"
                            || i.footprint_id.as_str() == "FP_AC_5790A_A"
                    });
                if show_inst_c {
                ui.add_space(8.0);

                // Instrument C — Fluke 5790A / 5790B AC Measurement Standard (flat same-layer row)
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
                let inst_c_title = format!(
                    "Instrument C  •  {}  [DMM_5790A_A]",
                    app.config.fluke_5790_model.display_name()
                );
                let prev_5790_en = app.meter_5790a_enabled;
                let (m5790_changed, _) = Self::show_endpoint_card_with_extras(
                    ui,
                    pal,
                    "dmm_5790a",
                    &inst_c_title,
                    "Fluke 5790A / 5790B AC/DC Transfer Standard (Alternate ACV, ACI, & DCV >= 600 µV)",
                    "e.g. GPIB0::6::INSTR",
                    m5790a_badge,
                    Some((
                        &mut app.meter_5790a_enabled,
                        "Enable Fluke 5790A / 5790B AC Measurement Standard",
                    )),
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
                    0.0,
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("5790 Model:").strong().size(12.2));
                            crate::theme::combo_box("conn_5790_model_sel")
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
                        });
                    },
                    |_| {},
                );
                meta_changed |= m5790_changed;
                if prev_5790_en && !app.meter_5790a_enabled {
                    app.config.use_5790a_for_acv = false;
                    app.config.use_5790a_for_aci = false;
                    app.active_meter_bezel_5790a = false;
                }
                if let Some(act) = m5790_action {
                    app.validation_pending.insert("dmm_5790a".to_string());
                    let ep = app.meter_5790a_form.to_endpoint();
                    let tmo = app.config.io_timeout_secs.clamp(2, 30);
                    match act {
                        EndpointCardAction::Validate { identify_display } => {
                            let lbl = identify_display
                                .then(|| app.config.user_tags.meter_5790a.clone())
                                .filter(|s| !s.trim().is_empty());
                            let _ = app.channels.cmd_tx.send(EngineCommand::ValidateInstrument {
                                target_key: "dmm_5790a".to_string(),
                                kind: pandora_instruments::InstrumentProbeKind::Fluke5790A,
                                endpoint: ep,
                                display_label: lbl,
                                timeout_secs: tmo,
                            });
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
                } // end if show_inst_c

                let show_inst_d = app.config.operation_mode
                    == pandora_core::OperationMode::ExtendedCalibration
                    || app.config.mil6010b_enabled
                    || app.block_diagram.bench_setup.instances.iter().any(|i| {
                        i.footprint_id.as_str() == "FP_BRG_6010B_A"
                            || i.footprint_id.as_str() == "FP_DCC_6010B_A"
                    });
                if show_inst_d {
                ui.add_space(8.0);

                // Instrument D — MIL 6010B DCC Resistance Bridge (flat same-layer row with right-side Test/Validate & collapsible Details)
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(
                                    "Instrument D  •  MIL 6010B DCC Bridge  [BRG_6010B_A]",
                                )
                                .size(15.5)
                                .strong(),
                            );
                            ui.label(
                                RichText::new(
                                    "Measurements International Model 6010B Direct Current Comparator Resistance Bridge (OHM-DCC, default PAD 15)",
                                )
                                .size(12.0)
                                .color(pal.text_muted),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if app.config.mil6010b_enabled
                                && ui
                                    .add_enabled(
                                        !app.mil6010b_running,
                                        egui::Button::new(
                                            RichText::new("Test / Validate").size(12.2).strong(),
                                        ),
                                    )
                                    .on_hover_text("Query MIL 6010B bridge status (Q)")
                                    .clicked()
                            {
                                let ep = app.mil6010b_ep_form.to_endpoint();
                                app.config.mil6010b_endpoint = Some(ep.clone());
                                let _ = app.channels.cmd_tx.send(
                                    EngineCommand::QueryMil6010bStatus { endpoint: ep },
                                );
                            }
                            if !app.config.mil6010b_enabled {
                                draw_pill(ui, "Disabled", pal.text_muted, pal.card_alt_bg);
                            } else if app.mil6010b_state.connected {
                                draw_pill(ui, "Connected", Color32::WHITE, pal.good);
                            } else {
                                draw_pill(ui, "Not Polled", pal.text_muted, pal.card_alt_bg);
                            }
                        });
                    });

                    ui.add_space(4.0);
                    if ui
                        .checkbox(
                            &mut app.config.mil6010b_enabled,
                            RichText::new("Enable MIL 6010B DCC Resistance Bridge")
                                .size(12.8)
                                .strong(),
                        )
                        .changed()
                    {
                        meta_changed = true;
                        if app.config.mil6010b_enabled {
                            pandora_core::protocol::backfill_ohm_dcc_points(
                                &mut app.config.custom_points,
                                is_datron,
                            );
                        } else {
                            app.fn_ohm_dcc = false;
                            app.config.use_mil6010b_for_ohms = false;
                            app.active_meter_bezel_mil6010b = false;
                        }
                    }

                    if app.config.mil6010b_enabled {
                        ui.add_space(4.0);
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
                        egui::CollapsingHeader::new(
                            RichText::new(format!(
                                "Details  •  MIL 6010B  •  {}",
                                backends[idx]
                            ))
                            .size(12.5)
                            .strong(),
                        )
                        .id_salt("conn_mil6010b_details_collapse")
                        .default_open(false)
                        .show(ui, |ui| {
                            egui::ComboBox::from_id_salt("conn_mil6010b_backend_combo")
                                .selected_text(backends[idx])
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    for (i, label) in backends.iter().enumerate() {
                                        if ui
                                            .selectable_value(
                                                &mut app.mil6010b_ep_form.backend_idx,
                                                i,
                                                *label,
                                            )
                                            .changed()
                                        {
                                            meta_changed = true;
                                            if i == 4 {
                                                app.mil6010b_ep_form.sim_profile =
                                                    "mil6010b".to_string();
                                                app.mil6010b_ep_form.sim_pad =
                                                    pandora_instruments::MIL6010B_DEFAULT_GPIB_PAD;
                                            }
                                        }
                                    }
                                });
                            ui.add_space(6.0);

                            egui::Grid::new("conn_mil6010b_ep_grid")
                                .num_columns(2)
                                .spacing([10.0, 6.0])
                                    .show(ui, |ui| match app.mil6010b_ep_form.backend_idx {
                                        0 => {
                                            ui.label("VISA Resource:");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut app.mil6010b_ep_form.visa_resource,
                                                    )
                                                    .desired_width(210.0),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.end_row();
                                        }
                                        1 => {
                                            ui.label("Host / IP:");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut app.mil6010b_ep_form.prologix_host,
                                                    )
                                                    .desired_width(170.0),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.end_row();
                                            ui.label("Port / GPIB PAD:");
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(
                                                            &mut app.mil6010b_ep_form.prologix_port,
                                                        )
                                                        .range(1..=65535),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                ui.label("PAD:");
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(
                                                            &mut app.mil6010b_ep_form.prologix_pad,
                                                        )
                                                        .range(0..=30),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            });
                                            ui.end_row();
                                        }
                                        2 => {
                                            ui.label("Serial Port:");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut app.mil6010b_ep_form.usb_port_name,
                                                    )
                                                    .desired_width(150.0),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.end_row();
                                            ui.label("GPIB PAD:");
                                            if ui
                                                .add(
                                                    egui::DragValue::new(
                                                        &mut app.mil6010b_ep_form.usb_pad,
                                                    )
                                                    .range(0..=30),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.end_row();
                                        }
                                        3 => {
                                            ui.label("VXI-11 Host:");
                                            if ui
                                                .add(
                                                    egui::TextEdit::singleline(
                                                        &mut app.mil6010b_ep_form.vxi11_host,
                                                    )
                                                    .desired_width(170.0),
                                                )
                                                .changed()
                                            {
                                                meta_changed = true;
                                            }
                                            ui.end_row();
                                            ui.label("Interface / PAD:");
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add(
                                                        egui::TextEdit::singleline(
                                                            &mut app
                                                                .mil6010b_ep_form
                                                                .vxi11_interface,
                                                        )
                                                        .desired_width(80.0),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                ui.label("PAD:");
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(
                                                            &mut app.mil6010b_ep_form.vxi11_pad,
                                                        )
                                                        .range(0..=30),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            });
                                            ui.end_row();
                                        }
                                        4 => {
                                            ui.label("Sim Profile:");
                                            ui.label(
                                                RichText::new(
                                                    "Simulated MIL 6010B DCC Bridge (PAD 15)",
                                                )
                                                .color(pal.accent),
                                            );
                                            ui.end_row();
                                        }
                                        _ => {
                                            ui.label("LXI Host / Port:");
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add(
                                                        egui::TextEdit::singleline(
                                                            &mut app.mil6010b_ep_form.lxi_host,
                                                        )
                                                        .desired_width(140.0),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(
                                                            &mut app.mil6010b_ep_form.lxi_port,
                                                        )
                                                        .range(1..=65535),
                                                    )
                                                    .changed()
                                                {
                                                    meta_changed = true;
                                                }
                                            });
                                            ui.end_row();
                                        }
                                    });

                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .add_enabled(
                                            !app.mil6010b_running,
                                            egui::Button::new("Query Status (Q)"),
                                        )
                                        .clicked()
                                    {
                                        let ep = app.mil6010b_ep_form.to_endpoint();
                                        app.config.mil6010b_endpoint = Some(ep.clone());
                                        let _ = app.channels.cmd_tx.send(
                                            EngineCommand::QueryMil6010bStatus { endpoint: ep },
                                        );
                                    }
                                    if ui
                                        .add_enabled(
                                            !app.mil6010b_running,
                                            egui::Button::new("Standby (S)"),
                                        )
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
                                        app.mil6010b_ep_form =
                                            EndpointFormState::default_mil6010b(true);
                                        app.config.mil6010b_endpoint =
                                            Some(app.mil6010b_ep_form.to_endpoint());
                                        meta_changed = true;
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
                                    ui.label(
                                        RichText::new(msg).size(11.8).color(pal.text_muted),
                                    );
                                }
                        }); // end MIL 6010B collapsible Details
                    }
                });
                } // end if show_inst_d

                // Additional IAL Instruments (Instrument E, F, ...) added via Block Diagram Library
                let extra_fps: Vec<(pandora_instruments::FootprintId, pandora_instruments::InstrumentFootprint, pandora_instruments::InstrumentType, bool)> = app
                    .block_diagram
                    .bench_setup
                    .instances
                    .iter()
                    .filter(|inst| {
                        let id = inst.footprint_id.as_str();
                        id != cal_fp_id
                            && id != dmm_fp_id
                            && id != "FP_DMM_5790A_A"
                            && id != "FP_BRG_6010B_A"
                    })
                    .filter_map(|inst| {
                        let fp = app.block_diagram.inventory.get(&inst.footprint_id)?;
                        if matches!(
                            fp.family,
                            pandora_instruments::InstrumentFamily::Interconnect
                                | pandora_instruments::InstrumentFamily::Interface
                        ) {
                            return None;
                        }
                        Some((
                            inst.footprint_id.clone(),
                            fp.clone(),
                            inst.instrument_type,
                            inst.enabled,
                        ))
                    })
                    .collect();

                let mut remove_extra_fp: Option<pandora_instruments::FootprintId> = None;
                for (extra_idx, (fp_id, fp, role, enabled)) in extra_fps.into_iter().enumerate() {
                    let letter = (b'E' + (extra_idx as u8).min(21)) as char;
                    let clean_fp_id = fp_id
                        .as_str()
                        .strip_prefix("FP_")
                        .unwrap_or(fp_id.as_str())
                        .to_string();
                    ui.add_space(8.0);
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Instrument {letter}  •  {}  [{clean_fp_id}]",
                                        fp.display_tag
                                    ))
                                    .size(15.5)
                                    .strong(),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{} • {} • Driver: {}",
                                        role.label(),
                                        fp.family.label(),
                                        fp.driver_id
                                    ))
                                    .size(12.0)
                                    .color(pal.text_muted),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .button("Remove Instrument")
                                    .on_hover_text(
                                        "Remove this instrument from Bench Connections and Block Diagram",
                                    )
                                    .clicked()
                                {
                                    remove_extra_fp = Some(fp_id.clone());
                                }
                                draw_pill(
                                    ui,
                                    if enabled { "Active (IAL)" } else { "Disabled" },
                                    if enabled { Color32::WHITE } else { pal.text_muted },
                                    if enabled { pal.accent } else { pal.card_alt_bg },
                                );
                            });
                        });
                        egui::CollapsingHeader::new(
                            RichText::new(format!("Details  •  {}  •  {}", fp.model, fp.driver_id))
                                .size(12.5)
                                .strong(),
                        )
                        .id_salt(("conn_extra_ial_details", fp_id.as_str()))
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "ID: {clean_fp_id}  •  Serial: {}",
                                    if fp.serial_number.is_empty() {
                                        "(unassigned)"
                                    } else {
                                        &fp.serial_number
                                    }
                                ))
                                .size(12.0)
                                .color(pal.text_secondary),
                            );
                            if ui.button("Edit in Block Diagram ->").clicked() {
                                app.block_diagram.selected_footprint = Some(fp_id);
                                app.active_workspace = WorkspaceTab::BlockDiagram;
                            }
                        });
                    });
                }
                if let Some(rm_fp) = remove_extra_fp {
                    app.block_diagram.remove_footprint(&rm_fp);
                    meta_changed = true;
                }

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
                        .min_size(egui::vec2(280.0, crate::theme::UNIFORM_CONTROL_HEIGHT));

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
                        .min_size(egui::vec2(255.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                        .min_size(egui::vec2(175.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                            .min_size(egui::vec2(280.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                            if ui.button("Dismiss").clicked() {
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
