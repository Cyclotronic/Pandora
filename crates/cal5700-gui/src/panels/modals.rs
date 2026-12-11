//! Interactive Operator Safety & Lead-Wiring Gate Modals (`WiringChange`, `AcalRecommended`, `ConfirmCalStore`)
//! featuring crisp `egui::Painter` vector instrument binding-post diagrams.

use crate::app::Cal5700App;
use crate::theme::{draw_pill, Palette};
use crate::AppFlavor;
use cal5700_core::GateCalibrator;
use cal5700_core::{
    describe_wiring_group, help_anchor_for_wiring_group, CableHarnessMode, EngineCommand,
    GateDecision, OperatorGate, WiringGroup,
};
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
    let active = ring_col != Color32::from_rgb(71, 85, 105);
    painter.circle_filled(pos, 6.8, ring_col);
    painter.circle_filled(
        pos,
        2.9,
        if active {
            Color32::from_rgb(241, 245, 249)
        } else {
            Color32::from_rgb(148, 163, 184)
        },
    );
    painter.circle_stroke(
        pos,
        6.8,
        Stroke::new(1.2_f32, Color32::from_rgb(15, 23, 42)),
    );

    let text_pos = if left_side {
        Pos2::new(pos.x - 11.0, pos.y)
    } else {
        Pos2::new(pos.x + 11.0, pos.y)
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
        if active {
            Color32::from_rgb(241, 245, 249)
        } else {
            Color32::from_rgb(148, 163, 184)
        },
    );
}

fn draw_binding_post_below(painter: &egui::Painter, pos: Pos2, ring_col: Color32, label: &str) {
    let active = ring_col != Color32::from_rgb(71, 85, 105);
    painter.circle_filled(pos, 6.8, ring_col);
    painter.circle_filled(
        pos,
        2.9,
        if active {
            Color32::from_rgb(241, 245, 249)
        } else {
            Color32::from_rgb(148, 163, 184)
        },
    );
    painter.circle_stroke(
        pos,
        6.8,
        Stroke::new(1.2_f32, Color32::from_rgb(15, 23, 42)),
    );
    painter.text(
        Pos2::new(pos.x, pos.y + 15.0),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(12.0),
        if active {
            Color32::from_rgb(241, 245, 249)
        } else {
            Color32::from_rgb(148, 163, 184)
        },
    );
}

fn draw_lead_curve(painter: &egui::Painter, p0: Pos2, p3: Pos2, col: Color32) {
    let dx = ((p3.x - p0.x).abs() * 0.44).max(36.0);
    let p1 = Pos2::new(p0.x + dx, p0.y);
    let p2 = Pos2::new(p3.x - dx, p3.y);
    painter.add(CubicBezierShape::from_points_stroke(
        [p0, p1, p2, p3],
        false,
        Color32::TRANSPARENT,
        Stroke::new(5.0_f32, Color32::from_rgb(15, 23, 36)),
    ));
    painter.add(CubicBezierShape::from_points_stroke(
        [p0, p1, p2, p3],
        false,
        Color32::TRANSPARENT,
        Stroke::new(2.8_f32, col),
    ));
}

