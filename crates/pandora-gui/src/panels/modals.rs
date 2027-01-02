//! Interactive Operator Safety & Lead-Wiring Gate Modals (`WiringChange`, `AcalRecommended`, `ConfirmCalStore`)
//! featuring crisp `egui::Painter` vector instrument binding-post diagrams.

use crate::app::Cal5700App;
use crate::panels::help_reference::{REFERENCE_TAB, REFERENCE_TAB_LABEL};
use crate::theme::{draw_pill, Palette};
use crate::AppFlavor;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Order, Pos2, Rect, RichText,
    Stroke, StrokeKind,
};
use pandora_core::GateCalibrator;
use pandora_core::{
    describe_wiring_group, help_anchor_for_wiring_group, CableHarnessMode, EngineCommand,
    GateDecision, OperatorGate, WiringGroup,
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

/// Uniform orthogonal rounded-corner schematic wire router.
/// Every 90-degree elbow is rounded with a smooth quarter-circle arc (7 points)
/// and stroked with a dark halo under the colored core.
fn draw_schematic_lead(painter: &egui::Painter, points: &[Pos2], corner_radius: f32, col: Color32) {
    if points.len() < 2 {
        return;
    }
    let mut routed = Vec::with_capacity(points.len() * 7);
    routed.push(points[0]);

    for i in 1..points.len() - 1 {
        let prev = points[i - 1];
        let curr = points[i];
        let next = points[i + 1];

        let v1 = curr - prev;
        let v2 = next - curr;
        let len1 = v1.length();
        let len2 = v2.length();
        if len1 < 0.5 || len2 < 0.5 {
            continue;
        }
        let u1 = v1 / len1;
        let u2 = v2 / len2;

        // Collinear segments need no corner arc.
        if u1.dot(u2).abs() > 0.999 {
            routed.push(curr);
            continue;
        }

        let r = corner_radius.min(len1 * 0.45).min(len2 * 0.45);
        if r < 1.0 {
            routed.push(curr);
            continue;
        }

        let p_start = curr - u1 * r;
        let p_end = curr + u2 * r;
        const ARC_STEPS: usize = 6;
        if u1.dot(u2).abs() < 0.05 {
            // Exact quarter-circle arc for orthogonal 90-degree elbows.
            let center = p_start + u2 * r;
            let va = p_start - center;
            let vb = p_end - center;
            for step in 0..=ARC_STEPS {
                let angle = (step as f32 / ARC_STEPS as f32) * std::f32::consts::FRAC_PI_2;
                routed.push(center + va * angle.cos() + vb * angle.sin());
            }
        } else {
            for step in 0..=ARC_STEPS {
                let t = step as f32 / ARC_STEPS as f32;
                let omt = 1.0 - t;
                routed.push(Pos2::new(
                    omt * omt * p_start.x + 2.0 * omt * t * curr.x + t * t * p_end.x,
                    omt * omt * p_start.y + 2.0 * omt * t * curr.y + t * t * p_end.y,
                ));
            }
        }
    }

    routed.push(points[points.len() - 1]);

    painter.add(egui::Shape::line(
        routed.clone(),
        Stroke::new(5.0_f32, Color32::from_rgb(15, 23, 36)),
    ));
    painter.add(egui::Shape::line(routed, Stroke::new(2.8_f32, col)));
}

/// Routes a wire from `from` to `to` through a dedicated vertical channel `channel_x`
/// using uniform rounded 90-degree elbows.
fn draw_lead_channel(painter: &egui::Painter, from: Pos2, to: Pos2, channel_x: f32, col: Color32) {
    if (from.y - to.y).abs() < 1.0 {
        draw_schematic_lead(painter, &[from, to], 9.0, col);
    } else {
        draw_schematic_lead(
            painter,
            &[
                from,
                Pos2::new(channel_x, from.y),
                Pos2::new(channel_x, to.y),
                to,
            ],
            9.0,
            col,
        );
    }
}

/// A lead from a bottom-row calibrator post (AUX, V-GUARD, GND) leaves vertically into a
/// horizontal corridor above that row, then turns into `channel_x` to reach `to` with
/// uniform rounded 90-degree elbows.
fn draw_row3_lead(
    painter: &egui::Painter,
    from: Pos2,
    to: Pos2,
    col: Color32,
    lane_rise: f32,
    channel_x: f32,
) {
    let lane = from.y - lane_rise;
    if (lane - to.y).abs() < 1.0 {
        draw_schematic_lead(painter, &[from, Pos2::new(from.x, lane), to], 9.0, col);
    } else {
        draw_schematic_lead(
            painter,
            &[
                from,
                Pos2::new(from.x, lane),
                Pos2::new(channel_x, lane),
                Pos2::new(channel_x, to.y),
                to,
            ],
            9.0,
            col,
        );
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

pub(crate) fn draw_wiring_diagram(
    ui: &mut egui::Ui,
    group: WiringGroup,
    primary_dmm: pandora_core::PrimaryReferenceDmm,
) {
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
            | WiringGroup::Meter3458AAcScal
            | WiringGroup::MeterDatron1281ZeroShort { .. }
            | WiringGroup::MeterDatron1281Artifact10V
            | WiringGroup::MeterDatron1281ArtifactOhms
            | WiringGroup::MeterDatron1281ExternalSource
    );
    let left_title = match group {
        WiringGroup::Meter3458AZeroShort { .. } | WiringGroup::MeterDatron1281ZeroShort { .. } => {
            "4-WIRE LOW-THERMAL SHORT"
        }
        WiringGroup::Meter3458AArtifact10V | WiringGroup::MeterDatron1281Artifact10V => {
            "FLUKE 732B / 732C 10 V"
        }
        WiringGroup::Meter3458AArtifact10k | WiringGroup::MeterDatron1281ArtifactOhms => {
            "CERTIFIED RESISTOR STD"
        }
        WiringGroup::Meter3458AAcScal => "RF SYNTH + 50 Ω LOAD",
        WiringGroup::MeterDatron1281ExternalSource => "CERTIFIED ACV / CURRENT STD",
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

        let dmm_upper = primary_dmm.label().to_ascii_uppercase();
        let dmm_short = primary_dmm.short_label().to_ascii_uppercase();
        let (right_title, cable_badge): (String, String) = match group {
            WiringGroup::OpenTerminals => (String::new(), String::new()),
            WiringGroup::Artifact10V {
                reversed_polarity: false,
            } => (
                "FLUKE 732B / 732C 10 V".into(),
                "OUTPUT ONLY • SENSE OPEN".into(),
            ),
            WiringGroup::Artifact10V {
                reversed_polarity: true,
            } => (
                "FLUKE 732B / 732C 10 V".into(),
                "REV -10 V • SWAP AT OUTPUT".into(),
            ),
            WiringGroup::ArtifactResistance4W { nominal_ohms } => (
                if nominal_ohms >= 1000 {
                    "FLUKE 742A-10k STD".into()
                } else {
                    "FLUKE 742A-1 STD".into()
                },
                "4W KELVIN + CASE GUARD".into(),
            ),
            WiringGroup::DmmVoltageLeads => (
                format!("{dmm_upper} FRONT"),
                format!("V-GUARD -> {dmm_short} GUARD • OPEN"),
            ),
            WiringGroup::Fluke5440DividerLeads => (
                format!("{dmm_upper} FRONT (DIV ≤ 2.2 V)"),
                "5440A/B DIVIDED OUTPUT (DIV_HI / DIV_LO)".into(),
            ),
            WiringGroup::DmmHighVoltage2WireLeads => (
                format!("{dmm_upper} FRONT (HV)"),
                "HV > 42 V • SENSE OPEN!".into(),
            ),
            WiringGroup::DmmResistance4WLeads => (
                format!("{dmm_upper} FRONT (4W OHM)"),
                "DUAL SHIELDED 4W • GUARDED".into(),
            ),
            WiringGroup::DmmHighResistance2WGuarded => (
                format!("{dmm_upper} FRONT (2W OHM)"),
                "≥10 MΩ COAX 2W GUARDED".into(),
            ),
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            } => (
                format!("{dmm_upper} FRONT"),
                format!("MFC AUX -> {dmm_short} AMPS"),
            ),
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(_),
            } => (
                format!("{dmm_upper} FRONT (DCV/ACV)"),
                "4-WIRE EXT SHUNT".into(),
            ),
            WiringGroup::DmmPentahose5Wire => (
                format!("{dmm_upper} FRONT"),
                "5-WIRE HARNESS (AUX -> I)".into(),
            ),
            WiringGroup::DmmHexahose6Wire => (
                format!("{dmm_upper} FRONT"),
                "6-WIRE GUARDED HARNESS".into(),
            ),
            WiringGroup::Extended752ADivider {
                ratio_100_to_1: false,
            } => (
                format!("FLUKE 752A -> {dmm_short}"),
                "752A 10:1 RATIO DIVIDER".into(),
            ),
            WiringGroup::Extended752ADivider {
                ratio_100_to_1: true,
            } => (
                format!("FLUKE 752A -> {dmm_short}"),
                "752A 100:1 HV DIVIDER".into(),
            ),
            WiringGroup::Extended5790AAcv {
                high_voltage_input: false,
            } => (
                "FLUKE 5790A AC STD".into(),
                "SHORT COAX + GND -> GUARD".into(),
            ),
            WiringGroup::Extended5790AAcv {
                high_voltage_input: true,
            } => (
                "FLUKE 5790A HV INPUT".into(),
                "HV COAX/LEADS + GND -> GUARD".into(),
            ),
            WiringGroup::Meter3458AZeroShort {
                rear_terminals: false,
            } => ("HP 3458A FRONT".into(), "CAL 0 • 4W SHORTING PLUG".into()),
            WiringGroup::Meter3458AZeroShort {
                rear_terminals: true,
            } => ("HP 3458A REAR".into(), "CAL 0 • REAR 4W SHORT".into()),
            WiringGroup::Meter3458AArtifact10V => {
                ("HP 3458A FRONT".into(), "CAL 10V • CU SPADE LUGS".into())
            }
            WiringGroup::Meter3458AArtifact10k => {
                ("HP 3458A FRONT".into(), "CAL 10K • 4W + CASE GUARD".into())
            }
            WiringGroup::Meter3458AAcScal => (
                "HP 3458A FRONT".into(),
                "SCAL • 50 Ω BNC • GUARD TO LO".into(),
            ),
            WiringGroup::MeterDatron1281ZeroShort { channel: 0 } => (
                "DATRON 1281 FRONT".into(),
                "ZERO? • 4W SHORTING PLUG".into(),
            ),
            WiringGroup::MeterDatron1281ZeroShort { channel: 1 } => (
                "DATRON 1281 REAR CH A".into(),
                "ZERO? • REAR CH A 4W SHORT".into(),
            ),
            WiringGroup::MeterDatron1281ZeroShort { .. } => (
                "DATRON 1281 REAR CH B".into(),
                "ZERO? • REAR CH B 4W SHORT".into(),
            ),
            WiringGroup::MeterDatron1281Artifact10V => (
                "DATRON 1281 FRONT".into(),
                "CAL 10V • LOW-THERMAL LEADS".into(),
            ),
            WiringGroup::MeterDatron1281ArtifactOhms => (
                "DATRON 1281 FRONT".into(),
                "CAL OHMS • 4W KELVIN + GUARD".into(),
            ),
            WiringGroup::MeterDatron1281ExternalSource => (
                "DATRON 1281 FRONT".into(),
                "CAL ACV / CURRENT STANDARD".into(),
            ),
        };

        painter.text(
            Pos2::new(right_box.left() + 10.0, right_box.top() + 15.0),
            Align2::LEFT_CENTER,
            &right_title,
            FontId::proportional(13.0),
            Color32::from_rgb(163, 174, 191),
        );

        let gap_w = right_box.left() - left_box.right();
        let gap_c1 = left_box.right() + gap_w * 0.30;
        let gap_c2 = left_box.right() + gap_w * 0.50;
        let gap_c3 = left_box.right() + gap_w * 0.70;

        match group {
            WiringGroup::Artifact10V { reversed_polarity } => {
                // Series II Operators Manual Ch. 7 Fig. 7-3:
                // 732B connects to OUTPUT HI/LO + V-GUARD; SENSE HI/LO stay OPEN.
                // For -10 V, swap +10V HI and 10V COM (LO) at the calibrator OUTPUT HI/LO posts.
                act_out_hi = true;
                act_out_lo = true;
                act_guard = true;
                let r_hi = Pos2::new(rx, ry(0) + 12.0);
                let r_lo = Pos2::new(rx, ry(1) + 22.0);
                let r_grd = Pos2::new(rx, ry(3) + 16.0);
                if !reversed_polarity {
                    draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                    draw_lead_channel(&painter, l_out_lo, r_lo, gap_c2, col_lo);
                } else {
                    draw_lead_channel(&painter, l_out_hi, r_lo, gap_c1, col_lo);
                    draw_lead_channel(&painter, l_out_lo, r_hi, gap_c2, col_hi);
                }
                draw_row3_lead(&painter, l_guard, r_grd, col_grd, 14.0, gap_c3);
                draw_binding_post(&painter, r_hi, col_hi, "+10V HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "10V COM (LO)", false);
                draw_binding_post(&painter, r_grd, col_grd, "GUARD", false);
                painter.text(
                    Pos2::new(right_box.left() + 12.0, right_box.bottom() - 18.0),
                    Align2::LEFT_CENTER,
                    if reversed_polarity {
                        "Swap at OUTPUT HI/LO • SENSE OPEN!"
                    } else {
                        "Leave 57xx SENSE HI/LO OPEN!"
                    },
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
                draw_lead_channel(&painter, l_out_hi, r_ip, gap_c1, col_hi);
                draw_lead_channel(&painter, l_sns_hi, r_vp, gap_c2, col_shi);
                draw_lead_channel(&painter, l_out_lo, r_im, gap_c1 + 14.0, col_lo);
                draw_lead_channel(&painter, l_sns_lo, r_vm, gap_c2 + 14.0, col_slo);
                draw_row3_lead(&painter, l_guard, r_case, col_grd, 14.0, gap_c3);
                draw_binding_post(&painter, r_ip, col_hi, "I+ (Current HI)", false);
                draw_binding_post(&painter, r_vp, col_shi, "V+ (Sense HI)", false);
                draw_binding_post(&painter, r_im, col_lo, "I- (Current LO)", false);
                draw_binding_post(&painter, r_vm, col_slo, "V- (Sense LO)", false);
                draw_binding_post(&painter, r_case, col_grd, "CASE / GUARD", false);
            }
            WiringGroup::DmmVoltageLeads | WiringGroup::Fluke5440DividerLeads => {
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
                    left_box.right() + 10.0,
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
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_lead_channel(
                    &painter,
                    Pos2::new(shield_rect.right() - 8.0, shield_rect.bottom() - 4.0),
                    r_grd,
                    right_box.left() - 14.0,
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
                act_guard = true;
                let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                    false,
                );
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_lead_channel(&painter, l_guard, r_grd, gap_c2, col_grd);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                    false,
                );
                painter.text(
                    Pos2::new(rect.center().x, rect.bottom() - 22.0),
                    Align2::CENTER_CENTER,
                    "UNPLUG 4W SENSE! (<= 200 Vpk) • CONNECT SHIELDED GUARD",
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
                    left_box.right() + 8.0,
                );
                draw_row3_lead(
                    &painter,
                    l_guard,
                    Pos2::new(sh_sns.left() + 6.0, sh_sns.bottom() - 3.0),
                    col_grd,
                    14.0,
                    left_box.right() + 14.0,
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
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_lead_channel(&painter, l_sns_hi, r_shi, gap_c2, col_shi);
                draw_lead_channel(&painter, l_sns_lo, r_slo, gap_c2, col_slo);
                draw_lead_channel(
                    &painter,
                    Pos2::new(sh_out.right() - 6.0, sh_out.bottom() - 3.0),
                    r_grd,
                    right_box.left() - 14.0,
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
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_row3_lead(&painter, l_guard, r_grd, col_grd, 14.0, gap_c2);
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
                draw_row3_lead(&painter, l_aux_i, r_amps, col_aux, 28.0, gap_c2);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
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
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_lead_channel(&painter, l_sns_hi, r_shi, gap_c2, col_shi);
                draw_lead_channel(&painter, l_sns_lo, r_slo, gap_c2, col_slo);
                draw_row3_lead(&painter, l_aux_i, r_amps, col_aux, 28.0, gap_c1);
                if is_hex {
                    draw_row3_lead(&painter, l_guard, r_grd, col_grd, 14.0, gap_c3);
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
                    Rect::from_center_size(mid + egui::vec2(0.0, 10.0), egui::vec2(118.0, 104.0));
                let s_ip = Pos2::new(shunt_rect.left() + 10.0, shunt_rect.top() + 54.0);
                let s_im = Pos2::new(shunt_rect.left() + 10.0, shunt_rect.top() + 86.0);
                let s_vp = Pos2::new(shunt_rect.right() - 10.0, shunt_rect.top() + 54.0);
                let s_vm = Pos2::new(shunt_rect.right() - 10.0, shunt_rect.top() + 86.0);
                let ch_left_1 = left_box.right() + (shunt_rect.left() - left_box.right()) * 0.40;
                let ch_left_2 = left_box.right() + (shunt_rect.left() - left_box.right()) * 0.70;
                let ch_right_1 =
                    shunt_rect.right() + (right_box.left() - shunt_rect.right()) * 0.35;
                let ch_right_2 =
                    shunt_rect.right() + (right_box.left() - shunt_rect.right()) * 0.65;

                let (r_hi, r_lo, _, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
                draw_row3_lead(&painter, l_aux_i, s_ip, col_aux, 28.0, ch_left_1);
                draw_lead_channel(&painter, l_out_lo, s_im, ch_left_2, col_lo);
                draw_lead_channel(&painter, s_vp, r_hi, ch_right_1, col_hi);
                draw_lead_channel(&painter, s_vm, r_lo, ch_right_2, col_lo);

                painter.rect_filled(
                    shunt_rect,
                    CornerRadius::same(6),
                    Color32::from_rgb(30, 41, 59),
                );
                painter.rect_stroke(
                    shunt_rect,
                    CornerRadius::same(6),
                    Stroke::new(1.2_f32, col_aux),
                    StrokeKind::Inside,
                );
                painter.text(
                    Pos2::new(shunt_rect.center().x, shunt_rect.top() + 14.0),
                    Align2::CENTER_CENTER,
                    "4-WIRE SHUNT",
                    FontId::monospace(11.5),
                    col_aux,
                );
                painter.text(
                    Pos2::new(shunt_rect.center().x, shunt_rect.top() + 29.0),
                    Align2::CENTER_CENTER,
                    format!("{ohms} Ω"),
                    FontId::monospace(11.5),
                    Color32::from_rgb(226, 232, 240),
                );
                draw_binding_post(&painter, s_ip, col_aux, "I+", false);
                draw_binding_post(&painter, s_im, col_lo, "I-", false);
                draw_binding_post(&painter, s_vp, col_hi, "V+", true);
                draw_binding_post(&painter, s_vm, col_lo, "V-", true);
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
                let ch_left_1 = left_box.right() + (div_rect.left() - left_box.right()) * 0.30;
                let ch_left_2 = left_box.right() + (div_rect.left() - left_box.right()) * 0.55;
                let ch_left_3 = left_box.right() + (div_rect.left() - left_box.right()) * 0.80;
                let ch_right_1 = div_rect.right() + (right_box.left() - div_rect.right()) * 0.28;
                let ch_right_2 = div_rect.right() + (right_box.left() - div_rect.right()) * 0.54;
                let ch_right_3 = div_rect.right() + (right_box.left() - div_rect.right()) * 0.80;

                let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_shi, col_lo, col_grd, col_dim, col_dim, col_dim, true,
                    false,
                );
                draw_lead_channel(
                    &painter,
                    l_out_hi,
                    Pos2::new(div_rect.left(), div_rect.top() + 14.0),
                    ch_left_1,
                    col_hi,
                );
                draw_lead_channel(
                    &painter,
                    l_out_lo,
                    Pos2::new(div_rect.left(), div_rect.bottom() - 22.0),
                    ch_left_2,
                    col_lo,
                );
                draw_row3_lead(
                    &painter,
                    l_guard,
                    Pos2::new(div_rect.left(), div_rect.bottom() - 8.0),
                    col_grd,
                    14.0,
                    ch_left_3,
                );
                draw_lead_channel(
                    &painter,
                    Pos2::new(div_rect.right(), div_rect.top() + 14.0),
                    r_hi,
                    ch_right_1,
                    col_shi,
                );
                draw_lead_channel(
                    &painter,
                    Pos2::new(div_rect.right(), div_rect.bottom() - 22.0),
                    r_lo,
                    ch_right_2,
                    col_lo,
                );
                draw_lead_channel(
                    &painter,
                    Pos2::new(div_rect.right(), div_rect.bottom() - 8.0),
                    r_grd,
                    ch_right_3,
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
                    draw_lead_channel(&painter, l_out_hi, p_inp1_hi, gap_c1, col_hi);
                    draw_lead_channel(&painter, l_out_lo, p_inp1_lo, gap_c2, col_lo);
                } else {
                    painter.text(
                        Pos2::new(rect.center().x, rect.bottom() - 20.0),
                        Align2::CENTER_CENTER,
                        "INPUT 2 (>220V) + GND -> GUARD",
                        caption_font.clone(),
                        col_shi,
                    );
                    draw_lead_channel(&painter, l_out_hi, p_inp2_hi, gap_c1, col_hi);
                    draw_lead_channel(&painter, l_out_lo, p_inp2_lo, gap_c2, col_lo);
                }
                draw_row3_lead(&painter, l_gnd, p_grd, col_grd, 14.0, gap_c3);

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
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_grd);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_grd);
                draw_lead_channel(&painter, l_sns_hi, r_shi, gap_c2, col_grd);
                draw_lead_channel(&painter, l_sns_lo, r_slo, gap_c2, col_grd);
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
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_lead_channel(&painter, l_guard, r_grd, gap_c2, col_grd);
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
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_lead_channel(&painter, l_sns_hi, r_shi, gap_c2, col_shi);
                draw_lead_channel(&painter, l_sns_lo, r_slo, gap_c2, col_slo);
                draw_lead_channel(&painter, l_guard, r_grd, gap_c3, col_grd);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_shi, col_slo, col_dim, true,
                    false,
                );
            }
            WiringGroup::Meter3458AAcScal | WiringGroup::MeterDatron1281ExternalSource => {
                let (r_hi, r_lo, _, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
            }
            WiringGroup::MeterDatron1281ZeroShort { .. } => {
                let (r_hi, r_lo, _, r_shi, r_slo, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_grd, col_grd, col_dim, col_grd, col_grd, col_dim,
                    true, false,
                );
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_grd);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_grd);
                draw_lead_channel(&painter, l_sns_hi, r_shi, gap_c2, col_grd);
                draw_lead_channel(&painter, l_sns_lo, r_slo, gap_c2, col_grd);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_grd, col_grd, col_dim, col_grd, col_grd, col_dim,
                    true, false,
                );
            }
            WiringGroup::MeterDatron1281Artifact10V => {
                let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                    false,
                );
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_lead_channel(&painter, l_guard, r_grd, gap_c3, col_grd);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                    false,
                );
            }
            WiringGroup::MeterDatron1281ArtifactOhms => {
                let (r_hi, r_lo, r_grd, r_shi, r_slo, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_shi, col_slo, col_dim, true,
                    false,
                );
                draw_lead_channel(&painter, l_out_hi, r_hi, gap_c1, col_hi);
                draw_lead_channel(&painter, l_out_lo, r_lo, gap_c1, col_lo);
                draw_lead_channel(&painter, l_sns_hi, r_shi, gap_c2, col_shi);
                draw_lead_channel(&painter, l_sns_lo, r_slo, gap_c2, col_slo);
                draw_lead_channel(&painter, l_guard, r_grd, gap_c3, col_grd);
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
            WiringGroup::Meter3458AZeroShort { .. }
            | WiringGroup::MeterDatron1281ZeroShort { .. } => {
                draw_binding_post(&painter, l_out_hi, col_grd, "CU HI", true);
                draw_binding_post(&painter, l_out_lo, col_grd, "CU LO", true);
                draw_binding_post(&painter, l_sns_hi, col_grd, "CU S-HI", true);
                draw_binding_post(&painter, l_sns_lo, col_grd, "CU S-LO", true);
            }
            WiringGroup::Meter3458AArtifact10V | WiringGroup::MeterDatron1281Artifact10V => {
                draw_binding_post(&painter, l_out_hi, col_hi, "+10 V HI", true);
                draw_binding_post(&painter, l_out_lo, col_lo, "10 V LO", true);
                draw_binding_post_below(&painter, l_guard, col_grd, "GUARD");
            }
            WiringGroup::Meter3458AArtifact10k | WiringGroup::MeterDatron1281ArtifactOhms => {
                draw_binding_post(&painter, l_out_hi, col_hi, "I+ HI", true);
                draw_binding_post(&painter, l_out_lo, col_lo, "I- LO", true);
                draw_binding_post(&painter, l_sns_hi, col_shi, "V+ S-HI", true);
                draw_binding_post(&painter, l_sns_lo, col_slo, "V- S-LO", true);
                draw_binding_post_below(&painter, l_guard, col_grd, "CASE");
            }
            WiringGroup::Meter3458AAcScal => {
                draw_binding_post(&painter, l_out_hi, col_hi, "50Ω HI", true);
                draw_binding_post(&painter, l_out_lo, col_lo, "50Ω LO", true);
            }
            WiringGroup::MeterDatron1281ExternalSource => {
                draw_binding_post(&painter, l_out_hi, col_hi, "STD HI", true);
                draw_binding_post(&painter, l_out_lo, col_lo, "STD LO", true);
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

/// Authentic Datron / Wavetek 4708 & 4808 lead setup variants drawn with the 2×3 front terminal block
/// (`I+, I-, Guard` upper row; `Hi, Lo, ⏚` lower row; plus Option 70 Wideband 50 Ω Type-N).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum DatronDiagramSetup {
    /// `RS1`: 4-Wire Kelvin DCV (`1 V..200 V`) & ACV (`1 V..20 V`, `R5..R6`, `S1=`).
    Rs1Kelvin4W,
    /// `RS1-2W`: Low-Voltage DCV/ACV (`<= 100 mV`, `R1..R4`) & 2-Wire Resistance (`10 Ω..100 MΩ`, `S0=`).
    Rs1TwoWire,
    /// `RS1-4W`: 4-Wire Cardinal Resistance (`0 Ω` & `10 Ω..100 MΩ`, `F4`, `S1=`).
    Rs1Ohm4W,
    /// `RS2`: High-Voltage `100 V..1000 V` DCV & ACV (`R7..R8`, `S0=`, Two-Step `O1=`; `I+` & `I-` OPEN!).
    Rs2HighVoltage { use_5790a: bool },
    /// `RS3`: Direct Current (`100 µA..1 A`, `F2`/`F3`, `S0=`: `I+ -> AMPS`, `I- -> INPUT LO`) or Shunt / A40B / 4600 (`I+ / I-`).
    Rs3Current { shunt_ohms: Option<f64> },
}

fn infer_datron_diagram_setup(
    group: WiringGroup,
    title: &str,
    instructions: &str,
) -> DatronDiagramSetup {
    let t_up = title.to_ascii_uppercase();
    let i_up = instructions.to_ascii_uppercase();
    match group {
        WiringGroup::DmmCurrentLeads {
            external_shunt_ohms,
        } => DatronDiagramSetup::Rs3Current {
            shunt_ohms: external_shunt_ohms,
        },
        WiringGroup::Extended5790AAcv { .. } => {
            DatronDiagramSetup::Rs2HighVoltage { use_5790a: true }
        }
        WiringGroup::DmmHighVoltage2WireLeads => DatronDiagramSetup::Rs2HighVoltage {
            use_5790a: i_up.contains("5790A")
                && !t_up.contains("DCV")
                && !t_up.contains("DC ")
                && !i_up.contains("DCV")
                && !i_up.contains("DC VOLTAGE"),
        },
        WiringGroup::DmmVoltageLeads => DatronDiagramSetup::Rs1TwoWire,
        WiringGroup::DmmResistance4WLeads => DatronDiagramSetup::Rs1Ohm4W,
        WiringGroup::DmmHighResistance2WGuarded => DatronDiagramSetup::Rs1TwoWire,
        _ => {
            if t_up.contains("RS3") || t_up.contains("CURRENT") {
                DatronDiagramSetup::Rs3Current {
                    shunt_ohms: (i_up.contains("SHUNT")
                        || i_up.contains("A40B")
                        || i_up.contains("4600"))
                    .then_some(0.1),
                }
            } else if t_up.contains("RS2")
                || t_up.contains("HIGH VOLTAGE")
                || t_up.contains("1000 V")
                || i_up.contains("RS2")
            {
                DatronDiagramSetup::Rs2HighVoltage {
                    use_5790a: i_up.contains("5790A")
                        && !t_up.contains("DCV")
                        && !t_up.contains("DC ")
                        && !i_up.contains("DCV")
                        && !i_up.contains("DC VOLTAGE"),
                }
            } else if (t_up.contains("4-WIRE") || t_up.contains("4W"))
                && (t_up.contains("RES") || t_up.contains("OHM") || i_up.contains("F4"))
            {
                DatronDiagramSetup::Rs1Ohm4W
            } else if t_up.contains("2-WIRE")
                || t_up.contains("2W")
                || t_up.contains("100 MV")
                || (i_up.contains("S0=") && !i_up.contains("S1="))
            {
                DatronDiagramSetup::Rs1TwoWire
            } else {
                DatronDiagramSetup::Rs1Kelvin4W
            }
        }
    }
}

pub(crate) fn draw_datron_wiring_diagram(
    ui: &mut egui::Ui,
    setup: DatronDiagramSetup,
    primary_dmm: pandora_core::PrimaryReferenceDmm,
) {
    let desired = egui::vec2(ui.available_width().max(760.0), 286.0);
    let (rect, _resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let caption_font = FontId::monospace((12.0 * (rect.width() - 564.0) / 236.0).clamp(9.5, 11.8));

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
        Pos2::new(rect.left() + 282.0, rect.bottom() - 12.0),
    );
    let right_box = Rect::from_min_max(
        Pos2::new(rect.right() - 286.0, rect.top() + 12.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 12.0),
    );

    let use_5790a_right = matches!(
        setup,
        DatronDiagramSetup::Rs2HighVoltage { use_5790a: true }
    );
    let right_title_owned = if use_5790a_right {
        "FLUKE 5790A AC STANDARD".to_string()
    } else {
        primary_dmm.label().to_ascii_uppercase()
    };
    let right_title = right_title_owned.as_str();

    for (b, title) in [
        (left_box, "DATRON 4808 / 4708 OUTPUT"),
        (right_box, right_title),
    ] {
        painter.rect_filled(b, CornerRadius::same(6), box_bg);
        painter.rect_stroke(
            b,
            CornerRadius::same(6),
            Stroke::new(1.2_f32, box_border),
            StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(b.center().x, b.top() + 17.0),
            Align2::CENTER_CENTER,
            title,
            FontId::proportional(13.0),
            Color32::from_rgb(226, 232, 240),
        );
    }

    // Authentic Datron 2×3 front terminal block:
    // Upper row: I+ | I- | Guard
    // Lower row: Hi | Lo | ⏚ (Chassis Earth)
    let cx0 = left_box.left() + 56.0;
    let cx1 = left_box.left() + 144.0;
    let cx2 = left_box.left() + 232.0;
    let y_upper = left_box.top() + 92.0;
    let y_lower = left_box.top() + 162.0;

    let d_ip = Pos2::new(cx0, y_upper);
    let d_im = Pos2::new(cx1, y_upper);
    let d_guard = Pos2::new(cx2, y_upper);
    let d_hi = Pos2::new(cx0, y_lower);
    let d_lo = Pos2::new(cx1, y_lower);
    let d_earth = Pos2::new(cx2, y_lower);
    let d_wb_n = Pos2::new(left_box.left() + 44.0, left_box.bottom() - 22.0);

    // Subtle recessed bezel around the 2×3 terminal block
    let blk_rect = Rect::from_min_max(
        Pos2::new(left_box.left() + 20.0, y_upper - 24.0),
        Pos2::new(left_box.right() - 16.0, y_lower + 32.0),
    );
    painter.rect_stroke(
        blk_rect,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, Color32::from_rgb(56, 66, 82)),
        StrokeKind::Inside,
    );

    let col_hi = Color32::from_rgb(239, 68, 68);
    let col_lo = Color32::from_rgb(148, 163, 184);
    let col_shi = Color32::from_rgb(245, 158, 11);
    let col_slo = Color32::from_rgb(56, 189, 248);
    let col_grd = Color32::from_rgb(16, 185, 129);
    let col_aux = Color32::from_rgb(168, 85, 247);
    let col_dim = Color32::from_rgb(71, 85, 105);

    let gap_w = right_box.left() - left_box.right();
    let ch1 = left_box.right() + gap_w * 0.22;
    let ch2 = left_box.right() + gap_w * 0.38;
    let ch3 = left_box.right() + gap_w * 0.54;
    let ch4 = left_box.right() + gap_w * 0.70;
    let ch5 = left_box.right() + gap_w * 0.84;

    // Helper: route from an upper-row Datron post cleanly above `y_upper` into vertical channel `ch_x`
    let route_upper = |from: Pos2, rise: f32, ch_x: f32, to: Pos2, col: Color32| {
        let lane_y = y_upper - rise;
        draw_schematic_lead(
            &painter,
            &[
                from,
                Pos2::new(from.x, lane_y),
                Pos2::new(ch_x, lane_y),
                Pos2::new(ch_x, to.y),
                to,
            ],
            9.0,
            col,
        );
    };
    // Helper: route from a lower-row Datron post cleanly below `y_lower` into vertical channel `ch_x`
    let route_lower = |from: Pos2, drop: f32, ch_x: f32, to: Pos2, col: Color32| {
        let lane_y = y_lower + drop;
        draw_schematic_lead(
            &painter,
            &[
                from,
                Pos2::new(from.x, lane_y),
                Pos2::new(ch_x, lane_y),
                Pos2::new(ch_x, to.y),
                to,
            ],
            9.0,
            col,
        );
    };

    let mut act_ip = false;
    let mut act_im = false;
    let mut act_guard = false;
    let mut act_hi = false;
    let act_lo;
    let mut act_earth = false;

    let badge_txt: &str = match setup {
        DatronDiagramSetup::Rs1Kelvin4W => {
            act_hi = true;
            act_lo = true;
            act_ip = true;
            act_im = true;
            act_guard = true;
            let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                false,
            );
            route_upper(d_ip, 38.0, ch1, r_hi, col_shi);
            route_upper(d_im, 26.0, ch2, r_lo, col_slo);
            draw_lead_channel(&painter, d_guard, r_grd, ch3, col_grd);
            route_lower(d_hi, 34.0, ch4, r_hi, col_hi);
            route_lower(d_lo, 46.0, ch5, r_lo, col_lo);
            draw_dmm_3458a_posts(
                &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                false,
            );
            painter.text(
                Pos2::new(rect.center().x, rect.bottom() - 20.0),
                Align2::CENTER_CENTER,
                "S1= G1= • Hi/I+ -> IN HI • Lo/I- -> IN LO",
                caption_font,
                col_grd,
            );
            "RS1 • 4-WIRE KELVIN (S1=)"
        }
        DatronDiagramSetup::Rs1TwoWire => {
            act_hi = true;
            act_lo = true;
            act_guard = true;
            let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                false,
            );
            route_lower(d_hi, 34.0, ch2, r_hi, col_hi);
            draw_lead_channel(&painter, d_guard, r_grd, ch3, col_grd);
            route_lower(d_lo, 46.0, ch4, r_lo, col_lo);
            draw_dmm_3458a_posts(
                &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                false,
            );
            painter.text(
                Pos2::new(rect.center().x, rect.bottom() - 20.0),
                Align2::CENTER_CENTER,
                "S0= LOCAL 2W • I+ & I- OPEN",
                caption_font,
                col_slo,
            );
            "RS1-2W • <=100mV & 2W OHM (S0=)"
        }
        DatronDiagramSetup::Rs1Ohm4W => {
            act_hi = true;
            act_lo = true;
            act_ip = true;
            act_im = true;
            act_guard = true;
            let (r_hi, r_lo, r_grd, r_shi, r_slo, _) = draw_dmm_3458a_posts(
                &painter, right_box, col_hi, col_lo, col_grd, col_shi, col_slo, col_dim, true,
                false,
            );
            route_upper(d_ip, 38.0, ch1, r_shi, col_shi);
            route_upper(d_im, 26.0, ch2, r_slo, col_slo);
            draw_lead_channel(&painter, d_guard, r_grd, ch3, col_grd);
            route_lower(d_hi, 34.0, ch4, r_hi, col_hi);
            route_lower(d_lo, 46.0, ch5, r_lo, col_lo);
            draw_dmm_3458a_posts(
                &painter, right_box, col_hi, col_lo, col_grd, col_shi, col_slo, col_dim, true,
                false,
            );
            painter.text(
                Pos2::new(rect.center().x, rect.bottom() - 20.0),
                Align2::CENTER_CENTER,
                "F4 S1= • 0 Ω & 10 Ω..100 MΩ",
                caption_font,
                col_shi,
            );
            "RS1-4W • 4W CARDINAL OHMS (S1=)"
        }
        DatronDiagramSetup::Rs2HighVoltage { use_5790a } => {
            act_hi = true;
            act_lo = true;
            if use_5790a {
                act_earth = true;
                let rx = right_box.left() + 26.0;
                let p_inp1_hi = Pos2::new(rx, right_box.top() + 62.0);
                let p_inp1_lo = Pos2::new(rx, right_box.top() + 96.0);
                let p_inp2_hi = Pos2::new(rx, right_box.top() + 136.0);
                let p_inp2_lo = Pos2::new(rx, right_box.top() + 170.0);
                let p_grd = Pos2::new(right_box.left() + 168.0, right_box.top() + 196.0);

                route_lower(d_hi, 34.0, ch2, p_inp2_hi, col_hi);
                route_lower(d_lo, 46.0, ch3, p_inp2_lo, col_lo);
                draw_lead_channel(&painter, d_earth, p_grd, ch5, col_grd);

                draw_binding_post(&painter, p_inp1_hi, col_dim, "INPUT 1 HI (N)", false);
                draw_binding_post(&painter, p_inp1_lo, col_dim, "INPUT 1 SHELL", false);
                draw_binding_post(&painter, p_inp2_hi, col_hi, "INPUT 2 HI", false);
                draw_binding_post(&painter, p_inp2_lo, col_lo, "INPUT 2 LO", false);
                draw_binding_post(&painter, p_grd, col_grd, "GUARD", false);

                let sw_rect = Rect::from_min_max(
                    Pos2::new(right_box.left() + 10.0, right_box.bottom() - 32.0),
                    Pos2::new(right_box.right() - 10.0, right_box.bottom() - 8.0),
                );
                painter.rect_filled(
                    sw_rect,
                    CornerRadius::same(4),
                    Color32::from_rgb(68, 20, 24),
                );
                painter.text(
                    sw_rect.center(),
                    Align2::CENTER_CENTER,
                    "5790A INPUT 2 • EXT GUARD ON",
                    FontId::monospace(11.5),
                    Color32::from_rgb(254, 202, 202),
                );
            } else {
                act_guard = true;
                let (r_hi, r_lo, r_grd, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                    false,
                );
                route_lower(d_hi, 34.0, ch2, r_hi, col_hi);
                draw_lead_channel(&painter, d_guard, r_grd, ch3, col_grd);
                route_lower(d_lo, 46.0, ch4, r_lo, col_lo);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_grd, col_dim, col_dim, col_dim, false,
                    false,
                );
            }

            // Explicit HV hazard callout: full lethal voltage present on I+, I-, Hi, Lo!
            let warn_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.top() + 56.0),
                egui::vec2((gap_w - 16.0).max(150.0), 34.0),
            );
            painter.rect_filled(
                warn_rect,
                CornerRadius::same(5),
                Color32::from_rgb(82, 18, 24),
            );
            painter.rect_stroke(
                warn_rect,
                CornerRadius::same(5),
                Stroke::new(1.2_f32, col_hi),
                StrokeKind::Inside,
            );
            painter.text(
                warn_rect.center(),
                Align2::CENTER_CENTER,
                "⚡ I+ & I- OPEN!\nLETHAL HV ON I+,I-,Hi,Lo",
                FontId::monospace(10.2),
                Color32::from_rgb(254, 226, 226),
            );
            painter.text(
                Pos2::new(rect.center().x, rect.bottom() - 20.0),
                Align2::CENTER_CENTER,
                "S0= • 3s D0 DELAY -> O1=",
                caption_font,
                col_hi,
            );
            "RS2 • HV 100..1000 V (S0=)"
        }
        DatronDiagramSetup::Rs3Current { shunt_ohms } => {
            act_ip = true;
            act_im = true;
            act_lo = false;
            if let Some(ohms) = shunt_ohms {
                let mid = rect.center();
                let shunt_rect =
                    Rect::from_center_size(mid + egui::vec2(0.0, 12.0), egui::vec2(118.0, 102.0));
                let s_ip = Pos2::new(shunt_rect.left() + 10.0, shunt_rect.top() + 52.0);
                let s_im = Pos2::new(shunt_rect.left() + 10.0, shunt_rect.top() + 84.0);
                let s_vp = Pos2::new(shunt_rect.right() - 10.0, shunt_rect.top() + 52.0);
                let s_vm = Pos2::new(shunt_rect.right() - 10.0, shunt_rect.top() + 84.0);
                let ch_l1 = left_box.right() + (shunt_rect.left() - left_box.right()) * 0.42;
                let ch_l2 = left_box.right() + (shunt_rect.left() - left_box.right()) * 0.72;
                let ch_r1 = shunt_rect.right() + (right_box.left() - shunt_rect.right()) * 0.36;
                let ch_r2 = shunt_rect.right() + (right_box.left() - shunt_rect.right()) * 0.68;

                let (r_hi, r_lo, _, _, _, _) = draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
                route_upper(d_ip, 36.0, ch_l1, s_ip, col_aux);
                route_upper(d_im, 24.0, ch_l2, s_im, col_lo);
                draw_lead_channel(&painter, s_vp, r_hi, ch_r1, col_hi);
                draw_lead_channel(&painter, s_vm, r_lo, ch_r2, col_lo);

                painter.rect_filled(
                    shunt_rect,
                    CornerRadius::same(6),
                    Color32::from_rgb(30, 41, 59),
                );
                painter.rect_stroke(
                    shunt_rect,
                    CornerRadius::same(6),
                    Stroke::new(1.2_f32, col_aux),
                    StrokeKind::Inside,
                );
                painter.text(
                    Pos2::new(shunt_rect.center().x, shunt_rect.top() + 14.0),
                    Align2::CENTER_CENTER,
                    "A40B / 4600 SHUNT",
                    FontId::monospace(10.8),
                    col_aux,
                );
                painter.text(
                    Pos2::new(shunt_rect.center().x, shunt_rect.top() + 28.0),
                    Align2::CENTER_CENTER,
                    format!("{ohms} Ω 4W"),
                    FontId::monospace(11.0),
                    Color32::from_rgb(226, 232, 240),
                );
                draw_binding_post(&painter, s_ip, col_aux, "I+", false);
                draw_binding_post(&painter, s_im, col_lo, "I-", false);
                draw_binding_post(&painter, s_vp, col_hi, "V+", true);
                draw_binding_post(&painter, s_vm, col_lo, "V-", true);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_hi, col_lo, col_dim, col_dim, col_dim, col_dim, false,
                    false,
                );
                "RS3 • SHUNT / A40B / 4600"
            } else {
                let (_, r_lo, _, _, _, r_amps) = draw_dmm_3458a_posts(
                    &painter, right_box, col_dim, col_lo, col_dim, col_dim, col_dim, col_aux,
                    false, false,
                );
                route_upper(d_ip, 36.0, ch2, r_amps, col_aux);
                route_upper(d_im, 24.0, ch4, r_lo, col_lo);
                draw_dmm_3458a_posts(
                    &painter, right_box, col_dim, col_lo, col_dim, col_dim, col_dim, col_aux,
                    false, false,
                );
                painter.text(
                    Pos2::new(rect.center().x, rect.bottom() - 20.0),
                    Align2::CENTER_CENTER,
                    "F2/F3 S0= • I+ -> AMPS • I- -> LO",
                    caption_font,
                    col_aux,
                );
                "RS3 • DIRECT CURRENT (I+ / I-)"
            }
        }
    };

    // Center top callout badge
    let badge_rect = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.top() + 24.0),
        egui::vec2(212.0, 23.0),
    );
    painter.rect_filled(
        badge_rect,
        CornerRadius::same(4),
        Color32::from_rgb(24, 43, 66),
    );
    painter.text(
        badge_rect.center(),
        Align2::CENTER_CENTER,
        badge_txt,
        FontId::proportional(12.0),
        Color32::from_rgb(125, 211, 252),
    );

    // Draw the 6 Datron 2×3 binding posts on top of wire start segments
    let post_col_ip = if matches!(setup, DatronDiagramSetup::Rs3Current { .. }) && act_ip {
        col_aux
    } else if act_ip {
        col_shi
    } else {
        col_dim
    };
    draw_binding_post_below(&painter, d_ip, post_col_ip, "I+");
    draw_binding_post_below(&painter, d_im, if act_im { col_slo } else { col_dim }, "I-");
    draw_binding_post_below(
        &painter,
        d_guard,
        if act_guard { col_grd } else { col_dim },
        "Guard",
    );
    draw_binding_post_below(&painter, d_hi, if act_hi { col_hi } else { col_dim }, "Hi");
    draw_binding_post_below(&painter, d_lo, if act_lo { col_lo } else { col_dim }, "Lo");
    draw_binding_post_below(
        &painter,
        d_earth,
        if act_earth { col_grd } else { col_dim },
        "⏚",
    );

    // Option 70 Wideband 50 Ω Type-N indicator + Datron terminal block legend
    painter.circle_stroke(d_wb_n, 5.5, Stroke::new(1.2_f32, col_dim));
    painter.circle_filled(d_wb_n, 2.0, col_dim);
    painter.text(
        Pos2::new(d_wb_n.x + 10.0, d_wb_n.y),
        Align2::LEFT_CENTER,
        "OPT 70 WB (50 Ω N)",
        FontId::monospace(10.8),
        Color32::from_rgb(120, 134, 155),
    );
}

