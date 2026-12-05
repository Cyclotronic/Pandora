//! Interactive Operator Safety & Lead-Wiring Gate Modals (`WiringChange`, `AcalRecommended`, `ConfirmCalStore`)
//! featuring crisp `egui::Painter` vector instrument binding-post diagrams.

use crate::app::Cal5700App;
use crate::theme::{draw_pill, Palette};
use cal5700_core::{EngineCommand, GateDecision, OperatorGate, WiringGroup};
use eframe::egui::{
    self, epaint::CubicBezierShape, Align2, Color32, CornerRadius, FontId, Frame, Margin, Order,
    Pos2, Rect, RichText, Stroke, StrokeKind,
};

pub struct Modals;

fn draw_binding_post(
    painter: &egui::Painter,
    pos: Pos2,
    ring_col: Color32,
    label: &str,
    left_side: bool,
) {
    painter.circle_filled(pos, 7.0, ring_col);
    painter.circle_filled(pos, 3.0, Color32::from_rgb(226, 232, 240));
    painter.circle_stroke(
        pos,
        7.0,
        Stroke::new(1.2_f32, Color32::from_rgb(15, 23, 42)),
    );

    let text_pos = if left_side {
        Pos2::new(pos.x - 12.0, pos.y)
    } else {
        Pos2::new(pos.x + 12.0, pos.y)
    };
    let align = if left_side {
        Align2::RIGHT_CENTER
    } else {
        Align2::LEFT_CENTER
    };
    painter.text(
        text_pos,
        align,
        label,
        FontId::monospace(12.0),
        Color32::from_rgb(226, 232, 240),
    );
}

fn draw_lead_curve(painter: &egui::Painter, p0: Pos2, p3: Pos2, col: Color32) {
    let dx = (p3.x - p0.x).abs() * 0.48;
    let p1 = Pos2::new(p0.x + dx, p0.y);
    let p2 = Pos2::new(p3.x - dx, p3.y);
    // Subtle dark casing underglow so crossing leads stay crisp
    painter.add(CubicBezierShape::from_points_stroke(
        [p0, p1, p2, p3],
        false,
        Color32::TRANSPARENT,
        Stroke::new(5.2_f32, Color32::from_rgb(15, 23, 36)),
    ));
    painter.add(CubicBezierShape::from_points_stroke(
        [p0, p1, p2, p3],
        false,
        Color32::TRANSPARENT,
        Stroke::new(3.0_f32, col),
    ));
}