/// A lead from a bottom-row calibrator post (AUX, V-GUARD) leaves through a lane above that row, so
/// it never crosses another jack and reads as connected to it.
fn draw_row3_lead(
    painter: &egui::Painter,
    from: Pos2,
    to: Pos2,
    col: Color32,
    lane_rise: f32,
    box_right: f32,
) {
    let lane = from.y - lane_rise;
    let exit = Pos2::new(box_right + 4.0, lane);
    let mut run = vec![from, Pos2::new(from.x + 14.0, lane), exit];
    // A target just past the box has no room for a curve.
    let short = to.x - exit.x < 72.0;
    if short {
        run.push(to);
    }
    painter.add(egui::Shape::line(
        run.clone(),
        Stroke::new(5.0_f32, Color32::from_rgb(15, 23, 36)),
    ));
    painter.add(egui::Shape::line(run, Stroke::new(2.8_f32, col)));
    if !short {
        draw_lead_curve(painter, exit, to, col);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_dmm_3458a_posts(
    painter: &egui::Painter,
    right_box: Rect,
    c_hi: Color32,
    c_lo: Color32,
    c_grd: Color32,
    c_shi: Color32,
    c_slo: Color32,
    c_amps: Color32,
    guard_sw_open: bool,
    rear: bool,
) -> (Pos2, Pos2, Pos2, Pos2, Pos2, Pos2) {
    // Authentic HP / Agilent / Keysight 3458A front-panel geometry (Users Guide Fig. 43, p. 319):
    //   Left column (Ω Sense 4-Wire): [HI SENSE, LO SENSE, GUARD (500Vpk MAX)]
    //   Right column (Input 2-Wire):  [INPUT HI, INPUT LO, AMPS (I 1A/250V)]
    //   Right edge switches: Terminals (Front/Rear) & Guard (Open / To LO)
    let col_sns_x = right_box.left() + 20.0;
    let col_inp_x = right_box.left() + 148.0;
    let ry_sns = |row: usize| right_box.top() + 74.0 + (row as f32) * 50.0;
    let ry_inp = |row: usize| right_box.top() + 60.0 + (row as f32) * 50.0;

    let r_shi = Pos2::new(col_sns_x, ry_sns(0));
    let r_slo = Pos2::new(col_sns_x, ry_sns(1));
    let r_grd = Pos2::new(col_sns_x, ry_sns(2));
    let r_hi = Pos2::new(col_inp_x, ry_inp(0));
    let r_lo = Pos2::new(col_inp_x, ry_inp(1));
    let r_amps = Pos2::new(col_inp_x, ry_inp(2));

    painter.text(
        Pos2::new(col_sns_x - 4.0, right_box.top() + 36.0),
        Align2::LEFT_CENTER,
        "4W SENSE",
        FontId::monospace(12.0),
        Color32::from_rgb(148, 163, 184),
    );
    painter.text(
        Pos2::new(col_inp_x - 4.0, right_box.top() + 36.0),
        Align2::LEFT_CENTER,
        "2W INPUT",
        FontId::monospace(12.0),
        Color32::from_rgb(148, 163, 184),
    );

    draw_binding_post(painter, r_shi, c_shi, "HI SENSE", false);
    draw_binding_post(painter, r_slo, c_slo, "LO SENSE", false);
    draw_binding_post(painter, r_grd, c_grd, "GUARD", false);
    draw_binding_post(painter, r_hi, c_hi, "INPUT HI", false);
    draw_binding_post(painter, r_lo, c_lo, "INPUT LO", false);
    draw_binding_post(painter, r_amps, c_amps, "AMPS (1A)", false);

    let sw_rect = Rect::from_min_max(
        Pos2::new(right_box.left() + 10.0, right_box.bottom() - 32.0),
        Pos2::new(right_box.right() - 10.0, right_box.bottom() - 8.0),
    );
    let (sw_bg, sw_fg, sw_txt) = if guard_sw_open {
        (
            Color32::from_rgb(19, 56, 46),
            Color32::from_rgb(110, 231, 183),
            format!(
                "GUARD: OPEN • TERM: {}",
                if rear { "REAR" } else { "FRONT" }
            ),
        )
    } else {
        (
            Color32::from_rgb(36, 44, 56),
            Color32::from_rgb(203, 213, 225),
            format!(
                "GUARD: TO LO • TERM: {}",
                if rear { "REAR" } else { "FRONT" }
            ),
        )
    };
    painter.rect_filled(sw_rect, CornerRadius::same(4), sw_bg);
    painter.text(
        sw_rect.center(),
        Align2::CENTER_CENTER,
        sw_txt,
        FontId::monospace(12.0),
        sw_fg,
    );

    (r_hi, r_lo, r_grd, r_shi, r_slo, r_amps)
}

pub(crate) fn draw_wiring_diagram(ui: &mut egui::Ui, group: WiringGroup) {
    let desired = egui::vec2(ui.available_width().max(760.0), 278.0);
    let (rect, _resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    // The boxes take 564 points; the captions need 236 at full size.
    let caption_font = FontId::monospace((12.0 * (rect.width() - 564.0) / 236.0).clamp(9.5, 12.0));

    let bg = Color32::from_rgb(18, 20, 23);
    let box_bg = Color32::from_rgb(26, 29, 35);
    let box_border = Color32::from_rgb(46, 52, 64);

    painter.rect_filled(rect, CornerRadius::same(8), bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, box_border),
        StrokeKind::Inside,
    );

    let left_box = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top() + 12.0),
        Pos2::new(rect.left() + 278.0, rect.bottom() - 12.0),
    );
    let right_box = Rect::from_min_max(
        Pos2::new(rect.right() - 286.0, rect.top() + 12.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 12.0),
    );

    let is_3458a_artifact = matches!(
        group,
        WiringGroup::Meter3458AZeroShort { .. }
            | WiringGroup::Meter3458AArtifact10V
            | WiringGroup::Meter3458AArtifact10k
    );
    let left_title = match group {
        WiringGroup::Meter3458AZeroShort { .. } => "4-WIRE LOW-THERMAL SHORT",
        WiringGroup::Meter3458AArtifact10V => "FLUKE 732B / 732C 10 V",
        WiringGroup::Meter3458AArtifact10k => "742A-10k / ESI SR104",
        _ => "FLUKE 5700 / 5720 / 5730A",
    };

    painter.rect_filled(left_box, CornerRadius::same(6), box_bg);
    painter.rect_stroke(
        left_box,
        CornerRadius::same(6),
        Stroke::new(1.2_f32, box_border),
        StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(left_box.left() + 10.0, left_box.top() + 15.0),
        Align2::LEFT_CENTER,
        left_title,
        FontId::proportional(13.0),
        Color32::from_rgb(163, 174, 191),
    );

    let col_hi = Color32::from_rgb(248, 113, 113); // Crimson HI
    let col_lo = Color32::from_rgb(148, 163, 184); // Slate LO
    let col_shi = Color32::from_rgb(251, 191, 36); // Amber Sense HI
    let col_slo = Color32::from_rgb(56, 189, 248); // Cyan Sense LO
    let col_aux = Color32::from_rgb(251, 146, 60); // Orange-Red AUX (I)
    let col_grd = Color32::from_rgb(52, 211, 153); // Emerald V-GUARD / Shield
    let col_dim = Color32::from_rgb(71, 85, 105);

    // Authentic Fluke 5700A / 5720A / 5730A front output terminal geometry:
    //   Row 1 (top):    OUTPUT HI (left)    | SENSE HI (right)
    //   Row 2 (middle): OUTPUT LO (left)    | SENSE LO (right)
    //   Row 3 (bottom): AUX (I) (left)      | V-GUARD (middle) | GND (right)
    //   Row 4 (coax):   WIDEBAND Type-N (bottom center)
    let mfc_col_a = left_box.left() + 92.0;
    let mfc_col_b = left_box.right() - 22.0;
    let l_out_hi = Pos2::new(mfc_col_a, left_box.top() + 60.0);
    let l_out_lo = Pos2::new(mfc_col_a, left_box.top() + 110.0);
    let l_sns_hi = Pos2::new(mfc_col_b, left_box.top() + 74.0);
    let l_sns_lo = Pos2::new(mfc_col_b, left_box.top() + 124.0);
    let row3_y = left_box.top() + 174.0;
    let l_aux_i = Pos2::new(left_box.left() + 48.0, row3_y);
    let l_guard = Pos2::new(left_box.left() + 140.0, row3_y);
    let l_gnd = Pos2::new(left_box.right() - 36.0, row3_y);
    let l_wbnd = Pos2::new(left_box.center().x, left_box.bottom() - 18.0);

    // Track which MFC posts are active in the current wiring group
    let mut act_out_hi = false;
    let mut act_out_lo = false;
    let mut act_guard = false;
    let mut act_gnd = false;
    let mut act_sns_hi = false;
    let mut act_sns_lo = false;
    let mut act_aux = false;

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
            "Disconnect all test leads\nfrom OUTPUT, SENSE & AUX",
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

        let rx = right_box.left() + 22.0;
        let ry = |row: usize| right_box.top() + 50.0 + (row as f32) * 38.0;

        let (right_title, cable_badge) = match group {
            WiringGroup::OpenTerminals => ("", ""),
            WiringGroup::Artifact10V {
                reversed_polarity: false,
            } => ("FLUKE 732B / 732C 10 V", "SENSE ONLY • OUTPUT OPEN"),
            WiringGroup::Artifact10V {
                reversed_polarity: true,
            } => ("FLUKE 732B / 732C 10 V", "REV -10 V • SENSE ONLY"),
            WiringGroup::ArtifactResistance4W { nominal_ohms } => (
                if nominal_ohms >= 1000 {
                    "FLUKE 742A-10k STD"
                } else {
                    "FLUKE 742A-1 STD"
                },
                "4W KELVIN + CASE GUARD",
            ),
            WiringGroup::DmmVoltageLeads => ("HP 3458A FRONT", "V-GUARD -> 3458A GUARD • OPEN"),
            WiringGroup::DmmHighVoltage2WireLeads => {
                ("HP 3458A FRONT (HV)", "HV > 200 Vpk • SENSE OPEN!")
            }
            WiringGroup::DmmResistance4WLeads => {
                ("HP 3458A FRONT (OHMF)", "DUAL SHIELDED 4W • GUARDED")
            }
            WiringGroup::DmmHighResistance2WGuarded => {
                ("HP 3458A FRONT (2W OHM)", "≥10 MΩ COAX 2W GUARDED")
            }
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            } => ("HP 3458A FRONT", "MFC AUX -> 3458A AMPS (1A)"),
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(_),
            } => ("HP 3458A FRONT (DCV/ACV)", "4-TERMINAL EXT SHUNT"),
            WiringGroup::DmmPentahose5Wire => ("HP 3458A FRONT", "5-WIRE HARNESS (AUX -> I)"),
            WiringGroup::DmmHexahose6Wire => ("HP 3458A FRONT", "6-WIRE GUARDED HARNESS"),
            WiringGroup::Extended752ADivider {
                ratio_100_to_1: false,
            } => ("FLUKE 752A -> 3458A", "752A 10:1 RATIO DIVIDER"),
            WiringGroup::Extended752ADivider {
                ratio_100_to_1: true,
            } => ("FLUKE 752A -> 3458A", "752A 100:1 HV DIVIDER"),
            WiringGroup::Extended5790AAcv {
                high_voltage_input: false,
            } => ("FLUKE 5790A AC STD", "SHORT COAX + GND -> GUARD"),
            WiringGroup::Extended5790AAcv {
                high_voltage_input: true,
            } => ("FLUKE 5790A HV INPUT", "HV COAX/LEADS + GND -> GUARD"),
            WiringGroup::Meter3458AZeroShort {
                rear_terminals: false,
            } => ("HP 3458A FRONT", "CAL 0 • 4W SHORTING PLUG"),
            WiringGroup::Meter3458AZeroShort {
                rear_terminals: true,
            } => ("HP 3458A REAR", "CAL 0 • REAR 4W SHORT"),
            WiringGroup::Meter3458AArtifact10V => ("HP 3458A FRONT", "CAL 10V • CU SPADE LUGS"),
            WiringGroup::Meter3458AArtifact10k => ("HP 3458A FRONT", "CAL 10K • 4W + CASE GUARD"),
        };

        painter.text(
            Pos2::new(right_box.left() + 10.0, right_box.top() + 15.0),
            Align2::LEFT_CENTER,
            right_title,
            FontId::proportional(13.0),
            Color32::from_rgb(163, 174, 191),
        );

        match group {
            WiringGroup::Artifact10V { reversed_polarity } => {
                // SM Rev 2 Fig. 7-3: 732B connects ONLY to SENSE HI/LO + V-GUARD; OUTPUT HI/LO stay OPEN!
                act_sns_hi = true;
                act_sns_lo = true;
                act_guard = true;
                let r_hi = Pos2::new(rx, ry(0) + 12.0);
                let r_lo = Pos2::new(rx, ry(1) + 22.0);
                let r_grd = Pos2::new(rx, ry(3) + 16.0);
                if !reversed_polarity {
                    draw_lead_curve(&painter, l_sns_hi, r_hi, col_shi);
                    draw_lead_curve(&painter, l_sns_lo, r_lo, col_slo);
                } else {
                    draw_lead_curve(&painter, l_sns_hi, r_lo, col_shi);
                    draw_lead_curve(&painter, l_sns_lo, r_hi, col_slo);
                }
                draw_row3_lead(&painter, l_guard, r_grd, col_grd, 14.0, left_box.right());
                draw_binding_post(&painter, r_hi, col_hi, "+10 V HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "10 V LO", false);
                draw_binding_post(&painter, r_grd, col_grd, "GUARD / CHASSIS", false);
                painter.text(
                    Pos2::new(right_box.left() + 12.0, right_box.bottom() - 18.0),
                    Align2::LEFT_CENTER,
                    "Leave 57xx OUTPUT HI/LO OPEN!",
                    FontId::monospace(12.0),
                    Color32::from_rgb(251, 191, 36),
                );
            }
            WiringGroup::ArtifactResistance4W { .. } => {
                act_out_hi = true;
                act_out_lo = true;
                act_sns_hi = true;
                act_sns_lo = true;
                act_guard = true;
                let r_ip = Pos2::new(rx, ry(0) - 4.0);
                let r_vp = Pos2::new(rx, ry(1) - 4.0);
                // I- sits above V- so the OUT LO lead does not cross the SENSE LO jack.
                let r_im = Pos2::new(rx, ry(2) - 4.0);
                let r_vm = Pos2::new(rx, ry(3) - 4.0);
                let r_case = Pos2::new(rx, ry(4) - 4.0);
                draw_lead_curve(&painter, l_out_hi, r_ip, col_hi);
                draw_lead_curve(&painter, l_sns_hi, r_vp, col_shi);
                draw_lead_curve(&painter, l_sns_lo, r_vm, col_slo);
                draw_lead_curve(&painter, l_out_lo, r_im, col_lo);
                draw_row3_lead(&painter, l_guard, r_case, col_grd, 14.0, left_box.right());
                draw_binding_post(&painter, r_ip, col_hi, "I+ (Current HI)", false);
                draw_binding_post(&painter, r_vp, col_shi, "V+ (Sense HI)", false);
                draw_binding_post(&painter, r_vm, col_slo, "V- (Sense LO)", false);
                draw_binding_post(&painter, r_im, col_lo, "I- (Current LO)", false);
                draw_binding_post(&painter, r_case, col_grd, "CASE / GUARD", false);
            }
            WiringGroup::DmmVoltageLeads => {
                // Shielded pair; 57xx V-GUARD (shield) runs to 3458A GUARD with the GUARD switch OPEN.
                act_out_hi = true;
                act_out_lo = true;
                act_guard = true;
                let shield_rect = Rect::from_min_max(
                    Pos2::new(left_box.right() + 18.0, l_out_hi.y - 13.0),
                    Pos2::new(right_box.left() - 28.0, l_out_lo.y + 13.0),
                );
                painter.rect_filled(
                    shield_rect,
                    CornerRadius::same(9),
                    Color32::from_rgba_unmultiplied(16, 185, 129, 22),
                );
                painter.rect_stroke(
                    shield_rect,
                    CornerRadius::same(9),
                    Stroke::new(1.2_f32, col_grd),
                    StrokeKind::Inside,
                );
                draw_row3_lead(
                    &painter,
                    l_guard,
                    Pos2::new(shield_rect.left() + 8.0, shield_rect.bottom() - 4.0),
                    col_grd,
                    14.0,
                    left_box.right(),
                );
                painter.text(
                    Pos2::new(rect.center().x, rect.bottom() - 36.0),
                    Align2::CENTER_CENTER,
                    "V-GUARD (SHIELD) -> 3458A GUARD",
                    caption_font.clone(),
                    col_grd,
                );
                painter.text(
                    Pos2::new(rect.center().x, rect.bottom() - 18.0),
                    Align2::CENTER_CENTER,
                    "EXTSENSE OFF • EXTGUARD OFF",
                    caption_font.clone(),
                    Color32::from_rgb(203, 213, 225),
                );
                let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_lead_curve(
                    &painter,
                    Pos2::new(shield_rect.right() - 8.0, shield_rect.bottom() - 4.0),
                    r_grd,
                    col_grd,
                );
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
            }
            WiringGroup::DmmHighVoltage2WireLeads => {
                act_out_hi = true;
                act_out_lo = true;
                let (r_hi, r_lo, _, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
                painter.text(
                    Pos2::new(rect.center().x, rect.bottom() - 22.0),
                    Align2::CENTER_CENTER,
                    "UNPLUG 4W SENSE! (≤ 200 Vpk)",
                    caption_font.clone(),
                    Color32::from_rgb(248, 113, 113),
                );
            }
            WiringGroup::DmmResistance4WLeads => {
                // Two shielded pairs (OUTPUT HI/LO + SENSE HI/LO); 57xx V-GUARD (both shields) runs
                // to 3458A GUARD with the GUARD switch OPEN (EXTSENSE ON).
                act_out_hi = true;
                act_out_lo = true;
                act_sns_hi = true;
                act_sns_lo = true;
                act_guard = true;

                let sh_out = Rect::from_min_max(
                    Pos2::new(left_box.right() + 18.0, l_out_hi.y - 10.0),
                    Pos2::new(right_box.left() - 28.0, l_out_lo.y + 8.0),
                );
                let sh_sns = Rect::from_min_max(
                    Pos2::new(left_box.right() + 18.0, l_sns_hi.y - 8.0),
                    Pos2::new(right_box.left() - 28.0, l_sns_lo.y + 10.0),
                );
                for sh in [sh_out, sh_sns] {
                    painter.rect_filled(
                        sh,
                        CornerRadius::same(7),
                        Color32::from_rgba_unmultiplied(16, 185, 129, 20),
                    );
                    painter.rect_stroke(
                        sh,
                        CornerRadius::same(7),
                        Stroke::new(1.1_f32, col_grd),
                        StrokeKind::Inside,
                    );
                }
                draw_row3_lead(
                    &painter,
                    l_guard,
                    Pos2::new(sh_out.left() + 6.0, sh_out.bottom() - 3.0),
                    col_grd,
                    14.0,
                    left_box.right(),
                );
                draw_row3_lead(
                    &painter,
                    l_guard,
                    Pos2::new(sh_sns.left() + 6.0, sh_sns.bottom() - 3.0),
                    col_grd,
                    14.0,
                    left_box.right(),
                );
                painter.text(
                    Pos2::new(rect.center().x, rect.bottom() - 20.0),
                    Align2::CENTER_CENTER,
                    "2x SHIELDS: V-GUARD -> 3458A GUARD",
                    caption_font.clone(),
                    col_grd,
                );

                let (r_hi, r_lo, r_grd, r_shi, r_slo, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_shi, col_slo, col_dim, true,
                    false,
                );
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_lead_curve(&painter, l_sns_hi, r_shi, col_shi);
                draw_lead_curve(&painter, l_sns_lo, r_slo, col_slo);
                draw_lead_curve(
                    &painter,
                    Pos2::new(sh_out.right() - 6.0, sh_out.bottom() - 3.0),
                    r_grd,
                    col_grd,
                );
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_shi, col_slo, col_dim, true,
                    false,
                );
            }
            WiringGroup::DmmHighResistance2WGuarded => {
                act_out_hi = true;
                act_out_lo = true;
                act_guard = true;
                let sleeve = Rect::from_center_size(
                    Pos2::new(rect.center().x, rect.center().y + 4.0),
                    egui::vec2(88.0, 132.0),
                );
                painter.rect_filled(
                    sleeve,
                    CornerRadius::same(10),
                    Color32::from_rgba_unmultiplied(16, 185, 129, 22),
                );
                painter.rect_stroke(
                    sleeve,
                    CornerRadius::same(10),
                    Stroke::new(1.1_f32, col_grd),
                    StrokeKind::Inside,
                );
                painter.text(
                    Pos2::new(rect.center().x, rect.bottom() - 20.0),
                    Align2::CENTER_CENTER,
                    "PTFE COAX • 4W SENSE OPEN",
                    caption_font.clone(),
                    col_grd,
                );
                let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_row3_lead(&painter, l_guard, r_grd, col_grd, 14.0, left_box.right());
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
            }
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            } => {
                act_aux = true;
                act_out_lo = true;
                let (_, r_lo, _, _, _, r_amps) = draw_dmm_3458a_posts(
                    &painter, right_box, col_dim, col_lo, col_dim, col_dim, col_dim, col_aux,
                    false, false,
                );
                draw_row3_lead(&painter, l_aux_i, r_amps, col_aux, 28.0, left_box.right());
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_dim, col_lo, col_dim, col_dim, col_dim, col_aux,
                    false, false,
                );
            }
            WiringGroup::DmmPentahose5Wire | WiringGroup::DmmHexahose6Wire => {
                let is_hex = matches!(group, WiringGroup::DmmHexahose6Wire);
                act_out_hi = true;
                act_out_lo = true;
                act_sns_hi = true;
                act_sns_lo = true;
                act_aux = true;
                act_guard = is_hex;

                if is_hex {
                    let sleeve = Rect::from_center_size(
                        Pos2::new(rect.center().x, rect.center().y + 8.0),
                        egui::vec2(76.0, 162.0),
                    );
                    painter.rect_filled(
                        sleeve,
                        CornerRadius::same(10),
                        Color32::from_rgba_unmultiplied(16, 185, 129, 18),
                    );
                    painter.rect_stroke(
                        sleeve,
                        CornerRadius::same(10),
                        Stroke::new(1.0_f32, col_grd),
                        StrokeKind::Inside,
                    );
                }

                let dmm_grd = if is_hex { col_grd } else { col_dim };
                let (r_hi, r_lo, r_grd, r_shi, r_slo, r_amps) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, dmm_grd, col_shi, col_slo, col_aux,
                    is_hex, false,
                );
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_lead_curve(&painter, l_sns_hi, r_shi, col_shi);
                draw_lead_curve(&painter, l_sns_lo, r_slo, col_slo);
                draw_row3_lead(&painter, l_aux_i, r_amps, col_aux, 28.0, left_box.right());
                if is_hex {
                    draw_row3_lead(&painter, l_guard, r_grd, col_grd, 14.0, left_box.right());
                }
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, dmm_grd, col_shi, col_slo, col_aux,
                    is_hex, false,
                );
            }
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(ohms),
            } => {
                act_aux = true;
                act_out_lo = true;
                let mid = rect.center();
                let shunt_rect =
                    Rect::from_center_size(mid + egui::vec2(0.0, 8.0), egui::vec2(92.0, 54.0));
                let (r_hi, r_lo, _, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
                draw_row3_lead(
                    &painter,
                    l_aux_i,
                    Pos2::new(shunt_rect.left(), shunt_rect.top() + 14.0),
                    col_aux,
                    28.0,
                    left_box.right(),
                );
                // Level over each column of jacks, bending only in the gap, so no label is crossed.
                let lead_via = |from: Pos2, bend_from: Pos2, bend_to: Pos2, to: Pos2, col| {
                    painter.line_segment([from, bend_from], Stroke::new(2.8_f32, col));
                    draw_lead_curve(&painter, bend_from, bend_to, col);
                    painter.line_segment([bend_to, to], Stroke::new(2.8_f32, col));
                };
                let out_lo_exit = Pos2::new(left_box.right(), l_out_lo.y);
                let shunt_in = Pos2::new(shunt_rect.left(), shunt_rect.bottom() - 14.0);
                lead_via(l_out_lo, out_lo_exit, shunt_in, shunt_in, col_lo);
                for (y, post, col) in [
                    (shunt_rect.top() + 14.0, r_hi, col_hi),
                    (shunt_rect.bottom() - 14.0, r_lo, col_lo),
                ] {
                    let tap = Pos2::new(shunt_rect.right(), y);
                    let entry = Pos2::new(right_box.left(), post.y);
                    lead_via(tap, tap, entry, post, col);
                }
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
                    format!("4T SHUNT\n{ohms} Ω"),
                    FontId::monospace(12.0),
                    col_aux,
                );
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
            }
            WiringGroup::Extended752ADivider { ratio_100_to_1 } => {
                act_out_hi = true;
                act_out_lo = true;
                act_guard = true;
                let mid = rect.center();
                let div_rect =
                    Rect::from_center_size(mid + egui::vec2(0.0, 8.0), egui::vec2(98.0, 62.0));
                let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_shi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
                draw_lead_curve(
                    &painter,
                    l_out_hi,
                    Pos2::new(div_rect.left(), div_rect.top() + 14.0),
                    col_hi,
                );
                draw_lead_curve(
                    &painter,
                    l_out_lo,
                    Pos2::new(div_rect.left(), div_rect.bottom() - 22.0),
                    col_lo,
                );
                draw_row3_lead(
                    &painter,
                    l_guard,
                    Pos2::new(div_rect.left(), div_rect.bottom() - 8.0),
                    col_grd,
                    14.0,
                    left_box.right(),
                );
                draw_lead_curve(
                    &painter,
                    Pos2::new(div_rect.right(), div_rect.top() + 14.0),
                    r_hi,
                    col_shi,
                );
                draw_lead_curve(
                    &painter,
                    Pos2::new(div_rect.right(), div_rect.bottom() - 22.0),
                    r_lo,
                    col_lo,
                );
                draw_lead_curve(
                    &painter,
                    Pos2::new(div_rect.right(), div_rect.bottom() - 8.0),
                    r_grd,
                    col_grd,
                );
                painter.rect_filled(
                    div_rect,
                    CornerRadius::same(5),
                    Color32::from_rgb(30, 41, 59),
                );
                painter.rect_stroke(
                    div_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.2_f32, col_shi),
                    StrokeKind::Inside,
                );
                painter.text(
                    div_rect.center(),
                    Align2::CENTER_CENTER,
                    if ratio_100_to_1 {
                        "752A DIV\n100:1"
                    } else {
                        "752A DIV\n10:1"
                    },
                    FontId::monospace(12.0),
                    col_shi,
                );
                draw_dmm_3458a_posts(
                    &painter, right_box, col_shi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
            }
            WiringGroup::Extended5790AAcv { high_voltage_input } => {
                // Authentic Fluke 5790A AC Measurement Standard front panel:
                //   INPUT 1 (Type-N coax, 2.2 mV..220 V), INPUT 2 HI/LO (binding posts, 2.2 mV..1000 V),
                //   SHUNT HI (A40/A40B current shunt), GUARD (tied to 57xx GND with EXTGUARD ON).
                act_out_hi = true;
                act_out_lo = true;
                act_gnd = true;

                let p_inp1_hi = Pos2::new(rx, right_box.top() + 58.0);
                let p_inp1_lo = Pos2::new(rx, right_box.top() + 92.0);
                let p_inp2_hi = Pos2::new(rx, right_box.top() + 132.0);
                let p_inp2_lo = Pos2::new(rx, right_box.top() + 166.0);
                let p_shunt = Pos2::new(right_box.left() + 162.0, right_box.top() + 132.0);
                let p_grd = Pos2::new(right_box.left() + 162.0, right_box.top() + 196.0);

                if !high_voltage_input {
                    let coax_rect = Rect::from_min_max(
                        Pos2::new(left_box.right() + 16.0, l_out_hi.y - 10.0),
                        Pos2::new(right_box.left() - 16.0, l_out_lo.y + 10.0),
                    );
                    painter.rect_filled(
                        coax_rect,
                        CornerRadius::same(8),
                        Color32::from_rgba_unmultiplied(56, 189, 248, 20),
                    );
                    painter.rect_stroke(
                        coax_rect,
                        CornerRadius::same(8),
                        Stroke::new(1.1_f32, col_slo),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        Pos2::new(rect.center().x, rect.bottom() - 20.0),
                        Align2::CENTER_CENTER,
                        "TYPE-N COAX + GND -> GUARD",
                        caption_font.clone(),
                        col_slo,
                    );
                    draw_lead_curve(&painter, l_out_hi, p_inp1_hi, col_hi);
                    draw_lead_curve(&painter, l_out_lo, p_inp1_lo, col_lo);
                } else {
                    painter.text(
                        Pos2::new(rect.center().x, rect.bottom() - 20.0),
                        Align2::CENTER_CENTER,
                        "INPUT 2 (>220V) + GND -> GUARD",
                        caption_font.clone(),
                        col_shi,
                    );
                    draw_lead_curve(&painter, l_out_hi, p_inp2_hi, col_hi);
                    draw_lead_curve(&painter, l_out_lo, p_inp2_lo, col_lo);
                }
                draw_lead_curve(&painter, l_gnd, p_grd, col_grd);

                draw_binding_post(
                    &painter,
                    p_inp1_hi,
                    if !high_voltage_input { col_hi } else { col_dim },
                    "INPUT 1 HI (N)",
                    false,
                );
                draw_binding_post(
                    &painter,
                    p_inp1_lo,
                    if !high_voltage_input { col_lo } else { col_dim },
                    "INPUT 1 SHELL",
                    false,
                );
                draw_binding_post(
                    &painter,
                    p_inp2_hi,
                    if high_voltage_input { col_hi } else { col_dim },
                    "INPUT 2 HI",
                    false,
                );
                draw_binding_post(
                    &painter,
                    p_inp2_lo,
                    if high_voltage_input { col_lo } else { col_dim },
                    "INPUT 2 LO",
                    false,
                );
                draw_binding_post(&painter, p_shunt, col_dim, "SHUNT", false);
                draw_binding_post(&painter, p_grd, col_grd, "GUARD", false);

                let sw_rect = Rect::from_min_max(
                    Pos2::new(right_box.left() + 10.0, right_box.bottom() - 32.0),
                    Pos2::new(right_box.right() - 10.0, right_box.bottom() - 8.0),
                );
                painter.rect_filled(
                    sw_rect,
                    CornerRadius::same(4),
                    Color32::from_rgb(19, 56, 46),
                );
                painter.text(
                    sw_rect.center(),
                    Align2::CENTER_CENTER,
                    "5790A: EXT GUARD ON",
                    FontId::monospace(12.0),
                    Color32::from_rgb(110, 231, 183),
                );
            }
            WiringGroup::Meter3458AZeroShort { rear_terminals } => {
                let (r_hi, r_lo, _, r_shi, r_slo, _) = draw_dmm_3458a_posts(
                    &painter,
                    right_box,
                    col_grd,
                    col_grd,
                    col_dim,
                    col_grd,
                    col_grd,
                    col_dim,
                    false,
                    rear_terminals,
                );
                draw_lead_curve(&painter, l_out_hi, r_hi, col_grd);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_grd);
                draw_lead_curve(&painter, l_sns_hi, r_shi, col_grd);
                draw_lead_curve(&painter, l_sns_lo, r_slo, col_grd);
                draw_dmm_3458a_posts(
                    &painter,
                    right_box,
                    col_grd,
                    col_grd,
                    col_dim,
                    col_grd,
                    col_grd,
                    col_dim,
                    false,
                    rear_terminals,
                );
            }
            WiringGroup::Meter3458AArtifact10V => {
                let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_lead_curve(&painter, l_guard, r_grd, col_grd);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
            }
            WiringGroup::Meter3458AArtifact10k => {
                let (r_hi, r_lo, r_grd, r_shi, r_slo, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_shi, col_slo, col_dim, true,
                    false,
                );
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_lead_curve(&painter, l_sns_hi, r_shi, col_shi);
                draw_lead_curve(&painter, l_sns_lo, r_slo, col_slo);
                draw_lead_curve(&painter, l_guard, r_grd, col_grd);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_shi, col_slo, col_dim, true,
                    false,
                );
            }
            WiringGroup::OpenTerminals => {}
        }

        // Center top callout badge
        let badge_rect = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.top() + 24.0),
            egui::vec2(198.0, 23.0),
        );
        painter.rect_filled(
            badge_rect,
            CornerRadius::same(4),
            Color32::from_rgb(24, 43, 66),
        );
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            cable_badge,
            FontId::proportional(12.0),
            Color32::from_rgb(125, 211, 252),
        );
    }

    // Draw Left Source / Artifact Posts on top of wire starts
    if is_3458a_artifact {
        match group {
            WiringGroup::Meter3458AZeroShort { .. } => {
                draw_binding_post(&painter, l_out_hi, col_grd, "CU HI", true);
                draw_binding_post(&painter, l_out_lo, col_grd, "CU LO", true);
                draw_binding_post(&painter, l_sns_hi, col_grd, "CU S-HI", true);
                draw_binding_post(&painter, l_sns_lo, col_grd, "CU S-LO", true);
            }
            WiringGroup::Meter3458AArtifact10V => {
                draw_binding_post(&painter, l_out_hi, col_hi, "+10 V HI", true);
                draw_binding_post(&painter, l_out_lo, col_lo, "10 V LO", true);
                draw_binding_post_below(&painter, l_guard, col_grd, "GUARD");
            }
            WiringGroup::Meter3458AArtifact10k => {
                draw_binding_post(&painter, l_out_hi, col_hi, "I+ HI", true);
                draw_binding_post(&painter, l_out_lo, col_lo, "I- LO", true);
                draw_binding_post(&painter, l_sns_hi, col_shi, "V+ S-HI", true);
                draw_binding_post(&painter, l_sns_lo, col_slo, "V- S-LO", true);
                draw_binding_post_below(&painter, l_guard, col_grd, "CASE");
            }
            _ => {}
        }
    } else {
        painter.text(
            Pos2::new(left_box.left() + 14.0, left_box.top() + 36.0),
            Align2::LEFT_CENTER,
            "OUTPUT",
            FontId::monospace(12.0),
            Color32::from_rgb(148, 163, 184),
        );
        painter.text(
            Pos2::new(mfc_col_b - 6.0, left_box.top() + 36.0),
            Align2::RIGHT_CENTER,
            "SENSE",
            FontId::monospace(12.0),
            Color32::from_rgb(148, 163, 184),
        );
        draw_binding_post(
            &painter,
            l_out_hi,
            if act_out_hi { col_hi } else { col_dim },
            "OUT HI",
            true,
        );
        draw_binding_post(
            &painter,
            l_out_lo,
            if act_out_lo { col_lo } else { col_dim },
            "OUT LO",
            true,
        );
        draw_binding_post(
            &painter,
            l_sns_hi,
            if act_sns_hi { col_shi } else { col_dim },
            "SENSE HI",
            true,
        );
        draw_binding_post(
            &painter,
            l_sns_lo,
            if act_sns_lo { col_slo } else { col_dim },
            "SENSE LO",
            true,
        );
        draw_binding_post_below(
            &painter,
            l_aux_i,
            if act_aux { col_aux } else { col_dim },
            "AUX (I)",
        );
        draw_binding_post_below(
            &painter,
            l_guard,
            if act_guard { col_grd } else { col_dim },
            "V-GUARD",
        );
        draw_binding_post_below(
            &painter,
            l_gnd,
            if act_gnd { col_grd } else { col_dim },
            "GND",
        );
        painter.circle_stroke(l_wbnd, 5.5, Stroke::new(1.2_f32, col_dim));
        painter.circle_filled(l_wbnd, 2.0, col_dim);
        painter.text(
            Pos2::new(l_wbnd.x + 10.0, l_wbnd.y),
            Align2::LEFT_CENTER,
            "WIDEBAND",
            FontId::monospace(12.0),
            Color32::from_rgb(120, 134, 155),
        );
    }
}