/// Embedded offline instrument reference page of `Help & Wiring` (no I/O of any kind).
fn show_instrument_reference_page(app: &mut Cal5700App, ui: &mut egui::Ui, help_h: f32) {
    crate::panels::help_reference::draw(
        ui,
        &mut app.help_reference,
        app.flavor,
        (help_h - 200.0).max(160.0),
    );
    ui.add_space(10.0);
    if ui
        .add_sized([100.0, 36.0], egui::Button::new("Close"))
        .clicked()
    {
        app.wiring_guide_modal_open = false;
    }
}

/// Structured Datron 4708 / 4808 help & model reference inside `Help & Wiring`.
fn show_datron_lead_help(
    app: &mut Cal5700App,
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    pal: &Palette,
) {
    use pandora_core::datron_specs::DatronLeadSetup;
    use pandora_core::protocol::CalibratorFamily;

    let cur_tab = if app.wiring_guide_tab == REFERENCE_TAB {
        REFERENCE_TAB
    } else {
        app.wiring_guide_tab.min(4)
    };
    ui.horizontal_wrapped(|ui| {
        for (idx, lbl) in [
            (0usize, "1. Selected Model (4708 vs 4808)"),
            (1, "2. 2×3 Wiring Diagrams (RS1 / RS2 / RS3)"),
            (2, "3. R2D2 IEEE-488, BCD Digits & HV"),
            (3, "4. Sec. 7 Calibration & Sec. 8 Adjustment"),
            (4, "5. Options, Model 4600 & Self-Test"),
            (REFERENCE_TAB, REFERENCE_TAB_LABEL),
        ] {
            if ui.selectable_label(cur_tab == idx, lbl).clicked() {
                app.wiring_guide_tab = idx;
            }
        }
    });
    ui.add_space(8.0);

    if cur_tab == REFERENCE_TAB {
        let help_h = (ctx.screen_rect().height() - 56.0).max(200.0);
        show_instrument_reference_page(app, ui, help_h);
        return;
    }

    Frame::NONE
        .fill(pal.card_alt_bg)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            match cur_tab {
                0 => {
                    let is_4708 = app.config.calibrator_family == CalibratorFamily::Datron4708;
                    ui.label(
                        RichText::new(format!(
                            "Active Selection: {}",
                            app.config.calibrator_family.label()
                        ))
                        .strong()
                        .size(15.0)
                        .color(pal.good),
                    );
                    ui.add_space(4.0);
                    let lines: &[&str] = if is_4708 {
                        &[
                            "• MANUAL SOURCES: Datron 4708 User's Handbook (Section 5 IEEE-488, Section 6 Specifications, Section 7 Calibration / Verification, Section 8 Routine Adjustment) and Calibration & Servicing Handbook Parts 1-2.",
                            "• FIRMWARE IDENTITY (V3=): Known 4708 firmware strings report part 890077 (queried safely via V3= without ever sending SCPI *IDN?). Verify agreement between selected model and physical chassis before Section 8 NVM adjustment writes.",
                            "• RANGE COVERAGE: DCV 100 µV..1000 V (Opt 10), ACV 1 mV..1000 V (Opt 20), DCI/ACI 100 µA..1 A and Cardinal Resistance 10 Ω..100 MΩ (bundled together in physical Option 30 on the 4708).",
                            "• SENSE RULES (S0 vs S1): Local 2W sense (S0=) is required on R1..R4 (<= 100 mV), all current ranges (F2/F3), and ACV >= 100 V (R7..R8, plus 2W RS2 HV 100..1000 V with I+/I- open); Remote 4W sense (S1=) applies to F0 DCV 1 V..200 V (R5..R7), F1 ACV 1 V & 10 V (R5..R6), and F4 4W Resistance.",
                        ]
                    } else {
                        &[
                            "• MANUAL SOURCES: Wavetek 4800A/4805/4808 User's Handbook PN 850267 (347-page Issue 4.3 scan with Sections 6.3, 7 Calibration & 8 Routine Adjustment), 4808 Specifications Sheet, and 4808 Maintenance Handbook (Section 1.2 remote adjustment, Section 2.3 diagnostics).",
                            "• FIRMWARE IDENTITY (V3=): Known 4808 firmware strings report 890088 or 890198 (queried via V3=, never *IDN?). V3= does not report fitted hardware options; verify installed option checkboxes in '2. Calibration Settings'.",
                            "• BCD DIGIT LIMITS PER RANGE (M): F0 DCV allows 4.5d on 100 µV (R1), 5.5d on 1 mV (R2), 6.5d on 10 mV (R3), and 7.5d on 100 mV..1000 V (R4..R8, max 1020 V); F1 ACV, F2 DCI, and F3 ACI allow 6.5d; F4 Resistance uses cardinal A0/A1 only.",
                            "• SENSE RULES (S0 vs S1): On F1 ACV, S1= Remote 4W applies to 1 V & 10 V (R5..R6, <= 20 V), while S0= Local 2W is used on >= 100 V (R7..R8) and <= 100 mV (R2..R4). X0..X8 read active NVM constants/stamp without modifying NVM.",
                        ]
                    };
                    for line in lines {
                        ui.label(RichText::new(*line).size(13.2).color(pal.text_primary));
                        ui.add_space(5.0);
                    }
                }
                1 => {
                    let diag_id = egui::Id::new("datron_help_sub_diagram");
                    let mut sub_idx = ui
                        .ctx()
                        .data(|d| d.get_temp::<usize>(diag_id).unwrap_or(0));
                    ui.horizontal_wrapped(|ui| {
                        for (i, lbl) in [
                            (0usize, "1. RS1 4W DCV/ACV (S1=)"),
                            (1, "2. RS1-2W Low-V & 2W Ω (S0=)"),
                            (2, "3. RS1-4W Cardinal Ω (S1=)"),
                            (3, "4. RS2 HV 100..1000V (3458A)"),
                            (4, "5. RS2 HV / ACV (5790A)"),
                            (5, "6. RS3 Direct I+ / Lo"),
                            (6, "7. RS3 Shunt / A40B / 4600"),
                        ] {
                            if ui.selectable_value(&mut sub_idx, i, lbl).changed() {
                                ui.ctx().data_mut(|d| d.insert_temp(diag_id, sub_idx));
                            }
                        }
                    });
                    ui.add_space(6.0);
                    let (chosen_setup, summary_note) = match sub_idx {
                        1 => (
                            DatronDiagramSetup::Rs1TwoWire,
                            "RS1-2W (S0= Local 2-Wire): Connect Datron Hi -> 3458A INPUT HI and Datron Lo -> 3458A INPUT LO (leave I+ & I- open). Used for <= 100 mV DCV/ACV (R1..R4) and 2-Wire Resistance (10 Ω..100 MΩ).",
                        ),
                        2 => (
                            DatronDiagramSetup::Rs1Ohm4W,
                            "RS1-4W (F4, S1= Remote 4-Wire): Connect Datron Hi/Lo -> 3458A INPUT HI/LO, Datron I+/I- -> 3458A HI/LO SENSE, and Guard -> GUARD for 0 Ω and 10 Ω..100 MΩ cardinal resistance (true value recalled via V0=).",
                        ),
                        3 => (
                            DatronDiagramSetup::Rs2HighVoltage { use_5790a: false },
                            "RS2 High Voltage (100 V..1000 V DCV/ACV, R7..R8, S0=, Two-Step O1=): Connect HV-rated leads from Datron Hi -> 3458A INPUT HI and Lo -> INPUT LO. Leave Datron I+ & I- explicitly OPEN — full lethal voltage is present on I+, I-, Hi, and Lo!",
                        ),
                        4 => (
                            DatronDiagramSetup::Rs2HighVoltage { use_5790a: true },
                            "RS2 High-Voltage ACV -> Fluke 5790A (S0=, Two-Step O1=): Connect Datron Hi/Lo -> Fluke 5790A INPUT 2 HI/LO (or INPUT 1 up to 220 V), tie Datron ⏚ -> 5790A GUARD (EXT GUARD ON), and leave Datron I+ & I- OPEN.",
                        ),
                        5 => (
                            DatronDiagramSetup::Rs3Current { shunt_ohms: None },
                            "RS3 Direct Current (100 µA..1 A, F2/F3, S0=): Connect Datron upper-left I+ -> 3458A AMPS (1A) and Datron upper-middle I- -> 3458A INPUT LO (leave Hi and Lo open).",
                        ),
                        6 => (
                            DatronDiagramSetup::Rs3Current {
                                shunt_ohms: Some(app.shunt_ohms_val),
                            },
                            "RS3 External 4-Wire Shunt / Fluke A40B / Model 4600 (> 1 A or 5790A ACI): Route Datron I+ -> Shunt I+ and Datron I- -> Shunt I-, and sense V+/V- across 3458A INPUT HI/LO (or 5790A SHUNT input).",
                        ),
                        _ => (
                            DatronDiagramSetup::Rs1Kelvin4W,
                            "RS1 4-Wire Kelvin (S1= G1=): Connect Datron Hi & I+ -> 3458A INPUT HI, Datron Lo & I- -> 3458A INPUT LO (4-wire sense at meter terminals), and Guard -> GUARD. Used on F0 DCV 1 V..200 V (R5..R7) and F1 ACV 1 V & 10 V (R5..R6, <= 20 V).",
                        ),
                    };
                    draw_datron_wiring_diagram(ui, chosen_setup, app.config.primary_dmm);
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(summary_note)
                            .size(13.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.add_space(6.0);
                    for setup in [
                        DatronLeadSetup::Rs1KelvinSense,
                        DatronLeadSetup::Rs2HighVoltage,
                        DatronLeadSetup::Rs3CurrentTerminals,
                    ] {
                        ui.label(
                            RichText::new(setup.operator_prompt())
                                .size(12.6)
                                .color(pal.text_secondary),
                        );
                        ui.add_space(3.0);
                    }
                }
                2 => {
                    for line in [
                        "• NEVER SEND SCPI (*IDN?, *RST, *CLS, *OPC?): Any unrecognized character sets STB bit 7 (0x80), sounds the warning tone, and causes the entire command string to be ignored.",
                        "• FIXED EXECUTION ORDER: Regardless of token order in a string, the instrument executes K -> L -> Q -> W -> I -> O0 -> G -> D -> F -> R -> M -> A -> S -> H -> T -> O1 -> C -> P -> U -> V -> X.",
                        "• BCD DIGIT LIMITS ON M±<val>: Excess fractional digits raise Error 5 / STB 0x80. F0 DCV: 4.5d (R1 100 µV), 5.5d (R2 1 mV), 6.5d (R3 10 mV), 7.5d (R4..R8 100 mV..1000 V); F1 ACV / F2 DCI / F3 ACI: 6.5d; F4 Ohms: cardinal A0/A1 only.",
                        "• SENSE ON F1 ACV: S1= (Remote 4W) is valid on 1 V & 10 V (R5..R6, <= 20 V); S0= (Local 2W) is used on >= 100 V (R7..R8) and <= 100 mV (R2..R4).",
                        "• TWO-STEP HIGH VOLTAGE (> 110 V DC or > 75 V RMS AC): Program Function + Range + Value in standby first (e.g. O0F0R8M+1000.000=), wait the 3 s D0 safety delay, then send O1= separately.",
                    ] {
                        ui.label(RichText::new(line).size(13.2).color(pal.text_primary));
                        ui.add_space(5.0);
                    }
                }
                3 => {
                    for line in [
                        "• BIPM / GUM TERMINOLOGY: Calibration (Handbook Section 7, W0=) is read-only metrological verification against a traceable standard with zero NVM writes. Adjustment (Handbook Section 8, W1=) writes updated correction constants into non-volatile CAL RAM.",
                        "• ROUTINE ADJUSTMENT (C1 / C2 / C3 PRESELECTORS + C0 EXECUTION): With the rear RUN / CALIBRATION ENABLE keyswitch in ENABLE and W1= active, C3 (±0 / Pre-adjust), C2 (STD master reference), and C1 (SET non-nominal M<measured>) act as preselectors followed by C0= (CAL trigger) to compute and commit the NVM constant.",
                        "• MANDATORY 4W-BEFORE-2W RESISTANCE ADJUSTMENT (F4): 4-Wire Kelvin Resistance (S1=, 0 Ω & 10 Ω..100 MΩ R2..R9) MUST be adjusted before 2-Wire lead-compensation Resistance / Zero (S0=), because 2W compensation references the stored 4W cardinal constants.",
                        "• INTERVAL QUERIES: P0..P2 and U0..U5 report 24 h, 90 d, and 1 yr tolerances/limits; cardinal resistance true values are recalled directly via V0=.",
                    ] {
                        ui.label(RichText::new(line).size(13.2).color(pal.text_primary));
                        ui.add_space(5.0);
                    }
                }
                _ => {
                    for line in [
                        "• 4808 OPTIONS: Opt 10 (DCV <= 200 V), Opt 20 (ACV <= 200 V), Opt 30 (extends installed V options to 1000 V), Opt 40 (DCI/ACI <= 2 A), Opt 50 (Cardinal Ohms 10 Ω..100 MΩ), Opt 60 (Model 4600 10 A transconductance, depends on Opt 40), Opt 70 (10 Hz..30 MHz Wideband 50 Ω Type-N, depends on Opt 20).",
                        "• 4708 OPTIONS: Opt 10 (DCV 100 µV..1000 V), Opt 20 (ACV 1 mV..1000 V), physical Opt 30 (DCI/ACI 100 µA..1 A + Resistance 10 Ω..100 MΩ).",
                        "• STAGE 1 SELF-TEST INHIBITED IN REM (§2.3): Per Maintenance Handbook §2.3, the front-panel Stage 1 Watchdog / HV Trip / Cal-RAM Self-Test (TEST key -> SAFEtY -> Reset -> PASS) is hardware-inhibited while IEEE-488 REM is asserted. Use '8. Service & Backups -> Release to Local' (GTL) first.",
                    ] {
                        ui.label(RichText::new(line).size(13.2).color(pal.text_primary));
                        ui.add_space(5.0);
                    }
                }
            }
        });

    ui.add_space(12.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_sized(
                [235.0, 36.0],
                egui::Button::new("Open Printable View in Browser ↗"),
            )
            .clicked()
        {
            app.open_printable_help_in_browser(ctx, "#models");
        }
        if ui
            .add_sized([100.0, 36.0], egui::Button::new("Close"))
            .clicked()
        {
            app.wiring_guide_modal_open = false;
        }
    });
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
                AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, "INTEGRATED HELP MANUAL", Color32::WHITE, pal.accent);
                        let dmm_lbl = app.config.primary_dmm.label().to_ascii_uppercase();
                        let badge_lbl = if app.is_datron_active() {
                            format!("DATRON 4708 / 4808 <-> {dmm_lbl}")
                        } else {
                            format!("FLUKE 5700 / 5720 / 5730A <-> {dmm_lbl}")
                        };
                        draw_pill(ui, &badge_lbl, Color32::WHITE, pal.good);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Close (Esc)").clicked() {
                                app.wiring_guide_modal_open = false;
                            }
                        });
                    });
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new(if app.is_datron_active() {
                            "Datron Lead Setups & Calibration Steps"
                        } else {
                            "Bench Wiring Diagrams, Terminal Limits & Calibration Setups"
                        })
                        .strong()
                        .size(18.0),
                    );
                    ui.add_space(6.0);

                    if app.is_datron_active() {
                        show_datron_lead_help(app, ctx, ui, pal);
                        return;
                    }

                    ui.horizontal_wrapped(|ui| {
                        for (idx, lbl) in [
                            (0usize, "Overview"),
                            (12, "Model & Standards"),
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
                        ui.selectable_value(
                            &mut app.wiring_guide_tab,
                            REFERENCE_TAB,
                            REFERENCE_TAB_LABEL,
                        );
                    });
                    ui.add_space(8.0);

                    if app.wiring_guide_tab == REFERENCE_TAB {
                        show_instrument_reference_page(app, ui, help_h);
                        return;
                    }

                    if app.wiring_guide_tab == 12 {
                        use pandora_core::protocol::CalibratorFamily;
                        Frame::NONE
                            .fill(pal.card_alt_bg)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(14, 12))
                            .show(ui, |ui| {
                                ui.set_width(help_w - 30.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Selected Calibrator Profile: {}",
                                        app.config.calibrator_family.label()
                                    ))
                                    .strong()
                                    .size(15.0)
                                    .color(pal.good),
                                );
                                ui.add_space(4.0);
                                let model_notes: &[&str] = match app.config.calibrator_family {
                                    CalibratorFamily::Fluke5700A => &[
                                        "• SERIES I vs SERIES II MANUALS: Series II units follow Operators Manual PN 601622, Remote Guide PN 601655, and Service Manual PN 601630 Rev. 2 Ch. 3. Original Series I hardware uses Service Manual PN 791996 Rev. 9 Ch. 3.",
                                        "• ARTIFACT CALIBRATION (TABLE 3-1): Uses 10 V (<= 1.5 ppm), 1 Ohm (<= 10 ppm), and 10 kOhm (<= 4 ppm) standards (CAL_ZERO -> CAL_REF -> CAL_ADJ -> CAL_RPT? CHECK -> CAL_STORE). CAL_STORE swaps the A/B EEPROM bank and resets TW1..TW60 to 1.0.",
                                        "• ZERO & SENSE RULES: RANGELCK zero checks run across all 6 DCV and 5 DCI ranges plus 2W/4W resistance shorts. EXTSENSE OFF disconnects sense internally on DCV > 200 V and is mandatory before 100 MOhm (fault 835).",
                                    ],
                                    CalibratorFamily::Fluke5700Aep => &[
                                        "• 5700A/EP UPGRADE PROFILE: Applies 5720A specification tiers per the Fluke 5700A/EP Upgrade Data Sheet and Extended Specifications PN 1268275 using the same 10 V, 1 Ohm, and 10 kOhm artifact chain.",
                                        "• POSITIVE UPGRADE EVIDENCE: Because 5700A and 5700A/EP share chassis/serial lineage, confirm physical EP upgrade documentation and calibration records before grading against 5720A/EP limits.",
                                        "• BANK & RANGE TRIM ORDER: Run Artifact Adjustment (CAL_STORE) before closed-loop Range Adjustment (CAL_RNG STORE), and capture an explicit Vault backup in '5. Service & Backups' first.",
                                    ],
                                    CalibratorFamily::Fluke5730A => &[
                                        "• 5730A MANUALS & EMULATION: Follows 5730A Operators Manual Ch. 5-7 (Table 6-5) and 5730A Service Manual + Wideband supplement. Verify legacy 5700A/5720A *IDN? emulation is accounted for before applying limits.",
                                        "• ELECTRONIC CALIBRATION SECURITY (CAL_SECURE): Persistent calibration operations query CAL_SECURE?, unlock via CAL_SECURE OFF, <passcode> using the unit passcode entered in '2. Calibrate & Verify', verify CAL_SECURE? = 0, and relock via CAL_SECURE ON.",
                                        "• 5725A & 5790A/5790B STANDARDS: Routes 5725A current via CUR_POST IB5725 (verified via CUR_POST?). Supports HP 3458A (Std/Opt 002/HFL) and Fluke 5790A transfer workflows (5790B requires separate profile validation).",
                                    ],
                                    _ => &[
                                        "• 5720A SERIES II MANUALS: Follows Operators Manual PN 601622 Ch. 5, Remote Guide PN 601655, Service Manual PN 601630 Rev. 2 Ch. 3 model-specific 5720A tables, and Extended Specifications PN 1268275.",
                                        "• HARDWARE STATUS & FAULT FIFO: ISR? bit 0 = OPER, bit 1 = EXTGUARD, bit 2 = EXTSENSE, bit 12 (0x1000) = SETTLED; FAULT? drains the 16-slot FIFO (700 on overflow); rear switch in NORMAL raises fault 845 on store.",
                                        "• SAFE IDLE & RANGELCK ZEROS: Every run includes RANGELCK ON zero verification on DCV/DCI ranges plus 2W/4W resistance shorts, and resets to OUT 0 V, 0 HZ; EXTSENSE OFF; EXTGUARD OFF; STBY at completion.",
                                    ],
                                };
                                for line in model_notes {
                                    ui.label(RichText::new(*line).size(13.0).color(pal.text_primary));
                                    ui.add_space(4.0);
                                }
                                ui.add_space(6.0);
                                ui.separator();
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Amplifiers, Transfer Standards & SunCAL Boundary")
                                        .strong()
                                        .size(14.2)
                                        .color(pal.accent_fg()),
                                );
                                ui.add_space(4.0);
                                for line in [
                                    "• FLUKE 5725A AMPLIFIER: Selects CUR_POST IB5725 and confirms CUR_POST? readback before energized current steps (5725A Instruction Manual Sec. 2, 3, 5).",
                                    "• FLUKE 5790A AC STANDARD: Locks RANGE 1000; EXTGUARD OFF immediately on connect, run completion, and local release to protect the thermal sensor; sends *IDN? and *OPT? as sole IAD queries; refreshes EXTGUARD OFF; EXTGUARD ON above 220 V; reads UNCERT? and AC frequency.",
                                    "• FLUKE 752A / 732B / 742A / A40B: Complete 752A bridge balance before 10:1 (100 V) and 100:1 (1000 V) DCV division; connect 732B +10V HI and 10V COM (LO) to 57xx OUTPUT HI/LO + V-GUARD (SENSE HI/LO open) and swap at OUTPUT HI/LO for -10 V; use 4W Kelvin + case guard on 742A; match A40B 4-wire shunt to current/frequency.",
                                    "• SANDIA SUNCAL (suncalf CLI): Exports YAML with explicit signed scientific exponents and separated Type A + u_ref Type B terms, and invokes the unmodified external 'suncalf' CLI (PDF with Pandoc+LaTeX, or portable HTML).",
                                ] {
                                    ui.label(RichText::new(line).size(12.8).color(pal.text_primary));
                                    ui.add_space(4.0);
                                }
                            });
                        ui.add_space(12.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_sized(
                                    [235.0, 36.0],
                                    egui::Button::new("Open Printable View in Browser ↗"),
                                )
                                .clicked()
                            {
                                app.open_printable_help_in_browser(ctx, "#models");
                            }
                            if ui
                                .add_sized([100.0, 36.0], egui::Button::new("Close"))
                                .clicked()
                            {
                                app.wiring_guide_modal_open = false;
                            }
                        });
                        return;
                    }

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
                                "1. HIGH-VOLTAGE ACV (> 200 V PEAK) & 2W HV LEADS: HP 3458A HI/LO SENSE and LO-to-GUARD are rated <= 200 V peak (350 V peak non-destructive), whereas INPUT HI/LO is rated 1000 V DC / 700 V RMS AC.",
                                "2. On DCV > 200 V, 57xx EXTSENSE OFF disconnects sense terminals internally; before ACV > 140 V RMS (> 200 V peak), unclip HI SENSE and LO SENSE at the 3458A.",
                                "3. Verify HV-rated leads on 57xx OUTPUT HI/LO -> 3458A INPUT HI/LO and set the 3458A GUARD switch to TO LO.",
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
                                "2. Route 57xx current output (AUX or 5725A + OUTPUT LO) through an external 4-wire shunt (e.g. Fluke A40B / Guildline 7320) via its I+ and I- current terminals.",
                                "3. Connect the shunt V+ and V- Kelvin sense terminals to 3458A Front INPUT HI/LO (unplug 3458A SENSE HI/LO).",
                            ],
                        ),
                        7 => (
                            WiringGroup::DmmPentahose5Wire,
                            &[
                                "1. 5-WIRE HARNESS: Connects OUT HI/LO -> INPUT HI/LO, SENSE HI/LO -> HI/LO SENSE, and AUX (I) -> AMPS (1A) simultaneously; GUARD unconnected, switch TO LO.",
                                "2. Runs DCV <= 1000 V (EXTSENSE OFF disconnects sense internally above 200 V DC), ACV <= 140 V RMS, OHM, and DCI/ACI <= 1.05 A continuously; pauses in STBY before > 140 V RMS AC.",
                                "3. Note: Unshielded 5-wire bundles exhibit higher settling/leakage on 10 MOhm..100 MOhm than the dedicated 2W Guarded High-Ohms setup.",
                            ],
                        ),
                        8 => (
                            WiringGroup::DmmHexahose6Wire,
                            &[
                                "1. 6-WIRE GUARDED HARNESS: Adds Wire 6 from 57xx V-GUARD (plus outer shield drain at MFC end) -> 3458A GUARD with 3458A GUARD switch OPEN.",
                                "2. Reduces common-mode pickup and surface leakage across DCV <= 1000 V, ACV <= 140 V RMS, resistance, and <= 1.05 A current ranges.",
                                "3. Automatically pauses in verified STBY before > 140 V RMS (> 200 V peak) AC steps so you can unplug 3458A HI/LO SENSE.",
                            ],
                        ),
                        9 => (
                            WiringGroup::Artifact10V {
                                reversed_polarity: false,
                            },
                            &[
                                "1. SERIES II OM FIG. 7-3 (OUTPUT + GUARD, SENSE OPEN): Leave 5700/5720A SENSE HI and SENSE LO OPEN (disconnected)!",
                                "2. Connect Fluke 732B/732C +10V HI -> 57xx OUTPUT HI, 10V COM (LO) -> 57xx OUTPUT LO, and 732B GUARD -> 57xx V-GUARD via tellurium-copper spade leads. For -10 V, swap the +10V and COM wires at the calibrator OUTPUT HI/LO binding posts.",
                                "3. Allow >= 2 minutes thermal EMF settling after handling binding posts (and again after swapping polarity for -10 V).",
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

                    draw_wiring_diagram(ui, preview_group, app.config.primary_dmm);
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
                            .min_size(egui::vec2(250.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                                "Opens a local copy of the self-contained printable guide; the web server is not used",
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
                            if ui.button("Close (Esc)").clicked() {
                                app.wiring_guide_modal_open = false;
                            }
                        });
                    });
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new("Pandora - 3458A Stability Lab: Multi-Meter ACAL, Tiers & Drift Reference")
                            .strong()
                            .size(18.0),
                    );
                    ui.add_space(6.0);

                    let cur_tab = if app.wiring_guide_tab == REFERENCE_TAB {
                        REFERENCE_TAB
                    } else {
                        app.wiring_guide_tab.min(5)
                    };
                    ui.horizontal_wrapped(|ui| {
                        for (idx, lbl) in [
                            (0usize, "1. Parallel Multi-Meter ACAL"),
                            (1, "2. Performance Metrics & LTZ Rescaling"),
                            (2, "3. Plot Zooming & Strata"),
                            (3, "4. Log Import & Templates"),
                            (4, "5. Web URL & OS Services"),
                            (5, "6. 3458A Tiers & HPL Protocol"),
                            (REFERENCE_TAB, REFERENCE_TAB_LABEL),
                        ] {
                            if ui.selectable_label(cur_tab == idx, lbl).clicked() {
                                app.wiring_guide_tab = idx;
                            }
                        }
                    });
                    ui.add_space(8.0);

                    if app.wiring_guide_tab == REFERENCE_TAB {
                        show_instrument_reference_page(app, ui, help_h);
                        return;
                    }

                    let lines: &[&str] = match app.wiring_guide_tab.min(5) {
                        0 => &[
                            "• PARALLEL ACAL BROADCAST: When monitoring multiple 3458As, 3458aStudy sends 'INBUF ON; ACAL DCV' (or 'ACAL ALL') to ALL enabled meters first, waits the configured ACAL duration once in parallel, polls IEEE-488 STB bit 4 (Ready), and only then reads ERRSTR?, TEMP?, and all CAL? constants.",
                            "• FULL 253-CONSTANT CAPTURE: Every cycle records all 253 internal constants (CAL? 1,1 through CAL? 253,1) unconditionally to timestamped and rolling history .dsv files alongside the primary stability CSV.",
                            "• I/O TIMEOUT & CLEAR ABORTS: Configure 'I/O Timeout (s)' (default 10 s) in 'Meters & Schedule'. If any VXI-11, Prologix, or VISA gateway stops responding, monitoring aborts cleanly and names the exact device, gateway, GPIB bus, and PAD.",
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
                            "• FORMAT TEMPLATES: Click 'Session & Data Import -> Save Example Import Template' (or in 'Meters & Schedule') to generate a ready-to-fill sample file in your CSV folder.",
                        ],
                        4 => &[
                            "• CLICKABLE WEB CONSOLE: By default the embedded Web UI listens on port 6380 with no PIN required. Click the URL pill in the top bar or open 'Options -> Web & OS Service' to switch between Localhost (127.0.0.1) and All IPs / LAN (0.0.0.0), or to enable an optional Control PIN.",
                            "• WINDOWS SERVICE & LINUX SYSTEMD: Open 'Options -> Web & OS Service' to install, start, stop, or uninstall the 3458A Stability Lab as a native Windows Service or Linux systemd unit.",
                        ],
                        _ => &[
                            "• 3458A REFERENCE TIERS: Supports Standard A9 (8 ppm/yr), Option 002 (4 ppm/yr), and Fluke 3458A/HFL (PN 1281487, 2 ppm/yr; 2.1 ppm + 0.05 ppm 90-day / 3.0 ppm + 0.05 ppm 1-year at 10 V DC).",
                            "• HPL PROTOCOL & ROM CONSTANTS: Speaks native HPL (ID?, ERRSTR?, TARM SGL, END ALWAYS — never SCPI *IDN?). Logs CAL? 175 (ACAL DCV temp), CAL? 176 (ACAL OHMS temp, 900 s timeout), CAL? 177 (ACAL ACV temp), CAL? 87 (OCOMP gain), and evaluates CAL? 72 against ROM bounds 0.96..1.04.",
                            "• U132 NVRAM BACKUP (MREAD): Extracts the 68000 upper data bus byte ((word >> 8) & 0xFF) when backing up calibration RAM, and polls TCP port 10001 THP sensors (READ?3 / READ?1) alongside every cycle.",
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

        if let Some((ref net_ctx, ref net_err)) = app.network_lost_modal.clone() {
            let screen_rect = ctx.screen_rect();
            egui::Area::new(egui::Id::new("pandora_network_lost_scrim"))
                .order(Order::Middle)
                .fixed_pos(screen_rect.min)
                .show(ctx, |ui| {
                    let (r, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                    ui.painter()
                        .rect_filled(r, CornerRadius::ZERO, Color32::from_black_alpha(145));
                });

            let net_w = 640.0_f32.min(screen_rect.width() - 40.0);
            let net_resp = egui::Window::new("Network connection lost")
                .order(Order::Foreground)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .resizable(false)
                .default_width(net_w)
                .min_width(net_w)
                .max_width(net_w)
                .frame(
                    Frame::NONE
                        .fill(pal.card_bg)
                        .stroke(Stroke::new(2.0_f32, pal.hv_danger))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(22, 18)),
                )
                .show(ctx, |ui| {
                    ui.set_min_width(net_w);
                    ui.set_max_width(net_w);
                    ui.horizontal(|ui| {
                        draw_pill(ui, "NETWORK FAULT", Color32::WHITE, pal.hv_danger);
                        ui.label(
                            RichText::new("Network connection lost")
                                .size(18.0)
                                .strong(),
                        );
                    });
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!(
                            "An OS network error interrupted hardware communication during \"{net_ctx}\". The active sequence is paused — choose how to recover:"
                        ))
                        .size(13.0),
                    );
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(net_err)
                                    .monospace()
                                    .size(11.8)
                                    .color(pal.bad),
                            );
                        });
                    ui.add_space(10.0);
                    if app.network_recovery_busy {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Attempting network & instrument recovery...")
                                    .strong()
                                    .color(pal.accent_fg()),
                            );
                        });
                        ui.add_space(8.0);
                    }
                    let busy = app.network_recovery_busy;
                    ui.horizontal_wrapped(|ui| {
                        let reconnect_btn = egui::Button::new(
                            RichText::new("Reconnect and resume")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(180.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui
                            .add_enabled(!busy, reconnect_btn)
                            .on_hover_text(
                                "Drop stale sockets, reconnect to instruments, poll bench status, and resume the pending operation if instruments are in valid states.",
                            )
                            .clicked()
                        {
                            app.network_recovery_busy = true;
                            app.channels.resolve_network_recovery(
                                pandora_core::NetworkRecoveryAction::ReconnectAndResume,
                            );
                        }

                        let reset_btn = egui::Button::new(
                            RichText::new("Reset everything")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(217, 119, 6))
                        .min_size(egui::vec2(160.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui
                            .add_enabled(!busy, reset_btn)
                            .on_hover_text(
                                "Reconnect to network and instruments and bring all hardware to safe steady state (0 V, STANDBY, safe meter range).",
                            )
                            .clicked()
                        {
                            app.network_recovery_busy = true;
                            app.channels.resolve_network_recovery(
                                pandora_core::NetworkRecoveryAction::ResetEverything,
                            );
                        }

                        let abort_btn = egui::Button::new(
                            RichText::new("Abort operations")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(160.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui
                            .add(abort_btn)
                            .on_hover_text(
                                "Abort all pending operations and return immediately to idle/ready state without attempting any hardware I/O.",
                            )
                            .clicked()
                        {
                            app.network_lost_modal = None;
                            app.network_recovery_busy = false;
                            app.service_op_progress = None;
                            app.campaign_paused = false;
                            app.phase_status = (None, "Idle".into(), 0.0, false);
                            app.channels.resolve_network_recovery(
                                pandora_core::NetworkRecoveryAction::AbortOperations,
                            );
                        }
                    });
                });
            if let Some(r) = net_resp {
                app.last_modal_rects.insert("network_lost", r.response.rect);
            }
            return;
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

        // Pandora 0.8.x: Connection/wiring gates are rendered inline on the full-page
        // Block Diagram workspace (pinned Gate Action Bar), never as floating modal popups.
        // Critical safety gates (ConfirmHighVoltage, ConfirmCalStore, DiagnosticFaultHalt,
        // AcalRecommended, and non-wiring ProtocolStepGate) remain modal dialogs.
        if gate.is_connection_gate() {
            return;
        }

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
                    ui.label(RichText::new(&eff_title).strong().size(18.0));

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
                        let d_setup =
                            infer_datron_diagram_setup(eff_group, &eff_title, &eff_instructions);
                        draw_datron_wiring_diagram(ui, d_setup, app.config.primary_dmm);
                    } else if !(gate_ctx.calibrator == GateCalibrator::NotUsed
                        && matches!(eff_group, WiringGroup::OpenTerminals))
                    {
                        // The open-terminals drawing shows calibrator posts.
                        draw_wiring_diagram(ui, eff_group, app.config.primary_dmm);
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
                        .min_size(egui::vec2(280.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                        .min_size(egui::vec2(180.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                        .min_size(egui::vec2(240.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                        .min_size(egui::vec2(120.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                        .min_size(egui::vec2(250.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                        .min_size(egui::vec2(120.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(abort_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision: GateDecision::AbortToStandby,
                            });
                            app.pending_gate = None;
                        }
                    });
                }
                OperatorGate::DiagnosticFaultHalt { substate, faults } => {
                    draw_pill(
                        ui,
                        "SELF-DIAGNOSTIC FAULT HALT (DIAGFLT HALT)",
                        Color32::WHITE,
                        pal.hv_danger,
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Calibrator Halted on Self-Diagnostic Fault")
                            .strong()
                            .size(18.0),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Active diagnostic substate: {substate}. Choose whether to continue remaining self-test steps (DIAG CONT) or abort to STANDBY (DIAG ABORT)."
                        ))
                        .color(pal.text_secondary),
                    );
                    ui.add_space(8.0);
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(180.0)
                                .show(ui, |ui| {
                                    if faults.is_empty() {
                                        ui.label(
                                            RichText::new("STATE? = 2 (Halted on fault; fault queue drained)")
                                                .monospace()
                                                .size(12.5),
                                        );
                                    } else {
                                        for (code, desc) in faults {
                                            ui.label(
                                                RichText::new(format!("Fault {code}: {desc}"))
                                                    .monospace()
                                                    .size(12.5)
                                                    .color(pal.hv_danger),
                                            );
                                        }
                                    }
                                });
                        });
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        let cont_btn = egui::Button::new(
                            RichText::new("Continue Diagnostics (DIAG CONT)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(260.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(cont_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision: GateDecision::Proceed,
                            });
                            app.pending_gate = None;
                        }
                        let abort_btn = egui::Button::new(
                            RichText::new("Abort Diagnostics (DIAG ABORT)")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(230.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(abort_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision: GateDecision::AbortToStandby,
                            });
                            app.pending_gate = None;
                        }
                    });
                }
                OperatorGate::ConfirmHighVoltage {
                    max_voltage_v,
                    function,
                } => {
                    let gate_ctx = app.pending_gate_context;
                    let is_datron = gate_ctx.calibrator == GateCalibrator::Datron;
                    let hv_thr = pandora_core::HV_GATE_THRESHOLD_V as u32;
                    ui.horizontal(|ui| {
                        draw_pill(
                            ui,
                            &format!("⚡ HIGH VOLTAGE SAFETY INTERLOCK (> {hv_thr} V)"),
                            Color32::WHITE,
                            pal.hv_danger,
                        );
                        draw_pill(
                            ui,
                            gate_ctx.standby_label(),
                            Color32::WHITE,
                            if gate_ctx.standby_confirmed {
                                pal.good
                            } else {
                                pal.hv_danger
                            },
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "Authorize High-Voltage {function} Output (up to {max_voltage_v:.0} V)"
                        ))
                        .strong()
                        .size(18.0),
                    );
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.2_f32, pal.hv_danger))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(if is_datron {
                                    "• LETHAL HIGH VOLTAGE: Verify 1000 V-rated 2-wire leads on Datron Hi / Lo -> Standard INPUT HI / LO with Datron I+ & I- explicitly OPEN (full lethal potential appears on I+, I-, Hi, and Lo!)."
                                } else {
                                    "• LETHAL HIGH VOLTAGE: Verify 1000 V-rated leads on 57xx OUTPUT HI / LO -> Standard INPUT HI / LO (and unclip 3458A HI/LO SENSE before > 140 V RMS AC)."
                                })
                                .size(13.6)
                                .color(pal.text_primary),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!(
                                    "• Choose 'PROCEED (Unlock > {hv_thr} V)' to authorize high-voltage test points for this run, 'Skip > {hv_thr} V Points' to continue at <= {hv_thr} V only, or 'ABORT' to return to Standby."
                                ))
                                .size(13.2)
                                .color(pal.text_secondary),
                            );
                        });
                    ui.add_space(14.0);
                    ui.horizontal_wrapped(|ui| {
                        let proceed_btn = egui::Button::new(
                            RichText::new(format!("PROCEED (Unlock > {hv_thr} V)"))
                                .size(14.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(235.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(proceed_btn).clicked() {
                            app.config.allow_hv_above_100v = true;
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision: GateDecision::Proceed,
                            });
                            app.pending_gate = None;
                        }

                        let skip_btn = egui::Button::new(
                            RichText::new(format!("Skip > {hv_thr} V Points"))
                                .size(14.0)
                                .strong(),
                        )
                        .min_size(egui::vec2(190.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(skip_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision: GateDecision::SkipStep,
                            });
                            app.pending_gate = None;
                        }

                        let abort_btn = egui::Button::new(
                            RichText::new("ABORT")
                                .size(14.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(130.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(abort_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision: GateDecision::AbortToStandby,
                            });
                            app.pending_gate = None;
                        }
                    });
                }
                OperatorGate::ProtocolStepGate {
                    point_label,
                    message,
                    wiring_group,
                } => {
                    let gate_ctx = app.pending_gate_context;
                    let is_datron = gate_ctx.calibrator == GateCalibrator::Datron;
                    let eff_group_opt = wiring_group.map(|grp| {
                        if !is_datron && grp.is_selectable_dmm_harness_group() {
                            grp.for_harness_mode(app.config.cable_harness)
                        } else {
                            grp
                        }
                    });
                    ui.horizontal(|ui| {
                        if gate_ctx.simulated {
                            draw_pill(ui, "SIMULATION", Color32::WHITE, pal.hv_danger);
                        }
                        draw_pill(
                            ui,
                            "PROTOCOL OPERATOR GATE",
                            Color32::WHITE,
                            pal.accent,
                        );
                        draw_pill(
                            ui,
                            gate_ctx.standby_label(),
                            Color32::WHITE,
                            if gate_ctx.standby_confirmed {
                                pal.good
                            } else {
                                pal.hv_danger
                            },
                        );
                        if let Some(eff_grp) = eff_group_opt {
                            let help_anchor = help_anchor_for_wiring_group(eff_grp);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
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
                                },
                            );
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Paused before step: {point_label}"))
                            .strong()
                            .size(18.0),
                    );
                    ui.add_space(6.0);
                    let body_h = (screen_rect.height() - 220.0).max(100.0);
                    egui::ScrollArea::vertical()
                        .id_salt("gate_protocol_step_body")
                        .max_height(body_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if let Some(eff_grp) = eff_group_opt {
                                if is_datron {
                                    let d_setup = infer_datron_diagram_setup(
                                        eff_grp,
                                        &point_label,
                                        &message,
                                    );
                                    draw_datron_wiring_diagram(ui, d_setup, app.config.primary_dmm);
                                } else if !(gate_ctx.calibrator == GateCalibrator::NotUsed
                                    && matches!(eff_grp, WiringGroup::OpenTerminals))
                                {
                                    draw_wiring_diagram(ui, eff_grp, app.config.primary_dmm);
                                }
                                ui.add_space(10.0);
                            }
                            Frame::NONE
                                .fill(pal.card_alt_bg)
                                .stroke(Stroke::new(1.2_f32, pal.accent))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(14, 10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    for line in message.lines() {
                                        ui.label(
                                            RichText::new(line)
                                                .size(14.0)
                                                .color(pal.text_primary),
                                        );
                                    }
                                });
                        });
                    ui.add_space(14.0);
                    ui.horizontal_wrapped(|ui| {
                        let proceed_btn = egui::Button::new(
                            RichText::new("Confirmed — PROCEED")
                                .size(14.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(210.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(proceed_btn).clicked() {
                            let decision = if eff_group_opt
                                .is_some_and(|g| !is_datron && g.is_selectable_dmm_harness_group())
                            {
                                GateDecision::ProceedWithHarness(app.config.cable_harness)
                            } else {
                                GateDecision::Proceed
                            };
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision,
                            });
                            app.pending_gate = None;
                        }

                        let skip_btn = egui::Button::new(
                            RichText::new("Skip Step")
                                .size(14.0)
                                .strong(),
                        )
                        .min_size(egui::vec2(130.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add(skip_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision: GateDecision::SkipStep,
                            });
                            app.pending_gate = None;
                        }

                        let abort_btn = egui::Button::new(
                            RichText::new("ABORT (STBY)")
                                .size(14.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.hv_danger)
                        .min_size(egui::vec2(140.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
