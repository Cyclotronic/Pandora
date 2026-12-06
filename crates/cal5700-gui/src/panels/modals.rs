//! Interactive Operator Safety & Lead-Wiring Gate Modals (`WiringChange`, `AcalRecommended`, `ConfirmCalStore`)
//! featuring crisp `egui::Painter` vector instrument binding-post diagrams.

use crate::app::Cal5700App;
use crate::theme::{draw_pill, Palette};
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

pub(crate) fn draw_wiring_diagram(ui: &mut egui::Ui, group: WiringGroup) {
    let desired = egui::vec2(ui.available_width().max(580.0), 226.0);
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
        Pos2::new(rect.left() + 214.0, rect.bottom() - 14.0),
    );
    let right_box = Rect::from_min_max(
        Pos2::new(rect.right() - 214.0, rect.top() + 14.0),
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
        "FLUKE 5700 / 5720A (MFC)",
        FontId::proportional(12.5),
        Color32::from_rgb(148, 163, 184),
    );

    let col_hi = Color32::from_rgb(239, 68, 68); // Red HI
    let col_lo = Color32::from_rgb(148, 163, 184); // Slate/Black LO
    let col_shi = Color32::from_rgb(249, 115, 22); // Orange Sense HI
    let col_slo = Color32::from_rgb(56, 189, 248); // Cyan-Blue Sense LO
    let col_aux = Color32::from_rgb(250, 204, 21); // Amber MFC AUX -> 3458A I
    let col_grd = Color32::from_rgb(52, 211, 153); // Emerald V-GUARD / Shield Ground
    let col_dim = Color32::from_rgb(71, 85, 105);

    let lx = left_box.right() - 18.0;
    let ly = |row: usize| left_box.top() + 40.0 + (row as f32) * 28.0;
    let l_out_hi = Pos2::new(lx, ly(0));
    let l_out_lo = Pos2::new(lx, ly(1));
    let l_sns_hi = Pos2::new(lx, ly(2));
    let l_sns_lo = Pos2::new(lx, ly(3));
    let l_aux_i = Pos2::new(lx, ly(4));
    let l_guard = Pos2::new(lx, ly(5));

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
        let ry = |row: usize| right_box.top() + 40.0 + (row as f32) * 28.0;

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
            WiringGroup::DmmVoltageLeads => ("HP 3458A FRONT", "2-WIRE VOLTAGE (≤ 200 Vpk)"),
            WiringGroup::DmmHighVoltage2WireLeads => {
                ("HP 3458A FRONT (HV)", "HV > 200 Vpk • SENSE OPEN!")
            }
            WiringGroup::DmmResistance4WLeads => ("HP 3458A FRONT (OHMF)", "4-WIRE KELVIN SENSE"),
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            } => ("HP 3458A FRONT", "MFC AUX -> 3458A AMPS (I)"),
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(_),
            } => ("HP 3458A FRONT (V)", "4-TERMINAL EXT SHUNT"),
            WiringGroup::DmmPentahose5Wire => ("HP 3458A FRONT", "5-WIRE PENTAHOSE (AUX -> I)"),
            WiringGroup::DmmHexahose6Wire => ("HP 3458A FRONT", "6-WIRE HEXAHOSE (+ GUARD)"),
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
                let r_hi = Pos2::new(rx, ry(0));
                let r_lo = Pos2::new(rx, ry(1));
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_binding_post(&painter, r_hi, col_hi, "INPUT HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "INPUT LO", false);
                draw_binding_post(
                    &painter,
                    Pos2::new(rx, ry(2)),
                    col_dim,
                    "SENSE HI (open)",
                    false,
                );
                draw_binding_post(
                    &painter,
                    Pos2::new(rx, ry(3)),
                    col_dim,
                    "SENSE LO (open)",
                    false,
                );
                draw_binding_post(&painter, Pos2::new(rx, ry(4)), col_dim, "AMPS (I)", false);
                draw_binding_post(&painter, Pos2::new(rx, ry(5)), col_dim, "GUARD", false);
            }
            WiringGroup::DmmHighVoltage2WireLeads => {
                let r_hi = Pos2::new(rx, ry(0));
                let r_lo = Pos2::new(rx, ry(1));
                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_binding_post(&painter, r_hi, col_hi, "INPUT HI (HV)", false);
                draw_binding_post(&painter, r_lo, col_lo, "INPUT LO", false);
                painter.text(
                    Pos2::new(rx + 4.0, ry(2) + 8.0),
                    Align2::LEFT_CENTER,
                    "UNPLUG SENSE HI & LO!",
                    FontId::monospace(11.5),
                    Color32::from_rgb(248, 113, 113),
                );
                painter.text(
                    Pos2::new(rx + 4.0, ry(3) + 6.0),
                    Align2::LEFT_CENTER,
                    "(3458A SENSE ≤ 200 Vpk)",
                    FontId::monospace(10.5),
                    Color32::from_rgb(251, 191, 36),
                );
                draw_binding_post(
                    &painter,
                    Pos2::new(rx, ry(4)),
                    col_dim,
                    "AMPS (I) open",
                    false,
                );
                draw_binding_post(&painter, Pos2::new(rx, ry(5)), col_dim, "GUARD", false);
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
                draw_binding_post(&painter, Pos2::new(rx, ry(4)), col_dim, "AMPS (I)", false);
                draw_binding_post(&painter, Pos2::new(rx, ry(5)), col_dim, "GUARD", false);
            }
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            } => {
                let r_lo = Pos2::new(rx, ry(1));
                let r_amps = Pos2::new(rx, ry(4));
                draw_lead_curve(&painter, l_aux_i, r_amps, col_aux);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_binding_post(&painter, Pos2::new(rx, ry(0)), col_dim, "INPUT HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "INPUT LO", false);
                draw_binding_post(&painter, Pos2::new(rx, ry(2)), col_dim, "SENSE HI", false);
                draw_binding_post(&painter, Pos2::new(rx, ry(3)), col_dim, "SENSE LO", false);
                draw_binding_post(&painter, r_amps, col_aux, "AMPS (I)", false);
                draw_binding_post(&painter, Pos2::new(rx, ry(5)), col_dim, "GUARD", false);
            }
            WiringGroup::DmmPentahose5Wire | WiringGroup::DmmHexahose6Wire => {
                let is_hex = matches!(group, WiringGroup::DmmHexahose6Wire);
                let r_hi = Pos2::new(rx, ry(0));
                let r_lo = Pos2::new(rx, ry(1));
                let r_shi = Pos2::new(rx, ry(2));
                let r_slo = Pos2::new(rx, ry(3));
                let r_amps = Pos2::new(rx, ry(4));
                let r_grd = Pos2::new(rx, ry(5));

                if is_hex {
                    let sleeve = Rect::from_center_size(
                        Pos2::new(rect.center().x, rect.center().y + 12.0),
                        egui::vec2(76.0, 178.0),
                    );
                    painter.rect_filled(
                        sleeve,
                        CornerRadius::same(10),
                        Color32::from_rgba_unmultiplied(16, 185, 129, 18),
                    );
                    painter.rect_stroke(
                        sleeve,
                        CornerRadius::same(10),
                        Stroke::new(1.0_f32, Color32::from_rgb(52, 211, 153)),
                        StrokeKind::Inside,
                    );
                }

                draw_lead_curve(&painter, l_out_hi, r_hi, col_hi);
                draw_lead_curve(&painter, l_out_lo, r_lo, col_lo);
                draw_lead_curve(&painter, l_sns_hi, r_shi, col_shi);
                draw_lead_curve(&painter, l_sns_lo, r_slo, col_slo);
                draw_lead_curve(&painter, l_aux_i, r_amps, col_aux);
                if is_hex {
                    draw_lead_curve(&painter, l_guard, r_grd, col_grd);
                }

                draw_binding_post(&painter, r_hi, col_hi, "INPUT HI", false);
                draw_binding_post(&painter, r_lo, col_lo, "INPUT LO", false);
                draw_binding_post(&painter, r_shi, col_shi, "SENSE HI (≤200Vp)", false);
                draw_binding_post(&painter, r_slo, col_slo, "SENSE LO", false);
                draw_binding_post(&painter, r_amps, col_aux, "AMPS (I)", false);
                draw_binding_post(
                    &painter,
                    r_grd,
                    if is_hex { col_grd } else { col_dim },
                    if is_hex {
                        "GUARD (Shield)"
                    } else {
                        "GUARD (open)"
                    },
                    false,
                );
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
            egui::vec2(194.0, 22.0),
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
    draw_binding_post(&painter, l_aux_i, col_aux, "MFC AUX (I)", true);
    draw_binding_post(
        &painter,
        l_guard,
        if matches!(group, WiringGroup::DmmHexahose6Wire) {
            col_grd
        } else {
            col_dim
        },
        "V-GUARD / GND",
        true,
    );
}

impl Modals {
    fn show_wiring_guide_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        let screen_rect = ctx.screen_rect();
        egui::Area::new(egui::Id::new("cal5700_wiring_guide_scrim"))
            .order(Order::Middle)
            .fixed_pos(screen_rect.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(r, CornerRadius::ZERO, Color32::from_black_alpha(125));
            });

        egui::Window::new("Cable Harness Reference (Pentahose & Hexahose)")
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .default_width(680.0)
            .frame(
                Frame::NONE
                    .fill(pal.card_bg)
                    .stroke(Stroke::new(1.5_f32, pal.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(24, 20)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    draw_pill(ui, "BEGINNER WIRING GUIDE", Color32::WHITE, pal.accent);
                    draw_pill(ui, "MFC <-> HP 3458A", Color32::WHITE, pal.good);
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Pentahose (5-Wire) & Hexahose (6-Wire + Guard) Connections")
                        .strong()
                        .size(18.0),
                );
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut app.wiring_guide_tab,
                        0,
                        "5-Wire Pentahose (AUX -> I)",
                    );
                    ui.selectable_value(
                        &mut app.wiring_guide_tab,
                        1,
                        "6-Wire Hexahose (+ V-GUARD / Shield)",
                    );
                    ui.selectable_value(
                        &mut app.wiring_guide_tab,
                        2,
                        "HV > 200 Vpk (Unplug Sense!)",
                    );
                    ui.selectable_value(&mut app.wiring_guide_tab, 3, "> 1 A External Shunt");
                });
                ui.add_space(8.0);

                let (preview_group, notes): (WiringGroup, &[&str]) = match app.wiring_guide_tab {
                    0 => (
                        WiringGroup::DmmPentahose5Wire,
                        &[
                            "1. OUTPUT HI / LO (Red / Black): Fluke 5700/5720A OUTPUT HI/LO -> HP 3458A Front INPUT HI/LO.",
                            "2. SENSE HI / LO (Orange / Blue): Fluke 5700/5720A SENSE HI/LO -> HP 3458A Front SENSE HI/LO (4W Kelvin).",
                            "3. MFC AUX -> AMPS I (Amber): Fluke 5700/5720A AUX current post -> HP 3458A AMPS (I, 1 A fused) post.",
                            "4. Runs DCV (<= 200 V), ACV (<= 140 V RMS), OHM (1 Ohm..100 MOhm), and DCI/ACI (<= 1.05 A) hands-free with zero lead swaps.",
                        ],
                    ),
                    1 => (
                        WiringGroup::DmmHexahose6Wire,
                        &[
                            "1. Wires 1..5: Same 5 low-thermal PTFE conductors as Pentahose (OUTPUT HI/LO, SENSE HI/LO, and MFC AUX -> 3458A AMPS I).",
                            "2. Wire 6 (Emerald — Guard / Shield): Fluke 5700/5720A V-GUARD (plus outer braided shield drain, tied at one end) -> HP 3458A GUARD.",
                            "3. Minimizes common-mode pickup and cable leakage on 10 MOhm / 100 MOhm and sub-mV ranges.",
                            "4. Before any > 200 V peak step (200 V AC = 283 Vpk, 1000 V DC), 57xxCal pauses in STBY so you can unplug 3458A SENSE HI/LO.",
                        ],
                    ),
                    2 => (
                        WiringGroup::DmmHighVoltage2WireLeads,
                        &[
                            "1. WHY UNPLUG SENSE ABOVE 200 V PEAK: When 5700/5720A EXTSENSE is OFF, MFC SENSE HI is internally tied to OUTPUT HI.",
                            "2. HP 3458A SENSE HI/LO to LO is rated <= 200 V peak (350 V peak non-destructive), whereas INPUT HI/LO is rated 1000 V DC / 700 V RMS AC.",
                            "3. Unclip SENSE HI and SENSE LO at the HP 3458A before confirming any > 200 V peak HV step.",
                        ],
                    ),
                    _ => (
                        WiringGroup::DmmCurrentLeads {
                            external_shunt_ohms: Some(app.shunt_ohms_val),
                        },
                        &[
                            "1. Direct HP 3458A AMPS (I) input is hardware-limited to <= 1.05 A (1.25 A RMS / 1.5 A pk fuse).",
                            "2. For 2 A (DC2_2A / AC2_2A), route MFC AUX + OUTPUT LO through an external 4-terminal current shunt and wire shunt sense to 3458A INPUT HI/LO.",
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
                        ui.set_width(ui.available_width());
                        for line in notes {
                            ui.label(RichText::new(*line).size(13.5).color(pal.text_primary));
                        }
                    });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if app.wiring_guide_tab == 0 || app.wiring_guide_tab == 1 {
                        let target_mode = if app.wiring_guide_tab == 0 {
                            CableHarnessMode::Pentahose5Wire
                        } else {
                            CableHarnessMode::Hexahose6WireGuard
                        };
                        let use_btn = egui::Button::new(
                            RichText::new(format!("Select {}", target_mode.label()))
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.good)
                        .min_size(egui::vec2(270.0, 38.0));
                        if ui.add(use_btn).clicked() {
                            app.config.cable_harness = target_mode;
                            app.persist_local_state();
                            app.wiring_guide_modal_open = false;
                        }
                    }
                    if ui
                        .add_sized(
                            [215.0, 38.0],
                            egui::Button::new("Open Full HTML Help Guide ↗"),
                        )
                        .clicked()
                    {
                        let anchor = help_anchor_for_wiring_group(preview_group);
                        app.open_wiring_help_guide(ctx, anchor);
                    }
                    if ui
                        .add_sized([110.0, 38.0], egui::Button::new("Close"))
                        .clicked()
                    {
                        app.wiring_guide_modal_open = false;
                    }
                });
            });
    }

    pub fn show(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if app.pending_gate.is_none() {
            if app.wiring_guide_modal_open {
                Self::show_wiring_guide_modal(app, ctx, pal);
            }
            return;
        }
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
                    let is_selectable = group.is_selectable_dmm_harness_group();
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
                        draw_pill(
                            ui,
                            "CALIBRATOR VERIFIED IN STANDBY",
                            Color32::WHITE,
                            pal.good,
                        );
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

                    if is_selectable {
                        ui.add_space(6.0);
                        Frame::NONE
                            .fill(pal.accent_soft_bg)
                            .stroke(Stroke::new(1.0_f32, pal.accent))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(
                                        "Which cable configuration is connected between MFC and HP 3458A?",
                                    )
                                    .size(13.0)
                                    .strong()
                                    .color(pal.text_primary),
                                );
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    for mode in [
                                        CableHarnessMode::IndividualLeads,
                                        CableHarnessMode::Pentahose5Wire,
                                        CableHarnessMode::Hexahose6WireGuard,
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut app.config.cable_harness,
                                                mode,
                                                mode.label(),
                                            )
                                            .changed()
                                        {
                                            app.persist_local_state();
                                        }
                                    }
                                });
                            });
                    }

                    ui.add_space(8.0);

                    draw_wiring_diagram(ui, eff_group);

                    ui.add_space(10.0);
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
                            let decision = if is_selectable {
                                GateDecision::ProceedWithHarness(app.config.cable_harness)
                            } else {
                                GateDecision::Proceed
                            };
                            let _ = app
                                .channels
                                .cmd_tx
                                .send(EngineCommand::ResolveGate { decision });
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
