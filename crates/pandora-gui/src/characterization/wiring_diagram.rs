//! Interactive `egui::Painter` connection & wiring diagrams for `Pandora - Characterization`
//! (`VI-Tracer`), tailored to the active SMU family, plug-in module, sense mode (2W / 4W Kelvin),
//! driven guard / triax shield, and 2-terminal or 3-terminal DUT topology.

use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, Vec2};
use pandora_core::thermal_sweep::ThermalSweepConfig;
use pandora_core::vi_tracer::{ViTestTopology, ViTracerConfig};
use pandora_instruments::smu::{SmuFamily, SmuSenseMode};

/// Draws an interactive, dynamic hardware-rack-to-DUT wiring diagram and safety checklist
/// reflecting every selected & active SMU, DMM detector, and Thermal Control A/B + Fluke 1529.
pub fn draw_wiring_workspace(
    ui: &mut egui::Ui,
    cfg: &ViTracerConfig,
    thermal_a: &ThermalSweepConfig,
    thermal_b: &ThermalSweepConfig,
    pal: &Palette,
) {
    let active_rack = cfg.active_instruments();
    let has_smu = cfg.has_any_smu();
    let active_dmms: Vec<_> = active_rack
        .iter()
        .filter(|(_, inst)| !inst.family.is_smu())
        .collect();
    let thermal_active_count = usize::from(thermal_a.active) + usize::from(thermal_b.active);

    ui.horizontal_wrapped(|ui| {
        ui.heading(
            egui::RichText::new("Dynamic Hardware Connection & Wiring Diagram")
                .color(pal.table_chart_title),
        );
        ui.add_space(12.0);
        let summary_badge = if has_smu {
            format!(
                "{}  •  {} active instrument(s)  •  {}  •  {}",
                cfg.active_instrument_summary(),
                active_rack.len(),
                cfg.topology.label(),
                cfg.primary.sense_mode.label()
            )
        } else {
            format!(
                "0-SMU Detector-Only Rack ({} DMM(s))  •  Manual / External Source",
                active_dmms.len()
            )
        };
        ui.label(egui::RichText::new(summary_badge).color(pal.cyan).strong());
        if thermal_active_count > 0 {
            ui.label(
                egui::RichText::new(format!(
                    "• {thermal_active_count} Active Thermal Chamber(s)"
                ))
                .color(pal.pass)
                .strong(),
            );
        }
    });
    ui.add_space(6.0);

    // Resizable canvas for the schematic
    let avail_w = ui.available_width().max(640.0);
    let default_h =
        360.0 + (active_dmms.len() as f32 * 26.0) + (thermal_active_count as f32 * 44.0);
    let canvas_h =
        theme::resizable_chart_height(ui, "ppa_wiring_canvas_h", default_h, 240.0, 960.0);
    let (rect, _resp) = ui.allocate_exact_size(Vec2::new(avail_w, canvas_h), egui::Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(8), pal.readout_bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, pal.border_strong),
        egui::StrokeKind::Inside,
    );

    // Instrument chassis box on the left
    let inst_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 24.0, rect.top() + 28.0),
        Vec2::new(260.0, canvas_h - 56.0),
    );
    painter.rect_filled(inst_rect, CornerRadius::same(6), pal.card_bg);
    painter.rect_stroke(
        inst_rect,
        CornerRadius::same(6),
        Stroke::new(1.5_f32, pal.cyan),
        egui::StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(inst_rect.left() + 12.0, inst_rect.top() + 12.0),
        egui::Align2::LEFT_TOP,
        cfg.active_instrument_summary(),
        FontId::proportional(14.5),
        pal.text_primary,
    );
    painter.text(
        Pos2::new(inst_rect.left() + 12.0, inst_rect.top() + 32.0),
        egui::Align2::LEFT_TOP,
        cfg.family.dialect().label(),
        FontId::monospace(11.0),
        pal.text_muted,
    );

    // DUT fixture box on the right
    let dut_rect = Rect::from_min_size(
        Pos2::new(rect.right() - 280.0, rect.top() + 28.0),
        Vec2::new(256.0, canvas_h - 56.0),
    );
    painter.rect_filled(dut_rect, CornerRadius::same(6), pal.card_bg);
    painter.rect_stroke(
        dut_rect,
        CornerRadius::same(6),
        Stroke::new(1.5_f32, pal.source_digits),
        egui::StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(dut_rect.left() + 12.0, dut_rect.top() + 12.0),
        egui::Align2::LEFT_TOP,
        "DUT Test Fixture",
        FontId::proportional(15.0),
        pal.text_primary,
    );
    painter.text(
        Pos2::new(dut_rect.left() + 12.0, dut_rect.top() + 32.0),
        egui::Align2::LEFT_TOP,
        dut_short_name(cfg.topology),
        FontId::monospace(11.0),
        pal.source_digits,
    );

    let is_4w = cfg.primary.sense_mode == SmuSenseMode::FourWireKelvin;
    let is_3term = cfg.topology.requires_step_channel();
    let is_delta = cfg.topology.is_delta_mode() || cfg.delta_mode.enabled;
    let ch1_name = channel_terminal_prefix(cfg, cfg.primary.channel_id);
    let ch2_name = channel_terminal_prefix(cfg, cfg.secondary.channel_id);

    let col_force_hi = Color32::from_rgb(248, 113, 113); // crimson HI
    let col_sense_hi = Color32::from_rgb(251, 191, 36); // amber Sense HI
    let col_step = Color32::from_rgb(56, 189, 248); // cyan Step / Gate / Base
    let col_guard = Color32::from_rgb(167, 139, 250); // violet Guard / Triax
    let col_lo = Color32::from_rgb(148, 163, 184); // slate LO / Common

    let mut y = inst_rect.top() + 74.0;
    let step_y = 38.0;

    // 1. Primary FORCE HI
    let dut_hi_label = match cfg.topology {
        ViTestTopology::TwoTerminalDiode => "Anode (+)",
        ViTestTopology::TwoTerminalZener => "Cathode (+V / -Vz)",
        ViTestTopology::TwoTerminalResistor => "Terminal A (+)",
        ViTestTopology::ThreeTerminalBjtOutput => "Collector (C)",
        ViTestTopology::ThreeTerminalMosfetOutput | ViTestTopology::ThreeTerminalJfetOutput => {
            "Drain (D)"
        }
        ViTestTopology::DeltaModeLowResistance => "Shunt Force I+ (+I/-I)",
    };
    draw_wire(
        &painter,
        inst_rect.right(),
        dut_rect.left(),
        y,
        &format!("{ch1_name} FORCE HI"),
        dut_hi_label,
        col_force_hi,
        2.5,
        pal,
    );
    y += step_y;

    // 2. Primary SENSE HI (4W Kelvin or External Delta-Mode Nanovoltmeter)
    if is_delta {
        draw_wire(
            &painter,
            inst_rect.right(),
            dut_rect.left(),
            y,
            &format!(
                "{} CH{} HI",
                cfg.delta_mode.detector.short_label(),
                cfg.delta_mode.detector_channel
            ),
            "DUT Kelvin Sense V+",
            col_sense_hi,
            2.0,
            pal,
        );
        y += step_y;
    } else if is_4w {
        draw_wire(
            &painter,
            inst_rect.right(),
            dut_rect.left(),
            y,
            &format!("{ch1_name} SENSE HI"),
            &format!("{dut_hi_label} (Kelvin)"),
            col_sense_hi,
            1.8,
            pal,
        );
        y += step_y;
    }

    // 3. Secondary Step Channel (for 3-terminal BJT/MOSFET/JFET)
    if is_3term {
        let dut_ctrl = match cfg.topology {
            ViTestTopology::ThreeTerminalBjtOutput => "Base (B) — Stepped Ib",
            ViTestTopology::ThreeTerminalMosfetOutput | ViTestTopology::ThreeTerminalJfetOutput => {
                "Gate (G) — Stepped Vgs"
            }
            _ => "Control",
        };
        draw_wire(
            &painter,
            inst_rect.right(),
            dut_rect.left(),
            y,
            &format!("{ch2_name} FORCE HI"),
            dut_ctrl,
            col_step,
            2.2,
            pal,
        );
        y += step_y;
    }

    // 4. Driven Guard / Triax Inner Shield
    if cfg.primary.guard_enabled {
        let g_label = if matches!(
            cfg.family,
            SmuFamily::Keithley2450Series
                | SmuFamily::Keithley2600Series
                | SmuFamily::Keithley6430
                | SmuFamily::KeithleyElectrometer
                | SmuFamily::Keithley236
                | SmuFamily::Keithley237
                | SmuFamily::Keithley238
                | SmuFamily::Hp4142B
        ) {
            "TRIAX GUARD (Inner Shield)"
        } else {
            "GUARD Terminal"
        };
        draw_wire(
            &painter,
            inst_rect.right(),
            dut_rect.left(),
            y,
            g_label,
            "Fixture Guard Shield",
            col_guard,
            1.6,
            pal,
        );
        y += step_y;
    }

    // 5. Common LO / GNDU (respects user Virtual Channel Mapping)
    let lo_inst = if let Some(ret_ch) = cfg.channel_map.common_return_channel {
        format!("{} (Mapped Common)", channel_terminal_prefix(cfg, ret_ch))
    } else if cfg.family == SmuFamily::Hp4142B {
        "GNDU (0 V Common)".to_string()
    } else if is_3term {
        format!("{ch1_name} LO + {ch2_name} LO")
    } else {
        format!("{ch1_name} FORCE LO")
    };
    let dut_lo_label = match cfg.topology {
        ViTestTopology::TwoTerminalDiode => "Cathode (−)",
        ViTestTopology::TwoTerminalZener => "Anode (−)",
        ViTestTopology::TwoTerminalResistor => "Terminal B (−)",
        ViTestTopology::ThreeTerminalBjtOutput => "Emitter (E) — Common",
        ViTestTopology::ThreeTerminalMosfetOutput | ViTestTopology::ThreeTerminalJfetOutput => {
            "Source (S) — Common"
        }
        ViTestTopology::DeltaModeLowResistance => "Shunt Force I− & Sense V−",
    };
    draw_wire(
        &painter,
        inst_rect.right(),
        dut_rect.left(),
        y,
        &lo_inst,
        dut_lo_label,
        col_lo,
        2.5,
        pal,
    );

    if is_4w && y + step_y < inst_rect.bottom() - 12.0 {
        y += step_y;
        draw_wire(
            &painter,
            inst_rect.right(),
            dut_rect.left(),
            y,
            &format!("{ch1_name} SENSE LO"),
            &format!("{dut_lo_label} (Kelvin)"),
            col_lo,
            1.5,
            pal,
        );
    }

    // 6. Additional Active External DMM Detectors in Rack
    let col_dmm = Color32::from_rgb(74, 222, 128);
    for &(_, dmm) in &active_dmms {
        if y + 28.0 > inst_rect.bottom() - 8.0 {
            break;
        }
        y += 28.0;
        draw_wire(
            &painter,
            inst_rect.right(),
            dut_rect.left(),
            y,
            &format!("{} ({})", dmm.alias, dmm.detector_kind.short_label()),
            &format!("{} Input (HI/LO)", dmm.datalog_function.short_label()),
            col_dmm,
            2.0,
            pal,
        );
    }

    // 7. Active Thermal Control A / B TECs & Fluke 1529 Reference Probes
    let col_thermal = Color32::from_rgb(251, 146, 60);
    for th in [thermal_a, thermal_b] {
        if !th.active || y + 28.0 > inst_rect.bottom() - 8.0 {
            continue;
        }
        y += 28.0;
        let f1529_chs: Vec<String> = th
            .fluke1529_channels
            .iter()
            .enumerate()
            .filter(|&(_, &en)| en)
            .map(|(i, _)| format!("CH{}", i + 1))
            .collect();
        let f1529_note = if th.fluke1529_enabled && !f1529_chs.is_empty() {
            format!(" + F1529({})", f1529_chs.join(","))
        } else {
            String::new()
        };
        draw_wire(
            &painter,
            inst_rect.right(),
            dut_rect.left(),
            y,
            &format!("{}: {}", th.channel_name, th.controller.short_label()),
            &format!("Chamber TEC Drive{f1529_note}"),
            col_thermal,
            2.0,
            pal,
        );
    }

    theme::resizable_chart_handle(ui, "ppa_wiring_canvas_h", default_h, 240.0, 960.0, pal);

    ui.add_space(6.0);

    // Active Hardware Rack Summary Strip
    egui::Frame::group(ui.style())
        .fill(pal.card_bg)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new("Active Hardware Rack & Thermal Instrumentation")
                    .strong()
                    .color(pal.cyan),
            );
            for (_, inst) in &active_rack {
                ui.label(format!(
                    "• [{}] {} — {} ({})",
                    inst.role.short_badge(),
                    inst.alias,
                    inst.display_summary(),
                    inst.endpoint.bus_summary()
                ));
            }
            for th in [thermal_a, thermal_b] {
                if th.active {
                    ui.label(
                        egui::RichText::new(format!(
                            "• [THERMAL ACTIVE] {} — {} ({}) | Ref: {}",
                            th.channel_name,
                            th.controller.short_label(),
                            th.tec_endpoint.bus_summary(),
                            th.reference_sensor.label()
                        ))
                        .color(pal.pass),
                    );
                }
            }
        });

    ui.add_space(8.0);

    // Pre-run safety & compliance checklist card
    egui::Frame::group(ui.style())
        .fill(pal.card_bg)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new("Pre-Output Safety & Compliance Checklist")
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(4.0);
            ui.label(format!(
                "• Primary Channel CH{} compliance limit: {:.4E} {} ({}).",
                cfg.primary.channel_id,
                cfg.primary.compliance_limit.abs(),
                if cfg.primary.source_mode == pandora_instruments::smu::SmuSourceMode::Voltage {
                    "A (I-Limit)"
                } else {
                    "V (V-Limit)"
                },
                cfg.primary.sense_mode.label()
            ));
            if is_3term {
                ui.label(format!(
                    "• Secondary Step Channel CH{} ties its LO return to Primary LO / GNDU at the DUT Emitter/Source star point.",
                    cfg.secondary.channel_id
                ));
            }
            if matches!(
                cfg.family,
                SmuFamily::Keithley2600Series
                    | SmuFamily::KeithleyElectrometer
                    | SmuFamily::Keithley236
                    | SmuFamily::Keithley237
                    | SmuFamily::Keithley238
                    | SmuFamily::Hp4142B
            ) {
                ui.label(
                    egui::RichText::new(
                        "• Hardware Safety Interlock: close test-fixture lid interlock before sourcing > 40 V (mandatory for 200 V / 500 V / 1000 V / 3000 V ranges).",
                    )
                    .color(pal.source_digits),
                );
            }
            if is_delta {
                ui.label(
                    egui::RichText::new(format!(
                        "• Delta-Mode Low-Resistance: pair {} (Force +I/−I) with {} ({}) using twisted low-thermal-EMF copper Kelvin leads directly on the DUT potential terminals.",
                        cfg.active_instrument_summary(),
                        cfg.delta_mode.detector.label(),
                        cfg.delta_mode.detector_endpoint.bus_summary()
                    ))
                    .color(pal.cyan),
                );
            }
            if is_4w {
                ui.label(
                    "• 4-Wire Kelvin: connect Sense HI and Sense LO directly at the DUT pins — never leave Sense terminals open while remote sensing is enabled.",
                );
            }
            if cfg.primary.guard_enabled {
                ui.label(
                    "• Guarded Low-Current: keep driven Guard isolated from LO and chassis earth; use triax or shielded fixture enclosure for < 1 nA measurements.",
                );
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn draw_wire(
    painter: &egui::Painter,
    x_left: f32,
    x_right: f32,
    y: f32,
    left_label: &str,
    right_label: &str,
    color: Color32,
    width: f32,
    pal: &Palette,
) {
    let p1 = Pos2::new(x_left, y);
    let p2 = Pos2::new(x_right, y);
    painter.line_segment([p1, p2], Stroke::new(width, color));
    painter.circle_filled(p1, 4.5, color);
    painter.circle_filled(p2, 4.5, color);

    painter.text(
        Pos2::new(x_left - 10.0, y),
        egui::Align2::RIGHT_CENTER,
        left_label,
        FontId::monospace(11.5),
        pal.text_primary,
    );
    painter.text(
        Pos2::new(x_right + 10.0, y),
        egui::Align2::LEFT_CENTER,
        right_label,
        FontId::monospace(11.5),
        pal.text_secondary,
    );
}

fn channel_terminal_prefix(cfg: &ViTracerConfig, ch: u8) -> String {
    if let Some(note) = cfg.channel_map.custom_terminal_notes.get(&ch) {
        if !note.trim().is_empty() {
            return format!("CH{ch} ({})", note.trim());
        }
    }
    match cfg.family {
        SmuFamily::Keithley2400 => format!("Unit {ch} (2400-Ser)"),
        SmuFamily::Keithley2450Series => format!(
            "{} ({})",
            cfg.k2450_config.model.short_code(),
            cfg.k2450_config.terminals.label()
        ),
        SmuFamily::Hp4142B => format!("SLOT {ch}"),
        SmuFamily::Keithley2600Series => cfg.k2600_series.tsp_channel_expr(ch).to_ascii_uppercase(),
        SmuFamily::Keithley6430 => "6430 (Triax)".to_string(),
        SmuFamily::KeithleyElectrometer => {
            format!("{} (Triax)", cfg.electrometer_model.short_code())
        }
        SmuFamily::Keithley236 => "CH1 (Triax ±110V)".to_string(),
        SmuFamily::Keithley237 => "CH1 (Triax HV)".to_string(),
        SmuFamily::Keithley238 => "CH1 (Triax HC)".to_string(),
        SmuFamily::KeysightU2722A => format!("CH{ch} (@{ch})"),
        SmuFamily::ExternalDmm => format!("DMM ({})", cfg.detector_kind.short_label()),
    }
}

fn dut_short_name(topology: ViTestTopology) -> &'static str {
    match topology {
        ViTestTopology::TwoTerminalDiode => "2-Terminal Diode / LED",
        ViTestTopology::TwoTerminalZener => "2-Terminal Zener Diode",
        ViTestTopology::TwoTerminalResistor => "2-Terminal Resistor",
        ViTestTopology::ThreeTerminalBjtOutput => "3-Terminal BJT (C / B / E)",
        ViTestTopology::ThreeTerminalMosfetOutput => "3-Terminal MOSFET (D / G / S)",
        ViTestTopology::ThreeTerminalJfetOutput => "3-Terminal JFET (D / G / S)",
        ViTestTopology::DeltaModeLowResistance => "4-Wire Low-R Shunt (Delta-Mode)",
    }
}
