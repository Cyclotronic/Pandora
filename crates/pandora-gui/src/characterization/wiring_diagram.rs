//! Interactive `egui::Painter` per-instrument connection & wiring schematics for
//! **Pandora Parametric Analyzer (Pandora-PPA)**.
//!
//! Renders each active instrument (SMUs, DMM / Nanovoltmeter detectors, Thermal Control A/B TEC
//! controllers, and Fluke 1529 Chub-E4 reference thermometers) in its own distinct chassis box
//! with authentic manual-style terminal labels and color-coded Manhattan-routed interconnections
//! to the DUT test fixture and thermal chamber enclosure.

use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, Vec2};
use pandora_core::datalogger::DatalogFunction;
use pandora_core::thermal_sweep::ThermalSweepConfig;
use pandora_core::vi_tracer::{PpaInstrumentInstance, ViTestTopology, ViTracerConfig};
use pandora_instruments::smu::{DeltaDetectorKind, SmuFamily, SmuSenseMode};

struct ChassisTerminal {
    label: String,
    dut_target: String,
    color: Color32,
    width: f32,
    dashed: bool,
}

struct InstrumentBoxSpec {
    title: String,
    subtitle: String,
    bus_badge: String,
    accent: Color32,
    terminals: Vec<ChassisTerminal>,
}