fn draw_wiring_diagram(ui: &mut egui::Ui, group: WiringGroup) {
    let desired = egui::vec2(ui.available_width().max(560.0), 192.0);
    let (rect, _resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let painter = ui.painter_at(rect);

    let bg = Color32::from_rgb(15, 23, 36);
    let box_bg = Color32::from_rgb(27, 38, 56);
    let box_border = Color32::from_rgb(71, 85, 105);

    painter.rect_filled(rect, CornerRadius::same(8), bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, box_border),
        StrokeKind::Inside,
    );

    let left_box = Rect::from_min_max(
        Pos2::new(rect.left() + 14.0, rect.top() + 14.0),
        Pos2::new(rect.left() + 206.0, rect.bottom() - 14.0),
    );
    let right_box = Rect::from_min_max(
        Pos2::new(rect.right() - 206.0, rect.top() + 14.0),
        Pos2::new(rect.right() - 14.0, rect.bottom() - 14.0),
    );

    painter.rect_filled(left_box, CornerRadius::same(6), box_bg);
    painter.rect_stroke(
        left_box,
        CornerRadius::same(6),
        Stroke::new(1.2_f32, box_border),
        StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(left_box.left() + 12.0, left_box.top() + 14.0),
        Align2::LEFT_CENTER,
        "FLUKE 5700 / 5720A",
        FontId::proportional(12.5),
        Color32::from_rgb(148, 163, 184),
    );

    let col_hi = Color32::from_rgb(239, 68, 68); // Red HI
    let col_lo = Color32::from_rgb(148, 163, 184); // Slate/Black LO
    let col_shi = Color32::from_rgb(249, 115, 22); // Orange Sense HI
    let col_slo = Color32::from_rgb(56, 189, 248); // Cyan-Blue Sense LO
    let col_aux = Color32::from_rgb(250, 204, 21); // Amber Aux I

    let lx = left_box.right() - 18.0;
    let ly = |row: usize| left_box.top() + 38.0 + (row as f32) * 27.5;
    let l_out_hi = Pos2::new(lx, ly(0));
    let l_out_lo = Pos2::new(lx, ly(1));
    let l_sns_hi = Pos2::new(lx, ly(2));
    let l_sns_lo = Pos2::new(lx, ly(3));
    let l_aux_i = Pos2::new(lx, ly(4));

    if matches!(group, WiringGroup::OpenTerminals) {
        painter.rect_filled(
            right_box,
            CornerRadius::same(6),
            Color32::from_rgb(22, 33, 48),
        );
        painter.rect_stroke(
            right_box,
            CornerRadius::same(6),
            Stroke::new(1.2_f32, Color32::from_rgb(74, 222, 128)),
            StrokeKind::Inside,
        );
        painter.text(
            right_box.center() - egui::vec2(0.0, 14.0),
            Align2::CENTER_CENTER,
            "OPEN TERMINALS",
            FontId::proportional(15.0),
            Color32::from_rgb(74, 222, 128),
        );
        painter.text(
            right_box.center() + egui::vec2(0.0, 12.0),
            Align2::CENTER_CENTER,
            "Disconnect all test leads\nfrom front binding posts",
            FontId::proportional(12.5),
            Color32::from_rgb(203, 213, 225),
        );
    } else {
        painter.rect_filled(right_box, CornerRadius::same(6), box_bg);
        painter.rect_stroke(
            right_box,
            CornerRadius::same(6),
            Stroke::new(1.2_f32, box_border),
            StrokeKind::Inside,
        );

        let rx = right_box.left() + 18.0;
        let ry = |row: usize| right_box.top() + 42.0 + (row as f32) * 32.0;

        let (right_title, cable_badge) = match group {
            WiringGroup::OpenTerminals => ("", ""),
            WiringGroup::Artifact10V {
                reversed_polarity: false,
            } => ("FLUKE 732B 10 V REF", "PTFE LOW-THERMAL (+10 V)"),
            WiringGroup::Artifact10V {
                reversed_polarity: true,
            } => ("FLUKE 732B 10 V REF", "REVERSED POLARITY (-10 V)"),
            WiringGroup::ArtifactResistance4W { nominal_ohms } => (
                if nominal_ohms >= 1000 {
                    "FLUKE 742A-10k STD"
                } else {
                    "FLUKE 742A-1 STD"
                },
                "4-WIRE KELVIN ARTIFACT",
            ),
            WiringGroup::DmmVoltageLeads => ("HP 3458A FRONT", "LOW-THERMAL COPPER (2W)"),
            WiringGroup::DmmResistance4WLeads => ("HP 3458A FRONT (OHMF)", "4-WIRE KELVIN SENSE"),
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            } => ("HP 3458A FRONT", "DIRECT CURRENT (≤ 1 A)"),
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(_),
            } => ("HP 3458A FRONT (V)", "4-TERMINAL EXT SHUNT"),
        };

        painter.text(
            Pos2::new(right_box.left() + 12.0, right_box.top() + 14.0),
            Align2::LEFT_CENTER,
            right_title,
            FontId::proportional(12.5),
            Color32::from_rgb(148, 163, 184),
        );

        match group {
            WiringGroup::Artifact10V { reversed_polarity } => {
                let r_hi = Pos2::new(rx, ry(0) + 12.0);
                let r_lo = Pos2::new(rx, ry(2) + 12.0);
                if !reversed_polarity {
                    draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                    draw_lead_curve(&painter, l_sns_hi, r_hi, col_shi);
                    draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                    draw_lead_curve(&painter, l_sns_lo, r_lo, col_slo);
                } else {
                    draw_lead_curve(&painter, l_out_hi, r_lo, col_hi);
                    draw_lead_curve(&painter, l_sns_hi, r_lo, col_shi);
                    draw_lead_curve(&painter, l_out_lo, r_hi, col_lo);
                    draw_lead_curve(&painter, l_sns_lo, r_hi, col_slo);
                }
                draw_binding_post(&painter, r_hi, col_hi, "+10 V HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "10 V LO", false);
            }
            WiringGroup::ArtifactResistance4W { .. } => {
                let r_ip = Pos2::new(rx, ry(0));
                let r_vp = Pos2::new(rx, ry(1));
                let r_vm = Pos2::new(rx, ry(2));
                let r_im = Pos2::new(rx, ry(3));
                draw_lead_curve(&painter, l_out_hi, r_ip, col_hi);
                draw_lead_curve(&painter, l_sns_hi, r_vp, col_shi);
                draw_lead_curve(&painter, l_sns_lo, r_vm, col_slo);
                draw_lead_curve(&painter, l_out_lo, r_im, col_lo);
                draw_binding_post(&painter, r_ip, col_hi, "I+ (Current)", false);
                draw_binding_post(&painter, r_vp, col_shi, "V+ (Sense)", false);
                draw_binding_post(&painter, r_vm, col_slo, "V- (Sense)", false);
                draw_binding_post(&painter, r_im, col_lo, "I- (Current)", false);
            }
            WiringGroup::DmmVoltageLeads => {
                let r_hi = Pos2::new(rx, ry(0) + 10.0);
                let r_lo = Pos2::new(rx, ry(1) + 18.0);
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_binding_post(&painter, r_hi, col_hi, "INPUT HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "INPUT LO", false);
                painter.text(
                    Pos2::new(rx, ry(3) + 6.0),
                    Align2::LEFT_CENTER,
                    "SENSE HI/LO: OPEN (≤ 200 Vpk!)",
                    FontId::monospace(11.0),
                    Color32::from_rgb(251, 191, 36),
                );
            }
            WiringGroup::DmmResistance4WLeads => {
                let r_hi = Pos2::new(rx, ry(0));
                let r_lo = Pos2::new(rx, ry(1));
                let r_shi = Pos2::new(rx, ry(2));
                let r_slo = Pos2::new(rx, ry(3));
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_lead_curve(&painter, l_sns_hi, r_shi, col_shi);
                draw_lead_curve(&painter, l_sns_lo, r_slo, col_slo);
                draw_binding_post(&painter, r_hi, col_hi, "INPUT HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "INPUT LO", false);
                draw_binding_post(&painter, r_shi, col_shi, "SENSE HI", false);
                draw_binding_post(&painter, r_slo, col_slo, "SENSE LO", false);
            }
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            } => {
                let r_amps = Pos2::new(rx, ry(2));
                let r_lo = Pos2::new(rx, ry(1));
                draw_lead_curve(&painter, l_aux_i, r_amps, col_aux);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_binding_post(&painter, r_lo, col_lo, "INPUT LO", false);
                draw_binding_post(&painter, r_amps, col_aux, "AMPS (I)", false);
            }
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(ohms),
            } => {
                let mid = rect.center();
                let shunt_rect =
                    Rect::from_center_size(mid + egui::vec2(0.0, 12.0), egui::vec2(96.0, 54.0));
                let r_hi = Pos2::new(rx, ry(0) + 12.0);
                let r_lo = Pos2::new(rx, ry(2) + 8.0);
                draw_lead_curve(
                    &painter,
                    l_aux_i,
                    Pos2::new(shunt_rect.left(), shunt_rect.top() + 14.0),
                    col_aux,
                );
                draw_lead_curve(
                    &painter,
                    l_out_lo,
                    Pos2::new(shunt_rect.left(), shunt_rect.bottom() - 14.0),
                    col_lo,
                );
                draw_lead_curve(
                    &painter,
                    Pos2::new(shunt_rect.right(), shunt_rect.top() + 14.0),
                    r_hi,
                    col_hi,
                );
                draw_lead_curve(
                    &painter,
                    Pos2::new(shunt_rect.right(), shunt_rect.bottom() - 14.0),
                    r_lo,
                    col_lo,
                );
                painter.rect_filled(
                    shunt_rect,
                    CornerRadius::same(5),
                    Color32::from_rgb(30, 41, 59),
                );
                painter.rect_stroke(
                    shunt_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.2_f32, col_aux),
                    StrokeKind::Inside,
                );
                painter.text(
                    shunt_rect.center(),
                    Align2::CENTER_CENTER,
                    format!("SHUNT\n{ohms} Ω"),
                    FontId::monospace(11.5),
                    col_aux,
                );
                draw_binding_post(&painter, r_hi, col_hi, "INPUT HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "INPUT LO", false);
            }
            WiringGroup::OpenTerminals => {}
        }

        // Center top callout badge
        let badge_rect = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.top() + 24.0),
            egui::vec2(166.0, 22.0),
        );
        painter.rect_filled(
            badge_rect,
            CornerRadius::same(4),
            Color32::from_rgb(30, 58, 95),
        );
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            cable_badge,
            FontId::proportional(11.0),
            Color32::from_rgb(125, 211, 252),
        );
    }

    // Draw Left Calibrator Posts on top of wire starts
    draw_binding_post(&painter, l_out_hi, col_hi, "OUTPUT HI", true);
    draw_binding_post(&painter, l_out_lo, col_lo, "OUTPUT LO", true);
    draw_binding_post(&painter, l_sns_hi, col_shi, "SENSE HI", true);
    draw_binding_post(&painter, l_sns_lo, col_slo, "SENSE LO", true);
    draw_binding_post(&painter, l_aux_i, col_aux, "AUX I", true);
}