/// Datron lead setups as written steps. The wiring diagrams are drawn for the Fluke 57xx only.
fn show_datron_lead_help(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
    use cal5700_core::datron_specs::DatronLeadSetup;
    for setup in [
        DatronLeadSetup::Rs1KelvinSense,
        DatronLeadSetup::Rs2HighVoltage,
        DatronLeadSetup::Rs3CurrentTerminals,
    ] {
        ui.label(
            RichText::new(setup.operator_prompt())
                .size(14.0)
                .color(pal.text_primary),
        );
        ui.add_space(6.0);
    }
    ui.label(
        RichText::new("There are no wiring diagrams for the Datron 4708 / 4808 yet.")
            .color(pal.text_secondary),
    );
    ui.add_space(12.0);
    if ui
        .add_sized([100.0, 36.0], egui::Button::new("Close"))
        .clicked()
    {
        app.wiring_guide_modal_open = false;
    }
}

impl Modals {
    fn show_wiring_guide_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        let screen_rect = ctx.screen_rect();
        egui::Area::new(egui::Id::new("cal5700_wiring_guide_scrim"))
            .order(Order::Foreground)
            .fixed_pos(screen_rect.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(r, CornerRadius::ZERO, Color32::from_black_alpha(145));
            });

        let help_w = 820.0_f32.min(screen_rect.width() - 40.0);
        let help_w_side = if screen_rect.width() < 880.0 { 16 } else { 22 };
        let help_resp = egui::Window::new("Integrated Help & Metrology Reference")
            .order(Order::Tooltip)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .default_width(help_w)
            .min_width(help_w)
            .max_width(help_w)
            .frame(
                Frame::NONE
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.5_f32, pal.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(help_w_side, 18)),
            )
            .show(ctx, |ui| {
                ui.set_min_width(help_w);
                ui.set_max_width(help_w);
                let help_h = (screen_rect.height() - 56.0).max(200.0);
                egui::ScrollArea::vertical()
                    .id_salt("wiring_help_body")
                    .max_height(help_h)
                    .min_scrolled_height(help_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                match app.flavor {
                AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, "INTEGRATED HELP MANUAL", Color32::WHITE, pal.accent);
                        let badge_lbl = if app.flavor == AppFlavor::Datron4708 {
                            "DATRON 4708 / 4808 <-> HP 3458A"
                        } else {
                            "FLUKE 5700 / 5720 / 5730A <-> HP 3458A"
                        };
                        draw_pill(ui, badge_lbl, Color32::WHITE, pal.good);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Close (Esc)").clicked() {
                                app.wiring_guide_modal_open = false;
                            }
                        });
                    });
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new(if app.flavor == AppFlavor::Datron4708 {
                            "Datron Lead Setups & Calibration Steps"
                        } else {
                            "Bench Wiring Diagrams, Terminal Limits & Calibration Setups"
                        })
                        .strong()
                        .size(18.0),
                    );
                    ui.add_space(6.0);

                    if app.flavor == AppFlavor::Datron4708 {
                        show_datron_lead_help(app, ui, pal);
                        return;
                    }

                    ui.horizontal_wrapped(|ui| {
                        for (idx, lbl) in [
                            (0usize, "Overview"),
                            (1, "2W DCV Shielded"),
                            (2, "HV > 200 Vpk"),
                            (3, "4W Ohms Dual-Shield"),
                            (4, "2W High-Ohms (≥ 10 MΩ)"),
                            (5, "Direct Current (AUX->I)"),
                            (6, "> 1 A Ext Shunt"),
                            (7, "5-Wire Harness"),
                            (8, "6-Wire Guarded"),
                            (9, "732B 10 V Ref"),
                            (10, "742A 4W Ohms"),
                            (11, "5790A Coax ACV (SM)"),
                        ] {
                            ui.selectable_value(&mut app.wiring_guide_tab, idx, lbl);
                        }
                    });
                    ui.add_space(8.0);

                    let (preview_group, notes): (WiringGroup, &[&str]) = match app.wiring_guide_tab {
                        1 => (
                            WiringGroup::DmmVoltageLeads,
                            &[
                                "1. SHIELDED 2-WIRE DCV: Connect shielded dual low-thermal copper cable from 57xx OUTPUT HI/LO -> HP 3458A Front INPUT HI/LO.",
                                "2. GUARD: Connect 57xx V-GUARD (cable shield) -> 3458A GUARD (EXTSENSE OFF, EXTGUARD OFF).",
                                "3. Keep 3458A HI SENSE, LO SENSE, and AMPS (1A) open, with the 3458A GUARD switch set to OPEN.",
                            ],
                        ),
                        2 => (
                            WiringGroup::DmmHighVoltage2WireLeads,
                            &[
                                "1. UNPLUG 3458A SENSE ABOVE 200 V PEAK: When 5700/5720A EXTSENSE is OFF, MFC SENSE HI is internally tied to OUTPUT HI.",
                                "2. HP 3458A HI/LO SENSE and LO-to-GUARD are rated <= 200 V peak (350 V peak non-destructive), whereas INPUT HI/LO is rated 1000 V DC / 700 V RMS AC.",
                                "3. Leave ONLY HV-rated leads from 57xx OUTPUT HI/LO -> 3458A INPUT HI/LO and set 3458A GUARD switch to TO LO.",
                            ],
                        ),
                        3 => (
                            WiringGroup::DmmResistance4WLeads,
                            &[
                                "1. DUAL-BUNDLE SHIELDED 4W OHMS: Run two separate shielded pairs — Pair 1: 57xx OUTPUT HI/LO -> 3458A INPUT HI/LO; Pair 2: 57xx SENSE HI/LO -> 3458A HI/LO SENSE.",
                                "2. GUARD: Tie both cable shields to 57xx V-GUARD and connect V-GUARD -> 3458A GUARD with the 3458A GUARD switch OPEN (EXTSENSE ON, EXTGUARD OFF).",
                                "3. OCOMP + DELAY: 57xxCal enables 3458A OCOMP ON + DELAY 0.20 s up through the 100 kOhm range.",
                            ],
                        ),
                        4 => (
                            WiringGroup::DmmHighResistance2WGuarded,
                            &[
                                "1. WHY 2-WIRE GUARDED AT 10 MOhm, 19 MOhm & 100 MOhm: Unplugging SENSE HI/LO and AUX removes 4-wire parallel cable capacitance, PTFE dielectric soak, and 50/60 Hz hum pickup (0.2 Ohm lead resistance is < 0.02 ppm at 10 MOhm).",
                                "2. CONNECTIONS: Connect low-leakage PTFE / coaxial leads from 57xx OUTPUT HI/LO -> 3458A INPUT HI/LO and tie outer shield from 57xx V-GUARD -> 3458A GUARD.",
                                "3. SWITCHES: Verify the 3458A GUARD switch is OPEN; 57xxCal sets EXTSENSE OFF, OCOMP OFF, DELAY -1, and 2-wire OHM automatically.",
                            ],
                        ),
                        5 => (
                            WiringGroup::DmmCurrentLeads {
                                external_shunt_ohms: None,
                            },
                            &[
                                "1. DIRECT CURRENT (<= 1.05 A): Connect twisted pair from 57xx AUX (I) post -> 3458A AMPS (1A fused) post and 57xx OUTPUT LO -> 3458A INPUT LO.",
                                "2. Leave the 3458A GUARD terminal unconnected (switch TO LO). 57xxCal selects CUR_POST AUX and DCI / ACI automatically.",
                                "3. For 1 A thermal settling, use 'Reject First' in '2. Calibrate & Verify' (e.g. 600 reads, reject first 500) so self-heating settles before averaging.",
                            ],
                        ),
                        6 => (
                            WiringGroup::DmmCurrentLeads {
                                external_shunt_ohms: Some(app.shunt_ohms_val),
                            },
                            &[
                                "1. ABOVE 1.05 A (2.2 A / 5725A 11 A): Exceeds the HP 3458A 1 A fused input.",
                                "2. Route 57xx current output (AUX or 5725A + OUTPUT LO) through an external 4-terminal current shunt (e.g. Fluke A40B / Guildline 7320).",
                                "3. Connect the shunt potential sense terminals to 3458A Front INPUT HI/LO (unplug 3458A SENSE HI/LO).",
                            ],
                        ),
                        7 => (
                            WiringGroup::DmmPentahose5Wire,
                            &[
                                "1. 5-WIRE HARNESS: Connects OUT HI/LO -> INPUT HI/LO, SENSE HI/LO -> HI/LO SENSE, and AUX (I) -> AMPS (1A) simultaneously; GUARD unconnected, switch TO LO.",
                                "2. Runs DCV <= 200 V, ACV <= 140 V RMS, OHM, and DCI/ACI <= 1.05 A without manual lead swaps; pauses in STBY before > 200 Vpk HV.",
                                "3. Note: Unshielded 5-wire bundles exhibit higher settling/leakage on 10 MOhm..100 MOhm than the dedicated 2W Guarded High-Ohms setup (Tab 5).",
                            ],
                        ),
                        8 => (
                            WiringGroup::DmmHexahose6Wire,
                            &[
                                "1. 6-WIRE GUARDED HARNESS: Adds Wire 6 from 57xx V-GUARD (plus outer shield drain at MFC end) -> 3458A GUARD with 3458A GUARD switch OPEN.",
                                "2. Reduces common-mode pickup and surface leakage across voltage, resistance, and <= 1.05 A current ranges.",
                                "3. Automatically pauses in verified STBY before any > 200 V peak step so you can unplug 3458A HI/LO SENSE.",
                            ],
                        ),
                        9 => (
                            WiringGroup::Artifact10V {
                                reversed_polarity: false,
                            },
                            &[
                                "1. SM REV 2 FIG. 7-3 (SENSE ONLY): Leave 5700/5720A OUTPUT HI and OUTPUT LO OPEN (disconnected)!",
                                "2. Connect Fluke 732B/732C +10 V -> 57xx SENSE HI, 732B LO -> 57xx SENSE LO, and 732B GUARD/CHASSIS -> 57xx V-GUARD via tellurium-copper spade leads.",
                                "3. Allow >= 2 minutes thermal EMF settling after handling binding posts (and again after reversing polarity for -10 V).",
                            ],
                        ),
                        10 => (
                            WiringGroup::ArtifactResistance4W {
                                nominal_ohms: 10_000,
                            },
                            &[
                                "1. SM REV 2 FIG. 7-2 (742A-10k & 742A-1): Connect 57xx OUTPUT HI/LO -> resistor current posts (I+/I-) and 57xx SENSE HI/LO -> potential posts (V+/V-).",
                                "2. Connect 57xx V-GUARD -> resistor CASE / GUARD post (leave separate chassis GND post open to avoid ground loops).",
                                "3. Enter the exact temperature-corrected standard value in '2. Calibrate & Verify' before CAL_REF.",
                            ],
                        ),
                        11 => (
                            WiringGroup::Extended5790AAcv {
                                high_voltage_input: false,
                            },
                            &[
                                "1. SHORT COAX ACV (Fluke Service Manual): Connect short low-loss coaxial cable from 57xx OUTPUT HI/LO -> Fluke 5790A Type-N INPUT (or 3458A INPUT HI/LO).",
                                "2. CHASSIS GROUND TO GUARD: Connect a separate jumper wire from 57xx GND (chassis ground) -> 5790A GUARD terminal.",
                                "3. GUARD SETTINGS: Set 57xx EXTSENSE OFF and EXTGUARD OFF; enable EXT GUARD ON on the Fluke 5790A.",
                            ],
                        ),
                        _ => (
                            WiringGroup::OpenTerminals,
                            &[
                                "1. TERMINAL LAYOUT: Both instruments are drawn with their exact physical front-panel geometry (57xx: OUT HI/LO & SENSE HI/LO top rows, AUX / V-GUARD / GND bottom row; 3458A: 4W SENSE + GUARD on left, 2W INPUT + AMPS on right).",
                                "2. WARM-UP & BACKUP: Warm up both units >= 4 hours, verify 3458A ACAL within +-1 C, and capture a SHA-256 .cal5700.json backup before enabling writes.",
                                "3. ZERO CALIBRATION (CAL_ZERO): Disconnect all leads from OUTPUT, SENSE, and AUX and allow 1-2 minutes for thermal EMFs to decay.",
                                "4. SAFETY GATES: Every wiring transition places the 57xx in verified STANDBY (STBY; *WAI) before prompting.",
                            ],
                        ),
                    };

                    draw_wiring_diagram(ui, preview_group);
                    ui.add_space(10.0);

                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(help_w - 30.0);
                            for line in notes {
                                ui.label(RichText::new(*line).size(13.0).color(pal.text_primary));
                            }
                        });

                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        if matches!(app.wiring_guide_tab, 1 | 3 | 4 | 5 | 7 | 8 | 11) {
                            let target_mode = match app.wiring_guide_tab {
                                1 | 3 | 11 => CableHarnessMode::ShieldedServiceManual,
                                7 => CableHarnessMode::Pentahose5Wire,
                                8 => CableHarnessMode::Hexahose6WireGuard,
                                _ => CableHarnessMode::IndividualLeads,
                            };
                            let use_btn = egui::Button::new(
                                RichText::new(format!("Use {}", target_mode.label()))
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.good)
                            .min_size(egui::vec2(250.0, 36.0));
                            if ui.add(use_btn).clicked() {
                                app.config.cable_harness = target_mode;
                                app.persist_local_state();
                                app.wiring_guide_modal_open = false;
                            }
                        }
                        if ui
                            .add_sized(
                                [235.0, 36.0],
                                egui::Button::new("Open Printable View in Browser ↗"),
                            )
                            .on_hover_text(
                                "Serves the self-contained printable guide directly from memory over HTTP (/help)",
                            )
                            .clicked()
                        {
                            let anchor = help_anchor_for_wiring_group(preview_group);
                            app.open_printable_help_in_browser(ctx, anchor);
                        }
                        if ui
                            .add_sized([100.0, 36.0], egui::Button::new("Close"))
                            .clicked()
                        {
                            app.wiring_guide_modal_open = false;
                        }
                    });
                }
                AppFlavor::Study3458a => {
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, "INTEGRATED HELP MANUAL", Color32::WHITE, pal.accent);
                        draw_pill(ui, "HP / AGILENT / KEYSIGHT 3458A", Color32::WHITE, pal.good);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Close (Esc)").clicked() {
                                app.wiring_guide_modal_open = false;
                            }
                        });
                    });
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new("3458aStudy — Multi-Meter Stability, Parallel ACAL & Drift Reference")
                            .strong()
                            .size(18.0),
                    );
                    ui.add_space(6.0);

                    let cur_tab = app.wiring_guide_tab.min(4);
                    ui.horizontal_wrapped(|ui| {
                        for (idx, lbl) in [
                            (0usize, "1. Parallel Multi-Meter ACAL"),
                            (1, "2. Performance Metrics & LTZ Rescaling"),
                            (2, "3. Plot Zooming & Strata"),
                            (3, "4. Log Import & Templates"),
                            (4, "5. Web URL & OS Services"),
                        ] {
                            if ui.selectable_label(cur_tab == idx, lbl).clicked() {
                                app.wiring_guide_tab = idx;
                            }
                        }
                    });
                    ui.add_space(8.0);

                    let lines: &[&str] = match app.wiring_guide_tab.min(4) {
                        0 => &[
                            "• PARALLEL ACAL BROADCAST: When monitoring multiple 3458As, 3458aStudy sends 'INBUF ON; ACAL DCV' (or 'ACAL ALL') to ALL enabled meters first, waits the configured ACAL duration once in parallel, polls IEEE-488 STB bit 4 (Ready), and only then reads ERRSTR?, TEMP?, and all CAL? constants.",
                            "• FULL 253-CONSTANT CAPTURE: Every cycle records all 253 internal constants (CAL? 1,1 through CAL? 253,1) unconditionally to timestamped and rolling history .dsv files alongside the primary stability CSV.",
                            "• I/O TIMEOUT & CLEAR ABORTS: Configure 'I/O Timeout (s)' (default 10 s) in '2. Meters & Schedule'. If any VXI-11, Prologix, or VISA gateway stops responding, monitoring aborts cleanly and names the exact device, gateway, GPIB bus, and PAD.",
                            "• INSTANT STOP: Clicking 'STOP ALL (Esc)' aborts any active ACAL wait within < 250 ms and returns meters to LOCAL.",
                        ],
                        1 => &[
                            "• SELECT ANY CONSTANT: In each unit's Deep Analyzer (or Stacked Monitor), use the 'Constant' dropdown to plot CAL? 72, 100V divider (CAL? 73), 10 kOhm gain (CAL? 78), LTZ1000 7V ref (CAL? 2,1), or 40 kOhm ref (CAL? 1,1).",
                            "• LTZ1000 / 40k STEP RESCALING: External 10V / 10k adjustments shift CAL? 2,1 or CAL? 1,1 and cause an equal scale step in CAL? 72 / OHM constants. Enabling 'LTZ1000 / 40k Ext-Cal Step Rescaling' subtracts that reference shift so continuous A3 U180 health is visible across external calibrations, while plotting LTZ1000 aging (red diamonds, ppm/yr) alongside.",
                            "• FOUR-PANEL PERFORMANCE METRICS: Top-Left = Raw (open circles) + Temp/LTZ-Corrected (green triangles + dotted trend) + LTZ1000 (red diamonds); Top-Right = Constant ppm vs TEMP? (C) tempco scatter; Bottom-Left = TEMP? (C) thermal trace; Bottom-Right = Reference Drift / Allan sigma_y / OLS Residuals.",
                        ],
                        2 => &[
                            "• Y-AXIS WHEEL ZOOM & HARD X >= 0 CLAMP: Hover any plot and spin the Mouse Wheel to zoom the Y-axis around cursor level (hold Shift + Wheel for X-axis zoom). Panning clamps X >= 0 so time never scrolls into negative territory.",
                            "• BOX ZOOM & DELTA CURSORS: Right-click and drag a rectangle to box-zoom, drop A/B measurement cursors (Shift+Click / Alt+Click) for live Δy, Δt, dy/dt, σ, and Vpp, or double-click / press 'Reset Zoom' to auto-fit.",
                            "• EXPLICIT SCALE PRESETS: Use the 'X / Y Scale' bar (±0.2, ±0.5, ±1, ±2, ±5, ±10 ppm, Custom Y, Custom X) for repeatable comparisons across units.",
                        ],
                        3 => &[
                            "• SUPPORTED LOG FORMATS: Use 'Import 3458A Log v' in the top bar to load Ian Johnston WinGPIB CSVs, tin-/3458a_diag CSVs, xDevs X18 semicolon DSVs, 'xDevs legacy (do not use)' pipe-delimited DSVs, or TestController logs.",
                            "• FORMAT TEMPLATES: Click 'Import 3458A Log v -> Save Example Import Template' (or in '2. Meters & Schedule') to generate a ready-to-fill sample file in your CSV folder.",
                        ],
                        _ => &[
                            "• CLICKABLE WEB CONSOLE: By default the embedded Web UI listens on port 6380 with Control PIN '901' (0901 also accepted). Click the URL pill in the top bar or open '5. Web & OS Service' to switch between Localhost (127.0.0.1) and All IPs / LAN (0.0.0.0).",
                            "• WINDOWS SERVICE & LINUX SYSTEMD: Open '5. Web & OS Service' in the left rail to install, start, stop, or uninstall 3458aStudy as a native Windows Service or Linux systemd unit, or export '3458astudy.service' / '3458aStudyService.ps1'.",
                        ],
                    };

                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(16, 12))
                        .show(ui, |ui| {
                            ui.set_width(help_w - 34.0);
                            for line in lines {
                                ui.label(RichText::new(*line).size(13.2).color(pal.text_primary));
                                ui.add_space(5.0);
                            }
                        });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_sized([120.0, 36.0], egui::Button::new("Close"))
                            .clicked()
                        {
                            app.wiring_guide_modal_open = false;
                        }
                    });
                }
            }
                    });
            });
        if let Some(r) = help_resp {
            app.last_modal_rects.insert("wiring_help", r.response.rect);
        }
    }

    pub fn show(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if app.wiring_guide_modal_open {
            Self::show_wiring_guide_modal(app, ctx, pal);
        }

        if let Some((ref op_name, elapsed_s, est_total_s)) = app.service_op_progress.clone() {
            let screen_rect = ctx.screen_rect();
            egui::Area::new(egui::Id::new("cal5700_service_scrim"))
                .order(Order::Middle)
                .fixed_pos(screen_rect.min)
                .show(ctx, |ui| {
                    let (r, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                    ui.painter()
                        .rect_filled(r, CornerRadius::ZERO, Color32::from_black_alpha(125));
                });

            const SVC_W: f32 = 560.0;
            let svc_resp = egui::Window::new("Hardware Service Operation in Progress")
                .order(Order::Foreground)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .resizable(false)
                .default_width(SVC_W)
                .min_width(SVC_W)
                .max_width(SVC_W)
                .show(ctx, |ui| {
                    ui.set_min_width(SVC_W);
                    ui.set_max_width(SVC_W);
                    ui.label(RichText::new(format!("Wait for {op_name} to finish")).strong().size(18.0));
                    ui.add_space(8.0);
                    let rem_s = est_total_s.saturating_sub(elapsed_s);
                    ui.label(format!("Elapsed: {:02}:{:02}  •  Estimated Remaining: {:02}:{:02} (up to {} s)", elapsed_s / 60, elapsed_s % 60, rem_s / 60, rem_s % 60, est_total_s));
                    ui.add_space(4.0);
                    let frac = (elapsed_s as f32 / est_total_s.max(1) as f32).clamp(0.02, 0.99);
                    ui.add(egui::ProgressBar::new(frac).desired_width(SVC_W).animate(true));
                    ui.add_space(8.0);
                    ui.label("Calibrator internal check/self-test is running in STBY and polled non-invasively via IEEE-488 SPOLL. All other hardware actions are locked until completion.");
                    ui.add_space(14.0);
                    let abort_btn = egui::Button::new(RichText::new("Abort & Return to Standby (Esc)").strong().color(Color32::WHITE)).fill(pal.hv_danger);
                    if ui.add(abort_btn).clicked() {
                        app.channels.trigger_emergency_standby();
                    }
                });
            if let Some(r) = svc_resp {
                app.last_modal_rects
                    .insert("service_progress", r.response.rect);
            }
        }

        let Some((gate_id, gate)) = app.pending_gate.clone() else {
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

        let gate_w = 820.0_f32.min(screen_rect.width() - 40.0);
        let gate_w_side = if screen_rect.width() < 880.0 { 16 } else { 24 };
        let gate_resp = egui::Window::new("Operator Safety Gate")
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .default_width(gate_w)
            .min_width(gate_w)
            .max_width(gate_w)
            .frame(
                Frame::NONE
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.5_f32, pal.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(gate_w_side, 20)),
            )
            .show(ctx, |ui| {
                ui.set_min_width(gate_w);
                ui.set_max_width(gate_w);
                match gate {
                OperatorGate::WiringChange {
                    group,
                    title,
                    instructions,
                } => {
                    let gate_ctx = app.pending_gate_context;
                    let is_datron = gate_ctx.calibrator == GateCalibrator::Datron;
                    let is_selectable = !is_datron && group.is_selectable_dmm_harness_group();
                    let eff_group = if is_selectable {
                        group.for_harness_mode(app.config.cable_harness)
                    } else {
                        group
                    };
                    let (eff_title, eff_instructions) = if eff_group == group {
                        (title, instructions)
                    } else {
                        describe_wiring_group(eff_group)
                    };
                    let help_anchor = help_anchor_for_wiring_group(eff_group);

                    ui.horizontal(|ui| {
                        let standby_color = match (gate_ctx.calibrator, gate_ctx.standby_confirmed) {
                            (GateCalibrator::NotUsed, _) => pal.accent,
                            (_, true) => pal.good,
                            (_, false) => pal.hv_danger,
                        };
                        if gate_ctx.simulated {
                            draw_pill(ui, "SIMULATION", Color32::WHITE, pal.hv_danger);
                        }
                        draw_pill(ui, gate_ctx.standby_label(), Color32::WHITE, standby_color);
                        draw_pill(ui, "ACTION REQUIRED", Color32::WHITE, pal.accent);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button(
                                    RichText::new("Wiring & Procedure Help ↗")
                                        .size(12.5)
                                        .strong()
                                        .color(pal.accent_fg()),
                                )
                                .on_hover_text(
                                    "Open the illustrated HTML Bench Wiring & Calibration Procedure Help at this exact step",
                                )
                                .clicked()
                            {
                                app.open_wiring_help_guide(ctx, help_anchor);
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(eff_title).strong().size(18.0));

                    ui.add_space(8.0);

                    // Pills, title, buttons and frame take about 220 points.
                    let body_h = (screen_rect.height() - 220.0).max(100.0);
                    egui::ScrollArea::vertical()
                        .id_salt("gate_wiring_body")
                        .max_height(body_h)
                        .min_scrolled_height(body_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                    let steps = |ui: &mut egui::Ui| {
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for line in eff_instructions.lines() {
                                ui.label(RichText::new(line).size(14.0).color(pal.text_primary));
                            }
                        });
                    };
                    let steps_first = screen_rect.height() < 600.0;
                    if steps_first {
                        steps(ui);
                        ui.add_space(10.0);
                    }
                    if is_datron {
                        ui.label(
                            RichText::new(
                                "No wiring diagram for the Datron 4708 / 4808. Follow the written steps.",
                            )
                            .color(pal.text_secondary),
                        );
                    } else if !(gate_ctx.calibrator == GateCalibrator::NotUsed
                        && matches!(eff_group, WiringGroup::OpenTerminals))
                    {
                        // The open-terminals drawing shows calibrator posts.
                        draw_wiring_diagram(ui, eff_group);
                    }

                    if !steps_first {
                        ui.add_space(10.0);
                        steps(ui);
                    }
                        });

                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let ok_btn = egui::Button::new(
                            RichText::new("Confirmed — PROCEED")
                                .size(15.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(280.0, 42.0));
                        if ui.add(ok_btn).clicked() {
                            let decision = if is_selectable {
                                GateDecision::ProceedWithHarness(app.config.cable_harness)
                            } else {
                                GateDecision::Proceed
                            };
                            let _ = app
                                .channels
                                .cmd_tx
                                .send(EngineCommand::ResolveGate { gate_id, decision });
                            app.pending_gate = None;
                        }

                        let abort_btn = egui::Button::new(
                            RichText::new("ABORT (STBY)")
                                .size(15.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(180.0, 42.0));
                        if ui.add(abort_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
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
                                gate_id,
                                decision: GateDecision::RunAcalThenProceed,
                            });
                            app.pending_gate = None;
                        }
                        if ui
                            .add_sized([180.0, 40.0], egui::Button::new("Proceed Without ACAL"))
                            .clicked()
                        {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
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
                                gate_id,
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
                                gate_id,
                                decision: GateDecision::Proceed,
                            });
                            app.pending_gate = None;
                        }
                        if ui
                            .add_sized([120.0, 40.0], egui::Button::new("Skip Commit"))
                            .clicked()
                        {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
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
                                gate_id,
                                decision: GateDecision::AbortToStandby,
                            });
                            app.pending_gate = None;
                        }
                    });
                }
            }
            });
        if let Some(r) = gate_resp {
            app.last_modal_rects.insert("safety_gate", r.response.rect);
        }
    }
}