/// Draws a manual-style multi-instrument schematic where every active SMU, DMM detector,
/// TEC controller, and Fluke 1529 thermometer is rendered in its own chassis box with
/// individual routed wires to the DUT fixture / thermal chamber.
pub fn draw_wiring_workspace(
    ui: &mut egui::Ui,
    cfg: &ViTracerConfig,
    thermal_a: &ThermalSweepConfig,
    thermal_b: &ThermalSweepConfig,
    pal: &Palette,
) {
    let active_rack = cfg.active_instruments();
    let has_smu = cfg.has_any_smu();
    let is_4w = cfg.primary.sense_mode == SmuSenseMode::FourWireKelvin;
    let is_3term = cfg.topology.requires_step_channel();
    let is_delta = cfg.topology.is_delta_mode() || cfg.delta_mode.enabled;
    let thermal_active_count = usize::from(thermal_a.active) + usize::from(thermal_b.active);

    // Header summary strip
    ui.horizontal_wrapped(|ui| {
        ui.heading(
            egui::RichText::new("Instrument Connection & Wiring Schematic")
                .color(pal.table_chart_title),
        );
        ui.add_space(10.0);
        let summary_badge = if has_smu {
            format!(
                "{} active rack instrument(s)  •  {}  •  {}",
                active_rack.len(),
                cfg.topology.label(),
                cfg.primary.sense_mode.label()
            )
        } else {
            format!(
                "0-SMU Detector-Only Rack ({} DMM(s))  •  Manual / External Source",
                active_rack.len()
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

    // Build one individual chassis box per active instrument
    let mut boxes: Vec<InstrumentBoxSpec> = Vec::new();
    for &(_, inst) in &active_rack {
        boxes.push(build_rack_instrument_box(
            cfg, inst, is_4w, is_3term, is_delta,
        ));
    }
    // If Delta-Mode detector isn't already in active_rack as a separate DMM box, show it as its own box!
    if is_delta
        && !active_rack
            .iter()
            .any(|(_, i)| !i.family.is_smu() && i.detector_kind == cfg.delta_mode.detector)
    {
        boxes.push(build_delta_detector_box(cfg));
    }
    // Active Thermal Control A/B TECs & Fluke 1529 Chub-E4 each get their own chassis box
    for th in [thermal_a, thermal_b] {
        if !th.active {
            continue;
        }
        boxes.push(build_tec_box(th));
        if th.fluke1529_enabled {
            boxes.push(build_fluke1529_box(th));
        }
    }

    // Calculate vertical layout so every instrument box fits cleanly with zero overlap
    let box_gap = 14.0_f32;
    let box_header_h = 44.0_f32;
    let pin_pitch = 22.0_f32;
    let box_heights: Vec<f32> = boxes
        .iter()
        .map(|b| box_header_h + (b.terminals.len().max(2) as f32) * pin_pitch + 12.0)
        .collect();
    let total_boxes_h: f32 =
        box_heights.iter().sum::<f32>() + box_gap * (boxes.len().saturating_sub(1) as f32);
    let default_h = (total_boxes_h + 56.0).clamp(380.0, 1200.0);

    let avail_w = ui.available_width().max(680.0);
    let canvas_h =
        theme::resizable_chart_height(ui, "ppa_wiring_canvas_h", default_h, 280.0, 1400.0);
    let (rect, _resp) = ui.allocate_exact_size(Vec2::new(avail_w, canvas_h), egui::Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(8), pal.readout_bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, pal.border_strong),
        egui::StrokeKind::Inside,
    );

    let left_x = rect.left() + 20.0;
    let inst_w = (avail_w * 0.34).clamp(240.0, 340.0);
    let dut_w = (avail_w * 0.30).clamp(220.0, 310.0);
    let dut_x = rect.right() - dut_w - 20.0;

    // Right side: Optional Thermal Chamber dashed enclosure around DUT Test Fixture
    let dut_outer_rect = Rect::from_min_size(
        Pos2::new(dut_x, rect.top() + 24.0),
        Vec2::new(dut_w, (canvas_h - 48.0).max(200.0)),
    );
    if thermal_active_count > 0 {
        let chamber_rect = dut_outer_rect.expand(8.0);
        painter.rect_stroke(
            chamber_rect,
            CornerRadius::same(8),
            Stroke::new(1.5_f32, Color32::from_rgb(251, 146, 60)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(chamber_rect.left() + 10.0, chamber_rect.top() - 12.0),
            egui::Align2::LEFT_BOTTOM,
            "THERMAL CHAMBER ENCLOSURE",
            FontId::monospace(10.0),
            Color32::from_rgb(251, 146, 60),
        );
    }

    painter.rect_filled(dut_outer_rect, CornerRadius::same(6), pal.card_bg);
    painter.rect_stroke(
        dut_outer_rect,
        CornerRadius::same(6),
        Stroke::new(1.6_f32, pal.source_digits),
        egui::StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(dut_outer_rect.left() + 12.0, dut_outer_rect.top() + 10.0),
        egui::Align2::LEFT_TOP,
        "DUT Test Fixture",
        FontId::proportional(14.5),
        pal.text_primary,
    );
    painter.text(
        Pos2::new(dut_outer_rect.left() + 12.0, dut_outer_rect.top() + 29.0),
        egui::Align2::LEFT_TOP,
        dut_short_name(cfg.topology),
        FontId::monospace(11.0),
        pal.source_digits,
    );

    // Draw each individual instrument chassis box on the left and route every wire to the DUT fixture
    let total_wires: usize = boxes.iter().map(|b| b.terminals.len()).sum();
    let mut wire_index = 0usize;
    let route_left = left_x + inst_w;
    let route_right = dut_outer_rect.left();
    let route_span = (route_right - route_left).max(40.0);

    let mut cur_y = rect.top() + 24.0;
    for (b_idx, (spec, &bh)) in boxes.iter().zip(box_heights.iter()).enumerate() {
        let box_rect = Rect::from_min_size(Pos2::new(left_x, cur_y), Vec2::new(inst_w, bh));
        painter.rect_filled(box_rect, CornerRadius::same(6), pal.card_bg);
        painter.rect_stroke(
            box_rect,
            CornerRadius::same(6),
            Stroke::new(1.6_f32, spec.accent),
            egui::StrokeKind::Inside,
        );

        // Header bar inside each instrument box
        let hdr_rect = Rect::from_min_size(box_rect.min, Vec2::new(inst_w, 38.0));
        painter.rect_filled(
            hdr_rect,
            CornerRadius::same(5),
            spec.accent.gamma_multiply(0.14),
        );
        painter.text(
            Pos2::new(box_rect.left() + 10.0, box_rect.top() + 6.0),
            egui::Align2::LEFT_TOP,
            &spec.title,
            FontId::proportional(13.0),
            pal.text_primary,
        );
        painter.text(
            Pos2::new(box_rect.left() + 10.0, box_rect.top() + 22.0),
            egui::Align2::LEFT_TOP,
            format!("{}  •  {}", spec.subtitle, spec.bus_badge),
            FontId::monospace(10.0),
            pal.text_muted,
        );

        // Draw terminal pins & routed wires
        for (p_idx, term) in spec.terminals.iter().enumerate() {
            let py = box_rect.top() + box_header_h + (p_idx as f32 + 0.5) * pin_pitch;
            let dut_y = py.clamp(dut_outer_rect.top() + 52.0, dut_outer_rect.bottom() - 14.0);

            // Staggered vertical routing channel X so wires never overlap
            let frac = if total_wires > 1 {
                (wire_index as f32 + 1.0) / (total_wires as f32 + 1.0)
            } else {
                0.5
            };
            let mid_x = route_left + route_span * (0.22 + 0.56 * frac);

            draw_routed_wire(
                &painter,
                Pos2::new(route_left, py),
                Pos2::new(route_right, dut_y),
                mid_x,
                &term.label,
                &term.dut_target,
                term.color,
                term.width,
                term.dashed,
                pal,
            );
            wire_index += 1;
        }

        let _ = b_idx;
        cur_y += bh + box_gap;
    }

    theme::resizable_chart_handle(ui, "ppa_wiring_canvas_h", default_h, 280.0, 1400.0, pal);

    ui.add_space(6.0);

    // Pre-run safety & compliance checklist card
    egui::Frame::group(ui.style())
        .fill(pal.card_bg)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new("Pre-Output Safety & Connection Checklist")
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(4.0);
            if has_smu {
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
            }
            if is_3term {
                ui.label(format!(
                    "• Secondary Step Channel CH{} ties its LO return to Primary LO / GNDU at the DUT Emitter/Source star point.",
                    cfg.secondary.channel_id
                ));
            }
            if matches!(
                cfg.family,
                SmuFamily::Keithley2600Series
                    | SmuFamily::Keithley2450Series
                    | SmuFamily::KeithleyElectrometer
                    | SmuFamily::Keithley236
                    | SmuFamily::Keithley237
                    | SmuFamily::Keithley238
                    | SmuFamily::Hp4142B
            ) {
                ui.label(
                    egui::RichText::new(
                        "• Hardware Safety Interlock: close test-fixture lid interlock before sourcing > 40 V (mandatory for HV ranges).",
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
            if is_4w && has_smu {
                ui.label(
                    "• 4-Wire Kelvin: connect Sense HI and Sense LO directly at the DUT pins — never leave Sense terminals open while remote sensing is enabled.",
                );
            }
            if cfg.primary.guard_enabled && has_smu {
                ui.label(
                    "• Guarded Low-Current: keep driven Guard isolated from LO and chassis earth; use triax or shielded fixture enclosure for < 1 nA measurements.",
                );
            }
        });
}

fn build_rack_instrument_box(
    cfg: &ViTracerConfig,
    inst: &PpaInstrumentInstance,
    is_4w: bool,
    is_3term: bool,
    is_delta: bool,
) -> InstrumentBoxSpec {
    let col_force_hi = Color32::from_rgb(248, 113, 113);
    let col_sense_hi = Color32::from_rgb(251, 191, 36);
    let col_step = Color32::from_rgb(56, 189, 248);
    let col_guard = Color32::from_rgb(167, 139, 250);
    let col_lo = Color32::from_rgb(148, 163, 184);
    let col_dmm = Color32::from_rgb(74, 222, 128);

    if !inst.family.is_smu() {
        let mut terms = Vec::new();
        let connector = match inst.detector_kind {
            DeltaDetectorKind::Keithley2182A | DeltaDetectorKind::Hp34420A => {
                format!("LEMO CH{}", inst.hw_params.input_channel.clamp(1, 2))
            }
            DeltaDetectorKind::Fluke5790A => {
                format!("INPUT {}", inst.hw_params.input_channel.clamp(1, 2))
            }
            _ => {
                if inst.hw_params.rear_terminals {
                    "REAR INPUT".to_string()
                } else {
                    "FRONT INPUT".to_string()
                }
            }
        };
        terms.push(ChassisTerminal {
            label: format!("{connector} HI"),
            dut_target: format!("DUT {} V+ / HI", inst.datalog_function.short_label()),
            color: col_dmm,
            width: 2.2,
            dashed: false,
        });
        terms.push(ChassisTerminal {
            label: format!("{connector} LO"),
            dut_target: format!("DUT {} V− / LO", inst.datalog_function.short_label()),
            color: col_lo,
            width: 2.0,
            dashed: false,
        });
        if inst.datalog_function == DatalogFunction::Ohms4W {
            terms.push(ChassisTerminal {
                label: "4W SENSE HI/LO".to_string(),
                dut_target: "DUT Kelvin Potential Pins".to_string(),
                color: col_sense_hi,
                width: 1.7,
                dashed: false,
            });
        }
        if inst.hw_params.guard_enabled {
            terms.push(ChassisTerminal {
                label: "GUARD".to_string(),
                dut_target: "Fixture Guard Shield".to_string(),
                color: col_guard,
                width: 1.5,
                dashed: true,
            });
        }
        return InstrumentBoxSpec {
            title: format!("{} [{}]", inst.alias, inst.detector_kind.short_label()),
            subtitle: format!("DMM Detector • {}", inst.datalog_function.label()),
            bus_badge: inst.endpoint.bus_summary(),
            accent: col_dmm,
            terminals: terms,
        };
    }

    // SMU Box with authentic terminal nomenclature for that SMU family
    let ch1 = channel_terminal_prefix(cfg, cfg.primary.channel_id);
    let ch2 = channel_terminal_prefix(cfg, cfg.secondary.channel_id);
    let dut_hi_label = match cfg.topology {
        ViTestTopology::TwoTerminalDiode => "Anode (+)",
        ViTestTopology::TwoTerminalZener => "Cathode (+V / −Vz)",
        ViTestTopology::TwoTerminalResistor => "Terminal A (+)",
        ViTestTopology::ThreeTerminalBjtOutput => "Collector (C)",
        ViTestTopology::ThreeTerminalMosfetOutput | ViTestTopology::ThreeTerminalJfetOutput => {
            "Drain (D)"
        }
        ViTestTopology::DeltaModeLowResistance => "Shunt Force I+ (+I/−I)",
    };
    let dut_lo_label = match cfg.topology {
        ViTestTopology::TwoTerminalDiode => "Cathode (−)",
        ViTestTopology::TwoTerminalZener => "Anode (−)",
        ViTestTopology::TwoTerminalResistor => "Terminal B (−)",
        ViTestTopology::ThreeTerminalBjtOutput => "Emitter (E) — Common",
        ViTestTopology::ThreeTerminalMosfetOutput | ViTestTopology::ThreeTerminalJfetOutput => {
            "Source (S) — Common"
        }
        ViTestTopology::DeltaModeLowResistance => "Shunt Force I− Return",
    };

    let mut terms = vec![ChassisTerminal {
        label: format!("{ch1} FORCE HI"),
        dut_target: dut_hi_label.to_string(),
        color: col_force_hi,
        width: 2.4,
        dashed: false,
    }];
    if is_4w && !is_delta {
        terms.push(ChassisTerminal {
            label: format!("{ch1} SENSE HI"),
            dut_target: format!("{dut_hi_label} (Kelvin)"),
            color: col_sense_hi,
            width: 1.8,
            dashed: false,
        });
    }
    if is_3term {
        let ctrl = match cfg.topology {
            ViTestTopology::ThreeTerminalBjtOutput => "Base (B) — Stepped Ib",
            _ => "Gate (G) — Stepped Vgs",
        };
        terms.push(ChassisTerminal {
            label: format!("{ch2} FORCE HI"),
            dut_target: ctrl.to_string(),
            color: col_step,
            width: 2.2,
            dashed: false,
        });
    }
    if inst.hw_params.guard_enabled || cfg.primary.guard_enabled {
        let g_lbl = if matches!(
            inst.family,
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
            "GUARD"
        };
        terms.push(ChassisTerminal {
            label: g_lbl.to_string(),
            dut_target: "Fixture Guard Shield".to_string(),
            color: col_guard,
            width: 1.5,
            dashed: true,
        });
    }
    let lo_lbl = if let Some(ret_ch) = cfg.channel_map.common_return_channel {
        format!("{} (Common)", channel_terminal_prefix(cfg, ret_ch))
    } else if inst.family == SmuFamily::Hp4142B {
        "GNDU (0 V Common)".to_string()
    } else {
        format!("{ch1} FORCE LO")
    };
    terms.push(ChassisTerminal {
        label: lo_lbl,
        dut_target: dut_lo_label.to_string(),
        color: col_lo,
        width: 2.4,
        dashed: false,
    });
    if is_4w && !is_delta {
        terms.push(ChassisTerminal {
            label: format!("{ch1} SENSE LO"),
            dut_target: format!("{dut_lo_label} (Kelvin)"),
            color: col_lo,
            width: 1.6,
            dashed: false,
        });
    }

    InstrumentBoxSpec {
        title: format!("{} [{}]", inst.alias, inst.display_summary()),
        subtitle: format!(
            "{} • {}",
            inst.role.short_badge(),
            inst.family.dialect().label()
        ),
        bus_badge: inst.endpoint.bus_summary(),
        accent: Color32::from_rgb(56, 189, 248),
        terminals: terms,
    }
}

fn build_delta_detector_box(cfg: &ViTracerConfig) -> InstrumentBoxSpec {
    let col_sense = Color32::from_rgb(251, 191, 36);
    let col_lo = Color32::from_rgb(148, 163, 184);
    let col_trig = Color32::from_rgb(167, 139, 250);
    InstrumentBoxSpec {
        title: format!("Delta Detector — {}", cfg.delta_mode.detector.short_label()),
        subtitle: format!(
            "Low-Thermal Nanovoltmeter CH{}",
            cfg.delta_mode.detector_channel
        ),
        bus_badge: cfg.delta_mode.detector_endpoint.bus_summary(),
        accent: Color32::from_rgb(74, 222, 128),
        terminals: vec![
            ChassisTerminal {
                label: format!("CH{} SENSE V+", cfg.delta_mode.detector_channel),
                dut_target: "DUT Kelvin Potential V+".to_string(),
                color: col_sense,
                width: 2.0,
                dashed: false,
            },
            ChassisTerminal {
                label: format!("CH{} SENSE V−", cfg.delta_mode.detector_channel),
                dut_target: "DUT Kelvin Potential V−".to_string(),
                color: col_lo,
                width: 2.0,
                dashed: false,
            },
            ChassisTerminal {
                label: "TRIGGER LINK".to_string(),
                dut_target: "Sync to Primary SMU (+I/−I)".to_string(),
                color: col_trig,
                width: 1.5,
                dashed: true,
            },
        ],
    }
}

fn build_tec_box(th: &ThermalSweepConfig) -> InstrumentBoxSpec {
    let col_tec = Color32::from_rgb(251, 146, 60);
    let col_sens = Color32::from_rgb(251, 191, 36);
    let col_lo = Color32::from_rgb(148, 163, 184);
    InstrumentBoxSpec {
        title: format!("{} — {}", th.channel_name, th.controller.short_label()),
        subtitle: "TEC / Airbath Temperature Controller".to_string(),
        bus_badge: th.tec_endpoint.bus_summary(),
        accent: col_tec,
        terminals: vec![
            ChassisTerminal {
                label: "TEC OUTPUT +".to_string(),
                dut_target: "Chamber Peltier Element (+)".to_string(),
                color: col_tec,
                width: 2.4,
                dashed: false,
            },
            ChassisTerminal {
                label: "TEC OUTPUT −".to_string(),
                dut_target: "Chamber Peltier Element (−)".to_string(),
                color: col_lo,
                width: 2.4,
                dashed: false,
            },
            ChassisTerminal {
                label: "SENSOR 4W (RTD/NTC)".to_string(),
                dut_target: "Chamber Control Sensor".to_string(),
                color: col_sens,
                width: 1.8,
                dashed: false,
            },
        ],
    }
}

fn build_fluke1529_box(th: &ThermalSweepConfig) -> InstrumentBoxSpec {
    let col_prt = Color32::from_rgb(192, 132, 252);
    let mut terms = Vec::new();
    for (idx, &en) in th.fluke1529_channels.iter().enumerate() {
        if en {
            let lbl = th
                .fluke1529_channel_configs
                .get(idx)
                .map(|c| c.label.clone())
                .unwrap_or_else(|| format!("Probe CH{}", idx + 1));
            terms.push(ChassisTerminal {
                label: format!("CH{} PRT (4W)", idx + 1),
                dut_target: format!("Chamber Well: {lbl}"),
                color: col_prt,
                width: 1.8,
                dashed: false,
            });
        }
    }
    if terms.is_empty() {
        terms.push(ChassisTerminal {
            label: "CH1 PRT (4W)".to_string(),
            dut_target: "Chamber Reference Probe".to_string(),
            color: col_prt,
            width: 1.8,
            dashed: false,
        });
    }
    InstrumentBoxSpec {
        title: format!("Fluke 1529 Chub-E4 ({})", th.channel_name),
        subtitle: "4-Channel Reference Standards Thermometer".to_string(),
        bus_badge: th.fluke1529_endpoint.bus_summary(),
        accent: col_prt,
        terminals: terms,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_routed_wire(
    painter: &egui::Painter,
    p_left: Pos2,
    p_right: Pos2,
    mid_x: f32,
    left_label: &str,
    right_label: &str,
    color: Color32,
    width: f32,
    dashed: bool,
    pal: &Palette,
) {
    let stroke = Stroke::new(width, color);
    let elbow1 = Pos2::new(mid_x, p_left.y);
    let elbow2 = Pos2::new(mid_x, p_right.y);
    if dashed {
        draw_dashed_segment(painter, p_left, elbow1, stroke);
        draw_dashed_segment(painter, elbow1, elbow2, stroke);
        draw_dashed_segment(painter, elbow2, p_right, stroke);
    } else {
        painter.line_segment([p_left, elbow1], stroke);
        painter.line_segment([elbow1, elbow2], stroke);
        painter.line_segment([elbow2, p_right], stroke);
    }
    painter.circle_filled(p_left, 4.0, color);
    painter.circle_filled(p_right, 4.0, color);

    painter.text(
        Pos2::new(p_left.x - 8.0, p_left.y),
        egui::Align2::RIGHT_CENTER,
        left_label,
        FontId::monospace(10.5),
        pal.text_primary,
    );
    painter.text(
        Pos2::new(p_right.x + 8.0, p_right.y),
        egui::Align2::LEFT_CENTER,
        right_label,
        FontId::monospace(10.5),
        pal.text_secondary,
    );
}

fn draw_dashed_segment(painter: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke) {
    let d = b - a;
    let len = d.length();
    if len < 1.0 {
        return;
    }
    let dir = d / len;
    let dash = 6.0_f32;
    let gap = 4.0_f32;
    let mut t = 0.0_f32;
    while t < len {
        let t_end = (t + dash).min(len);
        painter.line_segment([a + dir * t, a + dir * t_end], stroke);
        t += dash + gap;
    }
}

fn channel_terminal_prefix(cfg: &ViTracerConfig, ch: u8) -> String {
    if let Some(note) = cfg.channel_map.custom_terminal_notes.get(&ch) {
        if !note.trim().is_empty() {
            return format!("CH{ch} ({})", note.trim());
        }
    }
    match cfg.family {
        SmuFamily::Keithley2400 => format!("Unit {ch} (2400)"),
        SmuFamily::Keithley2450Series => format!(
            "{} ({})",
            cfg.k2450_config.model.short_code(),
            cfg.k2450_config.terminals.label()
        ),
        SmuFamily::Hp4142B => format!("SLOT {ch}"),
        SmuFamily::Keithley2600Series => cfg.k2600_series.tsp_channel_expr(ch).to_ascii_uppercase(),
        SmuFamily::Keithley6430 => "6430 Triax".to_string(),
        SmuFamily::KeithleyElectrometer => {
            format!("{} Triax", cfg.electrometer_model.short_code())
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