impl Modals {
    pub fn show(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        let Some(gate) = app.pending_gate.clone() else {
            return;
        };

        // Dim background scrim so operator gate stands out cleanly
        let screen_rect = ctx.screen_rect();
        egui::Area::new(egui::Id::new("cal5700_modal_scrim"))
            .order(Order::Middle)
            .fixed_pos(screen_rect.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(r, CornerRadius::ZERO, Color32::from_black_alpha(125));
            });

        egui::Window::new("Operator Safety Gate")
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .default_width(640.0)
            .frame(
                Frame::NONE
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.5_f32, pal.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(24, 20)),
            )
            .show(ctx, |ui| match gate {
                OperatorGate::WiringChange {
                    group,
                    title,
                    instructions,
                } => {
                    ui.horizontal(|ui| {
                        draw_pill(
                            ui,
                            "CALIBRATOR VERIFIED IN STANDBY",
                            Color32::WHITE,
                            pal.good,
                        );
                        draw_pill(ui, "ACTION REQUIRED", Color32::WHITE, pal.accent);
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(title).strong().size(18.0));
                    ui.add_space(8.0);

                    draw_wiring_diagram(ui, group);

                    ui.add_space(10.0);
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for line in instructions.lines() {
                                ui.label(RichText::new(line).size(14.0).color(pal.text_primary));
                            }
                        });

                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let ok_btn = egui::Button::new(
                            RichText::new("Confirm Leads Connected & Proceed")
                                .size(15.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(280.0, 40.0));
                        if ui.add(ok_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::Proceed,
                            });
                            app.pending_gate = None;
                        }

                        if ui
                            .add_sized([110.0, 40.0], egui::Button::new("Skip Step"))
                            .clicked()
                        {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::SkipStep,
                            });
                            app.pending_gate = None;
                        }

                        let abort_btn = egui::Button::new(
                            RichText::new("Abort (STBY)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(130.0, 40.0));
                        if ui.add(abort_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::AbortToStandby,
                            });
                            app.pending_gate = None;
                        }
                    });
                }
                OperatorGate::AcalRecommended {
                    current_temp_c,
                    last_acal_temp_c,
                } => {
                    draw_pill(ui, "THERMAL DRIFT CHECK", Color32::WHITE, pal.weak);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("HP 3458A Auto-Calibration (ACAL) Recommended")
                            .strong()
                            .size(18.0),
                    );
                    ui.add_space(6.0);
                    ui.label(format!(
                        "Current HP 3458A Internal TEMP?:  {current_temp_c:.2} °C   |   Last ACAL Temp:  {}",
                        last_acal_temp_c
                            .map(|t| format!("{t:.2} °C"))
                            .unwrap_or_else(|| "Not recorded in this session".into())
                    ));
                    ui.label(
                        RichText::new(
                            "HP 3458A 24-hour transfer accuracy requires ACAL within ±1.0 °C of current internal temperature. Confirm no external active voltage source (e.g. Fluke 732B) is driving the 3458A input terminals before running ACAL ALL.",
                        )
                        .color(pal.text_secondary),
                    );
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let acal_btn = egui::Button::new(
                            RichText::new("Run ACAL ALL Now & Proceed")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(240.0, 40.0));
                        if ui.add(acal_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::RunAcalThenProceed,
                            });
                            app.pending_gate = None;
                        }
                        if ui
                            .add_sized([180.0, 40.0], egui::Button::new("Proceed Without ACAL"))
                            .clicked()
                        {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::Proceed,
                            });
                            app.pending_gate = None;
                        }
                        let abort_btn = egui::Button::new(
                            RichText::new("Abort (STBY)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(120.0, 40.0));
                        if ui.add(abort_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::AbortToStandby,
                            });
                            app.pending_gate = None;
                        }
                    });
                }
                OperatorGate::ConfirmCalStore { shift_report } => {
                    draw_pill(ui, "EEPROM BANK WRITE GATE", Color32::WHITE, pal.hv_danger);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Review Calibration Shifts Before CAL_STORE")
                            .strong()
                            .size(18.0),
                    );
                    ui.label(
                        RichText::new(
                            "IMPORTANT: CAL_STORE swaps the A/B EEPROM bank (overwriting PREVIOUS) and resets TW1..TW60 range multipliers to 1.0.",
                        )
                        .color(pal.hv_danger),
                    );
                    ui.add_space(8.0);
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    ui.label(RichText::new(shift_report).monospace().size(12.5));
                                });
                        });
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let commit_btn = egui::Button::new(
                            RichText::new("Commit CAL_STORE to EEPROM")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(250.0, 40.0));
                        if ui.add(commit_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::Proceed,
                            });
                            app.pending_gate = None;
                        }
                        if ui
                            .add_sized([120.0, 40.0], egui::Button::new("Skip Commit"))
                            .clicked()
                        {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::SkipStep,
                            });
                            app.pending_gate = None;
                        }
                        let abort_btn = egui::Button::new(
                            RichText::new("Abort (STBY)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(120.0, 40.0));
                        if ui.add(abort_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                decision: GateDecision::AbortToStandby,
                            });
                            app.pending_gate = None;
                        }
                    });
                }
            });
    }
}
