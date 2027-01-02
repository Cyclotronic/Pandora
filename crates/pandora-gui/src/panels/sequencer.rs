//! Workspaces 2, 3 & 5:
//! - `2. Calibration Settings` (`show_calibration_settings`): BIPM/GUM read-only calibration settings
//!   (`Basic Calibration` & `Extended Calibration`), function suites, optional-3458A / 5790A rules,
//!   reference timing, cable harness, saved procedures, and run control bar.
//! - `3. Test Point Protocol` (`show_test_point_protocol`): Dedicated protocol profile selector
//!   (`Service Manual`, `3458A-Aligned`, `Custom Editable Table`), CSV import/export, reset defaults,
//!   editable test point table, and compact run control bar.
//! - `5. Adjustments` (`show_adjustments`): Password-locked (`ADJUSTMENT_UNLOCK_PASSWORD`) NVM write
//!   procedures (`Artifact Adjustment for 57xx`, `Full Range-Adjustment for 57xx`,
//!   `Artifact Adjustment for 3458A`, and Datron Section 8 equivalents), certified artifact values,
//!   `5730A CAL_SECURE` passcode, and adjustment run control bar.

use crate::app::{Cal5700App, WorkspaceTab};
use crate::theme::{card_frame, draw_pill, Palette};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{HLine, Line, LineStyle, Plot, Points};
use pandora_core::{
    default_editable_points_for_profile,
    manual_specs::{CalInterval, VerificationPointProfile},
    parse_pps_spell,
    protocol::{
        default_editable_points_for_5790a_ac, default_editable_points_for_5790a_acv,
        default_editable_points_for_datron_profile, default_editable_points_for_profile_with_5725a,
        default_soak_delay_secs_for_point, simulate_adjustment_plan, CalibratorFamily,
        CaptureStageMode, CurrentPostChoice, EditableTestPoint, Meter5790ADfiltMode,
        Meter5790ADfiltRestart, Meter5790AInputChoice, PointDetectorChoice, SampleStage,
        SimulatedAdjustmentStep,
    },
    CableHarnessMode, EngineCommand, LogLevel, OperationMode, OperatorGate, PrimaryReferenceDmm,
};
use pandora_instruments::MeterOcompMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum ProtocolTableGroup {
    #[default]
    All,
    Dcv,
    Acv,
    Acv5790,
    Ohm,
    Ohm2w,
    OhmDcc,
    Dci,
    Aci,
    Aci5790,
}

impl ProtocolTableGroup {
    const ALL_TABS: [Self; 10] = [
        Self::All,
        Self::Dcv,
        Self::Acv,
        Self::Acv5790,
        Self::Ohm,
        Self::Ohm2w,
        Self::OhmDcc,
        Self::Dci,
        Self::Aci,
        Self::Aci5790,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All Points",
            Self::Dcv => "DCV",
            Self::Acv => "ACV",
            Self::Acv5790 => "ACV-5790",
            Self::Ohm => "OHM 4W",
            Self::Ohm2w => "OHM 2W",
            Self::OhmDcc => "OHM-DCC",
            Self::Dci => "DCI",
            Self::Aci => "ACI",
            Self::Aci5790 => "ACI-5790",
        }
    }

    const fn gate_tag(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Dcv => "DCV",
            Self::Acv => "ACV",
            Self::Acv5790 => "ACV-5790",
            Self::Ohm => "OHM",
            Self::Ohm2w => "OHM2W",
            Self::OhmDcc => "OHM-DCC",
            Self::Dci => "DCI",
            Self::Aci => "ACI",
            Self::Aci5790 => "ACI-5790",
        }
    }

    fn matches_non_gate(self, pt: &EditableTestPoint) -> bool {
        let fc = pt.function.trim().to_ascii_uppercase();
        let is_5790 = pt.detector_override == PointDetectorChoice::Fluke5790A;
        let is_dcc = fc == "OHM-DCC" || pt.detector_override == PointDetectorChoice::Mil6010bDcc;
        match self {
            Self::All => true,
            Self::Dcv => fc == "DCV",
            Self::Acv => fc == "ACV" && !is_5790,
            Self::Acv5790 => fc == "ACV" && is_5790,
            Self::Ohm => fc == "OHM" && !is_dcc,
            Self::Ohm2w => fc == "OHM2W",
            Self::OhmDcc => is_dcc,
            Self::Dci => fc == "DCI",
            Self::Aci => fc == "ACI" && !is_5790,
            Self::Aci5790 => fc == "ACI" && is_5790,
        }
    }

    fn matches_point_at(self, points: &[EditableTestPoint], idx: usize) -> bool {
        if self == Self::All {
            return true;
        }
        let Some(pt) = points.get(idx) else {
            return false;
        };
        if !pt.is_gate_row() {
            return self.matches_non_gate(pt);
        }
        // Check explicit gate tag `GATE:<GROUP>` first.
        if let Some(tag) = pt
            .range_token
            .trim()
            .to_ascii_uppercase()
            .strip_prefix("GATE:")
        {
            return tag == self.gate_tag();
        }
        // Otherwise associate untagged GATE rows with the next non-gate point's group.
        for next_pt in points.iter().skip(idx + 1) {
            if !next_pt.is_gate_row() {
                return self.matches_non_gate(next_pt);
            }
        }
        false
    }

    fn new_point_for_group(self, is_datron: bool) -> EditableTestPoint {
        let mut pt = new_default_custom_point(is_datron);
        match self {
            Self::All | Self::Dcv => {}
            Self::Acv => {
                pt.function = "ACV".to_string();
                pt.unit = "V".to_string();
                pt.freq_hz = 1000.0;
                pt.range_token = if is_datron { "R6" } else { "AC22V" }.to_string();
            }
            Self::Acv5790 => {
                pt.function = "ACV".to_string();
                pt.unit = "V".to_string();
                pt.freq_hz = 1000.0;
                pt.detector_override = PointDetectorChoice::Fluke5790A;
                pt.range_token = if is_datron { "R6" } else { "AC22V" }.to_string();
            }
            Self::Ohm => {
                pt.function = "OHM".to_string();
                pt.unit = "OHM".to_string();
                pt.value = 100.0;
                pt.range_token = if is_datron { "R3" } else { "OHM100" }.to_string();
            }
            Self::Ohm2w => {
                pt.function = "OHM2W".to_string();
                pt.unit = "OHM".to_string();
                pt.value = 100.0;
                pt.range_token = if is_datron { "R3" } else { "OHM100" }.to_string();
            }
            Self::OhmDcc => {
                pt.function = "OHM-DCC".to_string();
                pt.unit = "OHM".to_string();
                pt.value = 10.0;
                pt.detector_override = PointDetectorChoice::Mil6010bDcc;
                pt.sense_mode = pandora_core::SenseModeChoice::FourWire;
                pt.range_token = if is_datron { "R2" } else { "OHM10" }.to_string();
                pt.mil6010b_override = Some(pandora_instruments::Mil6010bConfig {
                    rs_ohms: 10.0,
                    rx_nominal_ohms: 10.0,
                    ..Default::default()
                });
            }
            Self::Dci => {
                pt.function = "DCI".to_string();
                pt.unit = "A".to_string();
                pt.value = 0.01;
                pt.range_token = if is_datron { "R3" } else { "DCI22MA" }.to_string();
            }
            Self::Aci => {
                pt.function = "ACI".to_string();
                pt.unit = "A".to_string();
                pt.value = 0.01;
                pt.freq_hz = 1000.0;
                pt.range_token = if is_datron { "R3" } else { "ACI22MA" }.to_string();
            }
            Self::Aci5790 => {
                pt.function = "ACI".to_string();
                pt.unit = "A".to_string();
                pt.value = 0.01;
                pt.freq_hz = 1000.0;
                pt.detector_override = PointDetectorChoice::Fluke5790A;
                pt.range_token = if is_datron { "R3" } else { "ACI22MA" }.to_string();
            }
        }
        pt
    }

    fn new_gate_for_group(self) -> EditableTestPoint {
        let mut g =
            EditableTestPoint::new_gate("Verify wiring / safety connections before continuing");
        if self != Self::All {
            g.range_token = format!("GATE:{}", self.gate_tag());
        }
        g
    }

    fn is_supported_by_bench(self, app: &Cal5700App) -> bool {
        let fam = app.config.calibrator_family;
        match self {
            Self::All => true,
            Self::Dcv => !fam.is_resistance_only() && !fam.is_ac_only(),
            Self::Acv => !fam.is_resistance_only() && !fam.is_dcv_only(),
            Self::Acv5790 => {
                app.config.has_ac_transfer_standard()
                    && !fam.is_resistance_only()
                    && !fam.is_dcv_only()
            }
            Self::Ohm | Self::Ohm2w => !fam.is_dcv_only() && !fam.is_ac_only(),
            Self::OhmDcc => app.config.has_dcc_bridge() && !fam.is_dcv_only() && !fam.is_ac_only(),
            Self::Dci => !fam.is_resistance_only() && !fam.is_dcv_only() && !fam.is_ac_only(),
            Self::Aci => !fam.is_resistance_only() && !fam.is_dcv_only(),
            Self::Aci5790 => {
                app.config.has_ac_transfer_standard()
                    && !fam.is_resistance_only()
                    && !fam.is_dcv_only()
            }
        }
    }

    fn for_point(pt: &EditableTestPoint) -> Self {
        if pt.is_gate_row() {
            return Self::All;
        }
        let f = pt.function.trim().to_ascii_uppercase();
        if f == "OHM-DCC" || pt.detector_override == PointDetectorChoice::Mil6010bDcc {
            return Self::OhmDcc;
        }
        match f.as_str() {
            "DCV" => Self::Dcv,
            "ACV" => {
                if pt.detector_override == PointDetectorChoice::Fluke5790A {
                    Self::Acv5790
                } else {
                    Self::Acv
                }
            }
            "OHM2W" => Self::Ohm2w,
            "OHM" => Self::Ohm,
            "DCI" => Self::Dci,
            "ACI" => {
                if pt.detector_override == PointDetectorChoice::Fluke5790A {
                    Self::Aci5790
                } else {
                    Self::Aci
                }
            }
            _ => Self::All,
        }
    }

    fn is_suite_enabled(self, app: &Cal5700App) -> bool {
        match self {
            Self::All => true,
            Self::Dcv => app.fn_dcv,
            Self::Acv => app.fn_acv,
            Self::Acv5790 => app.config.use_5790a_for_acv,
            Self::Ohm => app.fn_ohm,
            Self::Ohm2w => app.fn_ohm_2w,
            Self::OhmDcc => app.fn_ohm_dcc,
            Self::Dci => app.fn_dci,
            Self::Aci => app.fn_aci,
            Self::Aci5790 => app.config.use_5790a_for_aci,
        }
    }

    fn set_suite_enabled(self, app: &mut Cal5700App, enabled: bool) {
        match self {
            Self::All => {}
            Self::Dcv => app.fn_dcv = enabled,
            Self::Acv => app.fn_acv = enabled,
            Self::Acv5790 => app.config.use_5790a_for_acv = enabled,
            Self::Ohm => app.fn_ohm = enabled,
            Self::Ohm2w => app.fn_ohm_2w = enabled,
            Self::OhmDcc => app.fn_ohm_dcc = enabled,
            Self::Dci => app.fn_dci = enabled,
            Self::Aci => app.fn_aci = enabled,
            Self::Aci5790 => app.config.use_5790a_for_aci = enabled,
        }
    }
}

#[derive(Debug, Clone)]
struct TestPointContextMenuState {
    anchor_global: usize,
    target_globals: Vec<usize>,
    pos: egui::Pos2,
    group: ProtocolTableGroup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TestPointContextAction {
    SelectAll,
    AddPointAbove(usize, bool, ProtocolTableGroup),
    AddGateAbove(usize, ProtocolTableGroup),
    AddAcalGateAbove(usize, ProtocolTableGroup),
    AddPointBelow(usize, bool, ProtocolTableGroup),
    AddGateBelow(usize, ProtocolTableGroup),
    AddAcalGateBelow(usize, ProtocolTableGroup),
    Disable(Vec<usize>),
    Enable(Vec<usize>),
    Cut(Vec<usize>),
    Copy(Vec<usize>),
    PasteAfter(usize),
    Delete(Vec<usize>),
}

fn new_default_custom_point(is_datron: bool) -> EditableTestPoint {
    EditableTestPoint {
        enabled: true,
        function: "DCV".to_string(),
        range_token: if is_datron {
            "R6".to_string()
        } else {
            "DC11V".to_string()
        },
        value: 10.0,
        unit: "V".to_string(),
        freq_hz: 0.0,
        custom_ref_uncert_ppm: None,
        dmm_range_override: None,
        samples_override: None,
        reject_override: None,
        range_lock_from: None,
        nplc_override: None,
        aper_override: None,
        soak_delay_secs: None,
        detector_override: PointDetectorChoice::Auto,
        max_retries: pandora_core::protocol::default_point_retries(),
        gate_before: None,
        wiring_group: None,
        parallel_triggers: Vec::new(),
        sense_mode: pandora_core::SenseModeChoice::Auto,
        mil6010b_override: None,
        source_footprint_id: None,
        zero_null_action: Default::default(),
    }
}

/// Applies a multi-row right-click context action (`Add Point/Gate above/below`, `Disable`,
/// `Enable`, `Cut`, `Copy`, `Paste`, `Delete`) to `points` and `clipboard`.
/// Returns the updated anchor/selected row index if any.
fn apply_test_point_context_action(
    points: &mut Vec<EditableTestPoint>,
    clipboard: &mut Vec<EditableTestPoint>,
    action: TestPointContextAction,
) -> Option<usize> {
    let normalize = |mut rows: Vec<usize>, len: usize| -> Vec<usize> {
        rows.retain(|&r| r < len);
        rows.sort_unstable();
        rows.dedup();
        rows
    };

    match action {
        TestPointContextAction::SelectAll => None,
        TestPointContextAction::AddPointAbove(anchor, is_datron, group) => {
            let insert_at = anchor.min(points.len());
            points.insert(insert_at, group.new_point_for_group(is_datron));
            Some(insert_at)
        }
        TestPointContextAction::AddGateAbove(anchor, group) => {
            let insert_at = anchor.min(points.len());
            points.insert(insert_at, group.new_gate_for_group());
            Some(insert_at)
        }
        TestPointContextAction::AddAcalGateAbove(anchor, group) => {
            let insert_at = anchor.min(points.len());
            points.insert(
                insert_at,
                EditableTestPoint::acal_gate_row("DCV", group.gate_tag()),
            );
            Some(insert_at)
        }
        TestPointContextAction::AddPointBelow(anchor, is_datron, group) => {
            let insert_at = if points.is_empty() {
                0
            } else {
                (anchor + 1).min(points.len())
            };
            points.insert(insert_at, group.new_point_for_group(is_datron));
            Some(insert_at)
        }
        TestPointContextAction::AddGateBelow(anchor, group) => {
            let insert_at = if points.is_empty() {
                0
            } else {
                (anchor + 1).min(points.len())
            };
            points.insert(insert_at, group.new_gate_for_group());
            Some(insert_at)
        }
        TestPointContextAction::AddAcalGateBelow(anchor, group) => {
            let insert_at = if points.is_empty() {
                0
            } else {
                (anchor + 1).min(points.len())
            };
            points.insert(
                insert_at,
                EditableTestPoint::acal_gate_row("DCV", group.gate_tag()),
            );
            Some(insert_at)
        }
        TestPointContextAction::Disable(rows) => {
            let rows = normalize(rows, points.len());
            for &r in &rows {
                points[r].enabled = false;
            }
            rows.last().copied()
        }
        TestPointContextAction::Enable(rows) => {
            let rows = normalize(rows, points.len());
            for &r in &rows {
                points[r].enabled = true;
            }
            rows.last().copied()
        }
        TestPointContextAction::Copy(rows) => {
            let rows = normalize(rows, points.len());
            if !rows.is_empty() {
                *clipboard = rows.iter().map(|&r| points[r].clone()).collect();
            }
            rows.last().copied()
        }
        TestPointContextAction::Cut(rows) => {
            let rows = normalize(rows, points.len());
            if rows.is_empty() {
                return None;
            }
            *clipboard = rows.iter().map(|&r| points[r].clone()).collect();
            for &r in rows.iter().rev() {
                points.remove(r);
            }
            if points.is_empty() {
                None
            } else {
                Some(rows[0].min(points.len() - 1))
            }
        }
        TestPointContextAction::PasteAfter(anchor) => {
            if clipboard.is_empty() {
                return None;
            }
            let insert_at = if points.is_empty() {
                0
            } else {
                (anchor + 1).min(points.len())
            };
            let pasted_len = clipboard.len();
            points.splice(insert_at..insert_at, clipboard.iter().cloned());
            Some(insert_at + pasted_len - 1)
        }
        TestPointContextAction::Delete(rows) => {
            let rows = normalize(rows, points.len());
            if rows.is_empty() {
                return None;
            }
            for &r in rows.iter().rev() {
                points.remove(r);
            }
            if points.is_empty() {
                None
            } else {
                Some(rows[0].min(points.len() - 1))
            }
        }
    }
}

/// Renders the dedicated Test Points Editor row right-click context menu in a foreground Area.
/// Returns `(chosen_action, should_close)`.
fn render_test_point_context_menu_popup(
    ctx: &egui::Context,
    menu_state: &TestPointContextMenuState,
    clipboard_len: usize,
    is_datron: bool,
    pal: &Palette,
) -> (Option<TestPointContextAction>, bool) {
    let mut chosen: Option<TestPointContextAction> = None;
    let mut close = false;
    let targets = &menu_state.target_globals;
    let n = targets.len().max(1);
    let top_anchor = targets.first().copied().unwrap_or(menu_state.anchor_global);
    let paste_anchor = targets.last().copied().unwrap_or(menu_state.anchor_global);
    let group = menu_state.group;

    let area_resp = egui::Area::new(egui::Id::new("tp_row_context_menu_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(menu_state.pos)
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(196.0);
                ui.label(
                    RichText::new(if n == 1 {
                        format!("1 row selected ({})", group.label())
                    } else {
                        format!("{n} rows selected ({})", group.label())
                    })
                    .color(pal.text_secondary),
                );
                ui.separator();

                if ui.button("Select All  (Ctrl+A)").clicked() {
                    chosen = Some(TestPointContextAction::SelectAll);
                    close = true;
                }
                ui.separator();

                if ui.button("Add Point above").clicked() {
                    chosen = Some(TestPointContextAction::AddPointAbove(
                        top_anchor, is_datron, group,
                    ));
                    close = true;
                }
                if ui
                    .button(RichText::new("Add Gate above").color(pal.weak))
                    .clicked()
                {
                    chosen = Some(TestPointContextAction::AddGateAbove(top_anchor, group));
                    close = true;
                }
                if ui
                    .button(RichText::new("Add ACAL Gate above").color(pal.accent_fg()))
                    .on_hover_text("Insert a mid-sequence Auto-Calibration (ACAL) gate row above")
                    .clicked()
                {
                    chosen = Some(TestPointContextAction::AddAcalGateAbove(top_anchor, group));
                    close = true;
                }
                if ui.button("Add Point below").clicked() {
                    chosen = Some(TestPointContextAction::AddPointBelow(
                        paste_anchor,
                        is_datron,
                        group,
                    ));
                    close = true;
                }
                if ui
                    .button(RichText::new("Add Gate below").color(pal.weak))
                    .clicked()
                {
                    chosen = Some(TestPointContextAction::AddGateBelow(paste_anchor, group));
                    close = true;
                }
                if ui
                    .button(RichText::new("Add ACAL Gate below").color(pal.accent_fg()))
                    .on_hover_text("Insert a mid-sequence Auto-Calibration (ACAL) gate row below")
                    .clicked()
                {
                    chosen = Some(TestPointContextAction::AddAcalGateBelow(
                        paste_anchor,
                        group,
                    ));
                    close = true;
                }

                ui.separator();

                let disable_lbl = if n > 1 {
                    format!("Disable points ({n})")
                } else {
                    "Disable points".to_string()
                };
                if ui.button(disable_lbl).clicked() {
                    chosen = Some(TestPointContextAction::Disable(targets.clone()));
                    close = true;
                }
                let enable_lbl = if n > 1 {
                    format!("Enable points ({n})")
                } else {
                    "Enable points".to_string()
                };
                if ui.button(enable_lbl).clicked() {
                    chosen = Some(TestPointContextAction::Enable(targets.clone()));
                    close = true;
                }

                ui.separator();
                let cut_lbl = if n > 1 {
                    format!("Cut ({n})")
                } else {
                    "Cut".to_string()
                };
                if ui.button(cut_lbl).clicked() {
                    chosen = Some(TestPointContextAction::Cut(targets.clone()));
                    close = true;
                }
                let copy_lbl = if n > 1 {
                    format!("Copy ({n})")
                } else {
                    "Copy".to_string()
                };
                if ui.button(copy_lbl).clicked() {
                    chosen = Some(TestPointContextAction::Copy(targets.clone()));
                    close = true;
                }
                let paste_lbl = if clipboard_len > 0 {
                    format!("Paste ({clipboard_len})")
                } else {
                    "Paste".to_string()
                };
                if ui
                    .add_enabled(clipboard_len > 0, egui::Button::new(paste_lbl))
                    .on_disabled_hover_text("Copy or Cut one or more test points first")
                    .clicked()
                {
                    chosen = Some(TestPointContextAction::PasteAfter(paste_anchor));
                    close = true;
                }

                ui.separator();
                let del_lbl = if n > 1 {
                    format!("Delete ({n})")
                } else {
                    "Delete".to_string()
                };
                if ui.button(RichText::new(del_lbl).color(pal.fail)).clicked() {
                    chosen = Some(TestPointContextAction::Delete(targets.clone()));
                    close = true;
                }
            });
        });

    if !close {
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let clicked_outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area_resp.response.rect.contains(p))
        });
        if esc || clicked_outside {
            close = true;
        }
    }
    (chosen, close)
}

fn custom_range_choices_for(
    func: &str,
    is_datron: bool,
) -> &'static [(&'static str, &'static str)] {
    match (is_datron, func) {
        (false, "DCV") => &[
            ("DC220MV", "220 mV"),
            ("DC2.2V", "2.2 V"),
            ("DC11V", "11 V"),
            ("DC22V", "22 V"),
            ("DC220V", "220 V"),
            ("DC1100V", "1100 V"),
        ],
        (false, "ACV") => &[
            ("AC2.2MV", "2.2 mV"),
            ("AC22MV", "22 mV"),
            ("AC220MV", "220 mV"),
            ("AC2.2V", "2.2 V"),
            ("AC22V", "22 V"),
            ("AC220V", "220 V"),
            ("AC1100V", "1100 V"),
        ],
        (false, "OHM-DCC") => &[
            ("OHM1", "1 Ω"),
            ("OHM1.9", "1.9 Ω"),
            ("OHM10", "10 Ω"),
            ("OHM19", "19 Ω"),
            ("OHM100", "100 Ω"),
            ("OHM190", "190 Ω"),
            ("OHM1K", "1 kΩ"),
            ("OHM1.9K", "1.9 kΩ"),
            ("OHM10K", "10 kΩ"),
            ("OHM19K", "19 kΩ"),
        ],
        (false, "OHM" | "OHM2W") => &[
            ("OHMSHORT", "0 Ω Short"),
            ("OHM1", "1 Ω"),
            ("OHM1.9", "1.9 Ω"),
            ("OHM10", "10 Ω"),
            ("OHM19", "19 Ω"),
            ("OHM100", "100 Ω"),
            ("OHM190", "190 Ω"),
            ("OHM1K", "1 kΩ"),
            ("OHM1.9K", "1.9 kΩ"),
            ("OHM10K", "10 kΩ"),
            ("OHM19K", "19 kΩ"),
            ("OHM100K", "100 kΩ"),
            ("OHM190K", "190 kΩ"),
            ("OHM1M", "1 MΩ"),
            ("OHM1.9M", "1.9 MΩ"),
            ("OHM10M", "10 MΩ"),
            ("OHM19M", "19 MΩ"),
            ("OHM100M", "100 MΩ"),
        ],
        (false, "DCI") => &[
            ("DC220UA", "220 µA"),
            ("DC2.2MA", "2.2 mA"),
            ("DC22MA", "22 mA"),
            ("DC220MA", "220 mA"),
            ("DC2.2A", "2.2 A"),
            ("DC11A", "11 A (5725A)"),
        ],
        (false, _) => &[
            ("AC220UA", "220 µA"),
            ("AC2.2MA", "2.2 mA"),
            ("AC22MA", "22 mA"),
            ("AC220MA", "220 mA"),
            ("AC2.2A", "2.2 A"),
            ("AC11A", "11 A (5725A)"),
        ],
        (true, "DCV") => &[
            ("R1", "100 µV (R1)"),
            ("R2", "1 mV (R2)"),
            ("R3", "10 mV (R3)"),
            ("R4", "100 mV (R4)"),
            ("R5", "1 V (R5)"),
            ("R6", "10 V (R6)"),
            ("R7", "100 V (R7)"),
            ("R8", "1000 V (R8)"),
        ],
        (true, "ACV") => &[
            ("R2", "1 mV (R2)"),
            ("R3", "10 mV (R3)"),
            ("R4", "100 mV (R4)"),
            ("R5", "1 V (R5)"),
            ("R6", "10 V (R6)"),
            ("R7", "100 V (R7)"),
            ("R8", "1000 V (R8)"),
        ],
        (true, "OHM-DCC") => &[
            ("R2", "10 Ω (R2)"),
            ("R3", "100 Ω (R3)"),
            ("R4", "1 kΩ (R4)"),
            ("R5", "10 kΩ (R5)"),
        ],
        (true, "OHM" | "OHM2W") => &[
            ("R0", "0 Ω Short (R0)"),
            ("R2", "10 Ω (R2)"),
            ("R3", "100 Ω (R3)"),
            ("R4", "1 kΩ (R4)"),
            ("R5", "10 kΩ (R5)"),
            ("R6", "100 kΩ (R6)"),
            ("R7", "1 MΩ (R7)"),
            ("R8", "10 MΩ (R8)"),
            ("R9", "100 MΩ (R9)"),
        ],
        (true, _) => &[
            ("R1", "100 µA (R1)"),
            ("R2", "1 mA (R2)"),
            ("R3", "10 mA (R3)"),
            ("R4", "100 mA (R4)"),
            ("R5", "1 A (R5)"),
        ],
    }
}

pub struct SequencerPanel;

impl SequencerPanel {
    fn mode_badge_for(
        mode: OperationMode,
        is_datron: bool,
        dmm: pandora_core::PrimaryReferenceDmm,
    ) -> &'static str {
        if mode == OperationMode::ArtifactAdjustment3458A {
            return match dmm {
                pandora_core::PrimaryReferenceDmm::Hp3458A => "ADJUST 3458A • ARTIFACT CAL",
                pandora_core::PrimaryReferenceDmm::Datron1281 => "ADJUST 1281 • SPECIAL INTERNAL",
                pandora_core::PrimaryReferenceDmm::Datron1271 => "ADJUST 1271 • SPECIAL INTERNAL",
                pandora_core::PrimaryReferenceDmm::Datron4950 => "ADJUST 4950 • CHAR & HISTORY",
                pandora_core::PrimaryReferenceDmm::Fluke8508a => "ADJUST 8508A • PER-RANGE",
                pandora_core::PrimaryReferenceDmm::Keithley2002 => "ADJUST 2002 • PER-RANGE",
                pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                    "ADJUST 2001 (+1801) • PER-RANGE"
                }
                pandora_core::PrimaryReferenceDmm::Keithley2182 => "ADJUST 2182A • PER-RANGE",
                pandora_core::PrimaryReferenceDmm::Keithley182 => "ADJUST 182 • PER-RANGE DDC",
                pandora_core::PrimaryReferenceDmm::Hp34420a => "ADJUST 34420A • PER-RANGE",
                pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => "ADJUST SDM3065X • PER-RANGE",
            };
        }
        if !is_datron {
            return match mode {
                OperationMode::BasicCalibration => match dmm {
                    pandora_core::PrimaryReferenceDmm::Hp3458A => "VERIFY • 3458A STD",
                    pandora_core::PrimaryReferenceDmm::Datron1281 => "VERIFY • 1281 STD",
                    pandora_core::PrimaryReferenceDmm::Datron1271 => "VERIFY • 1271 STD",
                    pandora_core::PrimaryReferenceDmm::Fluke8508a => "VERIFY • 8508A STD",
                    _ => "VERIFY • REF DMM",
                },
                _ => mode.badge(),
            };
        }
        match mode {
            OperationMode::BasicCalibration => "BASIC",
            OperationMode::ExtendedCalibration => "ADVANCED",
            OperationMode::DisciplinedCalibration => "DISCIPLINED",
            OperationMode::QuickCheck => "QUICK CHECK",
            OperationMode::ArtifactAdjustment57xx => "ADJUST 4708/4808 • W1 / C2",
            OperationMode::FullRangeAdjustment57xx => "ADJUST • SEC 8 AUTOCAL",
            OperationMode::ArtifactAdjustment3458A => "ADJUST DMM",
        }
    }

    fn mode_title_for(
        mode: OperationMode,
        is_datron: bool,
        dmm: pandora_core::PrimaryReferenceDmm,
    ) -> &'static str {
        if mode == OperationMode::ArtifactAdjustment3458A {
            return match dmm {
                pandora_core::PrimaryReferenceDmm::Hp3458A => "Artifact Adjustment for HP 3458A",
                pandora_core::PrimaryReferenceDmm::Datron1281 => {
                    "Special Internal & External Cal for Datron 1281"
                }
                pandora_core::PrimaryReferenceDmm::Datron1271 => {
                    "Special Internal & External Cal for Datron 1271"
                }
                pandora_core::PrimaryReferenceDmm::Datron4950 => {
                    "Characterization & History Cal for Datron 4950"
                }
                pandora_core::PrimaryReferenceDmm::Fluke8508a => {
                    "Manual Per-Range Adjustment for Fluke 8508A"
                }
                pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                    "Manual Per-Range Adjustment for Keithley 2001 (+1801)"
                }
                pandora_core::PrimaryReferenceDmm::Keithley2002 => {
                    "Manual Per-Range Adjustment for Keithley 2002"
                }
                pandora_core::PrimaryReferenceDmm::Hp34420a => {
                    "Manual Per-Range Adjustment for HP 34420A"
                }
                pandora_core::PrimaryReferenceDmm::Keithley2182 => {
                    "Manual Per-Range Adjustment for Keithley 2182 / 2182A"
                }
                pandora_core::PrimaryReferenceDmm::Keithley182 => {
                    "Manual Per-Range Adjustment for Keithley 182"
                }
                pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => {
                    "Manual Per-Range Adjustment for Siglent SDM3065X"
                }
            };
        }
        if !is_datron {
            return mode.title();
        }
        match mode {
            OperationMode::BasicCalibration => "Basic",
            OperationMode::ExtendedCalibration => "Advanced",
            OperationMode::DisciplinedCalibration => "Disciplined",
            OperationMode::QuickCheck => "Quick check",
            OperationMode::ArtifactAdjustment57xx => "Master Ref & Zero for 4708/4808",
            OperationMode::FullRangeAdjustment57xx => "Section 8 Autocal for 4708/4808",
            OperationMode::ArtifactAdjustment3458A => "Reference DMM Adjustment",
        }
    }

    fn mode_summary_for(
        mode: OperationMode,
        is_datron: bool,
        dmm: pandora_core::PrimaryReferenceDmm,
    ) -> &'static str {
        if mode == OperationMode::ArtifactAdjustment3458A {
            return match dmm {
                pandora_core::PrimaryReferenceDmm::Hp3458A => mode.summary(),
                pandora_core::PrimaryReferenceDmm::Datron1281
                | pandora_core::PrimaryReferenceDmm::Datron1271 => {
                    "Datron 1271/1281 Special Internal & External calibration: supports ENBCAL SPECIAL (optional CLRMEM SELF -> SRCE_CAL? -> *CAL?), guided external per-range standards, SELFCORR ON, and EXITCAL commit."
                }
                pandora_core::PrimaryReferenceDmm::Datron4950 => {
                    "Wavetek / Datron 4950 Multifunction Transfer Standard Characterization Adjustment: runs *CAL?, guided per-range primary standard characterization, EXITCAL commit, and persistent History Data Storage."
                }
                _ => {
                    "Guided manual per-range adjustment for the active Reference DMM: captures pre-adjustment backup, unlocks calibration NVM, steps through each enabled range with operator gates, and commits/re-locks NVM."
                }
            };
        }
        if !is_datron {
            return match mode {
                OperationMode::ArtifactAdjustment57xx => {
                    "Runs 5700/5720/5730A internal ZERO + external artifact adjustment (Fluke 732B 10 V, 742A-1 1 Ω, 742A-10k 10 kΩ). Captures mandatory EEPROM backup first and stops for approval before CAL_STORE."
                }
                OperationMode::FullRangeAdjustment57xx => {
                    "Runs internal ZERO + closed-loop range-by-range adjustment against the active reference DMM (`CAL_RNG` + `STORE`). Take an EEPROM backup in 8. Service & Backups before running."
                }
                _ => mode.summary(),
            };
        }
        match mode {
            OperationMode::BasicCalibration => "direct verification with REF and DUT",
            OperationMode::ExtendedCalibration => {
                "advanced verification with manual standards for best uncertainty"
            }
            OperationMode::DisciplinedCalibration => {
                "advanced verification with reference detector for improved uncertainty"
            }
            OperationMode::QuickCheck => "verify all steps for instruments and connections",
            OperationMode::ArtifactAdjustment57xx => {
                "Datron zero/precal (C3) and master reference (C2) adjustment (requires rear ENABLE key). Take a backup in 8. Service & Backups first."
            }
            OperationMode::FullRangeAdjustment57xx => {
                "Datron Section 8 range-by-range autocalibration (W1, C0..C5, I<stamp>). Take a backup in 8. Service & Backups first."
            }
            OperationMode::ArtifactAdjustment3458A => mode.summary(),
        }
    }

    fn show_mode_card(
        ui: &mut egui::Ui,
        pal: &Palette,
        selected: bool,
        mode: OperationMode,
        is_datron: bool,
        dmm: pandora_core::PrimaryReferenceDmm,
    ) -> bool {
        let fill = if selected {
            pal.accent_soft_bg
        } else {
            pal.card_bg
        };
        let stroke = if selected {
            Stroke::new(2.0_f32, pal.accent)
        } else {
            Stroke::new(1.0_f32, pal.border)
        };
        let is_verify_mode = !mode.writes_nvm();
        let badge_bg = match mode {
            OperationMode::BasicCalibration => pal.btn_start_fill(),
            OperationMode::ExtendedCalibration => pal.pass,
            OperationMode::DisciplinedCalibration => Color32::from_rgb(14, 116, 144),
            OperationMode::QuickCheck => pal.btn_warn_fill(),
            OperationMode::ArtifactAdjustment57xx => pal.btn_warn_fill(),
            OperationMode::FullRangeAdjustment57xx => pal.accent,
            OperationMode::ArtifactAdjustment3458A => Color32::from_rgb(124, 58, 237),
        };
        let badge_fg = Palette::contrast_fg(badge_bg);

        let resp = Frame::NONE
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(44.0);
                if is_verify_mode {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(Self::mode_title_for(mode, is_datron, dmm))
                                .size(16.5)
                                .strong()
                                .color(if selected {
                                    pal.accent_fg()
                                } else {
                                    pal.text_primary
                                }),
                        );
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(
                            ui,
                            Self::mode_badge_for(mode, is_datron, dmm),
                            badge_fg,
                            badge_bg,
                        );
                    });
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(Self::mode_title_for(mode, is_datron, dmm))
                                .size(13.8)
                                .strong()
                                .color(if selected {
                                    pal.accent_fg()
                                } else {
                                    pal.text_primary
                                }),
                        );
                    });
                }
            })
            .response
            .interact(egui::Sense::click());

        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp.clicked()
    }

    /// Wiring, backup and approval state for the selected adjustment mode.
    fn show_write_readiness(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        is_datron: bool,
    ) {
        let gated_store =
            !is_datron && app.config.operation_mode == OperationMode::ArtifactAdjustment57xx;
        let wiring = match &app.pending_gate {
            Some((_, OperatorGate::WiringChange { title, .. })) => {
                (format!("Waiting for you: {title}"), pal.weak)
            }
            _ => (
                "Prompted before each lead change".to_string(),
                pal.text_primary,
            ),
        };
        let backup_path = if app.config.operation_mode == OperationMode::ArtifactAdjustment3458A {
            app.last_meter_backup_path.as_ref()
        } else {
            app.last_cal_backup_path.as_ref()
        };
        let backup = match backup_path.and_then(|p| p.file_name()) {
            Some(name) => (format!("Saved: {}", name.to_string_lossy()), pal.good),
            None => (
                "None recorded since the app started (capture in 8. Service & Backups)".to_string(),
                pal.weak,
            ),
        };
        let write = if app.config.adjustment_dry_run {
            (
                "DRY-RUN MODE — 0 hardware commands, 0 NVM/EEPROM writes".to_string(),
                pal.accent_fg(),
            )
        } else {
            match &app.pending_gate {
                Some((_, OperatorGate::ConfirmCalStore { .. })) => (
                    "APPROVAL PENDING: calibration store".to_string(),
                    pal.hv_danger,
                ),
                Some(_) => ("Run is waiting for your answer".to_string(), pal.weak),
                None if gated_store => (
                    "Stops for your approval before CAL_STORE".to_string(),
                    pal.text_primary,
                ),
                None => (
                    "No commit approval in this mode: constants are written as the run proceeds"
                        .to_string(),
                    pal.weak,
                ),
            }
        };
        for (name, (value, color)) in [("Wiring", wiring), ("Backup", backup), ("Write", write)] {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{name}:")).strong());
                ui.label(RichText::new(value).color(color));
            });
        }
    }

    /// Segmented `Capture Stage: [ As-Found ] [ As-Returned ]` selector synced across
    /// `2. Calibration Settings`, `3. Test Point Protocol`, and `4. Results & Plots`.
    fn show_capture_stage_switch(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Capture Stage:")
                    .size(13.2)
                    .strong()
                    .color(pal.text_primary),
            );
            for stage in CaptureStageMode::ALL {
                let active = app.config.capture_stage == stage;
                let active_col = match stage {
                    CaptureStageMode::AsFound => pal.pass,
                    CaptureStageMode::AsReturned => pal.good,
                };
                let (fg, bg, stroke) = if active {
                    (
                        Color32::WHITE,
                        active_col,
                        Stroke::new(1.4_f32, active_col),
                    )
                } else {
                    (
                        pal.text_secondary,
                        pal.card_alt_bg,
                        Stroke::new(1.0_f32, pal.border),
                    )
                };
                let btn = egui::Button::new(RichText::new(stage.label()).size(12.8).strong().color(fg))
                    .fill(bg)
                    .stroke(stroke)
                    .min_size(egui::vec2(106.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add(btn)
                    .on_hover_text(match stage {
                        CaptureStageMode::AsFound => {
                            "Record captured calibration points as As-Found (initial verification prior to any adjustment)"
                        }
                        CaptureStageMode::AsReturned => {
                            "Record captured calibration points as As-Returned (post-adjustment verification merged onto matching points)"
                        }
                    })
                    .clicked()
                {
                    app.set_capture_stage(stage);
                }
            }
        });
    }

    /// Shared 40 px Run Control Bar used across `2. Calibration Settings`, `3. Test Point Protocol`, and `5. Adjustments`.
    /// Preserves existing `completed_results` on re-run (`#28`) and renders full-height `40 px` Pause/Resume (`#13`, `#14`).
    fn show_run_control_card(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        is_datron: bool,
        for_adjustments: bool,
        compact_protocol_bar: bool,
    ) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let is_running = app.phase_status.3;

            if for_adjustments {
                let dry_run = app.config.adjustment_dry_run;
                let dmm_unvalidated = app.config.operation_mode
                    == OperationMode::ArtifactAdjustment3458A
                    && !app.config.primary_dmm.oem_calibration_validated();
                let cal_unvalidated = app.config.operation_mode
                    != OperationMode::ArtifactAdjustment3458A
                    && !app.config.calibrator_family.oem_calibration_validated();
                if !dry_run && (dmm_unvalidated || cal_unvalidated) {
                    let target_lbl = if dmm_unvalidated {
                        app.config.primary_dmm.label()
                    } else {
                        app.config.calibrator_family.label()
                    };
                    let is_sim = if dmm_unvalidated {
                        matches!(
                            app.config.meter_endpoint,
                            pandora_transport::EndpointConfig::Simulated { .. }
                        )
                    } else {
                        matches!(
                            app.config.calibrator_endpoint,
                            pandora_transport::EndpointConfig::Simulated { .. }
                        )
                    };
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(if is_sim {
                            Color32::from_rgba_unmultiplied(217, 119, 6, 32)
                        } else {
                            Color32::from_rgba_unmultiplied(220, 38, 38, 38)
                        })
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            if is_sim { pal.weak } else { pal.bad },
                        ))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(if is_sim {
                                        format!(
                                            "DRY-RUN PREVIEW / SIMULATOR ONLY — {target_lbl} adjustment procedure is awaiting line-by-line OEM manual validation. Simulator preview is enabled; live GPIB hardware adjustment/NVM writes are blocked."
                                        )
                                    } else {
                                        format!(
                                            "BLOCKED ON LIVE HARDWARE (DRY-RUN PREVIEW ONLY) — {target_lbl} adjustment procedure has not yet completed line-by-line OEM manual validation. Enable Dry-Run Mode or switch the endpoint to Simulator to preview."
                                        )
                                    })
                                    .size(11.8)
                                    .strong()
                                    .color(if is_sim { pal.weak } else { pal.bad }),
                                );
                                if !is_sim
                                    && ui
                                        .button(
                                            RichText::new("Enable Dry-Run Mode")
                                                .strong()
                                                .color(pal.accent_fg()),
                                        )
                                        .clicked()
                                {
                                    app.config.adjustment_dry_run = true;
                                    app.sync_config_from_forms();
                                    app.simulated_adjustment_steps =
                                        simulate_adjustment_plan(&app.config);
                                }
                            });
                        });
                }
            }

            ui.horizontal_wrapped(|ui| {
                let dry_run_adj = for_adjustments && app.config.adjustment_dry_run;
                let base_start_lbl = if compact_protocol_bar {
                    match app.config.capture_stage {
                        CaptureStageMode::AsFound => "Start Calibration (As-Found)",
                        CaptureStageMode::AsReturned => "Start Calibration (As-Returned)",
                    }
                } else {
                    match (app.config.operation_mode, is_datron) {
                        (OperationMode::BasicCalibration, _) => "Start Basic Calibration",
                        (OperationMode::ExtendedCalibration, _) => "Start Advanced Calibration",
                        (OperationMode::DisciplinedCalibration, _) => "Start Disciplined Calibration",
                        (OperationMode::QuickCheck, _) => "Start Quick Check",
                        (OperationMode::ArtifactAdjustment57xx, true) => {
                            "Start 4708/4808 Master Ref Adj"
                        }
                        (OperationMode::ArtifactAdjustment57xx, false) => {
                            "Start 57xx Artifact Adjustment"
                        }
                        (OperationMode::FullRangeAdjustment57xx, true) => "Start Section 8 Autocal",
                        (OperationMode::FullRangeAdjustment57xx, false) => {
                            "Start 57xx Range Adjustment"
                        }
                        (OperationMode::ArtifactAdjustment3458A, _) => {
                            match app.config.primary_dmm {
                                pandora_core::PrimaryReferenceDmm::Hp3458A => {
                                    "Start 3458A Artifact Adjustment"
                                }
                                pandora_core::PrimaryReferenceDmm::Datron1281 => {
                                    "Start Datron 1281 Adjustment"
                                }
                                _ => "Start DMM Adjustment",
                            }
                        }
                    }
                };
                let start_lbl: String = if dry_run_adj {
                    format!(
                        "Run Dry-Run: {}",
                        base_start_lbl.trim_start_matches("Start ")
                    )
                } else {
                    base_start_lbl.to_string()
                };
                let dmm_dry_run_blocked = for_adjustments
                    && !dry_run_adj
                    && app.config.operation_mode == OperationMode::ArtifactAdjustment3458A
                    && !app.config.primary_dmm.oem_calibration_validated()
                    && !matches!(
                        app.config.meter_endpoint,
                        pandora_transport::EndpointConfig::Simulated { .. }
                    );
                let cal_dry_run_blocked = for_adjustments
                    && !dry_run_adj
                    && app.config.operation_mode != OperationMode::ArtifactAdjustment3458A
                    && !app.config.calibrator_family.oem_calibration_validated()
                    && !matches!(
                        app.config.calibrator_endpoint,
                        pandora_transport::EndpointConfig::Simulated { .. }
                    );
                let dry_run_blocked = dmm_dry_run_blocked || cal_dry_run_blocked;
                let can_start = !is_running
                    && app.service_op_progress.is_none()
                    && (!for_adjustments
                        || dry_run_adj
                        || (app.config.adjustments_unlocked && !dry_run_blocked));
                let start_fill = if dry_run_adj {
                    pal.accent
                } else if for_adjustments {
                    pal.btn_warn_fill()
                } else {
                    pal.btn_start_fill()
                };
                let start_btn = egui::Button::new(
                    RichText::new(&start_lbl)
                        .size(14.5)
                        .strong()
                        .color(Palette::contrast_fg(start_fill)),
                )
                .fill(start_fill)
                .min_size(egui::vec2(240.0, crate::theme::UNIFORM_CONTROL_HEIGHT));

                let start_resp = ui.add_enabled(can_start, start_btn).on_disabled_hover_text(
                    if for_adjustments && !dry_run_adj && !app.config.adjustments_unlocked {
                        "Locked: enable Dry-Run Mode above to preview safely, or enter the Adjustment Unlock Password to arm live NVM writes"
                    } else if for_adjustments && dry_run_blocked {
                        "Blocked on live hardware (Dry-Run Preview Only): awaiting OEM manual validation — enable Dry-Run Mode above or switch endpoint to Simulator"
                    } else {
                        "Wait for the active run or service operation to finish"
                    },
                );
                if start_resp.clicked() {
                    app.sync_config_from_forms();
                    app.persist_local_state();
                    let phases = app.selected_phases();
                    if phases.is_empty() {
                        app.push_log(
                            LogLevel::Warn,
                            "Select at least one procedure phase before starting.".to_string(),
                        );
                    } else {
                        app.clear_fault_toast_on_new_run();
                        app.aborted_banner = None;
                        app.campaign_paused = false;
                        app.channels.set_paused(false);
                        app.phase_status = (None, "Starting run".into(), 0.0, false);
                        // Non-destructive rerun (#28): keep existing completed_results & suncal_reports!
                        app.run_index_base = app.completed_results.len();
                        app.live_pre_samples.clear();
                        app.live_post_samples.clear();
                        app.sync_ial_context_to_config();
                        if dry_run_adj {
                            app.simulated_adjustment_steps =
                                simulate_adjustment_plan(&app.config);
                        } else {
                            app.active_workspace = crate::WorkspaceTab::BlockDiagram;
                        }
                        let _ = app.channels.cmd_tx.send(EngineCommand::StartCampaign {
                            config: app.config.clone(),
                            phases,
                        });
                    }
                }

                // Full-size 40 px Pause / Resume toggle button (#13, #14)
                let can_pause_or_resume = is_running || app.campaign_paused;
                let pause_lbl = if app.campaign_paused {
                    "▶ Resume"
                } else {
                    "⏸ Pause"
                };
                let (pause_fg, pause_fill, pause_stroke) = if app.campaign_paused {
                    (
                        Color32::WHITE,
                        Color32::from_rgb(217, 119, 6),
                        Stroke::new(1.5_f32, Color32::from_rgb(251, 191, 36)),
                    )
                } else if is_running {
                    (
                        if pal.is_dark {
                            Color32::from_rgb(254, 243, 199)
                        } else {
                            Color32::from_rgb(120, 53, 15)
                        },
                        if pal.is_dark {
                            Color32::from_rgb(78, 42, 14)
                        } else {
                            Color32::from_rgb(254, 243, 199)
                        },
                        Stroke::new(1.2_f32, pal.weak),
                    )
                } else {
                    (
                        pal.text_muted,
                        pal.card_alt_bg,
                        Stroke::new(1.0_f32, pal.border),
                    )
                };
                let pause_btn = egui::Button::new(
                    RichText::new(pause_lbl)
                        .size(14.0)
                        .strong()
                        .color(pause_fg),
                )
                .fill(pause_fill)
                .stroke(pause_stroke)
                .min_size(egui::vec2(172.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(can_pause_or_resume, pause_btn)
                    .on_hover_text(
                        "Finishes the active hardware measurement point cleanly and pauses until you click Resume",
                    )
                    .clicked()
                {
                    let next = !app.campaign_paused;
                    app.campaign_paused = next;
                    app.channels.set_paused(next);
                }

                let can_stop = is_running || app.campaign_paused;
                let stop_fill = if can_stop {
                    pal.btn_danger_fill()
                } else {
                    pal.card_alt_bg
                };
                let stop_fg = if can_stop {
                    Palette::contrast_fg(stop_fill)
                } else {
                    pal.text_muted
                };
                let stop_btn = egui::Button::new(
                    RichText::new(if is_datron {
                        "Stop & Standby (O0=)"
                    } else {
                        "Stop & Standby (STBY)"
                    })
                    .size(14.0)
                    .strong()
                    .color(stop_fg),
                )
                .fill(stop_fill)
                .min_size(egui::vec2(172.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui.add_enabled(can_stop, stop_btn).clicked() {
                    app.channels.trigger_emergency_standby();
                }

                if !compact_protocol_bar && !for_adjustments {
                    let proto_cnt = app.config.custom_points.iter().filter(|p| p.enabled).count();
                    let proto_btn = egui::Button::new(
                        RichText::new(format!("Test Points Editor ({proto_cnt})  ->"))
                            .size(13.2)
                            .strong()
                            .color(pal.accent_fg()),
                    )
                    .min_size(egui::vec2(210.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    if ui.add(proto_btn).clicked() {
                        app.active_workspace = WorkspaceTab::TestPointProtocol;
                    }
                }

                if !compact_protocol_bar {
                    let log_btn = egui::Button::new(
                        RichText::new("Save Debug Log (.log)")
                            .size(13.2)
                            .strong()
                            .color(pal.accent_fg()),
                    )
                    .min_size(egui::vec2(168.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    if ui
                        .add(log_btn)
                        .on_hover_text(
                            "Save full diagnostic log (.log) including endpoints, user tags, instrument state, fault log, and GPIB bus trace",
                        )
                        .clicked()
                    {
                        let _ = app.save_diagnostic_log_file();
                    }
                }

                let view_btn = egui::Button::new(
                    RichText::new(format!(
                        "Results & Plots ({} pts)  ->",
                        app.completed_results.len()
                    ))
                    .size(13.2)
                    .strong()
                    .color(pal.accent_fg()),
                )
                .min_size(egui::vec2(205.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui.add(view_btn).clicked() {
                    app.active_workspace = WorkspaceTab::GraphAndResults;
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Progress:").strong());
                ui.add(
                    egui::ProgressBar::new(app.phase_status.2.clamp(0.0, 1.0))
                        .text(&app.phase_status.1)
                        .animate(is_running)
                        .desired_width((ui.available_width() - 250.0).max(180.0)),
                );
                if app.campaign_paused {
                    draw_pill(ui, "⏸ PAUSED", Color32::WHITE, Color32::from_rgb(217, 119, 6));
                } else if let Some((ref lbl, rem, tot)) = app.settling_countdown {
                    draw_pill(
                        ui,
                        &format!("Settling {lbl}: {rem:.1}s / {tot:.0}s"),
                        Color32::WHITE,
                        pal.weak,
                    );
                }
            });

            if !compact_protocol_bar {
                if let Some(ref saved_log) = app.last_saved_debug_log {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, "SAVED LOG", Color32::WHITE, pal.good);
                        ui.monospace(saved_log.display().to_string());
                    });
                }
            }
        });
    }

    fn show_function_checkboxes(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        is_datron: bool,
    ) {
        let m3458a_on = app.config.has_reference_dmm();
        let dmm_lbl = app.config.primary_dmm.short_label();
        if !m3458a_on {
            app.fn_ohm = false;
            app.fn_ohm_2w = false;
        }
        let dcc_on = app.config.has_dcc_bridge();
        if !dcc_on {
            app.fn_ohm_dcc = false;
        }
        let ohm_disabled_tip = format!(
            "Fluke 5790A cannot measure resistance; enable a Reference DMM ({dmm_lbl}) in 1. Bench Connection for OHM / OHM 2W"
        );
        let dcc_disabled_tip = "Enable MIL 6010B DCC Resistance Bridge in 1. Bench Connection -> Optional Configurations for OHM-DCC";

        if app.is_fluke_5440_active() {
            app.fn_acv = false;
            app.fn_dci = false;
            app.fn_aci = false;
            app.fn_ohm = false;
            app.fn_ohm_2w = false;
            app.fn_ohm_dcc = false;
            ui.add_enabled(
                m3458a_on,
                egui::Checkbox::new(
                    &mut app.fn_dcv,
                    "DC Voltage (DCV)  —  Fluke 5440A/B (±1100 V OUTPUT, ±2.2 V DIVIDER; DCV-only)",
                ),
            );
            ui.add_enabled(
                m3458a_on && app.fn_dcv,
                egui::Checkbox::new(
                    &mut app.config.fluke_5440_divider_mode,
                    "Use 5440A/B Divided Output (DIVY) for points ≤ 2.2 V (prompts wiring gate)",
                ),
            )
            .on_hover_text(
                "Routes DCV points at or below ±2.2 V through the Fluke 5440A/B front-panel DIVIDED OUTPUT \
                 posts (0–220 mV at 0.01 µV res, 0.22–2.2 V at 0.1 µV res) using DIVY. The calibrator parks \
                 in STANDBY and prompts an operator wiring gate whenever switching between DIVIDED OUTPUT \
                 and normal OUTPUT (> 2.2 V).",
            );
            if app.config.fluke_5440_divider_mode && m3458a_on && app.fn_dcv {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new("5440A/B Gate Order:")
                            .size(12.0)
                            .color(pal.text_secondary),
                    );
                    ui.radio_value(
                        &mut app.config.fluke_5440_normal_output_first,
                        false,
                        "Divided Output (≤ 2.2 V) first",
                    );
                    ui.radio_value(
                        &mut app.config.fluke_5440_normal_output_first,
                        true,
                        "Normal Output (> 2.2 V) first",
                    );
                });
            }
            ui.label(
                RichText::new(
                    "Fluke 5440A/B is a DC voltage-only calibrator; AC, current, and resistance functions are deactivated.",
                )
                .size(11.8)
                .color(pal.text_muted),
            );
        } else if app.config.calibrator_family.is_ac_only() {
            app.fn_dcv = false;
            app.fn_dci = false;
            app.fn_ohm = false;
            app.fn_ohm_2w = false;
            app.fn_ohm_dcc = false;
            let ac_ref_on = m3458a_on || app.config.meter_5790a_endpoint.is_some();
            ui.add_enabled(
                ac_ref_on,
                egui::Checkbox::new(
                    &mut app.fn_acv,
                    "AC Voltage (ACV)  —  Datron 4200A (1 mV..1000 V, 10 Hz..1 MHz)",
                ),
            );
            ui.add_enabled(
                ac_ref_on && app.config.datron_opt_40_current,
                egui::Checkbox::new(
                    &mut app.fn_aci,
                    "AC Current (ACI)  —  Datron 4200A Option 30 (100 µA..1 A / 2 A max, 10 Hz..5 kHz)",
                ),
            );
            ui.label(
                RichText::new(
                    "Datron 4200A is an Autocal AC Standard (ACV/ACI only); DC and resistance functions are deactivated.",
                )
                .size(11.8)
                .color(pal.text_muted),
            );
        } else if app.is_fluke_5450a_active() {
            app.fn_dcv = false;
            app.fn_acv = false;
            app.fn_dci = false;
            app.fn_aci = false;
            ui.add_enabled(
                m3458a_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm,
                    "4-Wire Resistance (OHM)  —  SHORT + 17 cardinals (1 Ω .. 100 MΩ, VALUE; readback)",
                ),
            )
            .on_disabled_hover_text(&ohm_disabled_tip);
            ui.add_enabled(
                m3458a_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm_2w,
                    "2-Wire Resistance (OHM 2W)  —  SHORT + 1 Ω .. 100 MΩ (2W Comp OFF by default)",
                ),
            )
            .on_disabled_hover_text(&ohm_disabled_tip);
            ui.add_enabled(
                dcc_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm_dcc,
                    "Alternate 4-Wire Resistance via DCC (OHM-DCC)  —  1 Ω to 19 kΩ via MIL 6010B (no short)",
                ),
            )
            .on_disabled_hover_text(dcc_disabled_tip);
        } else if is_datron {
            ui.checkbox(&mut app.fn_dcv, "DC Voltage (DCV)  —  100 µV to 1000 V");
            if !m3458a_on && app.config.has_ac_transfer_standard() {
                ui.label(
                    RichText::new(
                        "   ↳ Reference DMM disabled: DCV points (>= 600 µV) are measured via Fluke 5790A.",
                    )
                    .size(12.0)
                    .color(pal.accent_fg()),
                );
            }
            ui.checkbox(
                &mut app.fn_acv,
                "AC Voltage (ACV)  —  10 mV to 1000 V (10 Hz – 1 MHz)",
            );
            ui.add_enabled(
                m3458a_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm,
                    "4-Wire Resistance (OHM)  —  0 Ω Short + 10 Ω to 100 MΩ",
                ),
            )
            .on_disabled_hover_text(&ohm_disabled_tip);
            ui.add_enabled(
                m3458a_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm_2w,
                    "2-Wire Resistance (OHM 2W)  —  0 Ω Short + 10 Ω to 100 MΩ",
                ),
            )
            .on_disabled_hover_text(&ohm_disabled_tip);
            ui.add_enabled(
                dcc_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm_dcc,
                    "Alternate 4-Wire Resistance via DCC (OHM-DCC)  —  10 Ω to 10 kΩ via MIL 6010B (no short)",
                ),
            )
            .on_disabled_hover_text(dcc_disabled_tip);
            ui.checkbox(
                &mut app.fn_dci,
                format!("DC Current (DCI)  —  Ascending 100 µA..1 A ({dmm_lbl} direct)"),
            );
            ui.checkbox(
                &mut app.fn_aci,
                format!("AC Current (ACI)  —  Ascending 100 µA..1 A ({dmm_lbl} direct)"),
            );
        } else {
            ui.checkbox(
                &mut app.fn_dcv,
                "DC Voltage (DCV)  —  220 mV to 1100 V ranges",
            );
            if !m3458a_on && app.config.has_ac_transfer_standard() {
                ui.label(
                    RichText::new(
                        "   ↳ Reference DMM disabled: DCV points (>= 600 µV) are measured via Fluke 5790A.",
                    )
                    .size(12.0)
                    .color(pal.accent_fg()),
                );
            }
            ui.checkbox(
                &mut app.fn_acv,
                "AC Voltage (ACV)  —  2.2 mV to 1100 V (10 Hz – 1 MHz)",
            );
            ui.add_enabled(
                m3458a_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm,
                    "4-Wire Resistance (OHM)  —  0 Ω Short to 100 MΩ",
                ),
            )
            .on_disabled_hover_text(&ohm_disabled_tip);
            ui.add_enabled(
                m3458a_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm_2w,
                    "2-Wire Resistance (OHM 2W)  —  0 Ω Short to 100 MΩ",
                ),
            )
            .on_disabled_hover_text(&ohm_disabled_tip);
            ui.add_enabled(
                dcc_on,
                egui::Checkbox::new(
                    &mut app.fn_ohm_dcc,
                    "Alternate 4-Wire Resistance via DCC (OHM-DCC)  —  1 Ω to 19 kΩ via MIL 6010B (no short)",
                ),
            )
            .on_disabled_hover_text(dcc_disabled_tip);
            ui.checkbox(
                &mut app.fn_dci,
                "DC Current (DCI)  —  Ascending 100 µA..2.2 A (+ 5725A 11 A)",
            );
            ui.checkbox(
                &mut app.fn_aci,
                "AC Current (ACI)  —  Ascending 100 µA..2.2 A (+ 5725A 11 A)",
            );
        }
        if !m3458a_on {
            ui.label(
                RichText::new(
                    "Note: Fluke 5790A cannot measure resistance; enable a Reference DMM in '1. Bench Connection' for OHM / OHM 2W.",
                )
                .size(12.0)
                .color(pal.text_muted),
            );
        }
    }

    /// Snaps a positive Y-axis half-span upward to a clean `1 - 1.5 - 2 - 3 - 5 - 7.5 - 10`
    /// decade step so live streaming plots never jitter or oscillate between frames.
    pub(crate) fn quantize_live_y_half_span(raw_half: f64) -> f64 {
        Self::quantize_live_y_half_span_min(raw_half, 0.5)
    }

    pub(crate) fn quantize_live_y_half_span_min(raw_half: f64, min_half: f64) -> f64 {
        let floor_v = if min_half.is_finite() && min_half > 0.0 {
            min_half
        } else {
            1e-6
        };
        let v = if raw_half.is_finite() {
            raw_half.abs().max(floor_v)
        } else {
            1.0_f64.max(floor_v)
        };
        let exp10 = 10.0_f64.powf(v.log10().floor());
        for m in [1.0, 1.5, 2.0, 3.0, 5.0, 7.5, 10.0] {
            let cand = m * exp10;
            if cand >= v - 1e-12 {
                return cand;
            }
        }
        10.0 * exp10
    }

    #[allow(dead_code)]
    fn show_inline_live_sample_strip(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let has_samples = !app.live_pre_samples.is_empty() || !app.live_post_samples.is_empty();
        if !app.phase_status.3 && !has_samples {
            return;
        }
        ui.add_space(10.0);
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            let first_sample = app
                .live_pre_samples
                .first()
                .or_else(|| app.live_post_samples.first());
            let label_trim = app.active_point_label.trim();
            let settling_zero_hint = first_sample.is_none()
                && (label_trim.starts_with("0 ")
                    || label_trim.starts_with("0.0 ")
                    || label_trim.starts_with("+0 ")
                    || label_trim.starts_with("-0 "));

            let zero_meta_opt = if let Some(s0) = first_sample {
                if s0.nominal.abs() <= 1e-15 {
                    let max_mag = app
                        .live_pre_samples
                        .iter()
                        .chain(app.live_post_samples.iter())
                        .map(|s| s.raw_reading.abs())
                        .fold(0.0_f64, f64::max);
                    Some(crate::panels::plots::zero_point_si_meta(
                        &s0.function,
                        &s0.point_label,
                        "",
                        s0.spec_ppm,
                        None,
                        max_mag,
                    ))
                } else {
                    None
                }
            } else if settling_zero_hint {
                let fn_guess = if label_trim.contains('Ω') || label_trim.to_ascii_uppercase().contains("OHM") {
                    "OHM"
                } else if label_trim.contains(" A") || label_trim.contains("µA") || label_trim.contains("mA") {
                    "DCI"
                } else {
                    "DCV"
                };
                Some(crate::panels::plots::zero_point_si_meta(
                    fn_guess,
                    label_trim,
                    "",
                    0.0,
                    None,
                    0.0,
                ))
            } else {
                None
            };

            let is_zero = zero_meta_opt.is_some();
            let (_zero_fs_si, spec_abs_si, z_scale, z_unit, z_dec) = zero_meta_opt
                .unwrap_or((1.0, 3.5e-6, 1.0, "µV".to_string(), 3));

            let cfg_expected = app
                .config
                .readings_per_point
                .saturating_add(app.config.discard_first_readings)
                .max(4);
            let mut target_n = cfg_expected;
            let mut spec_ppm = 0.0_f64;
            let mut max_abs_y = 0.0_f64;
            let mut kept_sum_y = 0.0_f64;
            let mut kept_cnt = 0usize;
            for s in app
                .live_pre_samples
                .iter()
                .chain(app.live_post_samples.iter())
            {
                target_n = target_n.max(s.target_samples).max(s.sample_index + 1);
                if s.spec_ppm.is_finite() && s.spec_ppm > 0.0 {
                    spec_ppm = spec_ppm.max(s.spec_ppm);
                }
                let y_val = if is_zero {
                    s.raw_reading / z_scale
                } else {
                    s.error_ppm
                };
                if y_val.is_finite() {
                    max_abs_y = max_abs_y.max(y_val.abs());
                    if s.stage != SampleStage::Settling {
                        kept_sum_y += y_val;
                        kept_cnt += 1;
                    }
                }
            }

            let spec_y = if is_zero {
                (spec_abs_si / z_scale).max(1e-9)
            } else {
                spec_ppm
            };
            let live_stat_str = if kept_cnt > 0 {
                let mean_y = kept_sum_y / (kept_cnt as f64);
                if is_zero {
                    format!(
                        "Zero Offset in {z_unit} • Mean: {mean_y:+.z_dec$} {z_unit} • ±Spec: ±{spec_y:.z_dec$} {z_unit}"
                    )
                } else if spec_y > 0.0 {
                    format!("Deviation in ppm • Mean: {mean_y:+.2} ppm • ±Spec: ±{spec_y:.2} ppm")
                } else {
                    format!("Deviation in ppm • Mean: {mean_y:+.2} ppm")
                }
            } else if is_zero {
                format!("Zero Offset in {z_unit} • ±Spec: ±{spec_y:.z_dec$} {z_unit}")
            } else {
                "Deviation in ppm".to_string()
            };

            // Strictly single-line header so wrapping never shifts the plot vertically during a run.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    let pt_title = if app.active_point_label.is_empty() {
                        if app.phase_status.3 {
                            "Settling / Preparing Point…"
                        } else {
                            "Active Point"
                        }
                    } else {
                        app.active_point_label.as_str()
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "Live Sample Readings — {pt_title} ({live_stat_str})"
                            ))
                            .size(13.5)
                            .strong()
                            .color(pal.text_secondary),
                        )
                        .truncate(),
                    );
                    if let Some(last) = app.completed_results.last() {
                        let st = last.post_stats.as_ref().unwrap_or(&last.pre_stats);
                        draw_pill(
                            ui,
                            &format!(
                                "Last: {} {} ({} • {:?})",
                                last.human_function_name(),
                                last.clean_test_point(false),
                                last.format_error_with_unit(st, false),
                                last.effective_grade()
                            ),
                            Color32::WHITE,
                            pal.grade_color(last.effective_grade()),
                        );
                    }
                },
            );

            let needed_half = if is_zero {
                let base_half = (spec_y * 1.30).max(1e-6);
                Self::quantize_live_y_half_span_min(base_half.max(max_abs_y * 1.20), 1e-6)
            } else {
                let base_half = if spec_y > 0.0 {
                    (spec_y * 1.30).max(0.5)
                } else {
                    1.0
                };
                Self::quantize_live_y_half_span(base_half.max(max_abs_y * 1.20))
            };

            // Ratchet Y half-span per active point so Y never shrinks or bounces mid-burst.
            let ratchet_id = egui::Id::new("seq_inline_live_y_ratchet");
            let ratchet_key = format!("{}|{}", app.active_point_label, is_zero);
            let y_half = ui.ctx().data_mut(|d| {
                let prev = d.get_temp::<(String, usize, f64)>(ratchet_id);
                let cur_count = app.live_pre_samples.len() + app.live_post_samples.len();
                let next_half = match prev {
                    Some((ref prev_lbl, prev_cnt, prev_h))
                        if prev_lbl == &ratchet_key && cur_count >= prev_cnt =>
                    {
                        prev_h.max(needed_half)
                    }
                    _ => needed_half,
                };
                d.insert_temp(ratchet_id, (ratchet_key, cur_count, next_half));
                next_half
            });

            let x_max = (target_n as f64) + 0.5;
            let spec_tick = (spec_y > 0.0).then_some(spec_y);
            let y_axis_unit = if is_zero {
                z_unit.clone()
            } else {
                "ppm".to_string()
            };
            let hover_unit = y_axis_unit.clone();
            let hover_spec = spec_y;
            let hover_dec = if is_zero { z_dec } else { 2 };

            let seq_plot_h = crate::theme::resizable_chart_height(
                ui,
                "seq_inline_live_plot_h",
                145.0,
                100.0,
                480.0,
            );
            crate::theme::with_subtle_plot_grid(ui, pal, |ui| {
                let base_fmt = crate::theme::bounded_dynamic_y_axis_formatter(spec_tick);
                let tick_unit = z_unit.clone();
                Plot::new("seq_inline_live_plot")
                    .height(seq_plot_h)
                    .auto_bounds([false, false])
                    .allow_scroll(false)
                    .allow_zoom(false)
                    .allow_drag(false)
                    .allow_boxed_zoom(false)
                    .show_grid([false, false])
                    .y_axis_min_width(if is_zero { 66.0 } else { 48.0 })
                    .x_axis_label("Sample Index [#]")
                    .y_axis_label(y_axis_unit)
                    .y_grid_spacer(crate::theme::bounded_dynamic_y_grid_spacer(
                        seq_plot_h, spec_tick,
                    ))
                    .y_axis_formatter(move |mark, range| {
                        let s = base_fmt(mark, range);
                        if is_zero {
                            format!("{s} {tick_unit}")
                        } else {
                            s
                        }
                    })
                    .label_formatter(move |name, pt| {
                        let idx = pt.x.round().max(1.0) as usize;
                        let val = pt.y;
                        let prefix = if name.is_empty() {
                            format!("Sample #{idx}")
                        } else {
                            format!("{name} • Sample #{idx}")
                        };
                        if is_zero {
                            format!(
                                "{prefix}\nZero Reading: {val:+.hover_dec$} {hover_unit} (±Spec: ±{hover_spec:.hover_dec$} {hover_unit})"
                            )
                        } else if hover_spec > 0.0 {
                            format!(
                                "{prefix}\nDeviation: {val:+.2} ppm (±Spec: ±{hover_spec:.2} ppm)"
                            )
                        } else {
                            format!("{prefix}\nDeviation: {val:+.2} ppm")
                        }
                    })
                    .show(ui, |plot_ui| {
                        plot_ui.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                            [0.5, -y_half],
                            [x_max, y_half],
                        ));
                        crate::theme::apply_standalone_axis_locks(plot_ui, "seq_inline_live_plot");
                        crate::theme::draw_subtle_grid_marks(plot_ui);
                        plot_ui.hline(
                            HLine::new(0.0)
                                .style(LineStyle::Dotted { spacing: 4.0 })
                                .color(pal.border_strong),
                        );
                        if spec_y > 0.0 {
                            let (pos_lbl, neg_lbl) = if is_zero {
                                (
                                    format!("+UUT Spec (+{spec_y:.z_dec$} {z_unit})"),
                                    format!("-UUT Spec (-{spec_y:.z_dec$} {z_unit})"),
                                )
                            } else {
                                ("+UUT Spec".to_string(), "-UUT Spec".to_string())
                            };
                            plot_ui.hline(
                                HLine::new(spec_y)
                                    .style(LineStyle::Dashed { length: 6.0 })
                                    .color(pal.bad)
                                    .name(pos_lbl),
                            );
                            plot_ui.hline(
                                HLine::new(-spec_y)
                                    .style(LineStyle::Dashed { length: 6.0 })
                                    .color(pal.bad)
                                    .name(neg_lbl),
                            );
                        }
                        if !app.live_pre_samples.is_empty() {
                            let rej_pts: Vec<[f64; 2]> = app
                                .live_pre_samples
                                .iter()
                                .filter(|s| s.stage == SampleStage::Settling)
                                .map(|s| {
                                    let y = if is_zero {
                                        s.raw_reading / z_scale
                                    } else {
                                        s.error_ppm
                                    };
                                    [(s.sample_index + 1) as f64, y]
                                })
                                .collect();
                            let pre_pts: Vec<[f64; 2]> = app
                                .live_pre_samples
                                .iter()
                                .filter(|s| s.stage != SampleStage::Settling)
                                .map(|s| {
                                    let y = if is_zero {
                                        s.raw_reading / z_scale
                                    } else {
                                        s.error_ppm
                                    };
                                    [(s.sample_index + 1) as f64, y]
                                })
                                .collect();
                            if !rej_pts.is_empty() {
                                plot_ui.line(
                                    Line::new(rej_pts.clone())
                                        .style(LineStyle::Dashed { length: 4.0 })
                                        .name("Rejected Settling")
                                        .color(pal.text_muted),
                                );
                                plot_ui.points(
                                    Points::new(rej_pts).radius(3.5_f32).color(pal.text_muted),
                                );
                            }
                            if !pre_pts.is_empty() {
                                let pre_name = if is_zero {
                                    format!("As-Found [{z_unit}]")
                                } else {
                                    "As-Found [ppm]".to_string()
                                };
                                plot_ui.line(
                                    Line::new(pre_pts.clone())
                                        .name(pre_name)
                                        .color(pal.pass),
                                );
                                plot_ui
                                    .points(Points::new(pre_pts).radius(4.0_f32).color(pal.pass));
                            }
                        }
                        if !app.live_post_samples.is_empty() {
                            let post_pts: Vec<[f64; 2]> = app
                                .live_post_samples
                                .iter()
                                .map(|s| {
                                    let y = if is_zero {
                                        s.raw_reading / z_scale
                                    } else {
                                        s.error_ppm
                                    };
                                    [(s.sample_index + 1) as f64, y]
                                })
                                .collect();
                            let post_name = if is_zero {
                                format!("As-Returned [{z_unit}]")
                            } else {
                                "As-Returned [ppm]".to_string()
                            };
                            plot_ui.line(
                                Line::new(post_pts.clone())
                                    .name(post_name)
                                    .color(pal.good),
                            );
                            plot_ui.points(Points::new(post_pts).radius(4.0_f32).color(pal.good));
                        }
                    });
            });
            {
                use crate::theme::LegendGlyph;
                let mut entries: Vec<(LegendGlyph, &str)> = Vec::new();
                if spec_y > 0.0 {
                    entries.push((LegendGlyph::DashedLine(pal.bad), "±UUT Spec"));
                }
                entries.push((LegendGlyph::FilledCircle(pal.pass), "As-Found"));
                if !app.live_post_samples.is_empty() {
                    entries.push((LegendGlyph::FilledCircle(pal.good), "As-Returned"));
                }
                if app
                    .live_pre_samples
                    .iter()
                    .any(|s| s.stage == SampleStage::Settling)
                {
                    entries.push((LegendGlyph::DashedLine(pal.text_muted), "Rejected Settling"));
                }
                ui.add_space(2.0);
                crate::theme::draw_external_legend(ui, pal, &entries);
            }
            crate::theme::resizable_chart_handle(
                ui,
                "seq_inline_live_plot_h",
                145.0,
                100.0,
                480.0,
                pal,
            );
        });
    }

    /// Backwards-compatible alias delegating to `show_calibration_settings`.
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        Self::show_calibration_settings(app, ui, pal);
    }

    /// Workspace 2: `Calibration Parameters` (read-only BIPM/GUM calibration parameters & specifications).
    pub fn show_calibration_settings(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let is_datron =
            app.flavor == crate::AppFlavor::Datron4708 || app.config.calibrator_family.is_datron();

        egui::ScrollArea::vertical()
            .id_salt("cal_settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Calibration Parameters")
                        .size(28.0)
                        .strong()
                        .color(pal.accent_fg()),
                );
                ui.label(
                    RichText::new(
                        "Metrology-standard terminology used here, with calibration involving measuring source against the reference instrument. No adjustment are performed by running experiments with this page",
                    )
                    .color(pal.text_secondary),
                );
                ui.add_space(10.0);

                // 1. Capture Stage Selector (Start / Pause / Stop & Standby live in the left rail)
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    Self::show_capture_stage_switch(app, ui, pal);
                });

                ui.add_space(10.0);

                // 2. Read-Only Calibration Mode Selector (Basic vs Extended)
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("CALIBRATION MODE • read-only (zero NVM writes)")
                            .size(13.0)
                            .strong()
                            .color(pal.good),
                    );
                    ui.add_space(4.0);
                    ui.columns(4, |cols| {
                        for (idx, mode) in [
                            OperationMode::BasicCalibration,
                            OperationMode::DisciplinedCalibration,
                            OperationMode::ExtendedCalibration,
                            OperationMode::QuickCheck,
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let selected = app.config.operation_mode == mode;
                            if Self::show_mode_card(
                                &mut cols[idx],
                                pal,
                                selected,
                                mode,
                                is_datron,
                                app.config.primary_dmm,
                            )
                            {
                                app.apply_operation_mode(mode);
                            }
                        }
                    });
                    if app.config.operation_mode == OperationMode::DisciplinedCalibration {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Transfer Method:").strong().size(12.0));
                            egui::ComboBox::from_id_salt("disciplined_transfer_mode_cb")
                                .width(210.0)
                                .selected_text(app.config.disciplined_transfer_mode.label())
                                .show_ui(ui, |ui| {
                                    for tm in pandora_core::DisciplinedTransferMode::ALL {
                                        ui.selectable_value(
                                            &mut app.config.disciplined_transfer_mode,
                                            tm,
                                            tm.label(),
                                        );
                                    }
                                });
                            ui.add_space(10.0);
                            ui.label(RichText::new("DUT DMM:").strong().size(12.0));
                            egui::ComboBox::from_id_salt("disciplined_dut_dmm_cb")
                                .width(190.0)
                                .selected_text(app.config.disciplined_dut_dmm.label())
                                .show_ui(ui, |ui| {
                                    for dmm in pandora_core::PrimaryReferenceDmm::ALL {
                                        ui.selectable_value(
                                            &mut app.config.disciplined_dut_dmm,
                                            dmm,
                                            dmm.label(),
                                        );
                                    }
                                });
                            ui.add_space(10.0);
                            ui.label(RichText::new("Roles:").strong().size(12.0));
                            egui::ComboBox::from_id_salt("disciplined_role_assignment_cb")
                                .width(245.0)
                                .selected_text(app.config.disciplined_role_assignment.label())
                                .show_ui(ui, |ui| {
                                    for role in pandora_core::DisciplinedRoleAssignment::ALL {
                                        ui.selectable_value(
                                            &mut app.config.disciplined_role_assignment,
                                            role,
                                            role.label(),
                                        );
                                    }
                                });
                        });
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(Self::mode_summary_for(
                            app.config.operation_mode,
                            is_datron,
                            app.config.primary_dmm,
                        ))
                            .size(12.5)
                            .color(pal.text_secondary),
                    );
                });

                ui.add_space(10.0);

                // 3. Two-Column Calibration Settings Cards (equalized height to fill empty space)
                //    In Novice Mode, "Reference Measurement & Bus Timing" is hidden so Function Suites uses full width.
                let setup_columns = if app.novice_mode {
                    1
                } else if ui.available_width() >= 1400.0 {
                    2
                } else {
                    1
                };
                let seq_pair_h_id = egui::Id::new("seq_two_col_settings_h");
                let prev_seq_pair_h: f32 = if setup_columns == 2 {
                    ui.ctx()
                        .data(|d| d.get_temp::<f32>(seq_pair_h_id))
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                let mut left_col_natural_h = 0.0_f32;
                let mut right_col_natural_h = 0.0_f32;
                ui.columns(setup_columns, |cols| {
                    // Left Column: Function Suites, 5790A Transfer, Extended Standards & HV Lock
                    card_frame(pal).show(&mut cols[0], |ui| {
                        ui.set_width(ui.available_width());
                        let left_inner = ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Function Suites & Safety Interlocks")
                                    .size(16.0)
                                    .strong(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("DCV + OHM").clicked() {
                                        app.fn_dcv = true;
                                        app.fn_acv = false;
                                        app.fn_ohm = app.config.has_reference_dmm();
                                        app.fn_ohm_2w = false;
                                        app.fn_ohm_dcc = false;
                                        app.fn_dci = false;
                                        app.fn_aci = false;
                                    }
                                    if ui.button("All Available").clicked() {
                                        app.fn_dcv = true;
                                        app.fn_acv = true;
                                        app.fn_ohm = app.config.has_reference_dmm();
                                        app.fn_ohm_2w = app.config.has_reference_dmm();
                                        app.fn_ohm_dcc = app.config.has_dcc_bridge();
                                        app.fn_dci = true;
                                        app.fn_aci = true;
                                    }
                                },
                            );
                        });
                        ui.add_space(6.0);

                        ui.horizontal_wrapped(|ui| {
                            ui.label(if is_datron {
                                "Datron Model:"
                            } else {
                                "Calibrator Family:"
                            });
                            let mut picked_fam = app.config.calibrator_family;
                            crate::theme::combo_box("seq_calibrator_family")
                                .selected_text(app.config.calibrator_family.label())
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    for fam in CalibratorFamily::ALL {
                                        if app.flavor == crate::AppFlavor::Datron4708
                                            && fam.is_fluke()
                                        {
                                            continue;
                                        }
                                        if app.flavor == crate::AppFlavor::Cal57xx
                                            && fam.is_datron()
                                        {
                                            continue;
                                        }
                                        ui.selectable_value(&mut picked_fam, fam, fam.label());
                                    }
                                });
                            if picked_fam != app.config.calibrator_family {
                                app.switch_calibrator_family(picked_fam);
                            }
                            if ui
                                .button("Model Reference & Manuals ->")
                                .on_hover_text(
                                    "Open integrated help for the selected calibrator model, installed options, and reference standards",
                                )
                                .clicked()
                            {
                                app.wiring_guide_tab = 12;
                                app.wiring_guide_modal_open = true;
                            }
                        });

                        if is_datron {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new("Installed Options:")
                                        .size(12.2)
                                        .color(pal.text_secondary),
                                );
                                if app.config.calibrator_family == CalibratorFamily::Datron4200A {
                                    app.config.datron_opt_20_acv = true;
                                    app.config.datron_opt_50_resistance = false;
                                    app.config.datron_opt_60_current_10a = false;
                                    app.config.datron_opt_70_wideband = false;
                                    ui.checkbox(
                                        &mut app.config.datron_opt_30_hv_1000v,
                                        "Opt 10 (1000 V ACV)",
                                    )
                                    .on_hover_text(
                                        "4200A Option 10: 1000 V High-Voltage AC range (45 Hz..100 kHz, up to 1100 V)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.datron_opt_40_current,
                                        "Opt 30 (AC Current 100 µA..1 A)",
                                    )
                                    .on_hover_text(
                                        "4200A Option 30: AC Current function (100 µA..1 A / 2 A max, 10 Hz..5 kHz)",
                                    );
                                } else if app.config.calibrator_family == CalibratorFamily::Datron4708 {
                                    ui.checkbox(&mut app.config.datron_opt_20_acv, "Opt 20 (ACV)")
                                        .on_hover_text("4708 Option 20: AC Voltage 1 mV..1000 V");
                                    let mut opt30_4708 = app.config.datron_opt_40_current
                                        || app.config.datron_opt_50_resistance;
                                    if ui
                                        .checkbox(&mut opt30_4708, "Opt 30 (DCI/ACI + Ohms)")
                                        .on_hover_text(
                                            "4708 Option 30 bundles DCI/ACI (100 uA..1 A) and Resistance (10 Ohm..100 MOhm)",
                                        )
                                        .changed()
                                    {
                                        app.config.datron_opt_40_current = opt30_4708;
                                        app.config.datron_opt_50_resistance = opt30_4708;
                                    }
                                    ui.checkbox(
                                        &mut app.config.datron_opt_60_current_10a,
                                        "Model 4600 Slave (10 A / R6)",
                                    )
                                    .on_hover_text(
                                        "Datron 4600 Transconductance Amplifier in Slave mode (R6, up to ±11 A / 20 kHz, requires 4708 fw >= 5.00 + Opt 30 + rear LEMO/D-sub cables)",
                                    );
                                } else {
                                    ui.checkbox(&mut app.config.datron_opt_20_acv, "Opt 20 (ACV)");
                                    ui.checkbox(
                                        &mut app.config.datron_opt_30_hv_1000v,
                                        "Opt 30 (1000 V)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.datron_opt_40_current,
                                        "Opt 40 (I <= 2 A)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.datron_opt_50_resistance,
                                        "Opt 50 (Ohms)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.datron_opt_60_current_10a,
                                        "Opt 60 (4600 10 A)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.datron_opt_70_wideband,
                                        "Opt 70 (Wideband)",
                                    );
                                }
                            });
                        }
                            if is_datron {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("External 4600 Solo Mode:")
                                            .size(12.2)
                                            .color(pal.text_secondary),
                                    );
                                    let mut solo_on = app.config.current_post.is_datron_4600_solo();
                                    if ui
                                        .checkbox(
                                            &mut solo_on,
                                            "Datron 4600 Solo (1 A/V standalone, <= 11 A)",
                                        )
                                        .on_hover_text(
                                            "Host calibrator drives 0..±11 V DC / 0.9..11 V AC into 4600 HI/LO INPUT (4W Remote Sense ON, Local Guard). Enforces hard |V_ref| <= 11.0 V software clamp.",
                                        )
                                        .changed()
                                    {
                                        app.config.current_post = if solo_on {
                                            CurrentPostChoice::Datron4600Solo
                                        } else {
                                            CurrentPostChoice::Aux
                                        };
                                    }
                                    if app.config.current_post.is_datron_4600_solo() {
                                        draw_pill(ui, "|V_ref| <= 11.0 V CLAMP", Color32::WHITE, Color32::from_rgb(217, 119, 6));
                                        ui.label(
                                            RichText::new(
                                                "Manual 4600 front-panel output ON/OFF • <= 2 V compliance • Bond Load LO -> 4600 INPUT GND for AC",
                                            )
                                            .size(11.6)
                                            .color(pal.text_muted),
                                        );
                                    }
                                });
                            }
                        ui.add_space(4.0);

                        Self::show_function_checkboxes(app, ui, pal, is_datron);

                        let active_dmm_label = app.config.primary_dmm.label();
                        let active_dmm_short = app.config.primary_dmm.short_label();
                        let show_5790a_alt = app.config.has_ac_transfer_standard()
                            && !app.config.calibrator_family.is_dcv_only()
                            && !app.config.calibrator_family.is_resistance_only();
                        if !show_5790a_alt {
                            app.config.use_5790a_for_acv = false;
                            app.config.use_5790a_for_aci = false;
                        }
                        if show_5790a_alt {
                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(4.0);
                            let _c_acv = ui
                                .checkbox(
                                    &mut app.config.use_5790a_for_acv,
                                    if is_datron {
                                        "Alternate ACV via Fluke 5790A — 10 mV to 1000 V (10 Hz - 1 MHz)"
                                    } else {
                                        "Alternate ACV via Fluke 5790A — 2.2 mV to 1100 V (10 Hz - 1 MHz)"
                                    },
                                )
                                .on_hover_text(format!(
                                    "Runs the Alternate ACV suite on the Fluke 5790A / 5790B independently of standard {active_dmm_label} ACV (you can enable either or both)."
                                ));
                            let _c_aci = ui
                                .checkbox(
                                    &mut app.config.use_5790a_for_aci,
                                    if is_datron {
                                        "Alternate ACI via Fluke 5790A — 100 µA to 1 A (10 A Opt 60) via A40B"
                                    } else {
                                        "Alternate ACI via Fluke 5790A — 220 µA to 2.2 A (11 A) via A40B"
                                    },
                                )
                                .on_hover_text(format!(
                                    "Runs the Alternate ACI suite across an A40B shunt on the Fluke 5790A / 5790B independently of standard {active_dmm_label} ACI (you can enable either or both)."
                                ));
                            if app.config.use_5790a_for_acv || app.config.use_5790a_for_aci {
                                ui.add_space(4.0);
                                ui.checkbox(
                                    &mut app.config.keep_source_alive_5790a,
                                    "Do not turn off source (1 mV keep-alive between 5790A AC points)",
                                )
                                .on_hover_text(
                                    "Suppresses dropping the calibrator to STBY between Alternate 5790A ACV/ACI points; holds a 1 mV low-potential output during range/frequency transitions so cables do not float.",
                                );
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(
                                            "↳ 5790A AC Standard active: granular wide-band ACV/ACI frequency points can be customized in 'Test Points Editor'.",
                                        )
                                        .size(12.0)
                                        .color(pal.accent_fg()),
                                    );
                                    if ui
                                        .button("Load 5790A Granular ACV/ACI -> Custom")
                                        .clicked()
                                    {
                                        let has_5725a = app
                                            .calibrator_state
                                            .as_ref()
                                            .is_some_and(|c| c.boost_5725a)
                                            || app.config.current_post
                                                == CurrentPostChoice::Boost5725A;
                                        app.config.custom_points =
                                            default_editable_points_for_5790a_ac(
                                                is_datron,
                                                app.config.calibrator_family,
                                                has_5725a,
                                            );
                                        app.config.point_profile =
                                            VerificationPointProfile::CustomTable;
                                        app.active_workspace = WorkspaceTab::TestPointProtocol;
                                    }
                                });
                            }
                        }

                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(
                                &mut app.config.ext_guard_enabled,
                                if is_datron {
                                    "Remote Guard (G1=)"
                                } else {
                                    "External Guard (EXTGUARD ON)"
                                },
                            )
                            .on_hover_text(if is_datron {
                                "Enable Datron remote guard (`G1=`) only when driving an external guard shield"
                            } else {
                                "Fluke Service Manual shielded DCV / 4W Ohms / 5790A ACV leave 57xx EXTGUARD OFF; check only when driving external guard via V-GUARD"
                            });
                        });

                        if app.config.operation_mode == OperationMode::ExtendedCalibration {
                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Extended Calibration Standards & Uncertainties")
                                    .strong(),
                            );
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(
                                    &mut app.config.extended_standards.use_752a_hv_dcv,
                                    format!("Fluke 752A + {active_dmm_short}/Null (HV DCV):"),
                                );
                                ui.add_enabled(
                                    app.config.extended_standards.use_752a_hv_dcv,
                                    egui::DragValue::new(
                                        &mut app.config.extended_standards.dcv_752a_uncert_ppm,
                                    )
                                    .speed(0.1)
                                    .range(0.1..=50.0)
                                    .fixed_decimals(2)
                                    .suffix(" ppm"),
                                );
                            });
                            if show_5790a_alt {
                                ui.horizontal_wrapped(|ui| {
                                    let acv_ceil_v = match app.config.primary_dmm {
                                        PrimaryReferenceDmm::Hp3458A => 700,
                                        PrimaryReferenceDmm::Keithley2001
                                        | PrimaryReferenceDmm::Keithley2002
                                        | PrimaryReferenceDmm::SiglentSdm3065x => 750,
                                        _ => 1000,
                                    };
                                    ui.checkbox(
                                        &mut app.config.extended_standards.use_5790a_acv,
                                        format!(
                                            "Fluke 5790A AC Note (>{acv_ceil_v} V manual; <={acv_ceil_v} V via {active_dmm_short}):"
                                        ),
                                    )
                                    .on_hover_text(format!(
                                        "Automated GPIB ACV measurements run on {active_dmm_label} within {acv_ceil_v} V RMS using its published specs; >{acv_ceil_v} V AC points are marked for manual 5790A readout."
                                    ));
                                    ui.add_enabled(
                                        app.config.extended_standards.use_5790a_acv,
                                        egui::DragValue::new(
                                            &mut app.config.extended_standards.acv_5790a_uncert_ppm,
                                        )
                                        .speed(0.5)
                                        .range(1.0..=500.0)
                                        .fixed_decimals(1)
                                        .suffix(" ppm"),
                                    );
                                });
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(
                                    &mut app.config.extended_standards.use_fixed_current_shunts,
                                    "Fixed Resistors / Shunts (DCI/ACI/5725A):",
                                );
                                ui.add_enabled(
                                    app.config.extended_standards.use_fixed_current_shunts,
                                    egui::DragValue::new(
                                        &mut app
                                            .config
                                            .extended_standards
                                            .high_current_shunt_ohms,
                                    )
                                    .speed(0.01)
                                    .range(
                                        crate::limits::HIGH_CURRENT_SHUNT_OHMS_MIN
                                            ..=crate::limits::HIGH_CURRENT_SHUNT_OHMS_MAX,
                                    )
                                    .suffix(" Ω"),
                                );
                                ui.add_enabled(
                                    app.config.extended_standards.use_fixed_current_shunts,
                                    egui::DragValue::new(
                                        &mut app
                                            .config
                                            .extended_standards
                                            .current_shunt_uncert_ppm,
                                    )
                                    .speed(0.5)
                                    .range(0.5..=500.0)
                                    .fixed_decimals(1)
                                    .suffix(" ppm"),
                                );
                            });
                        }

                        ui.add_space(8.0);
                        Frame::NONE
                            .fill(pal.card_alt_bg)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.checkbox(
                                    &mut app.config.dont_stop_on_faults,
                                    RichText::new("Don't stop with faults or errors (Diagnostics mode)")
                                        .color(pal.text_secondary),
                                )
                                .on_hover_text(
                                    "Session-only (OFF by default on launch). Applies globally to Verification, AC Flatness, Linearity, and Diagnostics until the app is closed.",
                                );
                            });
                        });
                        left_col_natural_h = left_inner.response.rect.height();
                        if prev_seq_pair_h > left_col_natural_h {
                            ui.allocate_space(egui::vec2(
                                0.0,
                                prev_seq_pair_h - left_col_natural_h,
                            ));
                        }
                    });

                    // Right Column: Reference Measurement, Cable Harness & Bus Timing (hidden in Novice Mode)
                    if !app.novice_mode {
                    card_frame(pal).show(&mut cols[setup_columns - 1], |ui| {
                        ui.set_width(ui.available_width());
                        let right_inner = ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Reference Measurement & Bus Timing")
                                .size(16.0)
                                .strong(),
                        );
                        ui.add_space(6.0);

                        egui::Grid::new("seq_metrology_grid")
                            .num_columns(2)
                            .spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                if matches!(
                                    app.config.calibrator_family,
                                    pandora_core::CalibratorFamily::Fluke5700A
                                        | pandora_core::CalibratorFamily::Fluke5700Aep
                                        | pandora_core::CalibratorFamily::Fluke5720A
                                        | pandora_core::CalibratorFamily::Fluke5730A
                                ) {
                                    ui.label("Current Output Post:");
                                    crate::theme::combo_box("seq_current_post_combo")
                                        .selected_text(app.config.current_post.short_label())
                                        .show_ui(ui, |ui| {
                                            for post in CurrentPostChoice::ALL {
                                                ui.selectable_value(
                                                    &mut app.config.current_post,
                                                    post,
                                                    post.label(),
                                                );
                                            }
                                        });
                                    ui.end_row();
                                }
                                let dmm_kind = app.config.primary_dmm;
                                let dmm_lbl = dmm_kind.short_label();
                                if dmm_kind == PrimaryReferenceDmm::Hp3458A
                                    && app.config.has_reference_dmm()
                                {
                                    ui.label("Pre-Run ACAL (HP 3458A):");
                                    crate::theme::combo_box("seq_pre_run_acal_3458a_cb")
                                        .selected_text(app.config.pre_run_acal_3458a.short_label())
                                        .width(210.0)
                                        .show_ui(ui, |ui| {
                                            for mode in pandora_core::protocol::PreRunAcal3458A::ALL
                                            {
                                                ui.selectable_value(
                                                    &mut app.config.pre_run_acal_3458a,
                                                    mode,
                                                    mode.label(),
                                                );
                                            }
                                        });
                                    ui.end_row();
                                }
                                let has_ref_dmm = app.config.has_reference_dmm();
                                let has_mil6010b = app.config.has_dcc_bridge();
                                let bridge_only_bench = !has_ref_dmm && has_mil6010b;
                                let dmm_int_kind = pandora_core::dmm_integration_kind(dmm_kind);
                                let nplc_applicable = has_ref_dmm
                                    && app.config.point_profile
                                        != VerificationPointProfile::Fluke5790AAcv
                                    && matches!(
                                        dmm_int_kind,
                                        pandora_core::DmmIntegrationKind::Nplc { .. }
                                    );
                                if !bridge_only_bench {
                                    match dmm_int_kind {
                                        pandora_core::DmmIntegrationKind::Nplc {
                                            min: nplc_min,
                                            max: nplc_max,
                                            presets,
                                            ..
                                        } => {
                                            ui.label(
                                                RichText::new(format!("{dmm_lbl} Integration:"))
                                                    .color(if nplc_applicable {
                                                        pal.text_primary
                                                    } else {
                                                        pal.text_muted
                                                    }),
                                            );
                                            ui.add_enabled_ui(nplc_applicable, |ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    let nplc_ref: &mut f64 = match dmm_kind {
                                                        PrimaryReferenceDmm::Keithley2002 => {
                                                            &mut app.config.keithley2002_nplc
                                                        }
                                                        PrimaryReferenceDmm::Keithley2001 => {
                                                            &mut app.config.keithley2001_nplc
                                                        }
                                                        PrimaryReferenceDmm::Hp34420a => {
                                                            &mut app.config.hp34420a_nplc
                                                        }
                                                        PrimaryReferenceDmm::SiglentSdm3065x => {
                                                            &mut app.config.siglent_sdm3065x_nplc
                                                        }
                                                        _ => &mut app.config.nplc,
                                                    };
                                                    *nplc_ref = nplc_ref.clamp(nplc_min, nplc_max);
                                                    ui.add(
                                                        egui::DragValue::new(nplc_ref)
                                                            .speed(0.5)
                                                            .range(nplc_min..=nplc_max)
                                                            .fixed_decimals(3)
                                                            .suffix(" NPLC"),
                                                    );
                                                    for &(preset, lbl) in presets {
                                                        let active =
                                                            (*nplc_ref - preset).abs() < 1e-4;
                                                        if ui
                                                            .selectable_label(active, lbl)
                                                            .clicked()
                                                        {
                                                            *nplc_ref = preset;
                                                        }
                                                    }
                                                    if dmm_kind != PrimaryReferenceDmm::Hp3458A {
                                                        app.config.nplc = *nplc_ref;
                                                    }
                                                });
                                            })
                                            .response
                                            .on_disabled_hover_text(
                                                "NPLC applies to NPLC-based Reference DMMs (not used by Fluke 5790A / 5790B)",
                                            );
                                            ui.end_row();
                                        }
                                        pandora_core::DmmIntegrationKind::Resolution { .. } => {
                                            ui.label(
                                                RichText::new(format!("{dmm_lbl} Resolution:"))
                                                    .color(if has_ref_dmm {
                                                        pal.text_primary
                                                    } else {
                                                        pal.text_muted
                                                    }),
                                            );
                                            ui.add_enabled_ui(has_ref_dmm, |ui| {
                                                ui.horizontal_wrapped(|ui| match dmm_kind {
                                                    PrimaryReferenceDmm::Fluke8508a => {
                                                        for r in pandora_instruments::Fluke8508aResolution::ALL {
                                                            ui.selectable_value(
                                                                &mut app.config.fluke8508a_resolution,
                                                                r,
                                                                r.short_label(),
                                                            );
                                                        }
                                                    }
                                                    PrimaryReferenceDmm::Datron1281 => {
                                                        for r in pandora_instruments::Datron1281Resolution::ALL {
                                                            ui.selectable_value(
                                                                &mut app.config.datron1281_resolution,
                                                                r,
                                                                r.short_label(),
                                                            );
                                                        }
                                                    }
                                                    PrimaryReferenceDmm::Datron1271 => {
                                                        for r in pandora_instruments::Datron1271Resolution::ALL {
                                                            ui.selectable_value(
                                                                &mut app.config.datron1271_resolution,
                                                                r,
                                                                r.short_label(),
                                                            );
                                                        }
                                                    }
                                                    PrimaryReferenceDmm::Datron4950 => {
                                                        for r in pandora_instruments::Datron4950Resolution::ALL {
                                                            ui.selectable_value(
                                                                &mut app.config.datron4950_resolution,
                                                                r,
                                                                r.short_label(),
                                                            );
                                                        }
                                                    }
                                                    PrimaryReferenceDmm::Keithley182 => {
                                                        ui.selectable_value(
                                                            &mut app.config.keithley182_resolution,
                                                            pandora_instruments::Keithley182Resolution::Digits5_5,
                                                            "5.5d",
                                                        );
                                                        ui.selectable_value(
                                                            &mut app.config.keithley182_resolution,
                                                            pandora_instruments::Keithley182Resolution::Digits6_5,
                                                            "6.5d",
                                                        );
                                                    }
                                                    _ => {}
                                                });
                                            });
                                            ui.end_row();
                                        }
                                    }
                                }
                                if has_mil6010b {
                                    ui.label(
                                        RichText::new("MIL 6010B Sampling Period:")
                                            .color(pal.text_primary),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        app.config.mil6010b_config.reversal_time_secs = app
                                            .config
                                            .mil6010b_config
                                            .reversal_time_secs
                                            .clamp(
                                                pandora_core::MIL6010B_REVERSAL_MIN_SECS,
                                                pandora_core::MIL6010B_REVERSAL_MAX_SECS,
                                            );
                                        ui.add(
                                            egui::DragValue::new(
                                                &mut app.config.mil6010b_config.reversal_time_secs,
                                            )
                                            .range(
                                                pandora_core::MIL6010B_REVERSAL_MIN_SECS
                                                    ..=pandora_core::MIL6010B_REVERSAL_MAX_SECS,
                                            )
                                            .prefix("T=")
                                            .suffix(" s"),
                                        )
                                        .on_hover_text(
                                            "MIL 6010B current-reversal sampling period T in seconds (T2..T999; replaces NPLC for DCC bridge measurements).",
                                        );
                                        for &(preset, lbl) in
                                            pandora_core::MIL6010B_REVERSAL_PRESETS
                                        {
                                            let active = app
                                                .config
                                                .mil6010b_config
                                                .reversal_time_secs
                                                == preset;
                                            if ui.selectable_label(active, lbl).clicked() {
                                                app.config.mil6010b_config.reversal_time_secs =
                                                    preset;
                                            }
                                        }
                                    });
                                    ui.end_row();
                                }

                                if matches!(
                                    dmm_kind,
                                    PrimaryReferenceDmm::Datron1281
                                        | PrimaryReferenceDmm::Datron1271
                                        | PrimaryReferenceDmm::Fluke8508a
                                ) {
                                    ui.label(
                                        RichText::new(format!("{dmm_lbl} Input:")).color(
                                            if app.config.has_reference_dmm() {
                                                pal.text_primary
                                            } else {
                                                pal.text_muted
                                            },
                                        ),
                                    );
                                    ui.add_enabled_ui(app.config.has_reference_dmm(), |ui| {
                                        ui.horizontal_wrapped(|ui| match dmm_kind {
                                            PrimaryReferenceDmm::Datron1281 => {
                                                crate::theme::combo_box("seq_d1281_input_term")
                                                    .selected_text(
                                                        app.config.datron1281_input_terminal.label(),
                                                    )
                                                    .width(165.0)
                                                    .show_ui(ui, |ui| {
                                                        for term in pandora_instruments::Datron1281InputTerminal::ALL {
                                                            ui.selectable_value(
                                                                &mut app.config.datron1281_input_terminal,
                                                                term,
                                                                term.label(),
                                                            );
                                                        }
                                                    });
                                            }
                                            PrimaryReferenceDmm::Datron1271 => {
                                                crate::theme::combo_box("seq_d1271_input_term")
                                                    .selected_text(
                                                        app.config.datron1271_input_terminal.label(),
                                                    )
                                                    .width(165.0)
                                                    .show_ui(ui, |ui| {
                                                        for term in pandora_instruments::Datron1271InputTerminal::ALL {
                                                            ui.selectable_value(
                                                                &mut app.config.datron1271_input_terminal,
                                                                term,
                                                                term.label(),
                                                            );
                                                        }
                                                    });
                                            }
                                            PrimaryReferenceDmm::Fluke8508a => {
                                                crate::theme::combo_box("seq_f8508a_input_term")
                                                    .selected_text(
                                                        app.config.fluke8508a_input_terminal.label(),
                                                    )
                                                    .width(165.0)
                                                    .show_ui(ui, |ui| {
                                                        for term in pandora_instruments::Fluke8508aInputTerminal::ALL {
                                                            ui.selectable_value(
                                                                &mut app.config.fluke8508a_input_terminal,
                                                                term,
                                                                term.label(),
                                                            );
                                                        }
                                                    });
                                            }
                                            _ => {}
                                        });
                                    })
                                    .response
                                    .on_hover_text(
                                        "Select active input terminal routing applied prior to measurement configuration (persisted across sessions)",
                                    );
                                    ui.end_row();
                                }

                                if dmm_kind == PrimaryReferenceDmm::Hp3458A {
                                    ui.label(
                                        RichText::new("3458A AC Aperture:").color(if nplc_applicable {
                                            pal.text_primary
                                        } else {
                                            pal.text_muted
                                        }),
                                    );
                                    ui.add_enabled_ui(nplc_applicable, |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.add(
                                                egui::DragValue::new(&mut app.config.ac_aperture_secs)
                                                    .speed(0.001)
                                                    .range(5.0e-7..=1.0)
                                                    .max_decimals(6)
                                                    .suffix(" s"),
                                            );
                                            for &(preset, lbl) in &[
                                                (0.001_f64, "1 ms"),
                                                (0.01, "10 ms"),
                                                (0.1, "0.1 s"),
                                                (1.0, "1.0 s"),
                                            ] {
                                                let active =
                                                    (app.config.ac_aperture_secs - preset).abs() < 1e-7;
                                                if ui.selectable_label(active, lbl).clicked() {
                                                    app.config.ac_aperture_secs = preset;
                                                }
                                            }
                                            ui.label(
                                                RichText::new(
                                                    "HP 3458A APER command (5e-7 ..= 1.0 s) used for ACV & ACI",
                                                )
                                                .size(11.5)
                                                .color(pal.text_muted),
                                            );
                                        });
                                    })
                                    .response
                                    .on_disabled_hover_text(
                                        "APER applies to HP 3458A ACV/ACI only (not used by Fluke 5790A / 5790B)",
                                    );
                                    ui.end_row();
                                } else if dmm_kind == PrimaryReferenceDmm::Keithley2002 {
                                    ui.label("K2002 AutoZero & Sync:");
                                    ui.add_enabled_ui(app.config.has_reference_dmm(), |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.selectable_value(
                                                &mut app.config.keithley2002_autozero_type,
                                                pandora_instruments::Keithley2002AutozeroType::Synchronous,
                                                "SYNC AZER",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.keithley2002_autozero_type,
                                                pandora_instruments::Keithley2002AutozeroType::Normal,
                                                "NORM AZER",
                                            );
                                            ui.checkbox(
                                                &mut app.config.keithley2002_line_sync,
                                                "Line Sync (:SYST:LSYN)",
                                            );
                                        });
                                    });
                                    ui.end_row();
                                }

                                ui.label("Samples per Point:");
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.horizontal_wrapped(|ui| {
                                        let samples_resp = ui.add(
                                            egui::DragValue::new(&mut app.config.readings_per_point)
                                                .range(
                                                    crate::limits::READINGS_PER_POINT_MIN
                                                        ..=crate::limits::READINGS_PER_POINT_MAX,
                                                )
                                                .suffix(" reads"),
                                        );
                                        let max_rej =
                                            app.config.readings_per_point.saturating_sub(1);
                                        if !samples_resp.has_focus()
                                            && app.config.discard_first_readings > max_rej
                                        {
                                            app.config.discard_first_readings = max_rej;
                                        }
                                        ui.label("Reject First:");
                                        let rej_bound =
                                            max_rej.max(app.config.discard_first_readings);
                                        ui.add(
                                            egui::DragValue::new(
                                                &mut app.config.discard_first_readings,
                                            )
                                            .range(0..=rej_bound),
                                        )
                                        .on_hover_text(
                                            "Discard initial settling samples (up to 999,999; bursts > 4096 compute exact GUM stats over all kept samples and decimate plotted points to 4096)",
                                        );
                                        ui.separator();
                                        crate::theme::show_samples_to_settle_controls(
                                            ui,
                                            &mut app.config.samples_to_settle,
                                            !app.phase_status.3,
                                        );
                                    });
                                    let integration_summary = if bridge_only_bench {
                                        let rev_t = app.config.mil6010b_config.reversal_time_secs;
                                        format!(
                                            "MIL 6010B Sampling Period: T = {} s • Full reversal cycle ≈ {} s",
                                            rev_t,
                                            rev_t.saturating_mul(2)
                                        )
                                    } else if let Some(res_lbl) =
                                        pandora_core::active_dmm_resolution_short_label(&app.config)
                                    {
                                        format!(
                                            "Integration: {} (Resolution-controlled by {} driver)",
                                            res_lbl, dmm_lbl
                                        )
                                    } else {
                                        let eff_nplc = pandora_core::active_dmm_nplc(&app.config)
                                            .unwrap_or(app.config.nplc);
                                        let ap_ms = eff_nplc * 1000.0 / 60.0;
                                        let rate = if ap_ms > 0.0 { 1000.0 / ap_ms } else { 0.0 };
                                        let nmrr = if eff_nplc >= 1.0 { ">= 60 dB" } else { "0 dB" };
                                        format!(
                                            "Aperture: {:.2} ms (@60 Hz) • Rate: {:.2} Sa/s • NMRR: {}",
                                            ap_ms, rate, nmrr
                                        )
                                    };
                                    ui.label(
                                        RichText::new(integration_summary)
                                            .size(11.5)
                                            .color(pal.text_muted),
                                    );
                                });
                                ui.end_row();

                                match dmm_kind {
                                    PrimaryReferenceDmm::Hp3458A => {
                                        ui.label("3458A Ohms OCOMP:");
                                        ui.horizontal(|ui| {
                                            ui.add_enabled_ui(app.config.has_reference_dmm(), |ui| {
                                                for m in MeterOcompMode::ALL {
                                                    ui.selectable_value(
                                                        &mut app.config.meter_ocomp_mode,
                                                        m,
                                                        m.label(),
                                                    );
                                                }
                                                ui.add_enabled(
                                                    app.config.meter_ocomp_mode != MeterOcompMode::Off,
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
                                                );
                                            });
                                        });
                                        ui.end_row();
                                    }
                                    PrimaryReferenceDmm::Keithley2002 => {
                                        ui.label("K2002 Ohms OCOMP:");
                                        ui.horizontal(|ui| {
                                            ui.add_enabled(
                                                app.config.has_reference_dmm(),
                                                egui::Checkbox::new(
                                                    &mut app.config.keithley2002_ocomp,
                                                    "Enable :OCOMpensated Ohms (ranges ≤ 200 kΩ)",
                                                ),
                                            );
                                        });
                                        ui.end_row();
                                    }
                                    PrimaryReferenceDmm::Keithley2001 => {
                                        ui.label("K2001 Ohms OCOMP:");
                                        ui.horizontal(|ui| {
                                            ui.add_enabled(
                                                app.config.has_reference_dmm(),
                                                egui::Checkbox::new(
                                                    &mut app.config.keithley2001_ocomp,
                                                    "Enable :OCOMpensated Ohms (ranges ≤ 20 kΩ)",
                                                ),
                                            );
                                        });
                                        ui.end_row();
                                    }
                                    PrimaryReferenceDmm::Fluke8508a => {
                                        ui.label("8508A True-Ohms:");
                                        ui.horizontal(|ui| {
                                            ui.add_enabled(
                                                app.config.has_reference_dmm(),
                                                egui::Checkbox::new(
                                                    &mut app.config.fluke8508a_true_ohms,
                                                    "Use True-Ohms (switched current reversal ≤ 20 kΩ)",
                                                ),
                                            );
                                        });
                                        ui.end_row();
                                    }
                                    PrimaryReferenceDmm::Datron1281 => {
                                        ui.label("1281 True-Ohms:");
                                        ui.horizontal(|ui| {
                                            ui.add_enabled(
                                                app.config.has_reference_dmm(),
                                                egui::Checkbox::new(
                                                    &mut app.config.datron1281_true_ohms,
                                                    "Use True-Ohms (≤ 100 kΩ)",
                                                ),
                                            );
                                            ui.add_enabled(
                                                app.config.has_reference_dmm(),
                                                egui::Checkbox::new(
                                                    &mut app.config.datron1281_dc_filter,
                                                    "Analog Filter (FILT_ON)",
                                                ),
                                            )
                                            .on_hover_text(
                                                "Enable Datron 1281 analog input filter (`FILT_ON`) on DCV/Ohms. Off (`FILT_OFF`) is much faster on TRUE_OHMS.",
                                            );
                                        });
                                        ui.end_row();
                                    }
                                    PrimaryReferenceDmm::Datron1271 => {
                                        ui.label("1271 True-Ohms:");
                                        ui.horizontal(|ui| {
                                            ui.add_enabled(
                                                app.config.has_reference_dmm(),
                                                egui::Checkbox::new(
                                                    &mut app.config.datron1271_true_ohms,
                                                    "Use True-Ohms (≤ 10 kΩ)",
                                                ),
                                            );
                                        });
                                        ui.end_row();
                                    }
                                    PrimaryReferenceDmm::Datron4950 => {
                                        ui.label("4950 True-Ohms:");
                                        ui.horizontal(|ui| {
                                            ui.add_enabled(
                                                app.config.has_reference_dmm(),
                                                egui::Checkbox::new(
                                                    &mut app.config.datron4950_true_ohms,
                                                    "Use True-Ohms (≤ 10 kΩ)",
                                                ),
                                            );
                                        });
                                        ui.end_row();
                                    }
                                    _ => {}
                                }

                                // Uniform DMM Additional Settings & Parameters (for all multimeters)
                                if app.config.has_reference_dmm() {
                                    match dmm_kind {
                                        PrimaryReferenceDmm::Datron1281 => {
                                            ui.label("1281 ACV & Guard:");
                                            ui.vertical(|ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.checkbox(
                                                        &mut app.config.datron1281_acv_hires,
                                                        "High-Res ACV (6½d, FAST_OFF)",
                                                    );
                                                    crate::theme::combo_box("seq_d1281_ac_coup")
                                                        .selected_text(
                                                            app.config
                                                                .datron1281_acv_coupling
                                                                .command_token(),
                                                        )
                                                        .width(72.0)
                                                        .show_ui(ui, |ui| {
                                                            for c in pandora_instruments::Datron1281Coupling::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.datron1281_acv_coupling,
                                                                    c,
                                                                    c.label(),
                                                                );
                                                            }
                                                        });
                                                    crate::theme::combo_box("seq_d1281_ac_filt")
                                                        .selected_text(
                                                            app.config.datron1281_acv_filter.label(),
                                                        )
                                                        .width(120.0)
                                                        .show_ui(ui, |ui| {
                                                            for f in pandora_instruments::Datron1281AcFilterBand::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.datron1281_acv_filter,
                                                                    f,
                                                                    f.label(),
                                                                );
                                                            }
                                                        });
                                                });
                                                ui.horizontal_wrapped(|ui| {
                                                    let mut ext_grd = app.config.datron1281_guard_mode
                                                        == pandora_instruments::Datron1281GuardMode::External;
                                                    if ui.checkbox(&mut ext_grd, "Ext Guard").changed() {
                                                        app.config.datron1281_guard_mode = if ext_grd {
                                                            pandora_instruments::Datron1281GuardMode::External
                                                        } else {
                                                            pandora_instruments::Datron1281GuardMode::Internal
                                                        };
                                                    }
                                                    ui.checkbox(
                                                        &mut app.config.datron1281_selfcorr,
                                                        "SelfCorr",
                                                    );
                                                });
                                            });
                                            ui.end_row();
                                        }
                                        PrimaryReferenceDmm::Datron1271 => {
                                            ui.label("1271 ACV & Guard:");
                                            ui.vertical(|ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.checkbox(
                                                        &mut app.config.datron1271_acv_hires,
                                                        "High-Res ACV (6½d, FAST_OFF)",
                                                    );
                                                    crate::theme::combo_box("seq_d1271_ac_coup")
                                                        .selected_text(
                                                            app.config
                                                                .datron1271_acv_coupling
                                                                .command_token(),
                                                        )
                                                        .width(72.0)
                                                        .show_ui(ui, |ui| {
                                                            for c in pandora_instruments::Datron1271Coupling::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.datron1271_acv_coupling,
                                                                    c,
                                                                    c.label(),
                                                                );
                                                            }
                                                        });
                                                    crate::theme::combo_box("seq_d1271_ac_filt")
                                                        .selected_text(
                                                            app.config.datron1271_acv_filter.label(),
                                                        )
                                                        .width(120.0)
                                                        .show_ui(ui, |ui| {
                                                            for f in pandora_instruments::Datron1271AcFilterBand::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.datron1271_acv_filter,
                                                                    f,
                                                                    f.label(),
                                                                );
                                                            }
                                                        });
                                                });
                                                ui.horizontal_wrapped(|ui| {
                                                    let mut ext_grd = app.config.datron1271_guard_mode
                                                        == pandora_instruments::Datron1271GuardMode::External;
                                                    if ui.checkbox(&mut ext_grd, "Ext Guard").changed() {
                                                        app.config.datron1271_guard_mode = if ext_grd {
                                                            pandora_instruments::Datron1271GuardMode::External
                                                        } else {
                                                            pandora_instruments::Datron1271GuardMode::Internal
                                                        };
                                                    }
                                                    ui.checkbox(
                                                        &mut app.config.datron1271_selfcorr,
                                                        "SelfCorr",
                                                    );
                                                });
                                            });
                                            ui.end_row();
                                        }
                                        PrimaryReferenceDmm::Datron4950 => {
                                            ui.label("4950 Input & ACV:");
                                            ui.vertical(|ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    crate::theme::combo_box("seq_d4950_input_term")
                                                        .selected_text(
                                                            app.config.datron4950_input_terminal.label(),
                                                        )
                                                        .width(125.0)
                                                        .show_ui(ui, |ui| {
                                                            for term in pandora_instruments::Datron4950InputTerminal::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.datron4950_input_terminal,
                                                                    term,
                                                                    term.label(),
                                                                );
                                                            }
                                                        });
                                                    ui.checkbox(
                                                        &mut app.config.datron4950_acv_hires,
                                                        "High-Res ACV (6½d)",
                                                    );
                                                    crate::theme::combo_box("seq_d4950_ac_coup")
                                                        .selected_text(
                                                            app.config
                                                                .datron4950_acv_coupling
                                                                .command_token(),
                                                        )
                                                        .width(72.0)
                                                        .show_ui(ui, |ui| {
                                                            for c in pandora_instruments::Datron4950Coupling::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.datron4950_acv_coupling,
                                                                    c,
                                                                    c.label(),
                                                                );
                                                            }
                                                        });
                                                    crate::theme::combo_box("seq_d4950_ac_filt")
                                                        .selected_text(
                                                            app.config.datron4950_acv_filter.label(),
                                                        )
                                                        .width(120.0)
                                                        .show_ui(ui, |ui| {
                                                            for f in pandora_instruments::Datron4950AcFilterBand::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.datron4950_acv_filter,
                                                                    f,
                                                                    f.label(),
                                                                );
                                                            }
                                                        });
                                                });
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.checkbox(
                                                        &mut app.config.datron4950_shunt_4953,
                                                        "4953 10A Shunt",
                                                    );
                                                    let mut ext_grd = app.config.datron4950_guard_mode
                                                        == pandora_instruments::Datron4950GuardMode::External;
                                                    if ui.checkbox(&mut ext_grd, "Ext Guard").changed() {
                                                        app.config.datron4950_guard_mode = if ext_grd {
                                                            pandora_instruments::Datron4950GuardMode::External
                                                        } else {
                                                            pandora_instruments::Datron4950GuardMode::Internal
                                                        };
                                                    }
                                                    ui.checkbox(
                                                        &mut app.config.datron4950_selfcorr,
                                                        "SelfCorr",
                                                    );
                                                });
                                            });
                                            ui.end_row();
                                        }
                                        PrimaryReferenceDmm::Fluke8508a => {
                                            ui.label("8508A ACV & Guard:");
                                            ui.vertical(|ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.checkbox(
                                                        &mut app.config.fluke8508a_acv_hires,
                                                        "High-Res ACV (6½d, FAST_OFF)",
                                                    );
                                                    crate::theme::combo_box("seq_f8508a_ac_coup")
                                                        .selected_text(
                                                            app.config
                                                                .fluke8508a_acv_coupling
                                                                .command_token(),
                                                        )
                                                        .width(72.0)
                                                        .show_ui(ui, |ui| {
                                                            for c in pandora_instruments::Fluke8508aCoupling::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.fluke8508a_acv_coupling,
                                                                    c,
                                                                    c.label(),
                                                                );
                                                            }
                                                        });
                                                    crate::theme::combo_box("seq_f8508a_ac_filt")
                                                        .selected_text(
                                                            app.config.fluke8508a_acv_filter.label(),
                                                        )
                                                        .width(120.0)
                                                        .show_ui(ui, |ui| {
                                                            for f in pandora_instruments::Fluke8508aAcFilterBand::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.fluke8508a_acv_filter,
                                                                    f,
                                                                    f.label(),
                                                                );
                                                            }
                                                        });
                                                });
                                                ui.horizontal_wrapped(|ui| {
                                                    let mut ext_grd = app.config.fluke8508a_guard_mode
                                                        == pandora_instruments::Fluke8508aGuardMode::External;
                                                    if ui.checkbox(&mut ext_grd, "Ext Guard").changed() {
                                                        app.config.fluke8508a_guard_mode = if ext_grd {
                                                            pandora_instruments::Fluke8508aGuardMode::External
                                                        } else {
                                                            pandora_instruments::Fluke8508aGuardMode::Internal
                                                        };
                                                    }
                                                });
                                            });
                                            ui.end_row();
                                        }
                                        PrimaryReferenceDmm::Keithley2001 => {
                                            let b_fw_unlocked = app
                                                .meter_2001_state
                                                .as_ref()
                                                .map(|s| s.preamp_1801_firmware_supported)
                                                .unwrap_or(false);
                                            ui.label("K2001 1801 Preamp:");
                                            ui.horizontal_wrapped(|ui| {
                                                ui.add_enabled_ui(b_fw_unlocked, |ui| {
                                                    ui.checkbox(
                                                        &mut app.config.keithley2001_preamp_1801,
                                                        "Model 1801 Preamp",
                                                    );
                                                    crate::theme::combo_box("seq_k1801_filt")
                                                        .selected_text(
                                                            app.config
                                                                .keithley2001_preamp_filter
                                                                .label(),
                                                        )
                                                        .width(125.0)
                                                        .show_ui(ui, |ui| {
                                                            for spd in pandora_instruments::Keithley1801FilterSpeed::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.keithley2001_preamp_filter,
                                                                    spd,
                                                                    spd.label(),
                                                                );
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
                                                    RichText::new(fw_note)
                                                        .size(11.0)
                                                        .color(pal.text_muted),
                                                );
                                            });
                                            ui.end_row();
                                        }
                                        PrimaryReferenceDmm::Hp34420a => {
                                            ui.label("34420A Mode & Filter:");
                                            ui.vertical(|ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    crate::theme::combo_box("seq_hp34420a_func")
                                                        .selected_text(
                                                            app.config.hp34420a_function.label(),
                                                        )
                                                        .width(180.0)
                                                        .show_ui(ui, |ui| {
                                                            for func in pandora_instruments::Hp34420aFunction::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.hp34420a_function,
                                                                    func,
                                                                    func.label(),
                                                                );
                                                            }
                                                        });
                                                    ui.checkbox(
                                                        &mut app.config.hp34420a_filter_enabled,
                                                        "Input Filter",
                                                    );
                                                    if app.config.hp34420a_filter_enabled {
                                                        crate::theme::combo_box("seq_hp34420a_filt_type")
                                                            .selected_text(
                                                                app.config
                                                                    .hp34420a_filter_type
                                                                    .label(),
                                                            )
                                                            .width(115.0)
                                                            .show_ui(ui, |ui| {
                                                                for ft in [
                                                                    pandora_instruments::Hp34420aFilterType::Analog,
                                                                    pandora_instruments::Hp34420aFilterType::Digital,
                                                                    pandora_instruments::Hp34420aFilterType::Both,
                                                                ] {
                                                                    ui.selectable_value(
                                                                        &mut app.config.hp34420a_filter_type,
                                                                        ft,
                                                                        ft.label(),
                                                                    );
                                                                }
                                                            });
                                                    }
                                                });
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.checkbox(
                                                        &mut app.config.hp34420a_zero_null_enabled,
                                                        "Zero-Point Null",
                                                    );
                                                    ui.checkbox(
                                                        &mut app.config.hp34420a_polarity_reversal,
                                                        "Thermal EMF Reversal (±V)",
                                                    );
                                                });
                                            });
                                            ui.end_row();
                                        }
                                        PrimaryReferenceDmm::Keithley182 => {
                                            ui.label("K182 Speed & Filter:");
                                            ui.vertical(|ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    crate::theme::combo_box("seq_k182_speed")
                                                        .selected_text(
                                                            app.config
                                                                .keithley182_integration_rate
                                                                .label(),
                                                        )
                                                        .width(145.0)
                                                        .show_ui(ui, |ui| {
                                                            for rate in pandora_instruments::Keithley182IntegrationRate::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.keithley182_integration_rate,
                                                                    rate,
                                                                    rate.label(),
                                                                );
                                                            }
                                                        });
                                                    crate::theme::combo_box("seq_k182_dfilt")
                                                        .selected_text(
                                                            app.config
                                                                .keithley182_digital_filter
                                                                .label(),
                                                        )
                                                        .width(110.0)
                                                        .show_ui(ui, |ui| {
                                                            for df in pandora_instruments::Keithley182DigitalFilter::ALL {
                                                                ui.selectable_value(
                                                                    &mut app.config.keithley182_digital_filter,
                                                                    df,
                                                                    df.label(),
                                                                );
                                                            }
                                                        });
                                                });
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.checkbox(
                                                        &mut app.config.keithley182_analog_filter,
                                                        "Analog Filter (O1)",
                                                    );
                                                    ui.checkbox(
                                                        &mut app.config.keithley182_rel_enabled,
                                                        "Zero-Point Null (REL / Z1)",
                                                    );
                                                    ui.checkbox(
                                                        &mut app.config.keithley182_polarity_reversal,
                                                        "Thermal EMF Reversal (±V)",
                                                    );
                                                });
                                            });
                                            ui.end_row();
                                        }
                                        PrimaryReferenceDmm::Keithley2182 => {
                                            ui.label("K2182 Channel & Filter:");
                                            ui.vertical(|ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    crate::theme::combo_box("seq_k2182_ch")
                                                        .selected_text(
                                                            app.config.keithley2182_channel.label(),
                                                        )
                                                        .width(150.0)
                                                        .show_ui(ui, |ui| {
                                                            for ch in [
                                                                pandora_instruments::Keithley2182Channel::Ch1,
                                                                pandora_instruments::Keithley2182Channel::Ch2,
                                                            ] {
                                                                ui.selectable_value(
                                                                    &mut app.config.keithley2182_channel,
                                                                    ch,
                                                                    ch.label(),
                                                                );
                                                            }
                                                        });
                                                    ui.checkbox(
                                                        &mut app.config.keithley2182_analog_filter,
                                                        "Analog Filter (LPAS)",
                                                    );
                                                    ui.checkbox(
                                                        &mut app.config.keithley2182_digital_filter,
                                                        "Digital Filter (DFIL)",
                                                    );
                                                });
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.checkbox(
                                                        &mut app.config.keithley2182_rel_enabled,
                                                        "Zero-Point Null (REL)",
                                                    );
                                                    ui.checkbox(
                                                        &mut app.config.keithley2182_polarity_reversal,
                                                        "Thermal EMF Reversal (±V)",
                                                    );
                                                });
                                            });
                                            ui.end_row();
                                        }
                                        PrimaryReferenceDmm::SiglentSdm3065x => {
                                            ui.label("SDM3065X Options:");
                                            ui.horizontal_wrapped(|ui| {
                                                ui.checkbox(
                                                    &mut app.config.siglent_sdm3065x_autozero,
                                                    "Auto-Zero (ZERO:AUTO ON)",
                                                );
                                                ui.checkbox(
                                                    &mut app.config.siglent_sdm3065x_high_z_10g,
                                                    "High-Z >10 GΩ (200 mV / 2 V)",
                                                );
                                            });
                                            ui.end_row();
                                        }
                                        _ => {}
                                    }

                                    if matches!(
                                        dmm_kind,
                                        PrimaryReferenceDmm::Hp34420a
                                            | PrimaryReferenceDmm::Keithley182
                                            | PrimaryReferenceDmm::Keithley2182
                                    ) || app.config.precision_divider.enabled
                                    {
                                        ui.label("Precision Divider:");
                                        ui.vertical(|ui| {
                                            ui.horizontal_wrapped(|ui| {
                                                ui.checkbox(
                                                    &mut app.config.precision_divider.enabled,
                                                    "External Divider (< 100 mV)",
                                                );
                                                if ui.button("Keithley 262").clicked() {
                                                    let en = app.config.precision_divider.enabled;
                                                    app.config.precision_divider =
                                                        pandora_core::PrecisionDividerProfile::keithley_262_preset();
                                                    app.config.precision_divider.enabled = en;
                                                }
                                                if ui.button("Custom DIY").clicked() {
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
                                                }
                                            });
                                            if app.config.precision_divider.enabled {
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
                                                        crate::theme::combo_box("seq_prec_div_tap")
                                                            .selected_text(tap_lbl)
                                                            .width(125.0)
                                                            .show_ui(ui, |ui| {
                                                                for (i, t) in app
                                                                    .config
                                                                    .precision_divider
                                                                    .taps
                                                                    .iter()
                                                                    .enumerate()
                                                                {
                                                                    ui.selectable_value(
                                                                        &mut app
                                                                            .config
                                                                            .precision_divider
                                                                            .selected_tap_index,
                                                                        i,
                                                                        &t.label,
                                                                    );
                                                                }
                                                            });
                                                        let tap = &mut app.config.precision_divider.taps[idx];
                                                        ui.label("K:");
                                                        ui.add(
                                                            egui::DragValue::new(&mut tap.actual_ratio)
                                                                .range(1.0..=1_000_000.0)
                                                                .speed(0.001),
                                                        );
                                                        ui.label("±ppm:");
                                                        ui.add(
                                                            egui::DragValue::new(
                                                                &mut tap.ratio_uncertainty_ppm,
                                                            )
                                                            .range(0.0..=10_000.0)
                                                            .speed(0.5),
                                                        );
                                                    });
                                                }
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.checkbox(
                                                        &mut app
                                                            .config
                                                            .precision_divider
                                                            .polarity_reversal_enabled,
                                                        "Polarity Reversal (±V)",
                                                    );
                                                    ui.checkbox(
                                                        &mut app
                                                            .config
                                                            .precision_divider
                                                            .zero_nulling_enabled,
                                                        "Zero-Point Nulling",
                                                    );
                                                });
                                            }
                                        });
                                        ui.end_row();
                                    }
                                }

                                ui.label("GPIB I/O Timeout:");
                                ui.horizontal_wrapped(|ui| {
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
                                        .on_hover_text(if is_datron {
                                            "Per-command GPIB read timeout in seconds (1.0 .. 4,294,967.0 s)"
                                        } else {
                                            "Per-command GPIB read timeout in seconds (1.0 .. 4,294,967.0 s; post-relay switch steps allow >= 15 s)"
                                        })
                                        .changed()
                                    {
                                        let tmo_ms = (tmo_s * 1000.0)
                                            .round()
                                            .clamp(1_000.0, u32::MAX as f64)
                                            as u32;
                                        app.config.io_timeout_ms = Some(tmo_ms);
                                        app.config.io_timeout_secs =
                                            ((tmo_ms as u64) / 1_000).max(1);
                                    }
                                });
                                ui.end_row();

                                ui.label("Soak / Settling Delay:");
                                ui.horizontal_wrapped(|ui| {
                                    let mut ovr_soak = app.config.global_soak_delay_secs.is_some();
                                    if ui.checkbox(&mut ovr_soak, "Override Soak Delay").changed() {
                                        app.config.global_soak_delay_secs =
                                            if ovr_soak { Some(5.0) } else { None };
                                    }
                                    if let Some(ref mut soak_s) = app.config.global_soak_delay_secs
                                    {
                                        ui.add(
                                            egui::DragValue::new(soak_s)
                                                .speed(0.5)
                                                .range(0.0..=600.0)
                                                .fixed_decimals(1)
                                                .suffix(" s"),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("Default per-range (4–25 s)")
                                                .size(12.0)
                                                .color(pal.text_muted),
                                        );
                                    }
                                });
                                ui.end_row();

                                ui.label("Post-Gate Thermal Settling:");
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(
                                        egui::DragValue::new(
                                            &mut app.config.post_gate_thermal_settle_secs,
                                        )
                                        .speed(1.0)
                                        .range(0.0..=600.0)
                                        .fixed_decimals(0)
                                        .suffix(" s"),
                                    )
                                    .on_hover_text(
                                        "Wait time after confirming a wiring-change gate so cable-handling thermal EMF decays before measurements start (0 s = immediate).",
                                    );
                                    for &(lbl, secs) in
                                        &[("0 s", 0.0), ("30 s", 30.0), ("60 s", 60.0), ("120 s", 120.0)]
                                    {
                                        let sel = (app.config.post_gate_thermal_settle_secs - secs)
                                            .abs()
                                            < 0.5;
                                        if ui.selectable_label(sel, lbl).clicked() {
                                            app.config.post_gate_thermal_settle_secs = secs;
                                        }
                                    }
                                });
                                ui.end_row();

                                let show_5790a_params = app.config.has_ac_transfer_standard()
                                    || app.config.use_5790a_for_acv
                                    || app.config.use_5790a_for_aci;
                                if show_5790a_params {
                                    ui.label("5790A Input:");
                                    ui.horizontal_wrapped(|ui| {
                                        ui.radio_value(
                                            &mut app.config.meter_5790a_input,
                                            Meter5790AInputChoice::Input1,
                                            "INPUT 1 (Type-N)",
                                        );
                                        ui.radio_value(
                                            &mut app.config.meter_5790a_input,
                                            Meter5790AInputChoice::Input2,
                                            "INPUT 2 (Binding Posts)",
                                        );
                                    });
                                    ui.end_row();

                                    ui.label("5790A Guard:");
                                    ui.horizontal_wrapped(|ui| {
                                        ui.radio_value(
                                            &mut app.config.meter_5790a_ext_guard,
                                            false,
                                            "Internal (EXTGUARD OFF)",
                                        );
                                        ui.radio_value(
                                            &mut app.config.meter_5790a_ext_guard,
                                            true,
                                            "External (EXTGUARD ON)",
                                        );
                                    });
                                    ui.end_row();

                                    ui.label("5790A Resolution:");
                                    ui.horizontal_wrapped(|ui| {
                                        ui.radio_value(
                                            &mut app.config.meter_5790a_hires,
                                            false,
                                            "Standard (HIRES OFF)",
                                        );
                                        ui.radio_value(
                                            &mut app.config.meter_5790a_hires,
                                            true,
                                            "High Res (HIRES ON)",
                                        );
                                    });
                                    ui.end_row();

                                    ui.label("5790A Digital Filter:");
                                    ui.horizontal_wrapped(|ui| {
                                        crate::theme::combo_box("seq_5790a_dfilt_mode")
                                            .selected_text(app.config.meter_5790a_dfilt_mode.label())
                                            .width(142.0)
                                            .show_ui(ui, |ui| {
                                                for m in Meter5790ADfiltMode::ALL {
                                                    ui.selectable_value(
                                                        &mut app.config.meter_5790a_dfilt_mode,
                                                        m,
                                                        m.label(),
                                                    );
                                                }
                                            })
                                            .response
                                            .on_hover_text(
                                                "Fluke 5790A digital filter speed (DFILT <OFF|FAST|MEDIUM|SLOW>, or Auto by frequency)",
                                            );
                                        ui.label(RichText::new("Restart:").size(12.0));
                                        crate::theme::combo_box("seq_5790a_dfilt_restart")
                                            .selected_text(app.config.meter_5790a_dfilt_restart.label())
                                            .width(126.0)
                                            .show_ui(ui, |ui| {
                                                for r in Meter5790ADfiltRestart::ALL {
                                                    ui.selectable_value(
                                                        &mut app.config.meter_5790a_dfilt_restart,
                                                        r,
                                                        r.label(),
                                                    );
                                                }
                                            })
                                            .response
                                            .on_hover_text(
                                                "Fluke 5790A digital filter restart window (DFILT <mode>,<FINE|MEDIUM|COARSE>)",
                                            );
                                    });
                                    ui.end_row();
                                }

                                // Custom Ref Uncert override removed: reference uncertainty is always derived
                                // from the active Reference DMM / 5790A published specification table.
                                app.config.custom_ref_uncert_ppm = None;

                                ui.label("Test Lead Harness:");
                                ui.horizontal(|ui| {
                                    crate::theme::combo_box("seq_cable_harness")
                                        .selected_text(app.config.cable_harness.label())
                                        .width(225.0)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut app.config.cable_harness,
                                                CableHarnessMode::Pentahose5Wire,
                                                "5-Wire Combined Harness",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.cable_harness,
                                                CableHarnessMode::Hexahose6WireGuard,
                                                "6-Wire Shielded Harness",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.cable_harness,
                                                CableHarnessMode::IndividualLeads,
                                                "Individual Leads",
                                            );
                                            ui.selectable_value(
                                                &mut app.config.cable_harness,
                                                CableHarnessMode::ShieldedServiceManual,
                                                "Shielded Service Manual",
                                            );
                                        });
                                    if ui
                                        .button("Wiring...")
                                        .on_hover_text(
                                            "Open interactive binding-post wiring diagram",
                                        )
                                        .clicked()
                                    {
                                        app.wiring_guide_tab = match app.config.cable_harness {
                                            CableHarnessMode::Pentahose5Wire => 7,
                                            CableHarnessMode::Hexahose6WireGuard => 8,
                                            CableHarnessMode::IndividualLeads
                                            | CableHarnessMode::ShieldedServiceManual => 1,
                                        };
                                        app.wiring_guide_modal_open = true;
                                    }
                                    if ui
                                        .button("Help")
                                        .on_hover_text(
                                            "Open integrated Bench Wiring & Calibration Reference",
                                        )
                                        .clicked()
                                    {
                                        let ctx = ui.ctx().clone();
                                        let anchor = match app.config.cable_harness {
                                            CableHarnessMode::Pentahose5Wire => "#pentahose",
                                            CableHarnessMode::Hexahose6WireGuard => "#hexahose",
                                            CableHarnessMode::IndividualLeads
                                            | CableHarnessMode::ShieldedServiceManual => "#overview",
                                        };
                                        app.open_wiring_help_guide(&ctx, anchor);
                                    }
                                });
                                ui.end_row();

                                let max_direct_a = pandora_core::dmm_max_direct_amps(
                                    app.config.primary_dmm,
                                    app.config.datron4950_shunt_4953,
                                );
                                let shunt_lbl = if max_direct_a > 0.0 {
                                    format!("Ext Shunt (> {max_direct_a:.0} A):")
                                } else {
                                    "Ext Shunt (Current):".to_string()
                                };
                                ui.checkbox(&mut app.shunt_enabled, shunt_lbl);
                                if app.shunt_enabled {
                                    ui.add(
                                        egui::DragValue::new(&mut app.shunt_ohms_val)
                                            .speed(0.01)
                                            .range(crate::limits::SHUNT_OHMS_MIN..=crate::limits::SHUNT_OHMS_MAX)
                                            .suffix(" Ω"),
                                    );
                                } else {
                                    let direct_msg = if max_direct_a > 0.0 {
                                        format!(
                                            "Direct {} DCI/ACI (≤ {max_direct_a:.0} A)",
                                            app.config.primary_dmm.short_label()
                                        )
                                    } else {
                                        format!(
                                            "{} requires external shunt for DCI/ACI",
                                            app.config.primary_dmm.short_label()
                                        )
                                    };
                                    ui.label(
                                        RichText::new(direct_msg)
                                            .size(12.5)
                                            .color(pal.text_muted),
                                    );
                                }
                                ui.end_row();

                                ui.label("Reports & Logs Dir:");
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.output_dir_text)
                                        .desired_width(210.0),
                                );
                                ui.end_row();
                            });

                        ui.add_space(6.0);
                        egui::CollapsingHeader::new(
                            RichText::new("Pre-Run Custom SCPI / GPIB Commands")
                                .size(13.0)
                                .strong(),
                        )
                        .id_salt("seq_pre_run_custom_cmds")
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(
                                    "Calibrator pre-run commands (one per line, sent in STBY):",
                                )
                                .size(12.0)
                                .color(pal.text_secondary),
                            );
                            ui.add(
                                egui::TextEdit::multiline(&mut app.config.pre_run_calibrator_cmds)
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY)
                                    .code_editor()
                                    .hint_text(if is_datron {
                                        "e.g. K0=\nL0=\nQ2=\nO0="
                                    } else {
                                        "e.g. PHASE 0; EXTSENSE OFF"
                                    }),
                            );
                            ui.add_space(4.0);
                            let ref_dmm_label = app.config.primary_dmm.label();
                            let ref_dmm_hint = match app.config.primary_dmm {
                                PrimaryReferenceDmm::Hp3458A => "e.g. AZERO ON; NDIG 8",
                                PrimaryReferenceDmm::Datron1281
                                | PrimaryReferenceDmm::Datron1271 => "e.g. DCV 10,RESL7",
                                PrimaryReferenceDmm::Datron4950 => "e.g. DCV 10",
                                PrimaryReferenceDmm::Fluke8508a => "e.g. DCV 20,RESL8",
                                _ => "e.g. :SENS:FUNC 'VOLT:DC'",
                            };
                            ui.label(
                                RichText::new(format!(
                                    "Reference Meter ({ref_dmm_label}) pre-run commands:"
                                ))
                                .size(12.0)
                                .color(pal.text_secondary),
                            );
                            ui.add(
                                egui::TextEdit::multiline(&mut app.config.pre_run_meter_cmds)
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY)
                                    .code_editor()
                                    .hint_text(ref_dmm_hint),
                            );
                            if app.config.has_ac_transfer_standard()
                                || app.config.use_5790a_for_acv
                                || app.config.use_5790a_for_aci
                            {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Fluke 5790A pre-run commands:")
                                        .size(12.0)
                                        .color(pal.text_secondary),
                                );
                                ui.add(
                                    egui::TextEdit::multiline(&mut app.config.pre_run_5790a_cmds)
                                        .desired_rows(2)
                                        .desired_width(f32::INFINITY)
                                        .code_editor()
                                        .hint_text("e.g. DFILT MEDIUM,MEDIUM; HIRES ON"),
                                );
                            }
                        });
                        });
                        right_col_natural_h = right_inner.response.rect.height();
                        if prev_seq_pair_h > right_col_natural_h {
                            ui.allocate_space(egui::vec2(
                                0.0,
                                prev_seq_pair_h - right_col_natural_h,
                            ));
                        }
                    });
                    }
                });
                if setup_columns == 2 && !app.novice_mode {
                    let target_h = left_col_natural_h.max(right_col_natural_h);
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(seq_pair_h_id, target_h));
                }
            });
    }

    fn show_custom_points_by_function(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        is_datron: bool,
    ) {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum ProtocolCol {
            On,
            Func,
            Range,
            Value,
            Unit,
            Freq,
            Detector,
            Source,
            ZeroNull,
            Sense,
            NplcAper,
            DccRxType,
            DccRxSource,
            DccRxValue,
            DccRsType,
            DccRsSource,
            DccRsValue,
            DccIx,
            DccIs,
            DccRxUnc,
            DccRsUnc,
            DccRevT,
            DccOrient,
            DccMeasM,
            DccStatJ,
            Soak,
            DmmRange,
            Samples,
            Reject,
            Retries,
            Gate,
            Action,
        }

        impl ProtocolCol {
            const fn header(
                self,
                group: ProtocolTableGroup,
                dmm: PrimaryReferenceDmm,
                bridge_only: bool,
            ) -> &'static str {
                match self {
                    Self::On => "On",
                    Self::Func => "Func",
                    Self::Range => "Range",
                    Self::Value => "Value",
                    Self::Unit => "Unit",
                    Self::Freq => "Freq [Hz]",
                    Self::Detector => "Detector",
                    Self::Source => "Source",
                    Self::ZeroNull => "Zero NULL",
                    Self::Sense => "Sense",
                    Self::NplcAper => pandora_core::dmm_integration_column_header(
                        dmm,
                        matches!(group, ProtocolTableGroup::Acv | ProtocolTableGroup::Aci),
                        matches!(group, ProtocolTableGroup::All),
                        bridge_only,
                    ),
                    Self::DccRxType => "RX Type",
                    Self::DccRxSource => "RX Source",
                    Self::DccRxValue => "RX Value",
                    Self::DccRsType => "RS Type",
                    Self::DccRsSource => "RS Source",
                    Self::DccRsValue => "RS Value",
                    Self::DccIx => "Test Ix [mA]",
                    Self::DccIs => "Test Is [mA]",
                    Self::DccRxUnc => "Rx Unc [ppm]",
                    Self::DccRsUnc => "Rs Unc [ppm]",
                    Self::DccRevT => "Rev T [s]",
                    Self::DccOrient => "Orientation",
                    Self::DccMeasM => "Meas M",
                    Self::DccStatJ => "Stat J",
                    Self::Soak => "Soak / Settling [s]",
                    Self::DmmRange => "DMM Range",
                    Self::Samples => "Samples",
                    Self::Reject => "Reject",
                    Self::Retries => "Retries",
                    Self::Gate => "Gate",
                    Self::Action => "Action",
                }
            }

            fn column_spec(self) -> Column {
                match self {
                    Self::On => Column::initial(38.0),
                    Self::Func => Column::initial(72.0),
                    Self::Range => Column::initial(92.0),
                    Self::Value => Column::initial(104.0),
                    Self::Unit => Column::initial(44.0),
                    Self::Freq => Column::initial(84.0),
                    Self::Detector => Column::initial(124.0),
                    Self::Source => Column::initial(128.0),
                    Self::ZeroNull => Column::initial(96.0),
                    Self::Sense => Column::initial(62.0),
                    Self::NplcAper => Column::initial(96.0),
                    Self::DccRxType => Column::initial(156.0),
                    Self::DccRxSource => Column::initial(96.0),
                    Self::DccRxValue => Column::initial(112.0),
                    Self::DccRsType => Column::initial(156.0),
                    Self::DccRsSource => Column::initial(96.0),
                    Self::DccRsValue => Column::initial(112.0),
                    Self::DccIx => Column::initial(88.0),
                    Self::DccIs => Column::initial(92.0),
                    Self::DccRxUnc => Column::initial(90.0),
                    Self::DccRsUnc => Column::initial(90.0),
                    Self::DccRevT => Column::initial(68.0),
                    Self::DccOrient => Column::initial(100.0),
                    Self::DccMeasM => Column::initial(66.0),
                    Self::DccStatJ => Column::initial(66.0),
                    Self::Soak => Column::initial(92.0),
                    Self::DmmRange => Column::initial(92.0),
                    Self::Samples => Column::initial(74.0),
                    Self::Reject => Column::initial(70.0),
                    Self::Retries => Column::initial(72.0),
                    Self::Gate => Column::initial(126.0),
                    Self::Action => Column::remainder().at_least(116.0),
                }
            }
        }

        let group_id = egui::Id::new("tp_active_function_group");
        let mut active_group: ProtocolTableGroup = ui
            .ctx()
            .data(|d| d.get_temp(group_id))
            .unwrap_or(ProtocolTableGroup::All);

        if !active_group.is_supported_by_bench(app) {
            active_group = ProtocolTableGroup::All;
        }

        // Per-function table selector bar — hide functions unsupported by active instruments;
        // Function Suites act as enable/disable switches for each supported table.
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Function Tables:").strong().size(13.0));
            for grp in ProtocolTableGroup::ALL_TABS {
                if !grp.is_supported_by_bench(app) {
                    continue;
                }
                let mut total = 0usize;
                let mut enabled_cnt = 0usize;
                for idx in 0..app.config.custom_points.len() {
                    let pt = &app.config.custom_points[idx];
                    if !ProtocolTableGroup::for_point(pt).is_supported_by_bench(app) {
                        continue;
                    }
                    if grp.matches_point_at(&app.config.custom_points, idx) {
                        total += 1;
                        if pt.enabled {
                            enabled_cnt += 1;
                        }
                    }
                }
                let suite_on = grp.is_suite_enabled(app);
                let dot = if grp == ProtocolTableGroup::All {
                    ""
                } else if suite_on {
                    "● "
                } else {
                    "○ "
                };
                let lbl = format!("{dot}{} ({enabled_cnt}/{total})", grp.label());
                let txt = if grp != ProtocolTableGroup::All && !suite_on {
                    RichText::new(lbl).color(pal.text_muted)
                } else {
                    RichText::new(lbl)
                };
                if ui.selectable_label(active_group == grp, txt).clicked() {
                    active_group = grp;
                }
            }
        });
        ui.ctx().data_mut(|d| d.insert_temp(group_id, active_group));

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if active_group != ProtocolTableGroup::All {
                let mut suite_on = active_group.is_suite_enabled(app);
                let suite_col = if suite_on { pal.good } else { pal.text_muted };
                if ui
                    .checkbox(
                        &mut suite_on,
                        RichText::new(format!("Enable {} Suite Table in Runs", active_group.label()))
                            .strong()
                            .color(suite_col),
                    )
                    .on_hover_text(
                        "Synced with Calibration Parameters -> Function Suites: enables or disables this function table during campaign runs.",
                    )
                    .changed()
                {
                    active_group.set_suite_enabled(app, suite_on);
                }
                if !suite_on {
                    draw_pill(
                        ui,
                        "SUITE DISABLED • rows grayed out",
                        pal.text_muted,
                        pal.card_alt_bg,
                    );
                }
            }
            let fixed_std_count = app
                .block_diagram
                .inventory
                .footprints
                .values()
                .filter(|f| {
                    f.family == pandora_instruments::ial::InstrumentFamily::FixedPointStandard
                        && f.fixed_point_standard.is_some()
                })
                .count();
            if fixed_std_count > 0
                && ui
                    .button(format!("Bind Matching Fixed Standards ({fixed_std_count})"))
                    .on_hover_text(
                        "Automatically bind matching manual Fixed Point Standards from the lab inventory to matching test points by function & nominal value.",
                    )
                    .clicked()
            {
                let stds: Vec<(String, pandora_instruments::ial::FixedPointStandardMetadata)> = app
                    .block_diagram
                    .inventory
                    .footprints
                    .values()
                    .filter_map(|f| {
                        (f.family
                            == pandora_instruments::ial::InstrumentFamily::FixedPointStandard)
                            .then(|| {
                                f.fixed_point_standard
                                    .clone()
                                    .map(|m| (f.footprint_id.as_str().to_string(), m))
                            })
                            .flatten()
                    })
                    .collect();
                for pt in &mut app.config.custom_points {
                    if pt.is_gate_row() {
                        continue;
                    }
                    if let Some((fp_id, _)) = stds
                        .iter()
                        .find(|(_, m)| m.matches_point(&pt.function, pt.value))
                    {
                        pt.source_footprint_id = Some(fp_id.clone());
                    }
                }
            }
        });
        ui.add_space(4.0);

        let cols: Vec<ProtocolCol> = match active_group {
            ProtocolTableGroup::OhmDcc => vec![
                ProtocolCol::On,
                ProtocolCol::DccRxType,
                ProtocolCol::DccRxSource,
                ProtocolCol::DccRxValue,
                ProtocolCol::DccRsType,
                ProtocolCol::DccRsSource,
                ProtocolCol::DccRsValue,
                ProtocolCol::DccIx,
                ProtocolCol::DccIs,
                ProtocolCol::DccRxUnc,
                ProtocolCol::DccRsUnc,
                ProtocolCol::DccRevT,
                ProtocolCol::DccOrient,
                ProtocolCol::DccMeasM,
                ProtocolCol::DccStatJ,
                ProtocolCol::Soak,
                ProtocolCol::Retries,
                ProtocolCol::Gate,
                ProtocolCol::Action,
            ],
            ProtocolTableGroup::Acv5790 | ProtocolTableGroup::Aci5790 => vec![
                ProtocolCol::On,
                ProtocolCol::Range,
                ProtocolCol::Value,
                ProtocolCol::Unit,
                ProtocolCol::Freq,
                ProtocolCol::Soak,
                ProtocolCol::Samples,
                ProtocolCol::Reject,
                ProtocolCol::Retries,
                ProtocolCol::Gate,
                ProtocolCol::Action,
            ],
            ProtocolTableGroup::Ohm | ProtocolTableGroup::Ohm2w => vec![
                ProtocolCol::On,
                ProtocolCol::Range,
                ProtocolCol::Value,
                ProtocolCol::Unit,
                ProtocolCol::Source,
                ProtocolCol::ZeroNull,
                ProtocolCol::Sense,
                ProtocolCol::NplcAper,
                ProtocolCol::Soak,
                ProtocolCol::DmmRange,
                ProtocolCol::Samples,
                ProtocolCol::Reject,
                ProtocolCol::Retries,
                ProtocolCol::Gate,
                ProtocolCol::Action,
            ],
            ProtocolTableGroup::Dcv | ProtocolTableGroup::Dci => vec![
                ProtocolCol::On,
                ProtocolCol::Range,
                ProtocolCol::Value,
                ProtocolCol::Unit,
                ProtocolCol::Detector,
                ProtocolCol::Source,
                ProtocolCol::ZeroNull,
                ProtocolCol::Sense,
                ProtocolCol::NplcAper,
                ProtocolCol::Soak,
                ProtocolCol::DmmRange,
                ProtocolCol::Samples,
                ProtocolCol::Reject,
                ProtocolCol::Retries,
                ProtocolCol::Gate,
                ProtocolCol::Action,
            ],
            ProtocolTableGroup::Acv | ProtocolTableGroup::Aci => vec![
                ProtocolCol::On,
                ProtocolCol::Range,
                ProtocolCol::Value,
                ProtocolCol::Unit,
                ProtocolCol::Freq,
                ProtocolCol::Detector,
                ProtocolCol::ZeroNull,
                ProtocolCol::Sense,
                ProtocolCol::NplcAper,
                ProtocolCol::Soak,
                ProtocolCol::DmmRange,
                ProtocolCol::Samples,
                ProtocolCol::Reject,
                ProtocolCol::Retries,
                ProtocolCol::Gate,
                ProtocolCol::Action,
            ],
            ProtocolTableGroup::All => vec![
                ProtocolCol::On,
                ProtocolCol::Func,
                ProtocolCol::Range,
                ProtocolCol::Value,
                ProtocolCol::Unit,
                ProtocolCol::Freq,
                ProtocolCol::Detector,
                ProtocolCol::Source,
                ProtocolCol::ZeroNull,
                ProtocolCol::Sense,
                ProtocolCol::NplcAper,
                ProtocolCol::Soak,
                ProtocolCol::DmmRange,
                ProtocolCol::Samples,
                ProtocolCol::Reject,
                ProtocolCol::Retries,
                ProtocolCol::Gate,
                ProtocolCol::Action,
            ],
        };

        let visible_global_indices: Vec<usize> = (0..app.config.custom_points.len())
            .filter(|&idx| {
                let pt = &app.config.custom_points[idx];
                ProtocolTableGroup::for_point(pt).is_supported_by_bench(app)
                    && active_group.matches_point_at(&app.config.custom_points, idx)
            })
            .collect();
        let row_suite_enabled_flags: Vec<bool> = visible_global_indices
            .iter()
            .map(|&gi| {
                let pt = &app.config.custom_points[gi];
                if pt.is_gate_row() {
                    active_group.is_suite_enabled(app)
                } else {
                    ProtocolTableGroup::for_point(pt).is_suite_enabled(app)
                }
            })
            .collect();

        if visible_global_indices.is_empty() {
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!(
                    "No points in {} table yet. Click '+ Add {} Point' or load a preset above.",
                    active_group.label(),
                    active_group.label()
                ))
                .color(pal.text_secondary),
            );
            return;
        }

        let mut remove_global_idx: Option<usize> = None;
        let cal_family = app.config.calibrator_family;
        let global_nplc = pandora_core::active_dmm_nplc(&app.config).unwrap_or(app.config.nplc);
        let global_aper = app.config.ac_aperture_secs;
        let global_reads = app.config.readings_per_point;
        let global_reject = app.config.discard_first_readings;
        let active_primary_dmm = app.config.primary_dmm;
        let active_dmm_int_kind = pandora_core::dmm_integration_kind(active_primary_dmm);
        let active_res_label = pandora_core::active_dmm_resolution_short_label(&app.config);
        let bridge_only_bench = !app.config.has_reference_dmm() && app.config.has_dcc_bridge();
        let default_6010b_cfg = app.config.mil6010b_config.clone();
        let cal_interval = app.config.cal_spec_interval;
        let dut_driver_id: String = app
            .block_diagram
            .bench_setup
            .active_instances_by_role(pandora_instruments::ial::InstrumentType::Dut)
            .into_iter()
            .filter_map(|inst| app.block_diagram.inventory.get(&inst.footprint_id))
            .find(|fp| fp.family == pandora_instruments::ial::InstrumentFamily::Calibrator)
            .map(|fp| fp.driver_id.clone())
            .unwrap_or_else(|| {
                pandora_core::protocol::driver_id_for_calibrator_family(cal_family).to_string()
            });
        let ref_driver_id: String = app
            .config
            .mil6010b_rs_source
            .as_ref()
            .filter(|s| s.enabled && !s.driver_id.is_empty())
            .map(|s| s.driver_id.clone())
            .or_else(|| {
                app.block_diagram
                    .bench_setup
                    .active_instances_with_footprint(&app.block_diagram.inventory)
                    .into_iter()
                    .find(|(inst, fp)| {
                        fp.family == pandora_instruments::ial::InstrumentFamily::Calibrator
                            && matches!(
                                inst.instrument_type,
                                pandora_instruments::ial::InstrumentType::MeasurementReference
                                    | pandora_instruments::ial::InstrumentType::Standard
                            )
                    })
                    .map(|(_, fp)| fp.driver_id.clone())
            })
            .unwrap_or_else(|| dut_driver_id.clone());
        let mut fixed_ohm_standards: Vec<(String, String, f64, f64)> = app
            .block_diagram
            .inventory
            .footprints
            .values()
            .filter(|f| f.family == pandora_instruments::ial::InstrumentFamily::FixedPointStandard)
            .filter_map(|f| {
                let meta = f.fixed_point_standard.as_ref()?;
                let fn_up = meta.function.trim().to_ascii_uppercase();
                let is_ohm = fn_up.is_empty()
                    || matches!(
                        fn_up.as_str(),
                        "OHM" | "OHM4W" | "OHM2W" | "OHM-DCC" | "RES" | "FRES"
                    );
                if !is_ohm {
                    return None;
                }
                let val = meta.value_at_temp(meta.ref_temp_c);
                let tag = if !f.display_tag.trim().is_empty() {
                    f.display_tag.clone()
                } else {
                    f.footprint_id.as_str().to_string()
                };
                let lbl = format!(
                    "{tag} ({} Ω)",
                    pandora_instruments::units::format_trimmed_value(val, 6)
                );
                Some((
                    f.footprint_id.as_str().to_string(),
                    lbl,
                    val,
                    meta.uncertainty_ppm,
                ))
            })
            .collect();
        fixed_ohm_standards.sort_by(|a, b| {
            a.2.partial_cmp(&b.2)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
        let table_h = (crate::theme::remaining_viewport_height(ui) - 44.0).max(300.0);

        let headers: Vec<&'static str> = cols
            .iter()
            .map(|c| c.header(active_group, active_primary_dmm, bridge_only_bench))
            .collect();
        let points_snapshot = app.config.custom_points.clone();
        let ids: Vec<u64> = visible_global_indices
            .iter()
            .map(|&gi| {
                let pt = &points_snapshot[gi];
                egui::Id::new((
                    gi,
                    &pt.function,
                    &pt.range_token,
                    pt.value.to_bits(),
                    pt.freq_hz.to_bits(),
                ))
                .value()
            })
            .collect();
        let cols_for_cell = cols.clone();
        let vis_for_cell = visible_global_indices.clone();
        let cell_at = |r: usize, c: usize| -> crate::grid::Cell {
            let Some(&gi) = vis_for_cell.get(r) else {
                return crate::grid::Cell::empty("");
            };
            let Some(pt) = points_snapshot.get(gi) else {
                return crate::grid::Cell::empty("");
            };
            let Some(&col) = cols_for_cell.get(c) else {
                return crate::grid::Cell::empty("");
            };
            match col {
                ProtocolCol::On => {
                    crate::grid::Cell::text(if pt.enabled { "true" } else { "false" })
                }
                ProtocolCol::Func => crate::grid::Cell::text(&pt.function),
                ProtocolCol::Range => crate::grid::Cell::text(&pt.range_token),
                ProtocolCol::Value => crate::grid::Cell::number(
                    pandora_instruments::units::format_trimmed_value(pt.value, 8),
                    pt.value,
                    &pt.unit,
                ),
                ProtocolCol::Unit => crate::grid::Cell::text(
                    pandora_instruments::units::display_unit_symbol(&pt.unit),
                ),
                ProtocolCol::Freq => {
                    if pt.freq_hz > 0.0 {
                        crate::grid::Cell::number(format!("{:.1}", pt.freq_hz), pt.freq_hz, "Hz")
                    } else {
                        crate::grid::Cell::empty("0")
                    }
                }
                ProtocolCol::Detector => crate::grid::Cell::text(pt.detector_override.label()),
                ProtocolCol::Source => crate::grid::Cell::text(
                    pt.source_footprint_id.as_deref().unwrap_or("Calibrator"),
                ),
                ProtocolCol::ZeroNull => crate::grid::Cell::text(pt.zero_null_action.label()),
                ProtocolCol::Sense => crate::grid::Cell::text(pt.sense_mode.label()),
                ProtocolCol::NplcAper => {
                    if pt.is_gate_row() {
                        crate::grid::Cell::empty("")
                    } else if pt.detector_override == PointDetectorChoice::Mil6010bDcc
                        || pt.function.eq_ignore_ascii_case("OHM-DCC")
                    {
                        let t = pt
                            .mil6010b_override
                            .as_ref()
                            .map_or(default_6010b_cfg.reversal_time_secs, |c| {
                                c.reversal_time_secs
                            });
                        crate::grid::Cell::number(format!("{t} s"), t as f64, "s")
                    } else if let Some(res_lbl) = active_res_label {
                        crate::grid::Cell::text(res_lbl)
                    } else if pt.is_ac_function()
                        && matches!(
                            active_dmm_int_kind,
                            pandora_core::DmmIntegrationKind::Nplc {
                                supports_ac_aper: true,
                                ..
                            }
                        )
                    {
                        let a = pt.aper_override.unwrap_or(global_aper);
                        crate::grid::Cell::number(format!("{a} s"), a, "s")
                    } else {
                        let n = pt.nplc_override.unwrap_or(global_nplc);
                        crate::grid::Cell::number(format!("{n}"), n, "")
                    }
                }
                ProtocolCol::DccRxType => {
                    let t = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.rx_source_type, |c| c.rx_source_type);
                    crate::grid::Cell::text(t.label())
                }
                ProtocolCol::DccRxSource => {
                    let c_opt = pt.mil6010b_override.as_ref();
                    let t = c_opt.map_or(default_6010b_cfg.rx_source_type, |c| c.rx_source_type);
                    if t == pandora_instruments::DccTerminalSourceType::FixedStandard {
                        crate::grid::Cell::empty("")
                    } else {
                        let tok = c_opt
                            .map(|c| c.rx_source_token.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&pt.range_token);
                        crate::grid::Cell::text(tok)
                    }
                }
                ProtocolCol::DccRxValue => crate::grid::Cell::number(
                    format!(
                        "{} Ω",
                        pandora_instruments::units::format_trimmed_value(pt.value, 8)
                    ),
                    pt.value,
                    "Ω",
                ),
                ProtocolCol::DccRsType => {
                    let t = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.rs_source_type, |c| c.rs_source_type);
                    crate::grid::Cell::text(t.label())
                }
                ProtocolCol::DccRsSource => {
                    let c_opt = pt.mil6010b_override.as_ref();
                    let t = c_opt.map_or(default_6010b_cfg.rs_source_type, |c| c.rs_source_type);
                    if t == pandora_instruments::DccTerminalSourceType::FixedStandard {
                        crate::grid::Cell::empty("")
                    } else {
                        let tok = c_opt.map(|c| c.rs_source_token.as_str()).unwrap_or("");
                        crate::grid::Cell::text(tok)
                    }
                }
                ProtocolCol::DccRsValue => {
                    let rs = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.rs_ohms, |c| c.rs_ohms);
                    crate::grid::Cell::number(
                        format!(
                            "{} Ω",
                            pandora_instruments::units::format_trimmed_value(rs, 8)
                        ),
                        rs,
                        "Ω",
                    )
                }
                ProtocolCol::DccIx => {
                    let ix = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.ix_ma, |c| c.ix_ma);
                    crate::grid::Cell::number(format!("{ix:.3} mA"), ix, "mA")
                }
                ProtocolCol::DccIs => {
                    let mut cfg_tmp = pt
                        .mil6010b_override
                        .clone()
                        .unwrap_or_else(|| default_6010b_cfg.clone());
                    if pt.value > 0.0 {
                        cfg_tmp.rx_nominal_ohms = pt.value;
                    }
                    let is_ma = cfg_tmp.expected_is_ma();
                    crate::grid::Cell::number(format!("{is_ma:.3} mA"), is_ma, "mA")
                }
                ProtocolCol::DccRxUnc => {
                    let u = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.rx_uncert_ppm, |c| c.rx_uncert_ppm);
                    crate::grid::Cell::number(format!("{u:.3} ppm"), u, "ppm")
                }
                ProtocolCol::DccRsUnc => {
                    let u = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.rs_uncert_ppm, |c| c.rs_uncert_ppm);
                    crate::grid::Cell::number(format!("{u:.3} ppm"), u, "ppm")
                }
                ProtocolCol::DccRevT => {
                    let t = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.reversal_time_secs, |c| {
                            c.reversal_time_secs
                        });
                    crate::grid::Cell::number(format!("{t} s"), t as f64, "s")
                }
                ProtocolCol::DccOrient => {
                    let o = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.orientation, |c| c.orientation);
                    crate::grid::Cell::text(o.short_label())
                }
                ProtocolCol::DccMeasM => {
                    let m = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.meas_count, |c| c.meas_count);
                    crate::grid::Cell::number(m.to_string(), m as f64, "")
                }
                ProtocolCol::DccStatJ => {
                    let j = pt
                        .mil6010b_override
                        .as_ref()
                        .map_or(default_6010b_cfg.stat_count, |c| c.stat_count);
                    crate::grid::Cell::number(j.to_string(), j as f64, "")
                }
                ProtocolCol::Soak => {
                    let def_s = default_soak_delay_secs_for_point(
                        cal_family,
                        &pt.function,
                        &pt.range_token,
                        pt.value,
                        pt.freq_hz,
                    );
                    let s = pt.soak_delay_secs.unwrap_or(def_s);
                    crate::grid::Cell::number(format!("{s:.1} s"), s, "s")
                }
                ProtocolCol::DmmRange => match pt.dmm_range_override {
                    Some(r) => crate::grid::Cell::number(r.to_string(), r, ""),
                    None => crate::grid::Cell::empty("Auto"),
                },
                ProtocolCol::Samples => {
                    let s = pt.samples_override.unwrap_or(global_reads);
                    crate::grid::Cell::number(s.to_string(), s as f64, "")
                }
                ProtocolCol::Reject => {
                    let rej = pt.reject_override.unwrap_or(global_reject);
                    crate::grid::Cell::number(rej.to_string(), rej as f64, "")
                }
                ProtocolCol::Retries => {
                    crate::grid::Cell::number(pt.max_retries.to_string(), pt.max_retries as f64, "")
                }
                ProtocolCol::Gate => {
                    crate::grid::Cell::text(pt.gate_before.as_deref().unwrap_or(""))
                }
                ProtocolCol::Action => crate::grid::Cell::text("Delete"),
            }
        };

        let table_salt = format!("proto_custom_tbl_{}", active_group.gate_tag());
        let mut grid = crate::grid::Grid::new(ui, &table_salt, &headers, ids, cell_at);
        grid.toolbar(ui);

        let drag_src_id = egui::Id::new("proto_custom_drag_src_row");
        let sel_row_id = egui::Id::new("proto_custom_last_selected_row");
        let clipboard_id = egui::Id::new("proto_custom_points_clipboard");
        let ctx_menu_id = egui::Id::new("proto_custom_ctx_menu_state");

        let mut drag_src: Option<usize> = ui.ctx().data(|d| d.get_temp(drag_src_id));
        let mut drop_target: Option<usize> = None;
        let mut last_sel_row: Option<usize> = None;
        let mut newly_opened_ctx_menu: Option<TestPointContextMenuState> = None;

        let selected_local_rows: Vec<usize> = grid
            .state
            .selected_row_col_slices(visible_global_indices.len(), cols.len())
            .0;
        let secondary_click_pos: Option<egui::Pos2> = ui.input(|i| {
            if i.pointer.secondary_clicked() {
                i.pointer.interact_pos()
            } else {
                None
            }
        });

        let scroll_out = crate::theme::show_bidirectional_table(
            ui,
            format!("proto_custom_hscroll_{}", active_group.gate_tag()),
            42.0,
            80.0,
            Some(table_h),
            |ui, tbl_h| {
                ui.visuals_mut().widgets.noninteractive.bg_stroke = egui::Stroke::NONE;
                let table_viewport_clip = ui.clip_rect();
                let mut builder = TableBuilder::new(ui)
                    .id_salt(&table_salt)
                    .striped(true)
                    .resizable(true)
                    .min_scrolled_height(80.0)
                    .max_scroll_height(tbl_h);
                for col in &cols {
                    builder = builder.column(col.column_spec());
                }
                if let Some(target) = grid.scroll_target() {
                    builder = builder.scroll_to_row(target, None);
                }

                let row_heights: Vec<f32> = visible_global_indices
                    .iter()
                    .map(|&gi| {
                        if app.config.custom_points[gi].is_gate_row() {
                            46.0
                        } else {
                            30.0
                        }
                    })
                    .collect();

                builder
                    .header(26.0, |mut h| {
                        for (c, col_lbl) in headers.iter().enumerate() {
                            let resp = grid.column(&mut h, true, |ui| {
                                ui.label(RichText::new(*col_lbl).strong());
                            });
                            grid.header(&resp, c);
                        }
                    })
                    .body(|body| {
                        body.heterogeneous_rows(row_heights.into_iter(), |mut row| {
                            let local_r = row.index();
                            let gi = visible_global_indices[local_r];
                            let row_suite_enabled =
                                row_suite_enabled_flags.get(local_r).copied().unwrap_or(true);
                            let is_sel = grid.selected_row(local_r) || grid.is_all_selected();
                            if is_sel {
                                last_sel_row = Some(gi);
                            }
                            row.set_selected(is_sel);
                            let mut row_bounds = egui::Rect::NOTHING;
                            let ref_dmm_active = app.config.has_reference_dmm();
                            let pt = &mut app.config.custom_points[gi];

                            let is_gate = pt.is_gate_row();
                            let mut gate_span_min: Option<egui::Pos2> = None;
                            let num_cols = cols.len();
                            let gate_col_idx = cols
                                .iter()
                                .position(|c| *c == ProtocolCol::Gate)
                                .unwrap_or(num_cols.saturating_sub(2));
                            let range_col_idx = cols
                                .iter()
                                .position(|c| *c == ProtocolCol::Range)
                                .unwrap_or(1);

                            for (c_idx, &col) in cols.iter().enumerate() {
                                if is_gate && c_idx >= range_col_idx && c_idx <= gate_col_idx {
                                    if c_idx == range_col_idx {
                                        let resp = grid.column(&mut row, false, |_ui| {});
                                        gate_span_min = Some(resp.rect.min);
                                        row_bounds = row_bounds.union(resp.rect);
                                        grid.cell_no_context_menu(&resp, local_r, c_idx);
                                    } else if c_idx < gate_col_idx {
                                        row.col(|_ui| {});
                                    } else {
                                        let gate_text = pt.gate_before.get_or_insert_with(|| {
                                            "Verify wiring / safety connections before continuing"
                                                .to_string()
                                        });
                                        let mut gate_rect = egui::Rect::NOTHING;
                                        row.col(|ui| {
                                            let span_min = gate_span_min
                                                .unwrap_or(ui.max_rect().min);
                                            let span_max = ui.max_rect().max;
                                            let full_span =
                                                egui::Rect::from_min_max(span_min, span_max);
                                            gate_rect = full_span;
                                            let span_rect = egui::Rect::from_min_max(
                                                egui::pos2(
                                                    full_span.left() + 2.0,
                                                    full_span.top() + 2.0,
                                                ),
                                                egui::pos2(
                                                    full_span.right() - 2.0,
                                                    full_span.bottom() - 2.0,
                                                ),
                                            );
                                            let span_clip =
                                                table_viewport_clip.intersect(full_span);
                                            let backdrop = if is_sel {
                                                ui.visuals()
                                                    .selection
                                                    .bg_fill
                                                    .gamma_multiply(0.35)
                                            } else if local_r % 2 == 1 {
                                                ui.visuals().faint_bg_color
                                            } else {
                                                pal.card_bg
                                            };
                                            ui.painter()
                                                .with_clip_rect(span_clip)
                                                .rect_filled(full_span, 0.0, backdrop);
                                            let mut child = ui.new_child(
                                                egui::UiBuilder::new()
                                                    .max_rect(span_rect)
                                                    .layout(egui::Layout::left_to_right(
                                                        egui::Align::Center,
                                                    )),
                                            );
                                            child.set_clip_rect(span_clip);
                                            let wire_lbl = pt
                                                .wiring_group
                                                .map(|g| g.editor_label())
                                                .unwrap_or("No Diagram (Message Only)");
                                            crate::theme::combo_box(("cust_gate_wire", gi))
                                                .selected_text(wire_lbl)
                                                .width(185.0)
                                                .show_ui(&mut child, |ui| {
                                                    ui.selectable_value(
                                                        &mut pt.wiring_group,
                                                        None,
                                                        "No Diagram (Message Only)",
                                                    );
                                                    for &preset in
                                                        pandora_core::WiringGroup::EDITOR_PRESETS
                                                    {
                                                        ui.selectable_value(
                                                            &mut pt.wiring_group,
                                                            Some(preset),
                                                            preset.editor_label(),
                                                        );
                                                    }
                                                });
                                            child.add(
                                                egui::TextEdit::multiline(gate_text)
                                                    .id_salt(("cust_gate_prompt", gi))
                                                    .desired_rows(2)
                                                    .desired_width(
                                                        (span_rect.width() - 205.0).max(120.0),
                                                    )
                                                    .hint_text(
                                                        "Operator Gate Prompt (calibrator pauses in STBY and displays this message)...",
                                                    ),
                                            );
                                        });
                                        if gate_rect.is_positive() {
                                            row_bounds = row_bounds.union(gate_rect);
                                        }
                                    }
                                    continue;
                                }

                                let resp = grid.column(&mut row, false, |ui| {
                                    if !row_suite_enabled {
                                        ui.multiply_opacity(0.45);
                                    }
                                    match col {
                                    ProtocolCol::On => {
                                        let cb = ui.checkbox(&mut pt.enabled, "");
                                        if !row_suite_enabled {
                                            cb.on_hover_text(
                                                "Suite disabled in Calibration Parameters -> Function Suites (enable suite to run this point).",
                                            );
                                        }
                                    }
                                    ProtocolCol::Func => {
                                        crate::theme::combo_box(("cust_pt_fn", gi))
                                            .selected_text(&pt.function)
                                            .width(66.0)
                                            .show_ui(ui, |ui| {
                                                for f in [
                                                    "DCV", "ACV", "OHM", "OHM2W", "OHM-DCC", "DCI",
                                                    "ACI", "GATE",
                                                ] {
                                                    if ui
                                                        .selectable_label(pt.function == f, f)
                                                        .clicked()
                                                    {
                                                        pt.function = f.to_string();
                                                        if f == "GATE" {
                                                            pt.range_token = "GATE".to_string();
                                                            pt.unit.clear();
                                                            if pt.gate_before.is_none() {
                                                                pt.gate_before = Some(
                                                                    "Verify wiring / safety connections before continuing".to_string(),
                                                                );
                                                            }
                                                        } else {
                                                            pt.unit = match f {
                                                                "OHM" | "OHM2W" | "OHM-DCC" => {
                                                                    "OHM"
                                                                }
                                                                "DCI" | "ACI" => "A",
                                                                _ => "V",
                                                            }
                                                            .to_string();
                                                            if f == "OHM-DCC" {
                                                                pt.detector_override =
                                                                    PointDetectorChoice::Mil6010bDcc;
                                                                pt.sense_mode =
                                                                    pandora_core::SenseModeChoice::FourWire;
                                                            }
                                                            if let Some(&(def_tok, _)) =
                                                                custom_range_choices_for(
                                                                    f, is_datron,
                                                                )
                                                                .first()
                                                            {
                                                                pt.range_token =
                                                                    def_tok.to_string();
                                                            }
                                                        }
                                                    }
                                                }
                                            });
                                    }
                                    ProtocolCol::Range => {
                                        let cal_fn = match pt.function.to_ascii_uppercase().as_str()
                                        {
                                            "ACV" => pandora_instruments::CalFunction::AcVolts,
                                            "OHM" | "OHM-DCC" => {
                                                pandora_instruments::CalFunction::Resistance4W
                                            }
                                            "OHM2W" => {
                                                pandora_instruments::CalFunction::Resistance2W
                                            }
                                            "DCI" => pandora_instruments::CalFunction::DcCurrent,
                                            "ACI" => pandora_instruments::CalFunction::AcCurrent,
                                            _ => pandora_instruments::CalFunction::DcVolts,
                                        };
                                        let human_rng = if is_datron {
                                            pandora_instruments::units::human_datron_range_label(
                                                cal_fn,
                                                &pt.range_token,
                                            )
                                        } else {
                                            pandora_instruments::units::human_calibrator_range_label(
                                                &pt.range_token,
                                            )
                                        };
                                        let choices =
                                            custom_range_choices_for(&pt.function, is_datron);
                                        crate::theme::combo_box(("cust_pt_rng", gi))
                                            .selected_text(&human_rng)
                                            .width(86.0)
                                            .show_ui(ui, |ui| {
                                                for &(tok, lbl) in choices {
                                                    ui.selectable_value(
                                                        &mut pt.range_token,
                                                        tok.to_string(),
                                                        lbl,
                                                    );
                                                }
                                            });
                                    }
                                    ProtocolCol::Value => {
                                        ui.add(
                                            egui::DragValue::new(&mut pt.value)
                                                .custom_formatter(|v, _| {
                                                    pandora_instruments::units::format_trimmed_value(
                                                        v, 8,
                                                    )
                                                })
                                                .speed(0.01)
                                                .max_decimals(8),
                                        );
                                    }
                                    ProtocolCol::Unit => {
                                        ui.monospace(
                                            pandora_instruments::units::display_unit_symbol(
                                                &pt.unit,
                                            ),
                                        );
                                    }
                                    ProtocolCol::Freq => {
                                        ui.add(
                                            egui::DragValue::new(&mut pt.freq_hz)
                                                .speed(10.0)
                                                .range(0.0..=30_000_000.0),
                                        );
                                    }
                                    ProtocolCol::Detector => {
                                        crate::theme::combo_box(("cust_pt_det", gi))
                                            .selected_text(pt.detector_override.label())
                                            .width(116.0)
                                            .show_ui(ui, |ui| {
                                                for det in PointDetectorChoice::ALL {
                                                    ui.selectable_value(
                                                        &mut pt.detector_override,
                                                        det,
                                                        det.label(),
                                                    );
                                                }
                                            });
                                    }
                                    ProtocolCol::Source => {
                                        let avail_stds: Vec<(String, String)> = app
                                            .block_diagram
                                            .inventory
                                            .footprints
                                            .values()
                                            .filter(|f| {
                                                f.family
                                                    == pandora_instruments::ial::InstrumentFamily::FixedPointStandard
                                            })
                                            .map(|f| {
                                                let lbl = if !f.display_tag.is_empty() {
                                                    f.display_tag.clone()
                                                } else {
                                                    f.footprint_id.as_str().to_string()
                                                };
                                                (f.footprint_id.as_str().to_string(), lbl)
                                            })
                                            .collect();
                                        let cur_lbl = pt
                                            .source_footprint_id
                                            .as_deref()
                                            .and_then(|id| {
                                                avail_stds
                                                    .iter()
                                                    .find(|(k, _)| k == id)
                                                    .map(|(_, l)| l.as_str())
                                            })
                                            .unwrap_or("Calibrator");
                                        crate::theme::combo_box(("cust_pt_src", gi))
                                            .selected_text(cur_lbl)
                                            .width(116.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut pt.source_footprint_id,
                                                    None,
                                                    "Calibrator (Active)",
                                                );
                                                for (fp_id, lbl) in &avail_stds {
                                                    ui.selectable_value(
                                                        &mut pt.source_footprint_id,
                                                        Some(fp_id.clone()),
                                                        lbl.as_str(),
                                                    );
                                                }
                                            });
                                    }
                                    ProtocolCol::ZeroNull => {
                                        crate::theme::combo_box(("cust_pt_znull", gi))
                                            .selected_text(pt.zero_null_action.label())
                                            .width(86.0)
                                            .show_ui(ui, |ui| {
                                                for za in pandora_core::ZeroNullAction::ALL {
                                                    ui.selectable_value(
                                                        &mut pt.zero_null_action,
                                                        za,
                                                        za.label(),
                                                    );
                                                }
                                            });
                                    }
                                    ProtocolCol::Sense => {
                                        crate::theme::combo_box(("cust_pt_sense", gi))
                                            .selected_text(pt.sense_mode.label())
                                            .width(54.0)
                                            .show_ui(ui, |ui| {
                                                for sm in pandora_core::SenseModeChoice::ALL {
                                                    ui.selectable_value(
                                                        &mut pt.sense_mode,
                                                        sm,
                                                        sm.label(),
                                                    );
                                                }
                                            });
                                    }
                                    ProtocolCol::NplcAper => {
                                        let is_bridge_row = pt.detector_override
                                            == PointDetectorChoice::Mil6010bDcc
                                            || pt.function.eq_ignore_ascii_case("OHM-DCC");
                                        if is_bridge_row {
                                            let pt_val = pt.value;
                                            let cfg =
                                                pt.mil6010b_override.get_or_insert_with(|| {
                                                    let mut c = default_6010b_cfg.clone();
                                                    if pt_val > 0.0 {
                                                        c.rx_nominal_ohms = pt_val;
                                                    }
                                                    c
                                                });
                                            ui.add(
                                                egui::DragValue::new(&mut cfg.reversal_time_secs)
                                                    .range(
                                                        pandora_core::MIL6010B_REVERSAL_MIN_SECS
                                                            ..=pandora_core::MIL6010B_REVERSAL_MAX_SECS,
                                                    )
                                                    .prefix("T=")
                                                    .suffix(" s"),
                                            )
                                            .on_hover_text(
                                                "MIL 6010B current-reversal sampling period T in seconds (T2..T999)",
                                            );
                                        } else {
                                            let pt_dmm_applicable = ref_dmm_active
                                                && !matches!(
                                                    pt.detector_override,
                                                    PointDetectorChoice::Fluke5790A
                                                );
                                            match active_dmm_int_kind {
                                                pandora_core::DmmIntegrationKind::Resolution {
                                                    ..
                                                } => {
                                                    let res_lbl =
                                                        active_res_label.unwrap_or("Driver");
                                                    ui.add_enabled_ui(pt_dmm_applicable, |ui| {
                                                        ui.monospace(res_lbl).on_hover_text(format!(
                                                            "{} configures integration via Resolution ({}) in Calibration Parameters rather than NPLC.",
                                                            active_primary_dmm.short_label(),
                                                            res_lbl
                                                        ));
                                                    });
                                                }
                                                pandora_core::DmmIntegrationKind::Nplc {
                                                    min: nplc_min,
                                                    max: nplc_max,
                                                    supports_ac_aper,
                                                    ..
                                                } => {
                                                    if pt.is_ac_function() && supports_ac_aper {
                                                        let mut has_aper =
                                                            pt.aper_override.is_some();
                                                        ui.add_enabled_ui(pt_dmm_applicable, |ui| {
                                                            ui.horizontal(|ui| {
                                                                if ui
                                                                    .checkbox(&mut has_aper, "")
                                                                    .changed()
                                                                {
                                                                    pt.aper_override = if has_aper {
                                                                        Some(global_aper)
                                                                    } else {
                                                                        None
                                                                    };
                                                                }
                                                                if let Some(ref mut aper_v) =
                                                                    pt.aper_override
                                                                {
                                                                    ui.add(
                                                                        egui::DragValue::new(
                                                                            aper_v,
                                                                        )
                                                                        .speed(0.001)
                                                                        .range(5.0e-7..=1.0)
                                                                        .max_decimals(6)
                                                                        .suffix(" s"),
                                                                    );
                                                                } else {
                                                                    ui.weak(format!(
                                                                        "{} s",
                                                                        pandora_instruments::units::format_trimmed_value(
                                                                            global_aper, 6,
                                                                        )
                                                                    ));
                                                                }
                                                            });
                                                        });
                                                    } else {
                                                        let mut has_nplc =
                                                            pt.nplc_override.is_some();
                                                        ui.add_enabled_ui(pt_dmm_applicable, |ui| {
                                                            ui.horizontal(|ui| {
                                                                if ui
                                                                    .checkbox(&mut has_nplc, "")
                                                                    .changed()
                                                                {
                                                                    pt.nplc_override = if has_nplc {
                                                                        Some(global_nplc.clamp(
                                                                            nplc_min, nplc_max,
                                                                        ))
                                                                    } else {
                                                                        None
                                                                    };
                                                                }
                                                                if let Some(ref mut nplc_v) =
                                                                    pt.nplc_override
                                                                {
                                                                    *nplc_v = nplc_v
                                                                        .clamp(nplc_min, nplc_max);
                                                                    ui.add(
                                                                        egui::DragValue::new(
                                                                            nplc_v,
                                                                        )
                                                                        .speed(0.5)
                                                                        .range(nplc_min..=nplc_max)
                                                                        .max_decimals(3),
                                                                    )
                                                                    .on_hover_text(format!(
                                                                        "{} NPLC bounds: {nplc_min}..={nplc_max}",
                                                                        active_primary_dmm
                                                                            .short_label()
                                                                    ));
                                                                } else {
                                                                    ui.weak(
                                                                        pandora_instruments::units::format_trimmed_value(
                                                                            global_nplc, 3,
                                                                        ),
                                                                    );
                                                                }
                                                            });
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    ProtocolCol::DccRxType => {
                                        let pt_val = pt.value;
                                        let pt_rng = pt.range_token.clone();
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            if c.rx_source_token.is_empty() {
                                                c.rx_source_token = pt_rng.clone();
                                            }
                                            c
                                        });
                                        let prev_type = cfg.rx_source_type;
                                        ui.horizontal(|ui| {
                                            crate::theme::combo_box(("tp_dcc_rx_type", gi))
                                                .selected_text(cfg.rx_source_type.label())
                                                .width(if cfg.rx_source_type
                                                    == pandora_instruments::DccTerminalSourceType::FixedStandard
                                                {
                                                    74.0
                                                } else {
                                                    144.0
                                                })
                                                .show_ui(ui, |ui| {
                                                    for st in pandora_instruments::DccTerminalSourceType::ALL {
                                                        ui.selectable_value(
                                                            &mut cfg.rx_source_type,
                                                            st,
                                                            st.label(),
                                                        );
                                                    }
                                                });
                                            if cfg.rx_source_type != prev_type {
                                                match cfg.rx_source_type {
                                                    pandora_instruments::DccTerminalSourceType::FixedStandard => {
                                                        cfg.rx_source_token.clear();
                                                        let best = fixed_ohm_standards
                                                            .iter()
                                                            .min_by(|a, b| {
                                                                let da = (a.2 - pt.value).abs();
                                                                let db = (b.2 - pt.value).abs();
                                                                da.partial_cmp(&db)
                                                                    .unwrap_or(std::cmp::Ordering::Equal)
                                                            });
                                                        if let Some((fp_id, _, val, unc)) = best {
                                                            cfg.rx_footprint_id = Some(fp_id.clone());
                                                            pt.value = *val;
                                                            cfg.rx_nominal_ohms = *val;
                                                            cfg.rx_uncert_ppm = *unc;
                                                        }
                                                    }
                                                    pandora_instruments::DccTerminalSourceType::DutCalibrator
                                                    | pandora_instruments::DccTerminalSourceType::ReferenceCalibrator => {
                                                        cfg.rx_footprint_id = None;
                                                        let drv = if cfg.rx_source_type
                                                            == pandora_instruments::DccTerminalSourceType::DutCalibrator
                                                        {
                                                            dut_driver_id.as_str()
                                                        } else {
                                                            ref_driver_id.as_str()
                                                        };
                                                        let (tok, _, val) =
                                                            pandora_core::protocol::dcc_nearest_cardinal_for_driver(
                                                                drv,
                                                                pt.value,
                                                            );
                                                        cfg.rx_source_token = tok.to_string();
                                                        pt.range_token = tok.to_string();
                                                        pt.value = val;
                                                        cfg.rx_nominal_ohms = val;
                                                        if let Some(u) = pandora_core::live_eval::lookup_ial_resistance_uncertainty_ppm(
                                                            drv,
                                                            val,
                                                            cal_interval,
                                                        ) {
                                                            cfg.rx_uncert_ppm = u;
                                                        }
                                                    }
                                                }
                                            }
                                            if cfg.rx_source_type
                                                == pandora_instruments::DccTerminalSourceType::FixedStandard
                                            {
                                                let cur_std = cfg
                                                    .rx_footprint_id
                                                    .as_deref()
                                                    .and_then(|id| {
                                                        fixed_ohm_standards
                                                            .iter()
                                                            .find(|(k, _, _, _)| k == id)
                                                    })
                                                    .map(|(_, lbl, _, _)| lbl.as_str())
                                                    .unwrap_or(if fixed_ohm_standards.is_empty() {
                                                        "(no std)"
                                                    } else {
                                                        "Select std..."
                                                    });
                                                crate::theme::combo_box(("tp_dcc_rx_std", gi))
                                                    .selected_text(cur_std)
                                                    .width(74.0)
                                                    .show_ui(ui, |ui| {
                                                        for (fp_id, lbl, val, unc) in
                                                            &fixed_ohm_standards
                                                        {
                                                            let sel = cfg
                                                                .rx_footprint_id
                                                                .as_deref()
                                                                == Some(fp_id.as_str());
                                                            if ui
                                                                .selectable_label(sel, lbl.as_str())
                                                                .clicked()
                                                            {
                                                                cfg.rx_footprint_id =
                                                                    Some(fp_id.clone());
                                                                pt.value = *val;
                                                                cfg.rx_nominal_ohms = *val;
                                                                cfg.rx_uncert_ppm = *unc;
                                                            }
                                                        }
                                                    });
                                            }
                                        });
                                    }
                                    ProtocolCol::DccRxSource => {
                                        let pt_val = pt.value;
                                        let pt_rng = pt.range_token.clone();
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            if c.rx_source_token.is_empty() {
                                                c.rx_source_token = pt_rng.clone();
                                            }
                                            c
                                        });
                                        let is_fixed = cfg.rx_source_type
                                            == pandora_instruments::DccTerminalSourceType::FixedStandard;
                                        if is_fixed {
                                            ui.add_enabled_ui(false, |ui| {
                                                crate::theme::combo_box(("tp_dcc_rx_src_dis", gi))
                                                    .selected_text("")
                                                    .width(86.0)
                                                    .show_ui(ui, |_| {});
                                            });
                                        } else {
                                            let drv = if cfg.rx_source_type
                                                == pandora_instruments::DccTerminalSourceType::DutCalibrator
                                            {
                                                dut_driver_id.as_str()
                                            } else {
                                                ref_driver_id.as_str()
                                            };
                                            let choices =
                                                pandora_core::protocol::dcc_cardinal_choices_for_driver(
                                                    drv,
                                                );
                                            if cfg.rx_source_token.is_empty() {
                                                let (tok, _, _) =
                                                    pandora_core::protocol::dcc_nearest_cardinal_for_driver(
                                                        drv,
                                                        pt.value,
                                                    );
                                                cfg.rx_source_token = tok.to_string();
                                            }
                                            let cur_lbl = choices
                                                .iter()
                                                .find(|(t, _, _)| {
                                                    t.eq_ignore_ascii_case(&cfg.rx_source_token)
                                                })
                                                .map(|(_, l, _)| *l)
                                                .unwrap_or(&cfg.rx_source_token);
                                            crate::theme::combo_box(("tp_dcc_rx_src", gi))
                                                .selected_text(cur_lbl)
                                                .width(86.0)
                                                .show_ui(ui, |ui| {
                                                    for &(tok, lbl, val) in choices {
                                                        let sel = cfg
                                                            .rx_source_token
                                                            .eq_ignore_ascii_case(tok);
                                                        if ui.selectable_label(sel, lbl).clicked() {
                                                            cfg.rx_source_token = tok.to_string();
                                                            pt.range_token = tok.to_string();
                                                            pt.value = val;
                                                            cfg.rx_nominal_ohms = val;
                                                            if let Some(u) = pandora_core::live_eval::lookup_ial_resistance_uncertainty_ppm(
                                                                drv,
                                                                val,
                                                                cal_interval,
                                                            ) {
                                                                cfg.rx_uncert_ppm = u;
                                                            }
                                                        }
                                                    }
                                                });
                                        }
                                    }
                                    ProtocolCol::DccRxValue => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        let is_fixed = cfg.rx_source_type
                                            == pandora_instruments::DccTerminalSourceType::FixedStandard;
                                        if is_fixed {
                                            if let Some((_, _, std_val, std_unc)) = cfg
                                                .rx_footprint_id
                                                .as_deref()
                                                .and_then(|id| {
                                                    fixed_ohm_standards
                                                        .iter()
                                                        .find(|(k, _, _, _)| k == id)
                                                })
                                            {
                                                pt.value = *std_val;
                                                cfg.rx_nominal_ohms = *std_val;
                                                if cfg.rx_uncert_ppm <= 0.0 {
                                                    cfg.rx_uncert_ppm = *std_unc;
                                                }
                                            }
                                        }
                                        ui.add_enabled_ui(!is_fixed, |ui| {
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut pt.value)
                                                        .custom_formatter(|v, _| {
                                                            pandora_instruments::units::format_trimmed_value(
                                                                v, 8,
                                                            )
                                                        })
                                                        .speed(1e-3)
                                                        .range(1e-4..=1e9)
                                                        .max_decimals(8)
                                                        .suffix(" Ω"),
                                                )
                                                .changed()
                                            {
                                                cfg.rx_nominal_ohms = pt.value;
                                            }
                                        });
                                        if pt.value > 0.0 {
                                            cfg.rx_nominal_ohms = pt.value;
                                        }
                                    }
                                    ProtocolCol::DccRsType => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        let prev_type = cfg.rs_source_type;
                                        ui.horizontal(|ui| {
                                            crate::theme::combo_box(("tp_dcc_rs_type", gi))
                                                .selected_text(cfg.rs_source_type.label())
                                                .width(if cfg.rs_source_type
                                                    == pandora_instruments::DccTerminalSourceType::FixedStandard
                                                {
                                                    74.0
                                                } else {
                                                    144.0
                                                })
                                                .show_ui(ui, |ui| {
                                                    for st in pandora_instruments::DccTerminalSourceType::ALL {
                                                        ui.selectable_value(
                                                            &mut cfg.rs_source_type,
                                                            st,
                                                            st.label(),
                                                        );
                                                    }
                                                });
                                            if cfg.rs_source_type != prev_type {
                                                match cfg.rs_source_type {
                                                    pandora_instruments::DccTerminalSourceType::FixedStandard => {
                                                        cfg.rs_source_token.clear();
                                                        let best = fixed_ohm_standards
                                                            .iter()
                                                            .min_by(|a, b| {
                                                                let da = (a.2 - cfg.rs_ohms).abs();
                                                                let db = (b.2 - cfg.rs_ohms).abs();
                                                                da.partial_cmp(&db)
                                                                    .unwrap_or(std::cmp::Ordering::Equal)
                                                            });
                                                        if let Some((fp_id, _, val, unc)) = best {
                                                            cfg.rs_footprint_id = Some(fp_id.clone());
                                                            cfg.rs_ohms = *val;
                                                            cfg.rs_uncert_ppm = *unc;
                                                        }
                                                    }
                                                    pandora_instruments::DccTerminalSourceType::DutCalibrator
                                                    | pandora_instruments::DccTerminalSourceType::ReferenceCalibrator => {
                                                        cfg.rs_footprint_id = None;
                                                        let drv = if cfg.rs_source_type
                                                            == pandora_instruments::DccTerminalSourceType::DutCalibrator
                                                        {
                                                            dut_driver_id.as_str()
                                                        } else {
                                                            ref_driver_id.as_str()
                                                        };
                                                        let (tok, _, val) =
                                                            pandora_core::protocol::dcc_nearest_cardinal_for_driver(
                                                                drv,
                                                                cfg.rs_ohms,
                                                            );
                                                        cfg.rs_source_token = tok.to_string();
                                                        cfg.rs_ohms = val;
                                                        if let Some(u) = pandora_core::live_eval::lookup_ial_resistance_uncertainty_ppm(
                                                            drv,
                                                            val,
                                                            cal_interval,
                                                        ) {
                                                            cfg.rs_uncert_ppm = u;
                                                        }
                                                    }
                                                }
                                            }
                                            if cfg.rs_source_type
                                                == pandora_instruments::DccTerminalSourceType::FixedStandard
                                            {
                                                let cur_std = cfg
                                                    .rs_footprint_id
                                                    .as_deref()
                                                    .and_then(|id| {
                                                        fixed_ohm_standards
                                                            .iter()
                                                            .find(|(k, _, _, _)| k == id)
                                                    })
                                                    .map(|(_, lbl, _, _)| lbl.as_str())
                                                    .unwrap_or(if fixed_ohm_standards.is_empty() {
                                                        "(no std)"
                                                    } else {
                                                        "Select std..."
                                                    });
                                                crate::theme::combo_box(("tp_dcc_rs_std", gi))
                                                    .selected_text(cur_std)
                                                    .width(74.0)
                                                    .show_ui(ui, |ui| {
                                                        for (fp_id, lbl, val, unc) in
                                                            &fixed_ohm_standards
                                                        {
                                                            let sel = cfg
                                                                .rs_footprint_id
                                                                .as_deref()
                                                                == Some(fp_id.as_str());
                                                            if ui
                                                                .selectable_label(sel, lbl.as_str())
                                                                .clicked()
                                                            {
                                                                cfg.rs_footprint_id =
                                                                    Some(fp_id.clone());
                                                                cfg.rs_ohms = *val;
                                                                cfg.rs_uncert_ppm = *unc;
                                                            }
                                                        }
                                                    });
                                            }
                                        });
                                    }
                                    ProtocolCol::DccRsSource => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        let is_fixed = cfg.rs_source_type
                                            == pandora_instruments::DccTerminalSourceType::FixedStandard;
                                        if is_fixed {
                                            ui.add_enabled_ui(false, |ui| {
                                                crate::theme::combo_box(("tp_dcc_rs_src_dis", gi))
                                                    .selected_text("")
                                                    .width(86.0)
                                                    .show_ui(ui, |_| {});
                                            });
                                        } else {
                                            let drv = if cfg.rs_source_type
                                                == pandora_instruments::DccTerminalSourceType::DutCalibrator
                                            {
                                                dut_driver_id.as_str()
                                            } else {
                                                ref_driver_id.as_str()
                                            };
                                            let choices =
                                                pandora_core::protocol::dcc_cardinal_choices_for_driver(
                                                    drv,
                                                );
                                            if cfg.rs_source_token.is_empty() {
                                                let (tok, _, _) =
                                                    pandora_core::protocol::dcc_nearest_cardinal_for_driver(
                                                        drv,
                                                        cfg.rs_ohms,
                                                    );
                                                cfg.rs_source_token = tok.to_string();
                                            }
                                            let cur_lbl = choices
                                                .iter()
                                                .find(|(t, _, _)| {
                                                    t.eq_ignore_ascii_case(&cfg.rs_source_token)
                                                })
                                                .map(|(_, l, _)| *l)
                                                .unwrap_or(&cfg.rs_source_token);
                                            crate::theme::combo_box(("tp_dcc_rs_src", gi))
                                                .selected_text(cur_lbl)
                                                .width(86.0)
                                                .show_ui(ui, |ui| {
                                                    for &(tok, lbl, val) in choices {
                                                        let sel = cfg
                                                            .rs_source_token
                                                            .eq_ignore_ascii_case(tok);
                                                        if ui.selectable_label(sel, lbl).clicked() {
                                                            cfg.rs_source_token = tok.to_string();
                                                            cfg.rs_ohms = val;
                                                            if let Some(u) = pandora_core::live_eval::lookup_ial_resistance_uncertainty_ppm(
                                                                drv,
                                                                val,
                                                                cal_interval,
                                                            ) {
                                                                cfg.rs_uncert_ppm = u;
                                                            }
                                                        }
                                                    }
                                                });
                                        }
                                    }
                                    ProtocolCol::DccRsValue => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        let is_fixed = cfg.rs_source_type
                                            == pandora_instruments::DccTerminalSourceType::FixedStandard;
                                        if is_fixed {
                                            if let Some((_, _, std_val, std_unc)) = cfg
                                                .rs_footprint_id
                                                .as_deref()
                                                .and_then(|id| {
                                                    fixed_ohm_standards
                                                        .iter()
                                                        .find(|(k, _, _, _)| k == id)
                                                })
                                            {
                                                cfg.rs_ohms = *std_val;
                                                if cfg.rs_uncert_ppm <= 0.0 {
                                                    cfg.rs_uncert_ppm = *std_unc;
                                                }
                                            }
                                        }
                                        ui.add_enabled_ui(!is_fixed, |ui| {
                                            ui.add(
                                                egui::DragValue::new(&mut cfg.rs_ohms)
                                                    .custom_formatter(|v, _| {
                                                        pandora_instruments::units::format_trimmed_value(
                                                            v, 8,
                                                        )
                                                    })
                                                    .speed(1e-3)
                                                    .range(1e-4..=1e9)
                                                    .max_decimals(8)
                                                    .suffix(" Ω"),
                                            );
                                        });
                                    }
                                    ProtocolCol::DccIx => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        ui.add(
                                            egui::DragValue::new(&mut cfg.ix_ma)
                                                .speed(0.5)
                                                .range(
                                                    pandora_instruments::MIL6010B_MIN_IX_MA
                                                        ..=pandora_instruments::MIL6010B_MAX_IX_MA,
                                                )
                                                .fixed_decimals(3)
                                                .suffix(" mA"),
                                        );
                                    }
                                    ProtocolCol::DccIs => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        if pt_val > 0.0 {
                                            cfg.rx_nominal_ohms = pt_val;
                                        }
                                        let is_ma = cfg.expected_is_ma();
                                        let col_txt = if is_ma
                                            > pandora_instruments::MIL6010B_MAX_IX_MA
                                        {
                                            pal.bad
                                        } else {
                                            pal.text_secondary
                                        };
                                        ui.label(
                                            RichText::new(format!("{is_ma:.3} mA"))
                                                .monospace()
                                                .color(col_txt),
                                        )
                                        .on_hover_text(format!(
                                            "Readonly: Test Is [mA] = Ix × (Rx / Rs) = {:.3} × ({:.6} / {:.6})",
                                            cfg.ix_ma, cfg.rx_nominal_ohms, cfg.rs_ohms
                                        ));
                                    }
                                    ProtocolCol::DccRxUnc => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        if cfg.rx_uncert_ppm <= 0.0 && pt_val > 0.0 {
                                            match cfg.rx_source_type {
                                                pandora_instruments::DccTerminalSourceType::FixedStandard => {
                                                    if let Some((_, _, _, std_unc)) = cfg
                                                        .rx_footprint_id
                                                        .as_deref()
                                                        .and_then(|id| {
                                                            fixed_ohm_standards
                                                                .iter()
                                                                .find(|(k, _, _, _)| k == id)
                                                        })
                                                    {
                                                        cfg.rx_uncert_ppm = *std_unc;
                                                    }
                                                }
                                                pandora_instruments::DccTerminalSourceType::DutCalibrator => {
                                                    if let Some(u) = pandora_core::live_eval::lookup_ial_resistance_uncertainty_ppm(
                                                        &dut_driver_id,
                                                        pt_val,
                                                        cal_interval,
                                                    ) {
                                                        cfg.rx_uncert_ppm = u;
                                                    }
                                                }
                                                pandora_instruments::DccTerminalSourceType::ReferenceCalibrator => {
                                                    if let Some(u) = pandora_core::live_eval::lookup_ial_resistance_uncertainty_ppm(
                                                        &ref_driver_id,
                                                        pt_val,
                                                        cal_interval,
                                                    ) {
                                                        cfg.rx_uncert_ppm = u;
                                                    }
                                                }
                                            }
                                        }
                                        ui.add(
                                            egui::DragValue::new(&mut cfg.rx_uncert_ppm)
                                                .speed(0.01)
                                                .range(0.0..=1000.0)
                                                .fixed_decimals(3)
                                                .suffix(" ppm"),
                                        );
                                    }
                                    ProtocolCol::DccRsUnc => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        if cfg.rs_uncert_ppm <= 0.0 && cfg.rs_ohms > 0.0 {
                                            match cfg.rs_source_type {
                                                pandora_instruments::DccTerminalSourceType::FixedStandard => {
                                                    if let Some((_, _, _, std_unc)) = cfg
                                                        .rs_footprint_id
                                                        .as_deref()
                                                        .and_then(|id| {
                                                            fixed_ohm_standards
                                                                .iter()
                                                                .find(|(k, _, _, _)| k == id)
                                                        })
                                                    {
                                                        cfg.rs_uncert_ppm = *std_unc;
                                                    }
                                                }
                                                pandora_instruments::DccTerminalSourceType::DutCalibrator => {
                                                    if let Some(u) = pandora_core::live_eval::lookup_ial_resistance_uncertainty_ppm(
                                                        &dut_driver_id,
                                                        cfg.rs_ohms,
                                                        cal_interval,
                                                    ) {
                                                        cfg.rs_uncert_ppm = u;
                                                    }
                                                }
                                                pandora_instruments::DccTerminalSourceType::ReferenceCalibrator => {
                                                    if let Some(u) = pandora_core::live_eval::lookup_ial_resistance_uncertainty_ppm(
                                                        &ref_driver_id,
                                                        cfg.rs_ohms,
                                                        cal_interval,
                                                    ) {
                                                        cfg.rs_uncert_ppm = u;
                                                    }
                                                }
                                            }
                                        }
                                        ui.add(
                                            egui::DragValue::new(&mut cfg.rs_uncert_ppm)
                                                .speed(0.01)
                                                .range(0.0..=1000.0)
                                                .fixed_decimals(3)
                                                .suffix(" ppm"),
                                        );
                                    }
                                    ProtocolCol::DccRevT => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        ui.add(
                                            egui::DragValue::new(&mut cfg.reversal_time_secs)
                                                .range(2..=999)
                                                .suffix(" s"),
                                        );
                                    }
                                    ProtocolCol::DccOrient => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        crate::theme::combo_box(("tp_6010b_orient", gi))
                                            .selected_text(cfg.orientation.short_label())
                                            .width(92.0)
                                            .show_ui(ui, |ui| {
                                                for o in pandora_instruments::Mil6010bOrientation::ALL
                                                {
                                                    ui.selectable_value(
                                                        &mut cfg.orientation,
                                                        o,
                                                        o.label(),
                                                    );
                                                }
                                            });
                                    }
                                    ProtocolCol::DccMeasM => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        ui.add(
                                            egui::DragValue::new(&mut cfg.meas_count)
                                                .range(1..=100_000)
                                                .prefix("M="),
                                        );
                                    }
                                    ProtocolCol::DccStatJ => {
                                        let pt_val = pt.value;
                                        let cfg = pt.mil6010b_override.get_or_insert_with(|| {
                                            let mut c = default_6010b_cfg.clone();
                                            if pt_val > 0.0 {
                                                c.rx_nominal_ohms = pt_val;
                                            }
                                            c
                                        });
                                        ui.add(
                                            egui::DragValue::new(&mut cfg.stat_count)
                                                .range(1..=100_000)
                                                .prefix("J="),
                                        );
                                    }
                                    ProtocolCol::Soak => {
                                        let def_soak = default_soak_delay_secs_for_point(
                                            cal_family,
                                            &pt.function,
                                            &pt.range_token,
                                            pt.value,
                                            pt.freq_hz,
                                        );
                                        let mut has_soak = pt.soak_delay_secs.is_some();
                                        ui.horizontal(|ui| {
                                            if ui.checkbox(&mut has_soak, "").changed() {
                                                pt.soak_delay_secs = if has_soak {
                                                    Some(def_soak)
                                                } else {
                                                    None
                                                };
                                            }
                                            if let Some(ref mut soak_v) = pt.soak_delay_secs {
                                                ui.add(
                                                    egui::DragValue::new(soak_v)
                                                        .speed(0.5)
                                                        .range(0.0..=600.0)
                                                        .fixed_decimals(1)
                                                        .suffix(" s"),
                                                );
                                            } else {
                                                ui.weak(format!("{def_soak:.1} s"));
                                            }
                                        });
                                    }
                                    ProtocolCol::DmmRange => {
                                        let fn_up = pt.function.trim().to_ascii_uppercase();
                                        let cal_fn = match fn_up.as_str() {
                                            "ACV" => pandora_instruments::CalFunction::AcVolts,
                                            "WBV" => pandora_instruments::CalFunction::WidebandAc,
                                            "DCI" => pandora_instruments::CalFunction::DcCurrent,
                                            "ACI" => pandora_instruments::CalFunction::AcCurrent,
                                            "OHM2W" | "RES2W" => {
                                                pandora_instruments::CalFunction::Resistance2W
                                            }
                                            "OHM" | "OHM4W" | "OHM-DCC" | "OHMDCC" | "RES" => {
                                                pandora_instruments::CalFunction::Resistance4W
                                            }
                                            _ => pandora_instruments::CalFunction::DcVolts,
                                        };
                                        let dmm_ranges = pandora_core::dmm_ranges_for_function(
                                            active_primary_dmm,
                                            cal_fn,
                                        );
                                        let sel_txt = match pt.dmm_range_override {
                                            None => "Auto".to_string(),
                                            Some(r) => dmm_ranges
                                                .iter()
                                                .find(|(rv, _)| {
                                                    (*rv - r).abs() <= rv.abs().max(1e-12) * 1e-4
                                                })
                                                .map(|(_, lbl)| lbl.clone())
                                                .unwrap_or_else(|| {
                                                    pandora_instruments::units::format_trimmed_value(
                                                        r, 4,
                                                    )
                                                }),
                                        };
                                        crate::theme::combo_box(("tp_dmm_rng", gi))
                                            .selected_text(sel_txt)
                                            .width(84.0)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut pt.dmm_range_override,
                                                    None,
                                                    "Auto (optimal)",
                                                );
                                                for (rv, rlbl) in &dmm_ranges {
                                                    ui.selectable_value(
                                                        &mut pt.dmm_range_override,
                                                        Some(*rv),
                                                        rlbl,
                                                    );
                                                }
                                            });
                                    }
                                    ProtocolCol::Samples => {
                                        let mut has_s = pt.samples_override.is_some();
                                        ui.horizontal(|ui| {
                                            if ui.checkbox(&mut has_s, "").changed() {
                                                pt.samples_override = if has_s {
                                                    Some(global_reads)
                                                } else {
                                                    None
                                                };
                                            }
                                            if let Some(ref mut s) = pt.samples_override {
                                                ui.add(egui::DragValue::new(s));
                                            } else {
                                                ui.weak(format!("{global_reads}"));
                                            }
                                        });
                                    }
                                    ProtocolCol::Reject => {
                                        let mut has_r = pt.reject_override.is_some();
                                        ui.horizontal(|ui| {
                                            if ui.checkbox(&mut has_r, "").changed() {
                                                pt.reject_override = if has_r {
                                                    Some(global_reject)
                                                } else {
                                                    None
                                                };
                                            }
                                            if let Some(ref mut r) = pt.reject_override {
                                                ui.add(egui::DragValue::new(r));
                                            } else {
                                                ui.weak(format!("{global_reject}"));
                                            }
                                        });
                                    }
                                    ProtocolCol::Retries => {
                                        ui.add(
                                            egui::DragValue::new(&mut pt.max_retries).range(
                                                0..=pandora_core::protocol::MAX_POINT_RETRIES,
                                            ),
                                        );
                                    }
                                    ProtocolCol::Gate => {
                                        let mut has_gate = pt.gate_before.is_some();
                                        ui.horizontal(|ui| {
                                            if ui.checkbox(&mut has_gate, "").changed() {
                                                pt.gate_before = if has_gate {
                                                    Some("Confirm setup & proceed".to_string())
                                                } else {
                                                    None
                                                };
                                            }
                                            if let Some(ref mut gmsg) = pt.gate_before {
                                                ui.add(
                                                    egui::TextEdit::singleline(gmsg)
                                                        .desired_width(92.0)
                                                        .hint_text("Gate prompt"),
                                                );
                                            } else {
                                                ui.weak("—");
                                            }
                                        });
                                    }
                                    ProtocolCol::Action => {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            let handle = ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("≡").strong().size(13.0),
                                                    )
                                                    .sense(egui::Sense::click_and_drag()),
                                                )
                                                .on_hover_text(
                                                    "Drag up or down to reorder this test point",
                                                );
                                            if handle.drag_started() {
                                                drag_src = Some(gi);
                                                ui.ctx()
                                                    .data_mut(|d| d.insert_temp(drag_src_id, gi));
                                            }
                                            if let Some(src) = drag_src {
                                                if let Some(ptr) = ui.ctx().pointer_interact_pos() {
                                                    let row_rect = ui.max_rect();
                                                    if ptr.y >= row_rect.top()
                                                        && ptr.y <= row_rect.bottom()
                                                        && src != gi
                                                    {
                                                        drop_target = Some(gi);
                                                        ui.painter().hline(
                                                            row_rect.x_range(),
                                                            if src < gi {
                                                                row_rect.bottom()
                                                            } else {
                                                                row_rect.top()
                                                            },
                                                            egui::Stroke::new(2.0_f32, pal.accent),
                                                        );
                                                    }
                                                }
                                            }
                                            if ui.button("Delete").clicked() {
                                                remove_global_idx = Some(gi);
                                            }
                                        });
                                    }
                                    }
                                });
                                row_bounds = row_bounds.union(resp.rect);
                                grid.cell_no_context_menu(&resp, local_r, c_idx);
                            }

                            // Detect right-click ANYWHERE over this row (including directly on ComboBox/DragValue/Checkbox/TextEdit).
                            if let Some(click_pos) = secondary_click_pos {
                                if row_bounds.is_positive()
                                    && table_viewport_clip.contains(click_pos)
                                    && row_bounds.contains(click_pos)
                                {
                                    let target_globals: Vec<usize> =
                                        if selected_local_rows.contains(&local_r)
                                            && !selected_local_rows.is_empty()
                                        {
                                            selected_local_rows
                                                .iter()
                                                .filter_map(|&lr| {
                                                    visible_global_indices.get(lr).copied()
                                                })
                                                .collect()
                                        } else {
                                            vec![gi]
                                        };
                                    newly_opened_ctx_menu = Some(TestPointContextMenuState {
                                        anchor_global: gi,
                                        target_globals,
                                        pos: click_pos,
                                        group: active_group,
                                    });
                                }
                            }
                        });
                    })
            },
        );
        crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);

        if let Some(sel) = last_sel_row {
            ui.ctx().data_mut(|d| d.insert_temp(sel_row_id, sel));
        }

        // Open new right-click menu if user secondary-clicked a row this frame
        if let Some(new_menu) = newly_opened_ctx_menu {
            ui.ctx().data_mut(|d| d.insert_temp(ctx_menu_id, new_menu));
        }

        // Render active context menu popup (if open)
        let active_menu: Option<TestPointContextMenuState> =
            ui.ctx().data(|d| d.get_temp(ctx_menu_id));
        if let Some(menu_state) = active_menu {
            let clipboard_len: usize = ui.ctx().data(|d| {
                d.get_temp::<Vec<EditableTestPoint>>(clipboard_id)
                    .map_or(0, |v| v.len())
            });
            let (chosen_action, should_close) = render_test_point_context_menu_popup(
                ui.ctx(),
                &menu_state,
                clipboard_len,
                is_datron,
                pal,
            );
            if should_close {
                ui.ctx()
                    .data_mut(|d| d.remove::<TestPointContextMenuState>(ctx_menu_id));
            }
            if let Some(ctx_action) = chosen_action {
                if ctx_action == TestPointContextAction::SelectAll {
                    grid.select_all();
                    grid.state.is_focused = true;
                    ui.ctx().memory_mut(|m| m.request_focus(grid.focus_id));
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(grid.id, grid.state.clone()));
                    ui.ctx().request_repaint();
                } else {
                    let mut clip: Vec<EditableTestPoint> = ui
                        .ctx()
                        .data(|d| d.get_temp(clipboard_id))
                        .unwrap_or_default();
                    let new_sel = apply_test_point_context_action(
                        &mut app.config.custom_points,
                        &mut clip,
                        ctx_action,
                    );
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(clipboard_id, clip);
                        if let Some(s) = new_sel {
                            d.insert_temp(sel_row_id, s);
                        } else {
                            d.remove::<usize>(sel_row_id);
                        }
                    });
                }
            }
        }

        if ui.input(|i| i.pointer.any_released()) {
            if let (Some(src), Some(dst)) = (drag_src, drop_target) {
                if src < app.config.custom_points.len()
                    && dst < app.config.custom_points.len()
                    && src != dst
                {
                    let moved = app.config.custom_points.remove(src);
                    app.config.custom_points.insert(dst, moved);
                    ui.ctx().data_mut(|d| d.insert_temp(sel_row_id, dst));
                }
            }
            ui.ctx().data_mut(|d| d.remove::<usize>(drag_src_id));
        }
        if let Some(idx) = remove_global_idx {
            if idx < app.config.custom_points.len() {
                app.config.custom_points.remove(idx);
            }
        }
    }

    /// Workspace 3: `3. Test Point Protocol` (dedicated protocol profile & editable table + compact run control bar).
    pub fn show_test_point_protocol(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let is_datron =
            app.flavor == crate::AppFlavor::Datron4708 || app.config.calibrator_family.is_datron();
        let d_model = app.config.calibrator_family.to_datron_model();
        let d_intv = match app.config.cal_spec_interval {
            CalInterval::Hours24 => pandora_core::datron_specs::DatronSpecInterval::Hours24,
            CalInterval::Days90 => pandora_core::datron_specs::DatronSpecInterval::Days90,
            CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                pandora_core::datron_specs::DatronSpecInterval::Year1
            }
        };
        let allow_ext_5790a = app.config.operation_mode == OperationMode::ExtendedCalibration
            || app.config.use_5790a_for_acv
            || app.config.use_5790a_for_aci;

        let has_5725a_amp = app.calibrator_state.as_ref().is_some_and(|c| c.boost_5725a)
            || app.config.current_post == CurrentPostChoice::Boost5725A;
        let use_5790a_input1 = app.config.meter_5790a_input == Meter5790AInputChoice::Input1;
        let builtin_preview = if app.config.point_profile != VerificationPointProfile::CustomTable {
            Some(
                if app.config.point_profile == VerificationPointProfile::Fluke5790AAcv {
                    default_editable_points_for_5790a_acv(
                        app.config.calibrator_family,
                        has_5725a_amp,
                        use_5790a_input1,
                    )
                } else if is_datron {
                    default_editable_points_for_datron_profile(
                        d_model,
                        d_intv,
                        app.config.point_profile,
                        allow_ext_5790a,
                    )
                } else {
                    default_editable_points_for_profile_with_5725a(
                        app.config.point_profile,
                        has_5725a_amp,
                    )
                },
            )
        } else {
            None
        };

        let unc_mode_id = egui::Id::new("tp_uncertainty_editor_mode");
        let mut show_uncertainty_editor: bool = ui
            .ctx()
            .data_mut(|d| d.get_temp(unc_mode_id).unwrap_or(false));

        let render_tp_header = |ui: &mut egui::Ui,
                                show_uncertainty_editor: &mut bool,
                                app: &Cal5700App| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Test Points Editor")
                        .size(28.0)
                        .strong()
                        .color(pal.table_chart_title),
                );
                let (en_cnt, tot_cnt) = if let Some(ref pv) = builtin_preview {
                    (pv.iter().filter(|p| p.enabled).count(), pv.len())
                } else {
                    (
                        app.config
                            .custom_points
                            .iter()
                            .filter(|p| p.enabled)
                            .count(),
                        app.config.custom_points.len(),
                    )
                };
                draw_pill(
                    ui,
                    &format!(
                        "{en_cnt} / {tot_cnt} pts • {}",
                        app.config.point_profile.label_for_family(is_datron)
                    ),
                    pal.accent_fg(),
                    pal.accent_soft_bg,
                );
            });
            ui.label(
                RichText::new(
                    "Select a factory test point profile or customize individual setpoints, detectors, NPLC integration, soak delays, and sample counts.",
                )
                .color(pal.text_secondary),
            );
            ui.add_space(8.0);

            // Sub-page toggle: Points Table vs Test Points Uncertainty Editor
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(
                        !*show_uncertainty_editor,
                        RichText::new("Points Table").strong(),
                    )
                    .clicked()
                {
                    *show_uncertainty_editor = false;
                }
                if ui
                    .selectable_label(
                        *show_uncertainty_editor,
                        RichText::new("Test Points Uncertainty Editor").strong(),
                    )
                    .on_hover_text(
                        "Configure source calibrator & reference instrument uncertainties (meters, shunts, dividers, custom contributors) and export the detailed Uncertainty Calculation PDF report.",
                    )
                    .clicked()
                {
                    *show_uncertainty_editor = true;
                }
            });
            ui.ctx()
                .data_mut(|d| d.insert_temp(unc_mode_id, *show_uncertainty_editor));
            ui.add_space(6.0);
        };

        egui::ScrollArea::vertical()
            .id_salt("test_point_protocol_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                render_tp_header(ui, &mut show_uncertainty_editor, app);
                if show_uncertainty_editor {
                    let active_points: Vec<EditableTestPoint> = builtin_preview
                        .clone()
                        .unwrap_or_else(|| app.config.custom_points.clone());
                    Self::show_uncertainty_editor_panel(app, ui, pal, is_datron, &active_points);
                    return;
                }

                // Compact Run Control Bar so user can Start / Pause / Stop directly from Section 3 (#2)
                // Start / Pause / Stop & Standby live in the left rail; Capture Stage lives in Calibration Parameters.
                ui.add_space(10.0);

                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());

                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Protocol Profile:").size(14.5).strong());
                        let prev_prof = app.config.point_profile;
                        for prof in VerificationPointProfile::ALL {
                            ui.selectable_value(
                                &mut app.config.point_profile,
                                prof,
                                prof.label_for_family(is_datron),
                            );
                        }
                        if app.config.point_profile != prev_prof
                            && app.config.point_profile == VerificationPointProfile::CustomTable
                            && app.config.custom_points.is_empty()
                        {
                            app.config.custom_points = if is_datron {
                                default_editable_points_for_datron_profile(
                                    d_model,
                                    d_intv,
                                    prev_prof,
                                    allow_ext_5790a,
                                )
                            } else {
                                default_editable_points_for_profile_with_5725a(
                                    prev_prof,
                                    has_5725a_amp,
                                )
                            };
                        }
                    });
                    ui.add_space(6.0);

                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button(RichText::new("Reset Defaults").strong())
                            .on_hover_text(
                                "Reset Custom Editable Table to the per-instrument default .pps spell (if supplied in default_spells/) or factory default test points",
                            )
                            .clicked()
                        {
                            let app_dir = pandora_transport::resolve_app_path(std::path::Path::new("."));
                            if let Some(def_spell) =
                                pandora_core::pps::load_default_pps_for_bench(&app_dir, &app.config)
                            {
                                app.config.custom_points = def_spell.points;
                                if let Some(ref settings) = def_spell.app_settings {
                                    settings.apply_to_config(&mut app.config);
                                }
                            } else {
                                app.config.custom_points = if is_datron {
                                    default_editable_points_for_datron_profile(
                                        d_model,
                                        d_intv,
                                        VerificationPointProfile::ServiceManual,
                                        allow_ext_5790a,
                                    )
                                } else {
                                    default_editable_points_for_profile_with_5725a(
                                        VerificationPointProfile::ServiceManual,
                                        has_5725a_amp,
                                    )
                                };
                                app.config.custom_points =
                                    pandora_core::expand_zero_ohm_points_for_dmm(
                                        std::mem::take(&mut app.config.custom_points),
                                        app.config.primary_dmm,
                                    );
                                pandora_core::apply_optimal_dmm_ranges_to_points(
                                    &mut app.config.custom_points,
                                    app.config.primary_dmm,
                                );
                            }
                            app.config.point_profile = VerificationPointProfile::CustomTable;
                        }
                        if ui
                            .button(format!(
                                "Optimize {} Ranges",
                                app.config.primary_dmm.short_label()
                            ))
                            .on_hover_text(
                                "Assign optimal fixed Reference DMM ranges to every point to minimize combined total uncertainty while preserving calibrator source scales",
                            )
                            .clicked()
                        {
                            app.config.custom_points =
                                pandora_core::expand_zero_ohm_points_for_dmm(
                                    std::mem::take(&mut app.config.custom_points),
                                    app.config.primary_dmm,
                                );
                            pandora_core::apply_optimal_dmm_ranges_to_points(
                                &mut app.config.custom_points,
                                app.config.primary_dmm,
                            );
                        }
                        let is_res_only = app.config.calibrator_family.is_resistance_only();
                        let is_dcv_only = app.config.calibrator_family.is_dcv_only();
                        let source_supports_ac = !is_res_only && !is_dcv_only;
                        let show_5790a_btns = app.config.has_ac_transfer_standard() && source_supports_ac;
                        if is_datron {
                            if ui.button("Load Datron Sec. 7 Cardinal -> Custom").clicked() {
                                app.config.custom_points =
                                    default_editable_points_for_datron_profile(
                                        d_model,
                                        d_intv,
                                        VerificationPointProfile::ServiceManual,
                                        allow_ext_5790a,
                                    );
                                app.config.custom_points =
                                    pandora_core::expand_zero_ohm_points_for_dmm(
                                        std::mem::take(&mut app.config.custom_points),
                                        app.config.primary_dmm,
                                    );
                                pandora_core::apply_optimal_dmm_ranges_to_points(
                                    &mut app.config.custom_points,
                                    app.config.primary_dmm,
                                );
                                app.config.point_profile = VerificationPointProfile::CustomTable;
                            }
                            if ui
                                .button("Load Datron Overrange (1.9x) -> Custom")
                                .on_hover_text(
                                    "Populate Custom Editable Table with Datron 10% / 50% / 100% / 1.9x overrange points and optimal DMM ranges",
                                )
                                .clicked()
                            {
                                app.config.custom_points =
                                    default_editable_points_for_datron_profile(
                                        d_model,
                                        d_intv,
                                        VerificationPointProfile::Dmm3458AAligned,
                                        allow_ext_5790a,
                                    );
                                app.config.custom_points =
                                    pandora_core::expand_zero_ohm_points_for_dmm(
                                        std::mem::take(&mut app.config.custom_points),
                                        app.config.primary_dmm,
                                    );
                                pandora_core::apply_optimal_dmm_ranges_to_points(
                                    &mut app.config.custom_points,
                                    app.config.primary_dmm,
                                );
                                app.config.point_profile = VerificationPointProfile::CustomTable;
                            }
                        } else if !is_res_only && !is_dcv_only {
                            if ui.button("Load Service Manual -> Custom").clicked() {
                                app.config.custom_points =
                                    default_editable_points_for_profile_with_5725a(
                                        VerificationPointProfile::ServiceManual,
                                        has_5725a_amp,
                                    );
                                app.config.custom_points =
                                    pandora_core::expand_zero_ohm_points_for_dmm(
                                        std::mem::take(&mut app.config.custom_points),
                                        app.config.primary_dmm,
                                    );
                                pandora_core::apply_optimal_dmm_ranges_to_points(
                                    &mut app.config.custom_points,
                                    app.config.primary_dmm,
                                );
                                app.config.point_profile = VerificationPointProfile::CustomTable;
                            }
                            if ui.button("Load 10%/50%/100% -> Custom").clicked() {
                                app.config.custom_points =
                                    default_editable_points_for_profile_with_5725a(
                                        VerificationPointProfile::Dmm3458AAligned,
                                        has_5725a_amp,
                                    );
                                app.config.custom_points =
                                    pandora_core::expand_zero_ohm_points_for_dmm(
                                        std::mem::take(&mut app.config.custom_points),
                                        app.config.primary_dmm,
                                    );
                                pandora_core::apply_optimal_dmm_ranges_to_points(
                                    &mut app.config.custom_points,
                                    app.config.primary_dmm,
                                );
                                app.config.point_profile = VerificationPointProfile::CustomTable;
                            }
                        }
                        if show_5790a_btns {
                            if ui
                                .button(
                                    RichText::new("Load 5790A ACV -> Custom")
                                        .strong()
                                        .color(pal.accent_fg()),
                                )
                                .on_hover_text(
                                    "Populate Custom Editable Table with the spec-filtered 27-frequency x 46-pair Fluke 5790A ACV matrix",
                                )
                                .clicked()
                            {
                                app.config.custom_points = default_editable_points_for_5790a_acv(
                                    app.config.calibrator_family,
                                    has_5725a_amp,
                                    use_5790a_input1,
                                );
                                app.config.point_profile = VerificationPointProfile::CustomTable;
                            }
                            if ui
                                .button(
                                    RichText::new("Load 5790A Granular ACV/ACI -> Custom")
                                        .color(pal.accent_fg()),
                                )
                                .on_hover_text(
                                    "Populate Custom Editable Table with granular Fluke 5790A ACV & ACI frequency flatness points across all ranges",
                                )
                                .clicked()
                            {
                                app.config.custom_points = default_editable_points_for_5790a_ac(
                                    is_datron,
                                    app.config.calibrator_family,
                                    has_5725a_amp,
                                );
                                app.config.point_profile = VerificationPointProfile::CustomTable;
                            }
                        }
                        if app.config.point_profile == VerificationPointProfile::CustomTable
                            && ui.button("Enable All").clicked()
                        {
                            for p in &mut app.config.custom_points {
                                p.enabled = true;
                            }
                        }
                    });

                    if app.config.use_5790a_for_acv || app.config.use_5790a_for_aci {
                        ui.add_space(4.0);
                        Frame::NONE
                            .fill(pal.accent_soft_bg)
                            .stroke(Stroke::new(1.0_f32, pal.accent))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    draw_pill(ui, "5790A AC STANDARD", Color32::WHITE, pal.accent);
                                    ui.label(
                                        RichText::new(
                                            "Fluke 5790A measurement is enabled in Calibration Settings. Click 'Load 5790A Granular ACV/ACI -> Custom' above for dense multi-frequency ACV/ACI points, or set per-row Detector to 'Fluke 5790A'.",
                                        )
                                        .size(12.2)
                                        .color(pal.text_primary),
                                    );
                                });
                            });
                    }
                    ui.add_space(6.0);

                    // Pandora Protocol Spell (.pps) Import / Export Bar (available on all profiles)
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Protocol Spell (.pps):").strong());
                        if app.protocol_pps_path_text.trim().is_empty() {
                            app.protocol_pps_path_text = pandora_transport::resolve_app_path(
                                std::path::Path::new(&app.output_dir_text),
                            )
                            .join("protocol_custom.pps")
                            .display()
                            .to_string();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut app.protocol_pps_path_text)
                                .desired_width(270.0),
                        );
                        if ui
                            .button(RichText::new("Export .pps Spell").strong())
                            .on_hover_text(
                                "Save the active protocol (points, per-point detectors/soak/NPLC, and pre-run commands) as a human-editable .pps Pandora Protocol Spell",
                            )
                            .clicked()
                        {
                            let path = pandora_transport::resolve_app_path(
                                std::path::Path::new(app.protocol_pps_path_text.trim()),
                            );
                            if let Some(parent) = path.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            let active_pts: Vec<EditableTestPoint> =
                                if let Some(ref pv) = builtin_preview {
                                    pv.clone()
                                } else {
                                    app.config.custom_points.clone()
                                };
                            let spell_name = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Pandora Spell");
                            let (text, exported_cnt) =
                                pandora_core::pps::export_pps_spell_for_ial(
                                    spell_name,
                                    &app.config,
                                    &active_pts,
                                );
                            match std::fs::write(&path, text.as_bytes()) {
                                Ok(()) => {
                                    app.protocol_pps_path_text = path.display().to_string();
                                    app.push_log(
                                        LogLevel::Success,
                                        format!(
                                            "Exported .pps spell ({exported_cnt} active IAL steps + settings & uncertainty dataset) -> {}",
                                            path.display()
                                        ),
                                    );
                                }
                                Err(e) => {
                                    app.push_log(
                                        LogLevel::Error,
                                        format!("Failed to write .pps spell: {e}"),
                                    );
                                }
                            }
                        }
                        if ui
                            .button(RichText::new("Import .pps Spell").strong())
                            .on_hover_text(
                                "Load a .pps Pandora Protocol Spell (text script or JSON); merges subset points into more capable setups and restores saved settings & uncertainty dataset",
                            )
                            .clicked()
                        {
                            let path = pandora_transport::resolve_app_path(
                                std::path::Path::new(app.protocol_pps_path_text.trim()),
                            );
                            match std::fs::read_to_string(&path)
                                .map_err(|e| e.to_string())
                                .and_then(|raw| parse_pps_spell(&raw))
                            {
                                Ok(spell) => {
                                    let step_cnt = spell.points.len();
                                    let (merged_upd, merged_add) =
                                        pandora_core::pps::merge_pps_subset_points(
                                            &mut app.config.custom_points,
                                            spell.points,
                                        );
                                    app.config.point_profile = VerificationPointProfile::CustomTable;
                                    if let Some(ref settings) = spell.app_settings {
                                        settings.apply_to_config(&mut app.config);
                                    }
                                    if let Some(cpre) = spell.calibrator_pre_commands {
                                        app.config.pre_run_calibrator_cmds = cpre;
                                    }
                                    if let Some(mpre) = spell.meter_3458a_pre_commands {
                                        app.config.pre_run_meter_cmds = mpre;
                                    }
                                    if let Some(fpre) = spell.meter_5790a_pre_commands {
                                        app.config.pre_run_5790a_cmds = fpre;
                                    }
                                    if spell.global_soak_delay_secs.is_some() {
                                        app.config.global_soak_delay_secs =
                                            spell.global_soak_delay_secs;
                                    }
                                    app.protocol_pps_path_text = path.display().to_string();
                                    app.push_log(
                                        LogLevel::Success,
                                        format!(
                                            "Imported .pps spell '{}' ({step_cnt} steps: {merged_upd} updated, {merged_add} added) <- {}",
                                            spell.name,
                                            path.display()
                                        ),
                                    );
                                }
                                Err(e) => {
                                    app.push_log(
                                        LogLevel::Error,
                                        format!("Failed to import .pps spell: {e}"),
                                    );
                                }
                            }
                        }
                        if ui
                            .button(RichText::new("Spell Guide (PDF)").color(pal.accent_fg()))
                            .on_hover_text(
                                "Export and open the Pandora Protocol Spell (.pps) Language & Formatting Guide PDF (loops, gates, macros, NPLC/APER)",
                            )
                            .clicked()
                        {
                            let pdf_path = pandora_transport::resolve_app_path(
                                std::path::Path::new(&app.output_dir_text),
                            )
                            .join("Pandora_Protocol_Spell_Guide.pdf");
                            match pandora_reporting::write_protocol_spell_guide_pdf(&pdf_path) {
                                Ok(p) => {
                                    app.push_log(
                                        LogLevel::Success,
                                        format!("Exported Protocol Spell Guide PDF -> {}", p.display()),
                                    );
                                    Cal5700App::open_path_in_os_file_manager(&p);
                                }
                                Err(e) => {
                                    app.push_log(
                                        LogLevel::Error,
                                        format!("Failed to export Protocol Spell Guide PDF: {e}"),
                                    );
                                }
                            }
                        }
                    });
                    ui.add_space(6.0);

                    if app.config.point_profile == VerificationPointProfile::CustomTable {
                        Self::show_custom_points_by_function(app, ui, pal, is_datron);
                    } else {
                        let preview = if is_datron {
                            default_editable_points_for_datron_profile(
                                d_model,
                                d_intv,
                                app.config.point_profile,
                                allow_ext_5790a,
                            )
                        } else {
                            default_editable_points_for_profile(app.config.point_profile)
                        };
                        let hv_cnt = preview
                            .iter()
                            .filter(|p| {
                                p.unit.eq_ignore_ascii_case("V")
                                    && p.value.abs() > pandora_core::HV_GATE_THRESHOLD_V
                            })
                            .count();
                        let ohm2w_cnt = preview
                            .iter()
                            .filter(|p| p.function.eq_ignore_ascii_case("OHM2W"))
                            .count();

                        ui.horizontal_wrapped(|ui| {
                            draw_pill(ui, "BUILT-IN PROFILE PREVIEW", Color32::WHITE, pal.pass);
                            ui.label(
                                RichText::new(format!(
                                    "{} — {} points ({} HV > {} V, {} OHM 2W)",
                                    app.config.point_profile.label_for_family(is_datron),
                                    preview.len(),
                                    hv_cnt,
                                    pandora_core::HV_GATE_THRESHOLD_V as u32,
                                    ohm2w_cnt
                                ))
                                .size(13.0)
                                .strong()
                                .color(pal.text_primary),
                            );
                            if ui
                                .button(
                                    RichText::new("Customize in Editable Table")
                                        .strong()
                                        .color(pal.accent_fg()),
                                )
                                .on_hover_text(
                                    "Copy all points from this built-in profile into the Custom Editable Table for per-row editing",
                                )
                                .clicked()
                            {
                                app.config.custom_points = preview.clone();
                                app.config.point_profile = VerificationPointProfile::CustomTable;
                            }
                        });
                        ui.add_space(6.0);

                        let cal_family = app.config.calibrator_family;
                        let global_nplc =
                            pandora_core::active_dmm_nplc(&app.config).unwrap_or(app.config.nplc);
                        let global_aper = app.config.ac_aperture_secs;
                        let global_soak = app.config.global_soak_delay_secs;
                        let preview_dmm = app.config.primary_dmm;
                        let preview_int_kind = pandora_core::dmm_integration_kind(preview_dmm);
                        let preview_res_lbl =
                            pandora_core::active_dmm_resolution_short_label(&app.config);
                        let preview_bridge_only =
                            !app.config.has_reference_dmm() && app.config.has_dcc_bridge();
                        let preview_rev_t = app.config.mil6010b_config.reversal_time_secs;
                        let table_h =
                            (crate::theme::remaining_viewport_height(ui) - 40.0).max(320.0);

                        let prof_tag = app.config.point_profile as u8;
                        let ids: Vec<u64> = preview
                            .iter()
                            .enumerate()
                            .map(|(i, pt)| {
                                egui::Id::new((
                                    prof_tag,
                                    is_datron,
                                    i,
                                    &pt.function,
                                    &pt.range_token,
                                    pt.value.to_bits(),
                                    pt.freq_hz.to_bits(),
                                ))
                                .value()
                            })
                            .collect();
                        let int_col_hdr = pandora_core::dmm_integration_column_header(
                            preview_dmm,
                            false,
                            true,
                            preview_bridge_only,
                        );
                        let preview_headers: [&str; 9] = [
                            "#",
                            "Func",
                            "Range",
                            "Nominal",
                            "Unit",
                            "Freq [Hz]",
                            "Detector",
                            int_col_hdr,
                            "Soak [s]",
                        ];
                        let cell_at = |r: usize, c: usize| -> crate::grid::Cell {
                            let Some(pt) = preview.get(r) else {
                                return crate::grid::Cell::empty("");
                            };
                            match c {
                                0 => crate::grid::Cell::text((r + 1).to_string()),
                                1 => crate::grid::Cell::text(&pt.function),
                                2 => {
                                    let cal_fn = match pt.function.to_ascii_uppercase().as_str() {
                                        "ACV" => pandora_instruments::CalFunction::AcVolts,
                                        "OHM" => pandora_instruments::CalFunction::Resistance4W,
                                        "OHM2W" => {
                                            pandora_instruments::CalFunction::Resistance2W
                                        }
                                        "DCI" => pandora_instruments::CalFunction::DcCurrent,
                                        "ACI" => pandora_instruments::CalFunction::AcCurrent,
                                        _ => pandora_instruments::CalFunction::DcVolts,
                                    };
                                    let rng_lbl = if is_datron {
                                        pandora_instruments::units::human_datron_range_label(
                                            cal_fn,
                                            &pt.range_token,
                                        )
                                    } else {
                                        pandora_instruments::units::human_calibrator_range_label(
                                            &pt.range_token,
                                        )
                                    };
                                    crate::grid::Cell::text(rng_lbl)
                                }
                                3 => {
                                    let nom_txt = pandora_instruments::units::format_trimmed_value(
                                        pt.value, 8,
                                    );
                                    crate::grid::Cell::number(nom_txt, pt.value, &pt.unit)
                                }
                                4 => crate::grid::Cell::text(
                                    pandora_instruments::units::display_unit_symbol(&pt.unit),
                                ),
                                5 => {
                                    if pt.freq_hz > 0.0 {
                                        crate::grid::Cell::number(
                                            format!("{:.1}", pt.freq_hz),
                                            pt.freq_hz,
                                            "Hz",
                                        )
                                    } else {
                                        crate::grid::Cell::empty("—")
                                    }
                                }
                                6 => crate::grid::Cell::text(pt.detector_override.label()),
                                7 => {
                                    if pt.is_gate_row() {
                                        crate::grid::Cell::empty("")
                                    } else if pt.detector_override
                                        == PointDetectorChoice::Mil6010bDcc
                                        || pt.function.eq_ignore_ascii_case("OHM-DCC")
                                    {
                                        let t = pt
                                            .mil6010b_override
                                            .as_ref()
                                            .map_or(preview_rev_t, |c| c.reversal_time_secs);
                                        crate::grid::Cell::number(format!("{t} s"), t as f64, "s")
                                    } else if let Some(res_lbl) = preview_res_lbl {
                                        crate::grid::Cell::text(res_lbl)
                                    } else if pt.is_ac_function()
                                        && matches!(
                                            preview_int_kind,
                                            pandora_core::DmmIntegrationKind::Nplc {
                                                supports_ac_aper: true,
                                                ..
                                            }
                                        )
                                    {
                                        let aper = pt.aper_override.unwrap_or(global_aper);
                                        let txt = format!(
                                            "{} s",
                                            pandora_instruments::units::format_trimmed_value(
                                                aper, 6,
                                            )
                                        );
                                        crate::grid::Cell::number(txt, aper, "s")
                                    } else {
                                        let nplc = pt.nplc_override.unwrap_or(global_nplc);
                                        let txt = pandora_instruments::units::format_trimmed_value(
                                            nplc, 3,
                                        );
                                        crate::grid::Cell::number(txt, nplc, "")
                                    }
                                }
                                8 => {
                                    let soak = pt.soak_delay_secs.or(global_soak).unwrap_or_else(
                                        || {
                                            default_soak_delay_secs_for_point(
                                                cal_family,
                                                &pt.function,
                                                &pt.range_token,
                                                pt.value,
                                                pt.freq_hz,
                                            )
                                        },
                                    );
                                    crate::grid::Cell::number(format!("{soak:.1} s"), soak, "s")
                                }
                                _ => crate::grid::Cell::empty(""),
                            }
                        };
                        let mut grid = crate::grid::Grid::new(
                            ui,
                            "proto_preview_tbl",
                            &preview_headers,
                            ids,
                            cell_at,
                        );
                        grid.toolbar(ui);

                        let _active_primary_dmm = app.config.primary_dmm;
                        let scroll_out = crate::theme::show_bidirectional_table(
                            ui,
                            (
                                "proto_preview_hscroll",
                                app.config.point_profile as u8,
                                is_datron,
                            ),
                            42.0,
                            80.0,
                            Some(table_h),
                            |ui, tbl_h| {
                                // Keep column dividers resizable on hover/drag while hiding idle vertical lines.
                                ui.visuals_mut().widgets.noninteractive.bg_stroke =
                                    egui::Stroke::NONE;
                                let mut builder = TableBuilder::new(ui)
                                    .id_salt((
                                        "proto_preview_tbl",
                                        app.config.point_profile as u8,
                                        is_datron,
                                    ))
                                    .striped(true)
                                    .resizable(true)
                                    .vscroll(false)
                                    .min_scrolled_height(80.0)
                                    .max_scroll_height(tbl_h.max(4000.0))
                                    .column(Column::initial(42.0))
                                    .column(Column::initial(72.0))
                                    .column(Column::initial(110.0))
                                    .column(Column::initial(126.0))
                                    .column(Column::initial(56.0))
                                    .column(Column::initial(94.0))
                                    .column(Column::initial(120.0))
                                    .column(Column::initial(78.0))
                                    .column(Column::remainder().at_least(96.0));

                                if let Some(target) = grid.scroll_target() {
                                    builder = builder.scroll_to_row(target, None);
                                }

                                builder
                            .header(22.0, |mut h| {
                                for (c, col_lbl) in preview_headers.iter().enumerate() {
                                    let resp = grid.column(&mut h, true, |ui| {
                                        ui.label(RichText::new(*col_lbl).strong());
                                    });
                                    grid.header(&resp, c);
                                }
                            })
                            .body(|body| {
                                body.rows(22.0, preview.len(), |mut row| {
                                    let i = row.index();
                                    row.set_selected(
                                        grid.selected_row(i) || grid.is_all_selected(),
                                    );
                                    let pt = &preview[i];

                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.label((i + 1).to_string());
                                    });
                                    grid.cell(&resp, i, 0);

                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.monospace(&pt.function);
                                    });
                                    grid.cell(&resp, i, 1);

                                    let resp = grid.column(&mut row, false, |ui| {
                                        let cal_fn = match pt.function.to_ascii_uppercase().as_str()
                                        {
                                            "ACV" => pandora_instruments::CalFunction::AcVolts,
                                            "OHM" | "OHM-DCC" => {
                                                pandora_instruments::CalFunction::Resistance4W
                                            }
                                            "OHM2W" => {
                                                pandora_instruments::CalFunction::Resistance2W
                                            }
                                            "DCI" => pandora_instruments::CalFunction::DcCurrent,
                                            "ACI" => pandora_instruments::CalFunction::AcCurrent,
                                            _ => pandora_instruments::CalFunction::DcVolts,
                                        };
                                        let rng_lbl = if is_datron {
                                            pandora_instruments::units::human_datron_range_label(
                                                cal_fn,
                                                &pt.range_token,
                                            )
                                        } else {
                                            pandora_instruments::units::human_calibrator_range_label(
                                                &pt.range_token,
                                            )
                                        };
                                        ui.monospace(rng_lbl);
                                    });
                                    grid.cell(&resp, i, 2);

                                    let resp = grid.column(&mut row, false, |ui| {
                                        let nom_txt =
                                            pandora_instruments::units::format_trimmed_value(
                                                pt.value, 8,
                                            );
                                        let is_hv = pt.unit.eq_ignore_ascii_case("V")
                                            && pt.value.abs() > 100.0;
                                        if is_hv {
                                            ui.horizontal(|ui| {
                                                ui.monospace(&nom_txt);
                                                draw_pill(ui, "HV", Color32::WHITE, pal.hv_danger);
                                            });
                                        } else {
                                            ui.monospace(nom_txt);
                                        }
                                    });
                                    grid.cell(&resp, i, 3);

                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.monospace(
                                            pandora_instruments::units::display_unit_symbol(
                                                &pt.unit,
                                            ),
                                        );
                                    });
                                    grid.cell(&resp, i, 4);

                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.monospace(if pt.freq_hz > 0.0 {
                                            format!("{:.1}", pt.freq_hz)
                                        } else {
                                            "—".to_string()
                                        });
                                    });
                                    grid.cell(&resp, i, 5);

                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.monospace(pt.detector_override.label());
                                    });
                                    grid.cell(&resp, i, 6);

                                    let resp = grid.column(&mut row, false, |ui| {
                                        if pt.is_gate_row() {
                                            ui.weak("—");
                                        } else if pt.detector_override
                                            == PointDetectorChoice::Mil6010bDcc
                                            || pt.function.eq_ignore_ascii_case("OHM-DCC")
                                        {
                                            let t = pt
                                                .mil6010b_override
                                                .as_ref()
                                                .map_or(preview_rev_t, |c| c.reversal_time_secs);
                                            ui.monospace(format!("T={t} s"));
                                        } else if let Some(res_lbl) = preview_res_lbl {
                                            ui.monospace(res_lbl);
                                        } else if pt.is_ac_function()
                                            && matches!(
                                                preview_int_kind,
                                                pandora_core::DmmIntegrationKind::Nplc {
                                                    supports_ac_aper: true,
                                                    ..
                                                }
                                            )
                                        {
                                            let aper = pt.aper_override.unwrap_or(global_aper);
                                            ui.monospace(format!(
                                                "{} s",
                                                pandora_instruments::units::format_trimmed_value(
                                                    aper, 6,
                                                )
                                            ));
                                        } else {
                                            let nplc = pt.nplc_override.unwrap_or(global_nplc);
                                            ui.monospace(
                                                pandora_instruments::units::format_trimmed_value(
                                                    nplc, 3,
                                                ),
                                            );
                                        }
                                    });
                                    grid.cell(&resp, i, 7);

                                    let resp = grid.column(&mut row, false, |ui| {
                                        let soak =
                                            pt.soak_delay_secs.or(global_soak).unwrap_or_else(|| {
                                                default_soak_delay_secs_for_point(
                                                    cal_family,
                                                    &pt.function,
                                                    &pt.range_token,
                                                    pt.value,
                                                    pt.freq_hz,
                                                )
                                            });
                                        ui.monospace(format!("{soak:.1} s"));
                                    });
                                    grid.cell(&resp, i, 8);
                                });
                            })
                            },
                        );
                        crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);
                    }
                });
            });
    }

    /// Workspace 5: `5. Adjustments` (strict password-unlocked NVM write procedures, `#4` & `#8`).
    pub fn show_adjustments(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let is_datron =
            app.flavor == crate::AppFlavor::Datron4708 || app.config.calibrator_family.is_datron();

        egui::ScrollArea::vertical()
            .id_salt("adjustments_workspace_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Instrument Adjustments (NVM Write Procedures)")
                        .size(28.0)
                        .strong(),
                );
                ui.label(
                    RichText::new(
                        "Non-volatile calibration constant adjustments require explicit password authorization and an up-to-date backup in '8. Service & Backups'.",
                    )
                    .color(pal.text_secondary),
                );
                ui.add_space(10.0);

                // 1. Strict Password-Only Adjustment Lock Banner (#8)
                let unlocked = app.config.adjustments_unlocked;
                let banner_bg = if unlocked {
                    if pal.is_dark {
                        Color32::from_rgb(69, 18, 24)
                    } else {
                        Color32::from_rgb(254, 226, 226)
                    }
                } else if pal.is_dark {
                    Color32::from_rgb(48, 34, 14)
                } else {
                    Color32::from_rgb(254, 243, 199)
                };
                let banner_border = if unlocked { pal.hv_danger } else { pal.weak };
                Frame::NONE
                    .fill(banner_bg)
                    .stroke(Stroke::new(1.5_f32, banner_border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            if unlocked {
                                draw_pill(
                                    ui,
                                    "ADJUSTMENTS UNLOCKED",
                                    Color32::WHITE,
                                    pal.hv_danger,
                                );
                                ui.label(
                                    RichText::new(
                                        "Non-volatile EEPROM / CAL RAM adjustment execution is armed for this session.",
                                    )
                                    .strong()
                                    .color(pal.hv_danger),
                                );
                                if ui.button("Lock Adjustments").clicked() {
                                    app.config.adjustments_unlocked = false;
                                    app.adj_password_input.clear();
                                    app.adj_password_error = None;
                                }
                            } else {
                                draw_pill(ui, "ADJUSTMENTS LOCKED", Color32::WHITE, pal.weak);
                                ui.label(
                                    RichText::new("Adjustment Unlock Password:")
                                        .size(13.5)
                                        .strong(),
                                );
                                let pw_resp = ui.add(
                                    egui::TextEdit::singleline(&mut app.adj_password_input)
                                        .hint_text("Enter unlock password")
                                        .desired_width(195.0),
                                );
                                let submit_pw = ui.button("Unlock Adjustments").clicked()
                                    || (pw_resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                                if submit_pw {
                                    if app.adj_password_input
                                        == pandora_core::ADJUSTMENT_UNLOCK_PASSWORD
                                    {
                                        app.config.adjustments_unlocked = true;
                                        app.adj_password_input.clear();
                                        app.adj_password_error = None;
                                    } else {
                                        app.adj_password_error =
                                            Some("Incorrect adjustment unlock password.".into());
                                    }
                                }
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .button(
                                            RichText::new("Go to 8. Service & Backups  ->")
                                                .strong()
                                                .color(pal.accent_fg()),
                                        )
                                        .clicked()
                                    {
                                        app.active_workspace = WorkspaceTab::Vault;
                                    }
                                },
                            );
                        });
                        if let Some(ref err_msg) = app.adj_password_error {
                            ui.add_space(4.0);
                            ui.label(RichText::new(err_msg).size(12.5).strong().color(pal.bad));
                        }
                    });

                ui.add_space(8.0);

                // 1b. Universal Opt-In Dry-Run Mode Banner (available for ALL instruments)
                let dry_run_on = app.config.adjustment_dry_run;
                let dry_bg = if dry_run_on {
                    pal.accent_soft_bg
                } else {
                    pal.card_alt_bg
                };
                let dry_border = if dry_run_on { pal.accent } else { pal.border };
                Frame::NONE
                    .fill(dry_bg)
                    .stroke(Stroke::new(
                        if dry_run_on { 1.5_f32 } else { 1.0_f32 },
                        dry_border,
                    ))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(14, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            if dry_run_on {
                                draw_pill(ui, "DRY-RUN MODE ACTIVE", Color32::WHITE, pal.accent);
                            } else {
                                draw_pill(
                                    ui,
                                    "LIVE HARDWARE MODE",
                                    pal.text_secondary,
                                    pal.card_bg,
                                );
                            }
                            let toggle_resp = ui
                                .checkbox(
                                    &mut app.config.adjustment_dry_run,
                                    RichText::new(
                                        "Universal Dry-Run Mode (Zero Bus I/O & Zero NVM Writes)",
                                    )
                                    .size(13.2)
                                    .strong(),
                                )
                                .on_hover_text(
                                    "When enabled, every adjustment procedure and action (including OEM-validated instruments) runs strictly in zero-hardware-I/O Dry-Run Preview mode without opening bus sessions, sending commands, writing NVM/EEPROM, or requiring the live unlock password.",
                                );
                            if toggle_resp.changed() && app.config.adjustment_dry_run {
                                app.sync_config_from_forms();
                                app.simulated_adjustment_steps =
                                    simulate_adjustment_plan(&app.config);
                            }
                        });
                        ui.label(
                            RichText::new(if app.config.adjustment_dry_run {
                                "Active for all instruments: edit parameters, inspect the exact command plan, and run full Dry-Run previews safely without unlocking live NVM writes or touching physical hardware."
                            } else {
                                "Enable Universal Dry-Run Mode to preview any instrument's adjustment procedure (OEM-validated or Dry-Run-Only) safely with zero bus traffic before executing live."
                            })
                            .size(12.0)
                            .color(pal.text_secondary),
                        );
                    });

                ui.add_space(10.0);

                if app.config.calibrator_family.is_fluke_5450a() {
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(
                                "FLUKE 5450A ADJUSTMENTS • 2-Wire Enhancement, SPCAL EAROM & Personality",
                            )
                            .size(14.0)
                            .strong()
                            .color(pal.accent_fg()),
                        );
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Poll STAT;").clicked() {
                                app.sync_config_from_forms();
                                let _ = app.channels.cmd_tx.send(EngineCommand::Fluke5450aPollStatus {
                                    config: Box::new(app.config.clone()),
                                });
                            }
                            let tw_on = app.fluke5450a_state.as_ref().is_some_and(|s| s.two_wire_comp);
                            let eg_on = app.fluke5450a_state.as_ref().is_some_and(|s| s.ext_guard);
                            if ui
                                .button(if tw_on {
                                    "2 WIRE COMP: ON -> OFF"
                                } else {
                                    "2 WIRE COMP: OFF -> ON"
                                })
                                .clicked()
                            {
                                app.sync_config_from_forms();
                                let _ = app.channels.cmd_tx.send(EngineCommand::Fluke5450aSetControl {
                                    config: Box::new(app.config.clone()),
                                    two_wire_comp: Some(!tw_on),
                                    ext_guard: None,
                                });
                            }
                            if ui
                                .button(if eg_on {
                                    "EXT GUARD: ON -> OFF"
                                } else {
                                    "EXT GUARD: OFF -> ON"
                                })
                                .clicked()
                            {
                                app.sync_config_from_forms();
                                let _ = app.channels.cmd_tx.send(EngineCommand::Fluke5450aSetControl {
                                    config: Box::new(app.config.clone()),
                                    two_wire_comp: None,
                                    ext_guard: Some(!eg_on),
                                });
                            }
                            if let Some(ref st) = app.fluke5450a_state {
                                ui.label(
                                    RichText::new(format!(
                                        "CalSwitch: {} | VALUE;: {}",
                                        st.cal_switch.label(),
                                        st.characterized_ohms
                                            .map(|v| format!("{v:.6} Ω"))
                                            .unwrap_or_else(|| "OPEN".to_string())
                                    ))
                                    .size(12.0)
                                    .color(pal.text_secondary),
                                );
                            }
                        });

                        let f5450_dry = app.config.adjustment_dry_run;
                        let f5450_live_blocked = !f5450_dry
                            && !matches!(
                                app.config.calibrator_endpoint,
                                pandora_transport::EndpointConfig::Simulated { .. }
                            )
                            && !pandora_core::CalibratorFamily::Fluke5450A
                                .oem_calibration_validated();
                        if f5450_live_blocked {
                            ui.add_space(4.0);
                            egui::Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(220, 38, 38, 38))
                                .stroke(egui::Stroke::new(1.0_f32, pal.bad))
                                .corner_radius(egui::CornerRadius::same(4))
                                .inner_margin(egui::Margin::same(6))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(
                                            "DRY-RUN PREVIEW / SIMULATOR ONLY — Fluke 5450A 2-Wire Enhancement, SPCAL EAROM, and PERSONALITY writes are blocked on live hardware pending OEM manual sign-off. Switch endpoint to Simulator to preview.",
                                        )
                                        .size(11.5)
                                        .strong()
                                        .color(pal.bad),
                                    );
                                });
                        }

                        ui.separator();
                        ui.label(
                            RichText::new(
                                "1. Volatile 2-Wire Enhancement (24 h, requires rear-panel CALIBRATION switch DISABLED):",
                            )
                            .size(12.2)
                            .strong(),
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Measured DMM Short [Ω]:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.fluke5450a_2w_short_input)
                                    .desired_width(95.0),
                            );
                            if ui
                                .add_enabled(
                                    f5450_dry || (unlocked && !f5450_live_blocked),
                                    egui::Button::new(if f5450_dry {
                                        "Run 2-Wire Enhancement (Dry-Run)"
                                    } else {
                                        "Run 2-Wire Enhancement"
                                    }),
                                )
                                .clicked()
                            {
                                if let Ok(short_r) =
                                    app.fluke5450a_2w_short_input.trim().parse::<f64>()
                                {
                                    app.sync_config_from_forms();
                                    let _ = app.channels.cmd_tx.send(
                                        EngineCommand::Fluke5450aRunTwoWireEnhancement {
                                            config: Box::new(app.config.clone()),
                                            dmm_short_ohms: short_r,
                                        },
                                    );
                                } else {
                                    app.fluke5450a_last_action_msg = Some((
                                        false,
                                        "Enter a valid numeric short resistance in ohms.".into(),
                                    ));
                                }
                            }
                        });

                        ui.separator();
                        ui.label(
                            RichText::new(
                                "2. Non-Volatile SPCAL EAROM Adjustment (requires rear-panel SP CAL + CALIBRATION ENABLE):",
                            )
                            .size(12.2)
                            .strong()
                            .color(pal.bad),
                        );
                        let cur_spec = &pandora_instruments::FLUKE_5450A_SPECS
                            [app.fluke5450a_spcal_cardinal_idx.min(17)];
                        let dcc_supported_pt =
                            pandora_core::Fluke5450aSpcalReference::dcc_bridge_supports_point(
                                cur_spec.nominal_ohms,
                            );
                        let dcc_ready =
                            dcc_supported_pt && app.config.mil6010b_endpoint.is_some();
                        if app.fluke5450a_spcal_ref
                            == pandora_core::Fluke5450aSpcalReference::DccBridge
                            && !dcc_ready
                        {
                            app.fluke5450a_spcal_ref =
                                pandora_core::Fluke5450aSpcalReference::Hp3458ADmm;
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Cardinal Point:");
                            crate::theme::combo_box("f5450a_spcal_point_adj")
                                .selected_text(format!(
                                    "{} {}",
                                    cur_spec.label,
                                    if dcc_supported_pt { "[DMM / DCC]" } else { "[DMM]" }
                                ))
                                .width(155.0)
                                .show_ui(ui, |ui| {
                                    for (i, sp) in
                                        pandora_instruments::FLUKE_5450A_SPECS.iter().enumerate()
                                    {
                                        let sup = pandora_core::Fluke5450aSpcalReference::dcc_bridge_supports_point(
                                            sp.nominal_ohms,
                                        );
                                        let lbl = format!(
                                            "{} {}",
                                            sp.label,
                                            if sup { "[DMM / DCC]" } else { "[DMM]" }
                                        );
                                        if ui
                                            .selectable_value(
                                                &mut app.fluke5450a_spcal_cardinal_idx,
                                                i,
                                                lbl,
                                            )
                                            .clicked()
                                        {
                                            app.fluke5450a_spcal_actual_input =
                                                format!("{:.6}", sp.nominal_ohms);
                                        }
                                    }
                                });

                            ui.label("Reference Method:");
                            crate::theme::combo_box("f5450a_spcal_ref_method")
                                .selected_text(app.fluke5450a_spcal_ref.label())
                                .width(175.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut app.fluke5450a_spcal_ref,
                                        pandora_core::Fluke5450aSpcalReference::Hp3458ADmm,
                                        pandora_core::Fluke5450aSpcalReference::Hp3458ADmm.label(),
                                    );
                                    ui.add_enabled_ui(dcc_ready, |ui| {
                                        ui.selectable_value(
                                            &mut app.fluke5450a_spcal_ref,
                                            pandora_core::Fluke5450aSpcalReference::DccBridge,
                                            pandora_core::Fluke5450aSpcalReference::DccBridge.label(),
                                        )
                                        .on_disabled_hover_text(
                                            "MIL 6010B DCC Bridge supports 1 Ω .. 100 kΩ when enabled in Bench Connections.",
                                        );
                                    });
                                    ui.selectable_value(
                                        &mut app.fluke5450a_spcal_ref,
                                        pandora_core::Fluke5450aSpcalReference::Manual,
                                        pandora_core::Fluke5450aSpcalReference::Manual.label(),
                                    );
                                });

                            if app.fluke5450a_spcal_ref
                                != pandora_core::Fluke5450aSpcalReference::Manual
                                && ui
                                    .button("Measure Actual via Selected Reference")
                                    .on_hover_text(
                                        "Outputs the selected 5450A cardinal, measures actual resistance via the chosen 3458A DMM or MIL 6010B DCC Bridge, returns 5450A to OPEN;, and populates Actual [Ω].",
                                    )
                                    .clicked()
                            {
                                app.sync_config_from_forms();
                                let _ = app.channels.cmd_tx.send(
                                    EngineCommand::Fluke5450aMeasureReference {
                                        config: Box::new(app.config.clone()),
                                        nominal_ohms: cur_spec.nominal_ohms,
                                        two_wire: app.fluke5450a_spcal_two_wire,
                                        reference: app.fluke5450a_spcal_ref,
                                    },
                                );
                            }
                        });

                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(&mut app.fluke5450a_spcal_two_wire, "2W Comp");
                            ui.label("Actual [Ω]:");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.fluke5450a_spcal_actual_input)
                                    .desired_width(125.0),
                            );
                            ui.checkbox(&mut app.fluke5450a_spcal_armed, "Arm EAROM Write");
                            if ui
                                .add_enabled(
                                    f5450_dry
                                        || (unlocked
                                            && app.fluke5450a_spcal_armed
                                            && !f5450_live_blocked),
                                    egui::Button::new(if f5450_dry {
                                        "Write SPCAL EAROM (Dry-Run)"
                                    } else {
                                        "Write SPCAL EAROM"
                                    }),
                                )
                                .clicked()
                            {
                                if let Ok(actual_r) =
                                    app.fluke5450a_spcal_actual_input.trim().parse::<f64>()
                                {
                                    let nom = pandora_instruments::FLUKE_5450A_SPECS
                                        [app.fluke5450a_spcal_cardinal_idx.min(17)]
                                    .nominal_ohms;
                                    app.sync_config_from_forms();
                                    let _ = app.channels.cmd_tx.send(
                                        EngineCommand::Fluke5450aSpcalAdjust {
                                            config: Box::new(app.config.clone()),
                                            nominal_ohms: nom,
                                            actual_ohms: actual_r,
                                            two_wire: app.fluke5450a_spcal_two_wire,
                                        },
                                    );
                                } else {
                                    app.fluke5450a_last_action_msg = Some((
                                        false,
                                        "Enter a valid numeric actual resistance in ohms.".into(),
                                    ));
                                }
                            }
                        });

                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            ui.label("3. Personality (<=8 chars):");
                            ui.add(
                                egui::TextEdit::singleline(&mut app.fluke5450a_personality_input)
                                    .desired_width(95.0),
                            );
                            if ui
                                .add_enabled(
                                    f5450_dry || (unlocked && !f5450_live_blocked),
                                    egui::Button::new(if f5450_dry {
                                        "Set PERSONALITY (Dry-Run)"
                                    } else {
                                        "Set PERSONALITY"
                                    }),
                                )
                                .clicked()
                            {
                                app.sync_config_from_forms();
                                let _ = app.channels.cmd_tx.send(
                                    EngineCommand::Fluke5450aSetPersonality {
                                        config: Box::new(app.config.clone()),
                                        text: app.fluke5450a_personality_input.clone(),
                                    },
                                );
                            }
                            ui.add_space(10.0);
                            if ui
                                .button(
                                    RichText::new("Preview 5450A Dry-Run Protocol")
                                        .color(pal.accent_fg())
                                        .strong(),
                                )
                                .on_hover_text(
                                    "Generate a zero-bus-I/O Dry-Run preview of the Fluke 5450A 2W Enhancement, SPCAL EAROM, and PERSONALITY command sequence below.",
                                )
                                .clicked()
                            {
                                app.sync_config_from_forms();
                                let mut dry_cfg = app.config.clone();
                                if dry_cfg.operation_mode == OperationMode::ArtifactAdjustment3458A
                                {
                                    dry_cfg.operation_mode = OperationMode::FullRangeAdjustment57xx;
                                }
                                app.simulated_adjustment_steps =
                                    simulate_adjustment_plan(&dry_cfg);
                            }
                        });

                        if let Some((ok, ref msg)) = app.fluke5450a_last_action_msg {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(msg)
                                    .size(12.0)
                                    .color(if ok { pal.good } else { pal.bad }),
                            );
                        }
                    });
                    ui.add_space(10.0);
                }

                // Inform operator if passive Fixed Point Standards are in the setup (calibration only, no NVM adjustment)
                let has_fixed_stds = app
                    .block_diagram
                    .bench_setup
                    .instances
                    .iter()
                    .filter(|i| i.enabled)
                    .any(|i| {
                        app.block_diagram.inventory.get(&i.footprint_id).is_some_and(|f| {
                            f.family == pandora_instruments::ial::InstrumentFamily::FixedPointStandard
                        })
                    });
                if has_fixed_stds {
                    Frame::NONE
                        .fill(pal.card_alt_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(
                                    "Note: Fixed Point Standards (e.g. Fluke 732B / 742A) are passive artifacts — verification & calibration are supported, while electronic NVM adjustment is not applicable.",
                                )
                                .size(12.0)
                                .color(pal.text_secondary),
                            );
                        });
                    ui.add_space(8.0);
                }

                // 2. Adjustment Procedure Selector — dynamically gated to ONLY active enabled instruments
                let mut available_adj_modes: Vec<OperationMode> = Vec::new();
                let cal_fam = app.config.calibrator_family;
                if matches!(
                    cal_fam,
                    pandora_core::CalibratorFamily::Fluke5700A
                        | pandora_core::CalibratorFamily::Fluke5700Aep
                        | pandora_core::CalibratorFamily::Fluke5720A
                        | pandora_core::CalibratorFamily::Fluke5730A
                ) {
                    available_adj_modes.push(OperationMode::ArtifactAdjustment57xx);
                    available_adj_modes.push(OperationMode::FullRangeAdjustment57xx);
                } else if cal_fam.is_datron()
                    || cal_fam == pandora_core::CalibratorFamily::Fluke5440B
                {
                    available_adj_modes.push(OperationMode::FullRangeAdjustment57xx);
                }
                if app.config.has_reference_dmm() {
                    available_adj_modes.push(OperationMode::ArtifactAdjustment3458A);
                }

                if !available_adj_modes.is_empty() {
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(if app.config.adjustment_dry_run {
                                "ADJUSTMENT PROCEDURE • DRY-RUN MODE (zero bus I/O, zero NVM writes)"
                            } else if app.config.adjustments_unlocked {
                                "ADJUSTMENT PROCEDURE • writes non-volatile memory"
                            } else {
                                "ADJUSTMENT PROCEDURE • preview (enable Dry-Run Mode or unlock password above)"
                            })
                            .size(13.0)
                            .strong()
                            .color(if app.config.adjustment_dry_run {
                                pal.accent_fg()
                            } else {
                                pal.weak
                            }),
                        );
                        ui.add_space(4.0);
                        ui.columns(available_adj_modes.len(), |cols| {
                            for (idx, mode) in available_adj_modes.iter().copied().enumerate() {
                                let selected = app.config.operation_mode == mode;
                                if Self::show_mode_card(
                                    &mut cols[idx],
                                    pal,
                                    selected,
                                    mode,
                                    is_datron,
                                    app.config.primary_dmm,
                                ) {
                                    app.apply_operation_mode(mode);
                                    if !app.simulated_adjustment_steps.is_empty() {
                                        app.sync_config_from_forms();
                                        app.simulated_adjustment_steps =
                                            simulate_adjustment_plan(&app.config);
                                    }
                                }
                            }
                        });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(Self::mode_summary_for(
                                app.config.operation_mode,
                                is_datron,
                                app.config.primary_dmm,
                            ))
                            .size(12.5)
                            .color(pal.text_secondary),
                        );
                        ui.add_space(8.0);
                        Self::show_write_readiness(app, ui, pal, is_datron);
                    });

                    ui.add_space(10.0);
                }

                // 3. Adjustment Run Control Bar (Start enabled ONLY when unlocked!)
                Self::show_run_control_card(app, ui, pal, is_datron, true, false);

                ui.add_space(12.0);

                // 4. Certified Artifact Values, 5730A Passcode & Active Reference DMM Adjustment Parameters
                let show_57xx_artifacts = app.config.calibrator_family.is_fluke();
                let show_ref_dmm_adj = app.config.has_reference_dmm();
                if show_57xx_artifacts || show_ref_dmm_adj {
                ui.add_enabled_ui(app.config.adjustments_unlocked || app.config.adjustment_dry_run, |ui| {
                    let cols_n = if show_57xx_artifacts && show_ref_dmm_adj && ui.available_width() >= 1350.0 {
                        2
                    } else {
                        1
                    };
                    ui.columns(cols_n, |cols| {
                        // Left Card: Certified 57xx Artifacts & 5730A Security Passcode (Fluke 57xx only)
                        if show_57xx_artifacts {
                        card_frame(pal).show(&mut cols[0], |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Certified External Standards & Security Passcodes")
                                    .size(16.0)
                                    .strong(),
                            );
                            ui.label(
                                RichText::new(
                                    "Enter exact certified values from your Fluke 732B (10 V DC) and 742A (10 kΩ / 1 Ω) calibration reports.",
                                )
                                .size(12.2)
                                .color(pal.text_muted),
                            );
                            ui.add_space(8.0);

                            egui::Grid::new("adj_artifacts_57xx_grid")
                                .num_columns(4)
                                .spacing([12.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label("732B +10 V:");
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.artifact_10v_pos)
                                            .speed(1e-6)
                                            .fixed_decimals(7)
                                            .suffix(" V"),
                                    );
                                    ui.label("732B -10 V:");
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.artifact_10v_neg)
                                            .speed(1e-6)
                                            .fixed_decimals(7)
                                            .suffix(" V"),
                                    );
                                    ui.end_row();

                                    ui.label("742A 10 kΩ:");
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.artifact_10k_ohm)
                                            .speed(1e-3)
                                            .fixed_decimals(4)
                                            .suffix(" Ω"),
                                    );
                                    ui.label("742A 1 Ω:");
                                    ui.add(
                                        egui::DragValue::new(&mut app.config.artifact_1_ohm)
                                            .speed(1e-6)
                                            .fixed_decimals(6)
                                            .suffix(" Ω"),
                                    );
                                    ui.end_row();
                                });

                            if !is_datron {
                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("5730A CAL_SECURE Passcode:").strong(),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut app.config.cal_secure_5730a_passcode,
                                        )
                                        .hint_text("Unit passcode for CAL_SECURE OFF (5730A)")
                                        .desired_width(220.0)
                                        .password(true),
                                    );
                                });
                            }

                            if app.config.operation_mode == OperationMode::FullRangeAdjustment57xx {
                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Range-Adjustment Function Scope").strong(),
                                );
                                Self::show_function_checkboxes(app, ui, pal, is_datron);
                                ui.add_space(6.0);
                                ui.checkbox(
                                    &mut app.config.perform_adjustment,
                                    if is_datron {
                                        "Execute Datron Section 8 Autocalibration (W1= / C0=)"
                                    } else {
                                        "Store adjusted range constants to EEPROM (CAL_RNG STORE)"
                                    },
                                );
                            }
                        });
                        }

                        // Right Card: Active Reference DMM Adjustment Setup
                        if show_ref_dmm_adj {
                        card_frame(pal).show(&mut cols[cols_n - 1], |ui| {
                            ui.set_width(ui.available_width());
                            match app.config.primary_dmm {
                                pandora_core::PrimaryReferenceDmm::Datron1281
                                | pandora_core::PrimaryReferenceDmm::Datron1271 => {
                                    let is_1271 = app.config.primary_dmm
                                        == pandora_core::PrimaryReferenceDmm::Datron1271;
                                    let model_lbl = if is_1271 {
                                        "Datron 1271"
                                    } else {
                                        "Datron 1281"
                                    };
                                    ui.label(
                                        RichText::new(format!(
                                            "{model_lbl} Special Internal & External Calibration"
                                        ))
                                        .size(16.0)
                                        .strong(),
                                    );
                                    ui.label(
                                        RichText::new(
                                            "Requires rear-panel CAL ENABLE key = ENABLE (passnumber optional unless LOCK NUM_ON). Supports Special Internal (ENBCAL SPECIAL -> SRCE_CAL? -> *CAL?), Calibrator-Driven & Semi-Manual per-range external calibration, and quoted EXITCAL.",
                                        )
                                        .size(12.2)
                                        .color(pal.text_muted),
                                    );
                                    ui.add_space(6.0);

                                    // Standalone Special Internal, Selfcal & SELFCORR toolbar
                                    ui.horizontal_wrapped(|ui| {
                                        let sp_btn = egui::Button::new(
                                            RichText::new("Run Special Internal Cal (ENBCAL SPECIAL)")
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(pal.hv_danger);
                                        if ui.add(sp_btn).clicked() {
                                            app.sync_config_from_forms();
                                            let d = &app.config.artifact_datron1281;
                                            let _ = app.channels.cmd_tx.send(
                                                EngineCommand::RunDatronSpecialInternalCal {
                                                    config: Box::new(app.config.clone()),
                                                    passnumber: d.passnumber.clone(),
                                                    clear_selfcal_memory: d.clear_selfcal_memory,
                                                    run_source_cal: d.run_source_cal,
                                                    enable_selfcorr_after: d.enable_selfcorr_after,
                                                    date_stamp: d.cal_due_date_stamp.clone(),
                                                },
                                            );
                                        }
                                        let sc_btn = egui::Button::new(
                                            RichText::new("Run Standalone Selfcal (*CAL?)")
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(pal.accent);
                                        if ui.add(sc_btn).clicked() {
                                            app.sync_config_from_forms();
                                            let pass =
                                                app.config.artifact_datron1281.passnumber.clone();
                                            let clear_mem =
                                                app.config.artifact_datron1281.clear_selfcal_memory;
                                            let srce =
                                                app.config.artifact_datron1281.run_source_cal;
                                            let selfcorr =
                                                app.config.artifact_datron1281.enable_selfcorr_after;
                                            let _ = app.channels.cmd_tx.send(
                                                EngineCommand::RunDatron1281StandaloneSelfcal {
                                                    config: Box::new(app.config.clone()),
                                                    passnumber: pass,
                                                    clear_selfcal_memory: clear_mem,
                                                    run_source_cal: srce,
                                                    enable_selfcorr_after: selfcorr,
                                                },
                                            );
                                        }
                                        if ui.button("SELFCORR ON").clicked() {
                                            app.sync_config_from_forms();
                                            let _ = app.channels.cmd_tx.send(
                                                EngineCommand::SetDatron1281Selfcorr {
                                                    config: Box::new(app.config.clone()),
                                                    enable: true,
                                                },
                                            );
                                        }
                                        if ui.button("SELFCORR OFF").clicked() {
                                            app.sync_config_from_forms();
                                            let _ = app.channels.cmd_tx.send(
                                                EngineCommand::SetDatron1281Selfcorr {
                                                    config: Box::new(app.config.clone()),
                                                    enable: false,
                                                },
                                            );
                                        }
                                    });
                                    if let Some((passed, ref msg)) = app.last_d1281_selfcal_status {
                                        ui.label(
                                            RichText::new(msg)
                                                .size(11.6)
                                                .color(if passed { pal.good } else { pal.hv_danger }),
                                        );
                                    }

                                    ui.add_space(6.0);
                                    let d1281 = &mut app.config.artifact_datron1281;
                                    egui::Grid::new("adj_1281_sec_grid")
                                        .num_columns(2)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.label("Stimulus Mode:");
                                            egui::ComboBox::from_id_salt("adj_1281_mode_combo")
                                                .selected_text(d1281.mode.label())
                                                .width(240.0)
                                                .show_ui(ui, |ui| {
                                                    for m in pandora_core::Datron1281AdjustmentMode::ALL {
                                                        ui.selectable_value(
                                                            &mut d1281.mode,
                                                            m,
                                                            m.label(),
                                                        );
                                                    }
                                                });
                                            ui.end_row();
                                            ui.label("1281 ENBCAL Passnumber:");
                                            ui.add(
                                                egui::TextEdit::singleline(&mut d1281.passnumber)
                                                    .hint_text("Optional (0..999999; 1281 default)")
                                                    .desired_width(180.0),
                                            );
                                            ui.end_row();
                                            ui.label("EXITCAL Date Stamp (8 char):");
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut d1281.cal_due_date_stamp,
                                                )
                                                .hint_text("e.g. 122827 (optional)")
                                                .desired_width(140.0),
                                            );
                                            ui.end_row();
                                            ui.label("Calibration Audit Note:");
                                            let cal_note_hint = format!(
                                                "e.g. 2026-12-28 {} / Ref Std",
                                                app.config.calibrator_family.label()
                                            );
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut d1281.cal_notes_stamp,
                                                )
                                                .hint_text(cal_note_hint)
                                                .desired_width(210.0),
                                            );
                                            ui.end_row();
                                        });

                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut d1281.run_selfcal_before,
                                        "Run Pre-Adjustment Selfcal (*CAL?) before external steps",
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.checkbox(&mut d1281.zero_front, "Front Short (CAL?)");
                                        ui.checkbox(
                                            &mut d1281.zero_rear_ch_a,
                                            "Rear Ch A Short (Opt 40)",
                                        );
                                        ui.checkbox(
                                            &mut d1281.zero_rear_ch_b,
                                            "Rear Ch B Short (Opt 40)",
                                        );
                                    });

                                    ui.add_space(6.0);
                                    // DCV 5-range matrix (Zero, +FR, -FR)
                                    egui::CollapsingHeader::new(
                                        "DCV Ranges (5 ranges × 3 pts: Zero, +FR, -FR; nominal 100% FR editable)",
                                    )
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        egui::Grid::new("adj_1281_dcv_grid")
                                            .num_columns(3)
                                            .spacing([10.0, 4.0])
                                            .show(ui, |ui| {
                                                ui.checkbox(&mut d1281.cal_dcv_100mv_enabled, "100 mV:");
                                                ui.add_enabled(
                                                    d1281.cal_dcv_100mv_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dcv_100mv)
                                                        .speed(1e-6)
                                                        .range(0.05..=0.195)
                                                        .fixed_decimals(7)
                                                        .suffix(" V"),
                                                );
                                                ui.label("DCV 0.1 (0, ±FR)");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_dcv_1v_enabled, "1 V:");
                                                ui.add_enabled(
                                                    d1281.cal_dcv_1v_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dcv_1v)
                                                        .speed(1e-6)
                                                        .range(0.5..=1.95)
                                                        .fixed_decimals(7)
                                                        .suffix(" V"),
                                                );
                                                ui.label("DCV 1 (0, ±FR)");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_10v_enabled, "10 V:");
                                                ui.add_enabled(
                                                    d1281.cal_10v_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_10v)
                                                        .speed(1e-6)
                                                        .range(5.0..=19.5)
                                                        .fixed_decimals(7)
                                                        .suffix(" V"),
                                                );
                                                ui.label("DCV 10 (0, ±FR)");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_dcv_100v_enabled, "100 V:");
                                                ui.add_enabled(
                                                    d1281.cal_dcv_100v_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dcv_100v)
                                                        .speed(1e-4)
                                                        .range(50.0..=195.0)
                                                        .fixed_decimals(5)
                                                        .suffix(" V"),
                                                );
                                                ui.label("DCV 100 (0, ±FR)");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_dcv_1000v_enabled, "1000 V (HV):");
                                                ui.add_enabled(
                                                    d1281.cal_dcv_1000v_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dcv_1000v)
                                                        .speed(1e-3)
                                                        .range(500.0..=1000.0)
                                                        .fixed_decimals(4)
                                                        .suffix(" V"),
                                                );
                                                ui.label("DCV 1000 (0, ±FR)");
                                                ui.end_row();
                                            });
                                    });

                                    // ACV 5-range matrix (LF 1 kHz Zero + LF FR + HF 60 kHz / 30 kHz; TFER_ON)
                                    egui::CollapsingHeader::new(
                                        "ACV Ranges (5 ranges: LF 1 kHz Zero/FR + HF 60 kHz / 30 kHz, TFER_ON)",
                                    )
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        ui.checkbox(
                                            &mut d1281.cal_acv_include_hf,
                                            "Include HF flatness points (60 kHz on 100 mV..100 V; 30 kHz on 1000 V)",
                                        );
                                        egui::Grid::new("adj_1281_acv_grid")
                                            .num_columns(3)
                                            .spacing([10.0, 4.0])
                                            .show(ui, |ui| {
                                                ui.checkbox(&mut d1281.cal_acv_100mv_enabled, "100 mV:");
                                                ui.add_enabled(
                                                    d1281.cal_acv_100mv_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_acv_100mv)
                                                        .speed(1e-5)
                                                        .range(0.05..=0.19)
                                                        .fixed_decimals(6)
                                                        .suffix(" V"),
                                                );
                                                ui.label("1 kHz / 60 kHz");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_acv_1v_enabled, "1 V:");
                                                ui.add_enabled(
                                                    d1281.cal_acv_1v_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_acv_1v)
                                                        .speed(1e-5)
                                                        .range(0.5..=1.9)
                                                        .fixed_decimals(6)
                                                        .suffix(" V"),
                                                );
                                                ui.label("1 kHz / 60 kHz");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_acv_10v_enabled, "10 V:");
                                                ui.add_enabled(
                                                    d1281.cal_acv_10v_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_acv_10v)
                                                        .speed(1e-5)
                                                        .range(5.0..=19.0)
                                                        .fixed_decimals(6)
                                                        .suffix(" V"),
                                                );
                                                ui.label("1 kHz / 60 kHz");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_acv_100v_enabled, "100 V:");
                                                ui.add_enabled(
                                                    d1281.cal_acv_100v_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_acv_100v)
                                                        .speed(1e-3)
                                                        .range(50.0..=190.0)
                                                        .fixed_decimals(4)
                                                        .suffix(" V"),
                                                );
                                                ui.label("1 kHz / 60 kHz");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_acv_1000v_enabled, "1000 V (HV):");
                                                ui.horizontal(|ui| {
                                                    ui.add_enabled(
                                                        d1281.cal_acv_1000v_enabled,
                                                        egui::DragValue::new(
                                                            &mut d1281.exact_acv_1000v_lf,
                                                        )
                                                        .speed(1.0)
                                                        .range(100.0..=1000.0)
                                                        .fixed_decimals(1)
                                                        .prefix("LF ")
                                                        .suffix(" V"),
                                                    );
                                                    ui.add_enabled(
                                                        d1281.cal_acv_1000v_enabled,
                                                        egui::DragValue::new(
                                                            &mut d1281.exact_acv_1000v_hf,
                                                        )
                                                        .speed(1.0)
                                                        .range(100.0..=1000.0)
                                                        .fixed_decimals(1)
                                                        .prefix("HF ")
                                                        .suffix(" V"),
                                                    );
                                                });
                                                ui.label("1 kHz / 30 kHz");
                                                ui.end_row();
                                            });
                                    });

                                    // Resistance matrix: Normal OHMS (100 Ω..10 MΩ), TruΩ (10 Ω + optional 100 Ω..100 kΩ), HiΩ (100 MΩ, 1 GΩ)
                                    egui::CollapsingHeader::new(
                                        "Resistance Ranges (Normal OHMS 100 Ω..10 MΩ, TruΩ 10 Ω, HiΩ 100 MΩ / 1 GΩ)",
                                    )
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        ui.checkbox(
                                            &mut d1281.cal_true_ohms_extended,
                                            "Also calibrate TruΩ 100 Ω..100 kΩ individually (default: TruΩ 10 Ω only; Normal Ohms covers 100 Ω..100 kΩ)",
                                        );
                                        egui::Grid::new("adj_1281_opt_std_grid")
                                            .num_columns(3)
                                            .spacing([10.0, 4.0])
                                            .show(ui, |ui| {
                                                ui.checkbox(&mut d1281.cal_10_ohm_enabled, "10 Ω (TruΩ):");
                                                ui.add_enabled(
                                                    d1281.cal_10_ohm_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_10_ohm)
                                                        .speed(1e-5)
                                                        .range(9.0..=11.0)
                                                        .fixed_decimals(6)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("TRUE_OHMS 10");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_100_ohm_enabled, "100 Ω:");
                                                ui.add_enabled(
                                                    d1281.cal_100_ohm_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_100_ohm)
                                                        .speed(1e-4)
                                                        .range(90.0..=110.0)
                                                        .fixed_decimals(5)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("OHMS 100,FWR");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_1k_ohm_enabled, "1 kΩ:");
                                                ui.add_enabled(
                                                    d1281.cal_1k_ohm_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_1k_ohm)
                                                        .speed(1e-3)
                                                        .range(900.0..=1_100.0)
                                                        .fixed_decimals(4)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("OHMS 1000,FWR");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_10k_enabled, "10 kΩ:");
                                                ui.add_enabled(
                                                    d1281.cal_10k_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_10k_ohm)
                                                        .speed(1e-3)
                                                        .range(9_000.0..=11_000.0)
                                                        .fixed_decimals(4)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("OHMS 10000,FWR");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_100k_ohm_enabled, "100 kΩ:");
                                                ui.add_enabled(
                                                    d1281.cal_100k_ohm_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_100k_ohm)
                                                        .speed(1e-2)
                                                        .range(90_000.0..=110_000.0)
                                                        .fixed_decimals(2)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("OHMS 100000,FWR");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_1m_ohm_enabled, "1 MΩ:");
                                                ui.add_enabled(
                                                    d1281.cal_1m_ohm_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_1m_ohm)
                                                        .speed(0.1)
                                                        .range(900_000.0..=1_100_000.0)
                                                        .fixed_decimals(1)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("OHMS 1E6,FWR");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_10m_ohm_enabled, "10 MΩ:");
                                                ui.add_enabled(
                                                    d1281.cal_10m_ohm_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_10m_ohm)
                                                        .speed(1.0)
                                                        .range(9_000_000.0..=11_000_000.0)
                                                        .fixed_decimals(1)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("OHMS 1E7,FWR");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_100m_ohm_enabled, "100 MΩ (HiΩ):");
                                                ui.add_enabled(
                                                    d1281.cal_100m_ohm_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_100m_ohm)
                                                        .speed(100.0)
                                                        .range(90_000_000.0..=110_000_000.0)
                                                        .fixed_decimals(0)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("HI_OHMS 1E8,FWR (Ext Std)");
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_1g_ohm_enabled, "1 GΩ (HiΩ):");
                                                ui.add_enabled(
                                                    d1281.cal_1g_ohm_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_1g_ohm)
                                                        .speed(1_000.0)
                                                        .range(900_000_000.0..=1_100_000_000.0)
                                                        .fixed_decimals(0)
                                                        .suffix(" Ω"),
                                                );
                                                ui.label("HI_OHMS 1E9,FWR (Ext Std)");
                                                ui.end_row();
                                            });
                                    });

                                    // DCI & ACI 5-range matrices (AUX terminals)
                                    egui::CollapsingHeader::new(
                                        "Current Ranges — DCI & ACI (5 ranges each, AUX terminals)",
                                    )
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        ui.checkbox(
                                            &mut d1281.cal_aci_include_hf,
                                            "Include ACI 5 kHz HF points across enabled ranges",
                                        );
                                        egui::Grid::new("adj_1281_curr_grid")
                                            .num_columns(4)
                                            .spacing([10.0, 4.0])
                                            .show(ui, |ui| {
                                                ui.checkbox(&mut d1281.cal_dci_100ua_enabled, "DCI 100 µA");
                                                ui.add_enabled(
                                                    d1281.cal_dci_100ua_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dci_100ua)
                                                        .speed(1e-8)
                                                        .range(5e-5..=1.9e-4)
                                                        .fixed_decimals(8)
                                                        .suffix(" A"),
                                                );
                                                ui.checkbox(&mut d1281.cal_aci_100ua_enabled, "ACI 100 µA");
                                                ui.add_enabled(
                                                    d1281.cal_aci_100ua_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_aci_100ua)
                                                        .speed(1e-8)
                                                        .range(5e-5..=1.9e-4)
                                                        .fixed_decimals(8)
                                                        .suffix(" A"),
                                                );
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_dci_1ma_enabled, "DCI 1 mA");
                                                ui.add_enabled(
                                                    d1281.cal_dci_1ma_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dci_1ma)
                                                        .speed(1e-7)
                                                        .range(5e-4..=1.9e-3)
                                                        .fixed_decimals(7)
                                                        .suffix(" A"),
                                                );
                                                ui.checkbox(&mut d1281.cal_aci_1ma_enabled, "ACI 1 mA");
                                                ui.add_enabled(
                                                    d1281.cal_aci_1ma_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_aci_1ma)
                                                        .speed(1e-7)
                                                        .range(5e-4..=1.9e-3)
                                                        .fixed_decimals(7)
                                                        .suffix(" A"),
                                                );
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_dci_10ma_enabled, "DCI 10 mA");
                                                ui.add_enabled(
                                                    d1281.cal_dci_10ma_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dci_10ma)
                                                        .speed(1e-7)
                                                        .range(5e-3..=1.9e-2)
                                                        .fixed_decimals(7)
                                                        .suffix(" A"),
                                                );
                                                ui.checkbox(&mut d1281.cal_aci_10ma_enabled, "ACI 10 mA");
                                                ui.add_enabled(
                                                    d1281.cal_aci_10ma_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_aci_10ma)
                                                        .speed(1e-7)
                                                        .range(5e-3..=1.9e-2)
                                                        .fixed_decimals(7)
                                                        .suffix(" A"),
                                                );
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_dci_100ma_enabled, "DCI 100 mA");
                                                ui.add_enabled(
                                                    d1281.cal_dci_100ma_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dci_100ma)
                                                        .speed(1e-6)
                                                        .range(5e-2..=1.9e-1)
                                                        .fixed_decimals(6)
                                                        .suffix(" A"),
                                                );
                                                ui.checkbox(&mut d1281.cal_aci_100ma_enabled, "ACI 100 mA");
                                                ui.add_enabled(
                                                    d1281.cal_aci_100ma_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_aci_100ma)
                                                        .speed(1e-6)
                                                        .range(5e-2..=1.9e-1)
                                                        .fixed_decimals(6)
                                                        .suffix(" A"),
                                                );
                                                ui.end_row();

                                                ui.checkbox(&mut d1281.cal_dci_1a_enabled, "DCI 1 A");
                                                ui.add_enabled(
                                                    d1281.cal_dci_1a_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_dci_1a)
                                                        .speed(1e-5)
                                                        .range(0.5..=1.0)
                                                        .fixed_decimals(5)
                                                        .suffix(" A"),
                                                );
                                                ui.checkbox(&mut d1281.cal_aci_1a_enabled, "ACI 1 A");
                                                ui.add_enabled(
                                                    d1281.cal_aci_1a_enabled,
                                                    egui::DragValue::new(&mut d1281.exact_aci_1a)
                                                        .speed(1e-5)
                                                        .range(0.5..=1.0)
                                                        .fixed_decimals(5)
                                                        .suffix(" A"),
                                                );
                                                ui.end_row();
                                            });
                                    });

                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut d1281.run_special_internal,
                                        "Include Special Internal Calibration (ENBCAL SPECIAL -> CHSE? ADC/DAC/FREQ -> EXITCAL)",
                                    );
                                    ui.indent("adj_1281_special_opts", |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.checkbox(
                                                &mut d1281.special_chse_adc,
                                                "CHSE? ADC (A-D resolution alignment)",
                                            );
                                            ui.checkbox(
                                                &mut d1281.special_chse_dac,
                                                "CHSE? DAC (analog output loop)",
                                            );
                                            ui.checkbox(
                                                &mut d1281.special_chse_freq,
                                                "CHSE? FREQ (freq counter)",
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("LINEF Synchronization:");
                                            let lf_lbl = match d1281.special_line_freq_hz {
                                                Some(50) => "50 Hz",
                                                Some(60) => "60 Hz",
                                                _ => "Unchanged",
                                            };
                                            egui::ComboBox::from_id_salt("adj_1281_linef_combo")
                                                .selected_text(lf_lbl)
                                                .width(120.0)
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(
                                                        &mut d1281.special_line_freq_hz,
                                                        None,
                                                        "Unchanged",
                                                    );
                                                    ui.selectable_value(
                                                        &mut d1281.special_line_freq_hz,
                                                        Some(50),
                                                        "50 Hz",
                                                    );
                                                    ui.selectable_value(
                                                        &mut d1281.special_line_freq_hz,
                                                        Some(60),
                                                        "60 Hz",
                                                    );
                                                });
                                        });
                                    });
                                    ui.checkbox(
                                        &mut d1281.clear_selfcal_memory,
                                        "Clear Selfcal Memory (CLRMEM SELF — explicit opt-in before SRCE_CAL?)",
                                    );
                                    ui.checkbox(
                                        &mut d1281.run_source_cal,
                                        "Run Internal Source Characterization (SRCE_CAL?, ~12 min)",
                                    );
                                    ui.checkbox(
                                        &mut d1281.run_selfcal_after,
                                        "Run Post-Adjustment Internal Selfcal (*CAL?) after external steps",
                                    );
                                    ui.checkbox(
                                        &mut d1281.enable_selfcorr_after,
                                        "Enable Selfcal Corrections (SELFCORR ON) & commit via EXITCAL",
                                    );
                                }
                                pandora_core::PrimaryReferenceDmm::Hp3458A => {
                                    ui.label(
                                        RichText::new("HP 3458A Artifact Adjustment Setup")
                                            .size(16.0)
                                            .strong(),
                                    );
                                    ui.label(
                                        RichText::new(
                                            "HP 3458A Calibration Manual external standards: 4-wire zero short (CAL 0), 10 V DC reference, and 10 kΩ standard.",
                                        )
                                        .size(12.2)
                                        .color(pal.text_muted),
                                    );
                                    ui.add_space(8.0);
                                    ui.checkbox(
                                        &mut app.config.artifact_3458a.cal_zero_front,
                                        "Front Terminals 4-Wire Low-Thermal Short (TERM FRONT; CAL 0)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.artifact_3458a.cal_zero_rear,
                                        "Rear Terminals 4-Wire Low-Thermal Short (TERM REAR; CAL 0)",
                                    );
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui.checkbox(
                                            &mut app.config.artifact_3458a.cal_10v_enabled,
                                            "10 V DC External Reference (CAL 10):",
                                        );
                                        ui.add_enabled(
                                            app.config.artifact_3458a.cal_10v_enabled,
                                            egui::DragValue::new(
                                                &mut app.config.artifact_3458a.exact_10v,
                                            )
                                            .speed(1e-6)
                                            .range(
                                                crate::limits::ARTIFACT_10V_MIN
                                                    ..=crate::limits::ARTIFACT_10V_MAX,
                                            )
                                            .fixed_decimals(7)
                                            .suffix(" V"),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.checkbox(
                                            &mut app.config.artifact_3458a.cal_10k_enabled,
                                            "10000 Ω Resistance External Reference (CAL 10000):",
                                        );
                                        ui.add_enabled(
                                            app.config.artifact_3458a.cal_10k_enabled,
                                            egui::DragValue::new(
                                                &mut app.config.artifact_3458a.exact_10k_ohm,
                                            )
                                            .speed(1e-3)
                                            .range(
                                                crate::limits::ARTIFACT_10K_OHM_MIN
                                                    ..=crate::limits::ARTIFACT_10K_OHM_MAX,
                                            )
                                            .fixed_decimals(4)
                                            .suffix(" Ω"),
                                        );
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        let en_10k = app.config.artifact_3458a.cal_10k_enabled;
                                        let ocomp_on = app.config.artifact_3458a.cal_10k_ocomp_on;
                                        let lbl = if ocomp_on { "OCOMP ON" } else { "OCOMP OFF" };
                                        if ui.add_enabled(en_10k, egui::Button::new(lbl)).clicked()
                                        {
                                            app.config.artifact_3458a.cal_10k_ocomp_on = !ocomp_on;
                                        }
                                        ui.label("DELAY:");
                                        ui.add_enabled(
                                            en_10k,
                                            egui::DragValue::new(
                                                &mut app.config.artifact_3458a.cal_10k_delay_secs,
                                            )
                                            .speed(0.05)
                                            .range(0.0..=600.0)
                                            .fixed_decimals(2)
                                            .suffix(" s"),
                                        );
                                    });
                                    ui.add_space(4.0);
                                    ui.checkbox(
                                        &mut app.config.artifact_3458a.scal_freq_1e5_enabled,
                                        "SCAL Line A: Freq (3 V @ 100 kHz -> SCAL 1E5)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.artifact_3458a.scal_10v_enabled,
                                        "SCAL Lines B-D: 10 V AC (3 V @ 100k/2M/8M -> SCAL 10)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.artifact_3458a.scal_1v_enabled,
                                        "SCAL Lines E-F: 1 V AC (1 V @ 100k/8M -> SCAL 1)",
                                    );
                                    ui.checkbox(
                                        &mut app.config.artifact_3458a.scal_100mv_enabled,
                                        "SCAL Lines G-H: 100 mV AC (100 mV @ 100k/8M -> SCAL .1)",
                                    );
                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut app.config.artifact_3458a.run_acal_all_after,
                                        "Run ACAL ALL after external artifact steps (~12-15 min on hardware)",
                                    );
                                    egui::Grid::new("adj_3458a_sec_grid")
                                        .num_columns(2)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.label("3458A Security Code:");
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut app.config.artifact_3458a.security_code,
                                                )
                                                .hint_text("3458 (blank if unsecured)")
                                                .desired_width(140.0),
                                            );
                                            ui.end_row();
                                            ui.label("Optional CALSTR Stamp:");
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut app.config.artifact_3458a.calstr_stamp,
                                                )
                                                .hint_text("e.g. 2026-12-11 732B/742A")
                                                .desired_width(210.0),
                                            );
                                            ui.end_row();
                                        });
                                }
                                pandora_core::PrimaryReferenceDmm::Datron4950 => {
                                    ui.label(
                                        RichText::new(
                                            "Wavetek / Datron 4950 Certified Calibration, Lead Characterization & History",
                                        )
                                        .size(16.0)
                                        .strong(),
                                    );
                                    ui.label(
                                        RichText::new(
                                            "OEM Certified Calibration workflow (ENBCAL CERTIFIED / CERT_AMB / CHSE? LEAD / CAL_FREQ? / per-range CAL? / EXIT DATE / CORRECTN) with persistent History Data Storage. Factory BASE store remains locked.",
                                        )
                                        .size(12.2)
                                        .color(pal.text_muted),
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.button("CORRECTN CERTIFIED").clicked() {
                                            app.sync_config_from_forms();
                                            let _ = app.channels.cmd_tx.send(
                                                EngineCommand::SetDatron4950CorrectionMode {
                                                    config: Box::new(app.config.clone()),
                                                    certified: true,
                                                },
                                            );
                                        }
                                        if ui.button("CORRECTN BASE (Loop Integrity)").clicked() {
                                            app.sync_config_from_forms();
                                            let _ = app.channels.cmd_tx.send(
                                                EngineCommand::SetDatron4950CorrectionMode {
                                                    config: Box::new(app.config.clone()),
                                                    certified: false,
                                                },
                                            );
                                        }
                                    });
                                    ui.add_space(6.0);

                                    let c4950 = &mut app.config.artifact_datron4950;
                                    egui::Grid::new("adj_4950_meta_grid")
                                        .num_columns(2)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.label("Certified Ambient (CERT_AMB):");
                                            ui.horizontal(|ui| {
                                                ui.selectable_value(
                                                    &mut c4950.cert_ambient_23c,
                                                    true,
                                                    "23 °C (DEG23C)",
                                                );
                                                ui.selectable_value(
                                                    &mut c4950.cert_ambient_23c,
                                                    false,
                                                    "20 °C (DEG20C)",
                                                );
                                            });
                                            ui.end_row();
                                            ui.label("Characterization Note:");
                                            ui.add(
                                                egui::TextEdit::singleline(&mut c4950.operator_note)
                                                    .hint_text("e.g. Primary 10V / 10k transfer char")
                                                    .desired_width(220.0),
                                            );
                                            ui.end_row();
                                            ui.label("Recorded Lab Temp / RH:");
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::DragValue::new(&mut c4950.ambient_temp_c)
                                                        .speed(0.1)
                                                        .range(10.0..=40.0)
                                                        .fixed_decimals(1)
                                                        .suffix(" °C"),
                                                );
                                                ui.add(
                                                    egui::DragValue::new(&mut c4950.ambient_rh_pct)
                                                        .speed(0.5)
                                                        .range(5.0..=90.0)
                                                        .fixed_decimals(1)
                                                        .suffix(" %RH"),
                                                );
                                            });
                                            ui.end_row();
                                        });

                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut c4950.sync_clock_date,
                                        "Sync Internal Clock/Calendar on Entry (DATE \"yyyy-mmm-dd hr:nn\")",
                                    );
                                    ui.horizontal(|ui| {
                                        ui.checkbox(
                                            &mut c4950.characterize_2w_lead,
                                            "Characterize 2-Wire Ohms Lead (CHSE? LEAD)",
                                        );
                                        ui.add_enabled(
                                            c4950.characterize_2w_lead,
                                            egui::TextEdit::singleline(&mut c4950.lead_serial)
                                                .hint_text("LEAD_NO serial")
                                                .desired_width(130.0),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.checkbox(
                                            &mut c4950.run_freq_cal,
                                            "Frequency Calibration (CAL_FREQ?, 300 Hz ±10%)",
                                        );
                                        ui.add_enabled(
                                            c4950.run_freq_cal,
                                            egui::DragValue::new(&mut c4950.freq_cal_hz)
                                                .speed(0.1)
                                                .range(270.0..=330.0)
                                                .fixed_decimals(3)
                                                .suffix(" Hz"),
                                        );
                                    });
                                    ui.checkbox(
                                        &mut c4950.run_zero_front,
                                        "Front 4-Wire Low-Thermal Short Zero (DCV 0.1,PCENT_0 -> CAL?)",
                                    );

                                    egui::CollapsingHeader::new(format!(
                                        "Characterization Range Matrix ({} / {} enabled)",
                                        c4950.char_points.iter().filter(|p| p.enabled).count(),
                                        c4950.char_points.len()
                                    ))
                                    .id_salt("adj_4950_char_matrix")
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        egui::Grid::new("adj_4950_char_pts_grid")
                                            .num_columns(3)
                                            .spacing([10.0, 4.0])
                                            .show(ui, |ui| {
                                                for pt in &mut c4950.char_points {
                                                    let suffix = match pt.function.as_str() {
                                                        "OHM" => " Ω",
                                                        "DCI" | "ACI" => " A",
                                                        _ => " V",
                                                    };
                                                    ui.checkbox(
                                                        &mut pt.enabled,
                                                        format!("{} {}", pt.function, pt.range_label),
                                                    );
                                                    ui.add_enabled(
                                                        pt.enabled,
                                                        egui::DragValue::new(&mut pt.exact_ref)
                                                            .speed((pt.range_si * 1e-5).max(1e-7))
                                                            .fixed_decimals(6)
                                                            .suffix(suffix),
                                                    );
                                                    ui.label(
                                                        RichText::new(&pt.cal_cmd_hint)
                                                            .size(11.0)
                                                            .color(pal.text_muted),
                                                    );
                                                    ui.end_row();
                                                }
                                            });
                                    });

                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut c4950.annotate_exit_date,
                                        "Stamp Certified Date & Internal Temp on Exit (EXIT DATE)",
                                    );
                                    ui.checkbox(
                                        &mut c4950.apply_certified_corrections_after,
                                        "Apply Certified Corrections on Exit (CORRECTN CERTIFIED)",
                                    );
                                    ui.checkbox(
                                        &mut c4950.store_history_record,
                                        "Persist Characterization History Data (<output_dir>/datron4950_history/history.json)",
                                    );

                                    let hist_path = pandora_instruments::datron4950::Datron4950HistoryArchive::default_path(
                                        &app.config.output_dir,
                                    );
                                    let hist_archive = pandora_instruments::datron4950::Datron4950HistoryArchive::load(
                                        &hist_path,
                                    )
                                    .unwrap_or_default();
                                    let hist_entries = &hist_archive.entries;
                                    egui::CollapsingHeader::new(format!(
                                        "Stored 4950 Characterization History ({} records)",
                                        hist_entries.len()
                                    ))
                                    .id_salt("adj_4950_hist_view")
                                    .default_open(false)
                                    .show(ui, |ui| {
                                        if hist_entries.is_empty() {
                                            ui.label(
                                                RichText::new("No 4950 characterization history records saved yet.")
                                                    .size(11.8)
                                                    .color(pal.text_muted),
                                            );
                                        } else {
                                            if ui.button("Export History CSV").clicked() {
                                                let csv_path = app
                                                    .config
                                                    .output_dir
                                                    .join("datron4950_history")
                                                    .join("datron4950_history.csv");
                                                match hist_archive.export_csv(&csv_path) {
                                                    Ok(rows) => {
                                                        app.header_toast = Some(crate::app::HeaderToast {
                                                            message: format!(
                                                                "Exported {rows} 4950 history row(s) -> {}",
                                                                csv_path.display()
                                                            ),
                                                            level: pandora_core::LogLevel::Success,
                                                            created_at: std::time::Instant::now(),
                                                            dismissed: false,
                                                        });
                                                    }
                                                    Err(e) => {
                                                        app.header_toast = Some(crate::app::HeaderToast {
                                                            message: format!(
                                                                "4950 history CSV export failed: {e}"
                                                            ),
                                                            level: pandora_core::LogLevel::Error,
                                                            created_at: std::time::Instant::now(),
                                                            dismissed: false,
                                                        });
                                                    }
                                                }
                                            }
                                            ui.add_space(4.0);
                                            for entry in hist_entries.iter().rev().take(8) {
                                                let amb_str = entry
                                                    .cert_ambient_c
                                                    .map(|a| format!(" • CERT_AMB {a} °C"))
                                                    .unwrap_or_default();
                                                let temp_str = entry
                                                    .internal_temp_c
                                                    .map(|t| format!(" • T={t:.1} °C"))
                                                    .unwrap_or_default();
                                                let lead_str = if entry.lead_characterized {
                                                    " • 2W-Lead"
                                                } else {
                                                    ""
                                                };
                                                let freq_str = entry
                                                    .freq_calibrated_hz
                                                    .map(|f| format!(" • Freq {f:.1} Hz"))
                                                    .unwrap_or_default();
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{} • SN {} • {} pts{}{}{}{} • {}",
                                                        entry.timestamp_utc.format("%Y-%m-%d %H:%M UTC"),
                                                        entry.serial_number,
                                                        entry.points.len(),
                                                        amb_str,
                                                        temp_str,
                                                        lead_str,
                                                        freq_str,
                                                        if entry.operator_note.is_empty() {
                                                            "(no note)"
                                                        } else {
                                                            &entry.operator_note
                                                        }
                                                    ))
                                                    .size(11.8),
                                                );
                                            }
                                        }
                                    });
                                }
                                other => {
                                    let supports_self_cal = matches!(
                                        other,
                                        pandora_core::PrimaryReferenceDmm::Fluke8508a
                                            | pandora_core::PrimaryReferenceDmm::Keithley2002
                                            | pandora_core::PrimaryReferenceDmm::Keithley2001
                                    );

                                    let (proto_note, sec_hint) = match other {
                                        pandora_core::PrimaryReferenceDmm::Fluke8508a => (
                                            "IEEE-488.2 ENBCAL / *CAL? / per-range CAL? / EXITCAL workflow (requires rear-panel CAL ENABLE = ENABLE).",
                                            "Optional ENBCAL passnumber (0..999999)",
                                        ),
                                        pandora_core::PrimaryReferenceDmm::Keithley2002 => (
                                            "SCPI :CAL:PROT:INIT / :CAL:PROT:AC / per-range :CAL:PROT:DC:STEPn / :CAL:PROT:SAVE / :CAL:PROT:LOCK.",
                                            "Not required (hardware CAL switch)",
                                        ),
                                        pandora_core::PrimaryReferenceDmm::Keithley2001 => (
                                            "SCPI :CAL:PROT:INIT / :CAL:PROT:AC / per-range :CAL:PROT:DC:STEPn (+ optional 1801 preamp) / :CAL:PROT:SAVE.",
                                            "Not required (hardware CAL switch)",
                                        ),
                                        pandora_core::PrimaryReferenceDmm::Keithley2182 => (
                                            "SCPI :CAL:PROT:CODE / :CAL:PROT:INIT / per-range Ch1 & Ch2 :CAL:PROT:DC:STEPn / :CAL:PROT:SAVE.",
                                            "Default: KI002182",
                                        ),
                                        pandora_core::PrimaryReferenceDmm::Keithley182 => (
                                            "DDC per-range R1X..R5X + C0X (Zero) / C1X (Gain) / L0X (Store NVM) workflow (front-panel CAL switch).",
                                            "Not required (hardware CAL switch)",
                                        ),
                                        pandora_core::PrimaryReferenceDmm::Hp34420a => (
                                            "SCPI CAL:SEC:STAT OFF / per-range CONF + CAL:VAL / CAL? / CAL:STR / CAL:SEC:STAT ON.",
                                            "Default: HP034420",
                                        ),
                                        pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => (
                                            "SCPI CAL:SEC:STAT OFF / per-range CONF + CAL:VAL / CAL? / CAL:STR / CAL:SEC:STAT ON.",
                                            "Default: SDM3065X",
                                        ),
                                        _ => ("", ""),
                                    };

                                    ui.label(
                                        RichText::new(format!(
                                            "{} Manual Per-Range Adjustment",
                                            other.label()
                                        ))
                                        .size(16.0)
                                        .strong(),
                                    );
                                    ui.label(
                                        RichText::new(proto_note)
                                            .size(12.2)
                                            .color(pal.text_muted),
                                    );
                                    ui.add_space(6.0);

                                    let g = &mut app.config.artifact_dmm;
                                    g.ensure_ranges_for(other);

                                    egui::Grid::new("adj_generic_dmm_sec_grid")
                                        .num_columns(2)
                                        .spacing([10.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.label("Security Code / Passnumber:");
                                            ui.add(
                                                egui::TextEdit::singleline(&mut g.security_code)
                                                    .hint_text(sec_hint)
                                                    .desired_width(210.0),
                                            );
                                            ui.end_row();
                                            ui.label("Calibration Audit String:");
                                            ui.add(
                                                egui::TextEdit::singleline(&mut g.cal_string)
                                                    .hint_text("e.g. 2026-12-29 Lab Ref Std")
                                                    .desired_width(210.0),
                                            );
                                            ui.end_row();
                                            ui.label("Cal Due / EXITCAL Date:");
                                            ui.add(
                                                egui::TextEdit::singleline(&mut g.cal_due_date)
                                                    .hint_text("e.g. 122927 (optional)")
                                                    .desired_width(140.0),
                                            );
                                            ui.end_row();
                                        });

                                    ui.add_space(6.0);
                                    if other == pandora_core::PrimaryReferenceDmm::Keithley2001
                                        && ui
                                            .checkbox(
                                                &mut g.keithley_1801_preamp_enabled,
                                                "Include Keithley 1801 Nanovolt Preamp Ranges (20 µV – 200 mV)",
                                            )
                                            .changed()
                                    {
                                        g.per_range_points =
                                            pandora_core::default_manual_range_points_for(
                                                other,
                                                g.keithley_1801_preamp_enabled,
                                            );
                                        g.per_range_dmm_owner = Some(other);
                                    }
                                    if supports_self_cal {
                                        let self_lbl = match other {
                                            pandora_core::PrimaryReferenceDmm::Keithley2002
                                            | pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                                                "Run Internal AC Self-Calibration (:CAL:PROT:AC)"
                                            }
                                            _ => "Run Internal Selfcal (*CAL?) before external steps",
                                        };
                                        ui.checkbox(&mut g.run_self_cal, self_lbl);
                                    }
                                    ui.checkbox(
                                        &mut g.run_zero_front,
                                        "Front / Ch1 4-Wire Low-Thermal Short Zero Adjustment",
                                    );

                                    ui.add_space(6.0);
                                    let enabled_n =
                                        g.per_range_points.iter().filter(|p| p.enabled).count();
                                    let total_n = g.per_range_points.len();
                                    egui::CollapsingHeader::new(format!(
                                        "Manual Per-Range Adjustment Matrix ({enabled_n} / {total_n} selected)"
                                    ))
                                    .id_salt(("adj_generic_per_range_matrix", other as usize))
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            if ui.button("Select All").clicked() {
                                                for p in &mut g.per_range_points {
                                                    p.enabled = true;
                                                }
                                            }
                                            if ui.button("Clear All").clicked() {
                                                for p in &mut g.per_range_points {
                                                    p.enabled = false;
                                                }
                                            }
                                            if ui.button("Reset Defaults").clicked() {
                                                g.per_range_points =
                                                    pandora_core::default_manual_range_points_for(
                                                        other,
                                                        g.keithley_1801_preamp_enabled,
                                                    );
                                                g.per_range_dmm_owner = Some(other);
                                            }
                                        });
                                        ui.add_space(4.0);
                                        egui::Grid::new("adj_generic_dmm_pts_grid")
                                            .num_columns(3)
                                            .spacing([10.0, 4.0])
                                            .show(ui, |ui| {
                                                for pt in &mut g.per_range_points {
                                                    let suffix = match pt.function.as_str() {
                                                        "OHM" => " Ω",
                                                        "DCI" | "ACI" => " A",
                                                        _ => " V",
                                                    };
                                                    let lbl = if pt.requires_hv {
                                                        format!(
                                                            "{} {} [HV]",
                                                            pt.function, pt.range_label
                                                        )
                                                    } else {
                                                        format!("{} {}", pt.function, pt.range_label)
                                                    };
                                                    ui.checkbox(&mut pt.enabled, lbl);
                                                    ui.add_enabled(
                                                        pt.enabled,
                                                        egui::DragValue::new(&mut pt.exact_ref)
                                                            .speed((pt.range_si * 1e-5).max(1e-7))
                                                            .fixed_decimals(7)
                                                            .suffix(suffix),
                                                    );
                                                    ui.label(
                                                        RichText::new(&pt.cal_cmd_hint)
                                                            .size(11.0)
                                                            .color(pal.text_muted),
                                                    );
                                                    ui.end_row();
                                                }
                                            });
                                    });

                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut g.store_and_lock,
                                        "Commit adjustment constants to NVM & re-lock security on completion",
                                    );
                                }
                            }
                        });
                        }
                    });
                });
                }

                ui.add_space(14.0);
                Self::show_simulated_adjustment_preview_card(app, ui, pal, is_datron);
            });
    }

    /// Password-free Dry-Run Adjustment Command & Protocol Preview card in `5. Adjustments`.
    fn show_simulated_adjustment_preview_card(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        is_datron: bool,
    ) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                draw_pill(ui, "DRY-RUN PREVIEW", Color32::WHITE, pal.accent);
                ui.label(
                    RichText::new("Simulate Adjustment (Dry-Run Command & Protocol Preview)")
                        .size(16.5)
                        .strong(),
                );
                if !app.simulated_adjustment_steps.is_empty() {
                    draw_pill(
                        ui,
                        &format!("{} steps", app.simulated_adjustment_steps.len()),
                        pal.accent_fg(),
                        pal.accent_soft_bg,
                    );
                }
            });
            ui.label(
                RichText::new(
                    "Inspect the exact GPIB / R2D2 / HPL command sequence, certified artifact hookups, soak/timeout budgets, and NVM write effects before unlocking or touching hardware non-volatile memory.",
                )
                .size(12.3)
                .color(pal.text_secondary),
            );
            ui.add_space(8.0);

            ui.horizontal_wrapped(|ui| {
                let gen_btn = egui::Button::new(
                    RichText::new("Generate / Refresh Dry-Run Protocol")
                        .size(13.2)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.accent)
                .min_size(egui::vec2(246.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui.add(gen_btn).clicked() {
                    app.sync_config_from_forms();
                    app.simulated_adjustment_steps = simulate_adjustment_plan(&app.config);
                    app.push_log(
                        LogLevel::Info,
                        format!(
                            "Generated dry-run adjustment protocol preview ({} steps) for {}.",
                            app.simulated_adjustment_steps.len(),
                            Self::mode_title_for(
                                app.config.operation_mode,
                                is_datron,
                                app.config.primary_dmm
                            )
                        ),
                    );
                }

                let has_steps = !app.simulated_adjustment_steps.is_empty();
                if ui
                    .add_enabled(
                        has_steps,
                        egui::Button::new(RichText::new("Copy Protocol Listing").strong())
                            .min_size(egui::vec2(165.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                    )
                    .clicked()
                {
                    let listing = Self::format_dry_run_listing_text(
                        &app.config,
                        &app.simulated_adjustment_steps,
                        is_datron,
                    );
                    ui.ctx().copy_text(listing);
                    app.push_log(
                        LogLevel::Success,
                        format!(
                            "Copied simulated adjustment protocol ({} steps) to clipboard.",
                            app.simulated_adjustment_steps.len()
                        ),
                    );
                }

                if ui
                    .add_enabled(
                        has_steps,
                        egui::Button::new(RichText::new("Export Dry-Run (.txt)").strong())
                            .min_size(egui::vec2(165.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                    )
                    .clicked()
                {
                    let out_dir = pandora_transport::resolve_app_path(std::path::Path::new(
                        app.output_dir_text.trim(),
                    ));
                    let _ = std::fs::create_dir_all(&out_dir);
                    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
                    let fam_slug = if app.config.operation_mode
                        == OperationMode::ArtifactAdjustment3458A
                    {
                        app.config
                            .primary_dmm
                            .short_label()
                            .to_ascii_lowercase()
                            .replace(' ', "_")
                    } else {
                        app.config.calibrator_family.filename_slug().to_string()
                    };
                    let out_path = out_dir.join(format!("adjustment_dry_run_{fam_slug}_{stamp}.txt"));
                    let listing = Self::format_dry_run_listing_text(
                        &app.config,
                        &app.simulated_adjustment_steps,
                        is_datron,
                    );
                    match std::fs::write(&out_path, listing) {
                        Ok(()) => {
                            app.push_log(
                                LogLevel::Success,
                                format!("Exported dry-run adjustment protocol -> {}", out_path.display()),
                            );
                        }
                        Err(e) => {
                            app.push_log(
                                LogLevel::Error,
                                format!("Failed to export dry-run adjustment protocol: {e}"),
                            );
                        }
                    }
                }
            });

            if app.simulated_adjustment_steps.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Click 'Generate / Refresh Dry-Run Protocol' above to build the step-by-step adjustment command table for the selected procedure (zero bus traffic, password-free).",
                    )
                    .size(12.2)
                    .color(pal.text_muted),
                );
                return;
            }

            ui.add_space(8.0);
            let rows_extracted: Vec<[String; 8]> = app
                .simulated_adjustment_steps
                .iter()
                .enumerate()
                .map(|(idx, st)| Self::extract_sim_step_columns(idx, st))
                .collect();

            let ids: Vec<u64> = rows_extracted
                .iter()
                .enumerate()
                .map(|(i, cols)| egui::Id::new((is_datron, i, cols)).value())
                .collect();
            const ADJ_DRY_HEADERS: &[&str] = &[
                "#",
                "Group",
                "Step & Target",
                "Standard & Wiring",
                "Soak/Timeout",
                "Calibrator Commands",
                "Reference Meter Commands",
                "NVM Write Effect",
            ];
            let cell_at = |r: usize, c: usize| -> crate::grid::Cell {
                let Some(cols) = rows_extracted.get(r) else {
                    return crate::grid::Cell::empty("");
                };
                match c {
                    0 => crate::grid::Cell::text(&cols[0]),
                    1 => crate::grid::Cell::text(&cols[1]),
                    2 => crate::grid::Cell::text(&cols[2]),
                    3 => crate::grid::Cell::text(&cols[3]),
                    4 => crate::grid::Cell::text(&cols[4]),
                    5 => crate::grid::Cell::text(&cols[5]),
                    6 => crate::grid::Cell::text(&cols[6]),
                    7 => crate::grid::Cell::text(&cols[7]),
                    _ => crate::grid::Cell::empty(""),
                }
            };
            let mut grid = crate::grid::Grid::new(
                ui,
                "adj_dry_run_preview_tbl",
                ADJ_DRY_HEADERS,
                ids,
                cell_at,
            );
            grid.toolbar(ui);

            // Extend Dry-Run Command & Protocol Preview to full content height so the entire table
            // scrolls smoothly with the Adjustments page without a cramped inner vertical viewport.
            let full_table_h: f32 = 30.0
                + rows_extracted
                    .iter()
                    .map(|cols| {
                        let line_cnt = cols[5]
                            .lines()
                            .count()
                            .max(cols[6].lines().count())
                            .max(cols[2].lines().count())
                            .max(1);
                        22.0 + (line_cnt.saturating_sub(1) as f32) * 15.0 + 4.0
                    })
                    .sum::<f32>();

            let scroll_out = egui::ScrollArea::horizontal()
                .id_salt("adj_dry_run_preview_hscroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut builder = TableBuilder::new(ui)
                        .id_salt("adj_dry_run_preview_tbl")
                        .striped(true)
                        .resizable(true)
                        .vscroll(false)
                        .min_scrolled_height(full_table_h)
                        .max_scroll_height(full_table_h)
                        .column(Column::initial(40.0))
                        .column(Column::initial(104.0))
                        .column(Column::initial(176.0))
                        .column(Column::initial(176.0))
                        .column(Column::initial(104.0))
                        .column(Column::initial(220.0))
                        .column(Column::initial(205.0))
                        .column(Column::remainder().at_least(150.0));

                    if let Some(target) = grid.scroll_target() {
                        builder = builder.scroll_to_row(target, None);
                    }

                    builder
                .header(24.0, |mut h| {
                    for (c, col_lbl) in ADJ_DRY_HEADERS.iter().enumerate() {
                        let resp = grid.column(&mut h, true, |ui| {
                            ui.label(RichText::new(*col_lbl).strong());
                        });
                        grid.header(&resp, c);
                    }
                })
                .body(|mut body| {
                    for (r, cols) in rows_extracted.iter().enumerate() {
                        let line_cnt = cols[5]
                            .lines()
                            .count()
                            .max(cols[6].lines().count())
                            .max(cols[2].lines().count())
                            .max(1);
                        let row_h = 22.0 + (line_cnt.saturating_sub(1) as f32) * 15.0;
                        body.row(row_h, |mut row| {
                            row.set_selected(grid.selected_row(r) || grid.is_all_selected());

                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(&cols[0]);
                            });
                            grid.cell(&resp, r, 0);

                            let resp = grid.column(&mut row, false, |ui| {
                                ui.label(RichText::new(&cols[1]).strong().color(pal.accent_fg()));
                            });
                            grid.cell(&resp, r, 1);

                            let resp = grid.column(&mut row, false, |ui| {
                                ui.label(RichText::new(&cols[2]).color(pal.text_primary));
                            });
                            grid.cell(&resp, r, 2);

                            let resp = grid.column(&mut row, false, |ui| {
                                ui.label(
                                    RichText::new(&cols[3]).size(12.2).color(pal.text_secondary),
                                );
                            });
                            grid.cell(&resp, r, 3);

                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(&cols[4]);
                            });
                            grid.cell(&resp, r, 4);

                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(&cols[5]);
                            });
                            grid.cell(&resp, r, 5);

                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(&cols[6]);
                            });
                            grid.cell(&resp, r, 6);

                            let resp = grid.column(&mut row, false, |ui| {
                                let is_write = cols[7].to_ascii_uppercase().contains("WRITE")
                                    || cols[7].to_ascii_uppercase().contains("STORE")
                                    || cols[7].to_ascii_uppercase().contains("EEPROM")
                                    || cols[7].to_ascii_uppercase().contains("NVM")
                                    || cols[7].to_ascii_uppercase().contains("C0")
                                    || cols[7].to_ascii_uppercase().contains("CAL ");
                                ui.label(RichText::new(&cols[7]).size(12.2).color(if is_write {
                                    pal.weak
                                } else {
                                    pal.text_secondary
                                }));
                            });
                            grid.cell(&resp, r, 7);
                        });
                    }
                });
                });
            grid.finish(ui, scroll_out.inner_rect);
        });
    }

    fn extract_sim_step_columns(idx: usize, step: &SimulatedAdjustmentStep) -> [String; 8] {
        let val = serde_json::to_value(step).unwrap_or(serde_json::Value::Null);
        let Some(map) = val.as_object() else {
            return [
                (idx + 1).to_string(),
                String::new(),
                format!("{step:?}"),
                "—".to_string(),
                "—".to_string(),
                "—".to_string(),
                "—".to_string(),
                "—".to_string(),
            ];
        };

        let stringify_val = |v: &serde_json::Value, sep: &str| -> String {
            match v {
                serde_json::Value::Null => String::new(),
                serde_json::Value::String(s) => s.trim().to_string(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => {
                    if *b {
                        "Yes".to_string()
                    } else {
                        "No".to_string()
                    }
                }
                serde_json::Value::Array(arr) => arr
                    .iter()
                    .filter_map(|item| match item {
                        serde_json::Value::String(s) if !s.trim().is_empty() => {
                            Some(s.trim().to_string())
                        }
                        serde_json::Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(sep),
                other => other.to_string(),
            }
        };

        let pick = |keys: &[&str], sep: &str| -> String {
            for &k in keys {
                if let Some(v) = map.get(k) {
                    let s = stringify_val(v, sep);
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            String::new()
        };

        let num_str = {
            let explicit = pick(&["step_number", "step_num", "step_no", "number"], " ");
            if explicit.parse::<usize>().map(|n| n >= 1).unwrap_or(false) {
                explicit
            } else {
                (idx + 1).to_string()
            }
        };

        let group = {
            let g = pick(
                &[
                    "group",
                    "phase",
                    "section",
                    "category",
                    "function_group",
                    "stage",
                    "subsystem",
                    "function",
                ],
                " ",
            );
            if g.is_empty() {
                "Adjustment".to_string()
            } else {
                g
            }
        };

        let step_and_target = {
            let combined = pick(&["step_and_target", "step_target"], " ");
            if !combined.is_empty() {
                combined
            } else {
                let s_lbl = pick(
                    &[
                        "step_title",
                        "title",
                        "step_label",
                        "step_name",
                        "step",
                        "label",
                        "name",
                        "description",
                    ],
                    " ",
                );
                let tgt = pick(
                    &[
                        "target",
                        "target_label",
                        "target_value",
                        "setpoint",
                        "nominal_label",
                        "nominal",
                        "artifact_target",
                    ],
                    " ",
                );
                if !s_lbl.is_empty() && !tgt.is_empty() && !s_lbl.contains(&tgt) {
                    format!("{s_lbl} — {tgt}")
                } else if !s_lbl.is_empty() {
                    s_lbl
                } else if !tgt.is_empty() {
                    tgt
                } else {
                    format!("Step #{}", idx + 1)
                }
            }
        };

        let std_and_wiring = {
            let combined = pick(&["standard_and_wiring", "standard_wiring"], " ");
            if !combined.is_empty() {
                combined
            } else {
                let std_s = pick(
                    &[
                        "standard",
                        "reference_standard",
                        "artifact",
                        "ref_standard",
                        "detector",
                    ],
                    " ",
                );
                let wir_s = pick(
                    &[
                        "wiring",
                        "wiring_setup",
                        "lead_setup",
                        "terminals",
                        "connection",
                        "connections",
                        "harness",
                    ],
                    " ",
                );
                if !std_s.is_empty() && !wir_s.is_empty() && !std_s.contains(&wir_s) {
                    format!("{std_s} • {wir_s}")
                } else if !std_s.is_empty() {
                    std_s
                } else if !wir_s.is_empty() {
                    wir_s
                } else {
                    "—".to_string()
                }
            }
        };

        let soak_timeout = {
            let combined = pick(
                &[
                    "soak_timeout",
                    "soak_and_timeout",
                    "timing",
                    "soak_timeout_label",
                    "timing_summary",
                ],
                " ",
            );
            if !combined.is_empty() {
                combined
            } else {
                let soak_raw = pick(
                    &[
                        "soak_secs",
                        "soak_delay_secs",
                        "settling_secs",
                        "soak_s",
                        "soak",
                    ],
                    " ",
                );
                let tout_raw = pick(
                    &["timeout_secs", "io_timeout_secs", "timeout_s", "timeout"],
                    " ",
                );
                let soak_fmt = if soak_raw.is_empty() {
                    String::new()
                } else if soak_raw.ends_with('s') {
                    format!("{soak_raw} soak")
                } else if let Ok(v) = soak_raw.parse::<f64>() {
                    format!("{v:.1}s soak")
                } else {
                    soak_raw
                };
                let tout_fmt = if tout_raw.is_empty() {
                    String::new()
                } else if tout_raw.ends_with('s') {
                    format!("{tout_raw} T/O")
                } else if let Ok(v) = tout_raw.parse::<f64>() {
                    format!("{v:.0}s T/O")
                } else {
                    tout_raw
                };
                match (soak_fmt.is_empty(), tout_fmt.is_empty()) {
                    (false, false) => format!("{soak_fmt} / {tout_fmt}"),
                    (false, true) => soak_fmt,
                    (true, false) => tout_fmt,
                    (true, true) => "—".to_string(),
                }
            }
        };

        let cal_cmds = {
            let c = pick(
                &[
                    "calibrator_commands",
                    "calibrator_cmds",
                    "cal_commands",
                    "cal_cmds",
                    "uut_commands",
                    "uut_cmds",
                    "source_commands",
                ],
                "\n",
            );
            if c.is_empty() {
                "—".to_string()
            } else {
                c
            }
        };

        let meter_cmds = {
            let m = pick(
                &[
                    "reference_meter_commands",
                    "ref_meter_commands",
                    "meter_commands",
                    "meter_cmds",
                    "ref_commands",
                    "ref_cmds",
                    "dmm_commands",
                    "dmm_cmds",
                    "standard_commands",
                ],
                "\n",
            );
            if m.is_empty() {
                "—".to_string()
            } else {
                m
            }
        };

        let nvm_effect = {
            let e = pick(
                &[
                    "nvm_write_effect",
                    "nvm_effect",
                    "write_effect",
                    "nvm_action",
                    "memory_effect",
                    "nvm_note",
                    "store_effect",
                    "effect",
                    "notes",
                ],
                " ",
            );
            if !e.is_empty() {
                e
            } else if let Some(b) = map
                .get("writes_nvm")
                .or_else(|| map.get("stores_nvm"))
                .and_then(|v| v.as_bool())
            {
                if b {
                    "Writes NVM".to_string()
                } else {
                    "Volatile / Read-only".to_string()
                }
            } else {
                "—".to_string()
            }
        };

        [
            num_str,
            group,
            step_and_target,
            std_and_wiring,
            soak_timeout,
            cal_cmds,
            meter_cmds,
            nvm_effect,
        ]
    }

    fn format_dry_run_listing_text(
        cfg: &pandora_core::RunConfiguration,
        steps: &[SimulatedAdjustmentStep],
        is_datron: bool,
    ) -> String {
        use std::fmt::Write as _;
        let mut out = String::with_capacity(4096);
        let _ = writeln!(
            out,
            "================================================================================"
        );
        let _ = writeln!(
            out,
            "PANDORA SIMULATED ADJUSTMENT DRY-RUN PROTOCOL (ZERO HARDWARE NVM WRITES)"
        );
        let _ = writeln!(
            out,
            "================================================================================"
        );
        let _ = writeln!(
            out,
            "Generated        : {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z")
        );
        let _ = writeln!(out, "Calibrator Family: {:?}", cfg.calibrator_family);
        let _ = writeln!(
            out,
            "Procedure Mode   : {}",
            Self::mode_title_for(cfg.operation_mode, is_datron, cfg.primary_dmm)
        );
        let _ = writeln!(
            out,
            "Artifacts        : +10V={:.7} V, -10V={:.7} V, 10kOhm={:.4} Ohm, 1Ohm={:.6} Ohm",
            cfg.artifact_10v_pos, cfg.artifact_10v_neg, cfg.artifact_10k_ohm, cfg.artifact_1_ohm
        );
        let _ = writeln!(out, "Total Steps      : {}", steps.len());
        let _ = writeln!(
            out,
            "--------------------------------------------------------------------------------"
        );
        for (idx, st) in steps.iter().enumerate() {
            let cols = Self::extract_sim_step_columns(idx, st);
            let _ = writeln!(out, "[Step {}] {} — {}", cols[0], cols[1], cols[2]);
            let _ = writeln!(out, "  Standard & Wiring : {}", cols[3]);
            let _ = writeln!(out, "  Soak / Timeout    : {}", cols[4]);
            let _ = writeln!(
                out,
                "  Calibrator Cmds   : {}",
                cols[5].replace('\n', " ; ")
            );
            let _ = writeln!(
                out,
                "  Ref Meter Cmds    : {}",
                cols[6].replace('\n', " ; ")
            );
            let _ = writeln!(out, "  NVM Write Effect  : {}", cols[7]);
            let _ = writeln!(out);
        }
        out
    }

    /// Dedicated Test Points Uncertainty Editor page: lets the operator configure specification
    /// interval and grade for every enabled instrument in the bench setup (triggering live
    /// recalculation across all collected data points and limits — Main Results, Linearity,
    /// AC Flatness, and WBV), inspect engineering-formatted nominals, auto ppm/% relative values,
    /// and absolute engineering tolerances (including exact zero-point specs), edit per-point
    /// overrides, and export the detailed Uncertainty Calculation PDF report.
    fn show_uncertainty_editor_panel(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        is_datron: bool,
        active_points: &[EditableTestPoint],
    ) {
        use pandora_analysis::uncertainty_budget::{
            evaluate_plan_uncertainty, format_engineering_si, format_ppm_or_percent,
            ReferenceInstrumentKind,
        };
        use pandora_core::fluke57xx_specs::SpecConfidence;
        use pandora_reporting::write_uncertainty_budget_pdf_report;

        // Keep BenchSetup, FootprintInventory, and EvaluationProfile synchronized with active bench.
        app.sync_block_diagram(false);
        app.sync_evaluation_profile_from_bench();

        // Keep reference instrument synced with active Bench Connection; no global contributors.
        app.config.uncertainty_budget.reference_instrument =
            ReferenceInstrumentKind::from_primary_dmm(app.config.primary_dmm);
        app.config.uncertainty_budget.source_cal_std_uncert_ppm = None;
        app.config.uncertainty_budget.ref_meter_extra_uncert_ppm = None;
        app.config.uncertainty_budget.shunt_uncert_ppm = None;
        app.config.uncertainty_budget.divider_uncert_ppm = None;
        app.config.uncertainty_budget.extra_contributors.clear();

        let active_points_filtered: Vec<EditableTestPoint> = active_points
            .iter()
            .filter(|p| {
                if !p.enabled || p.is_gate_row() {
                    return false;
                }
                if app.config.enabled_functions.is_empty() {
                    return true;
                }
                let fc = p.function.trim().to_ascii_uppercase();
                let eff_fn = if fc == "OHM-DCC"
                    || p.detector_override == pandora_core::PointDetectorChoice::Mil6010bDcc
                {
                    "OHM-DCC"
                } else if matches!(fc.as_str(), "OHM2W" | "RES2W")
                    || (matches!(fc.as_str(), "OHM" | "OHM4W" | "RES")
                        && p.sense_mode == pandora_core::SenseModeChoice::TwoWire)
                {
                    "OHM2W"
                } else if matches!(fc.as_str(), "OHM4W" | "RES") {
                    "OHM"
                } else {
                    fc.as_str()
                };
                app.config.enabled_functions.iter().any(|ef| {
                    ef.eq_ignore_ascii_case(eff_fn)
                        || (eff_fn == "OHM" && ef.eq_ignore_ascii_case("OHM4W"))
                })
            })
            .cloned()
            .collect();
        let active_points = active_points_filtered.as_slice();

        let _ = is_datron;
        let mut any_spec_changed = false;

        // Single source of truth: strictly one row per active non-Auxiliary / non-Interconnect /
        // non-Interface FootprintId in BenchSetup (eliminates legacy hardcoded rows and duplicates).
        let active_ial_rows: Vec<(
            pandora_instruments::ial::FootprintId,
            pandora_instruments::ial::InstrumentType,
            String,
            String,
        )> = app
            .block_diagram
            .bench_setup
            .active_instances()
            .into_iter()
            .filter(|inst| {
                inst.instrument_type != pandora_instruments::ial::InstrumentType::Auxiliary
            })
            .filter_map(|inst| {
                let fp = app.block_diagram.inventory.get(&inst.footprint_id)?;
                if matches!(
                    fp.family,
                    pandora_instruments::ial::InstrumentFamily::Interconnect
                        | pandora_instruments::ial::InstrumentFamily::Interface
                ) {
                    return None;
                }
                let label = pandora_instruments::ial::BenchSetup::spec_selector_label(
                    inst,
                    &app.block_diagram.inventory,
                );
                Some((
                    inst.footprint_id.clone(),
                    inst.instrument_type,
                    fp.driver_id.clone(),
                    label,
                ))
            })
            .collect();

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Per-Instrument Specification Interval & Grade Configuration")
                        .size(15.0)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(
                            RichText::new("Export Uncertainty Calculation PDF")
                                .strong()
                                .color(pal.accent_fg()),
                        )
                        .on_hover_text(
                            "Generate and open a detailed multi-page Vector PDF listing all printed spec components, absolute tolerances, overrides, RSS combination, and TUR for manual review.",
                        )
                        .clicked()
                    {
                        let breakdowns = evaluate_plan_uncertainty(&app.config, active_points);
                        let fname = format!(
                            "Pandora_Uncertainty_Calculation_{}.pdf",
                            chrono::Utc::now().format("%Y%m%d_%H%M%S")
                        );
                        let pdf_path = pandora_transport::resolve_app_path(std::path::Path::new(
                            &app.output_dir_text,
                        ))
                        .join(fname);
                        match write_uncertainty_budget_pdf_report(
                            &pdf_path,
                            &app.config,
                            &breakdowns,
                        ) {
                            Ok(()) => {
                                app.push_log(
                                    LogLevel::Success,
                                    format!(
                                        "Exported Uncertainty Calculation PDF ({} pts) -> {}",
                                        breakdowns.len(),
                                        pdf_path.display()
                                    ),
                                );
                                Cal5700App::open_file_with_os_default(&pdf_path);
                            }
                            Err(e) => {
                                app.push_log(
                                    LogLevel::Error,
                                    format!("Failed to export Uncertainty Calculation PDF: {e}"),
                                );
                            }
                        }
                    }
                });
            });

            ui.add_space(6.0);
            egui::Grid::new("per_instrument_spec_grade_grid")
                .striped(true)
                .num_columns(4)
                .min_col_width(120.0)
                .show(ui, |ui| {
                    ui.label(RichText::new("Role").strong().size(12.0));
                    ui.label(RichText::new("Enabled Instrument").strong().size(12.0));
                    ui.label(RichText::new("Calibration Interval").strong().size(12.0));
                    ui.label(RichText::new("Specification Grade / Options").strong().size(12.0));
                    ui.end_row();

                    for (fp_id, inst_type, driver_id, name_lbl) in &active_ial_rows {
                        let supported =
                            crate::panels::cal_specs::supported_intervals_for_driver(
                                &app.driver_registry,
                                driver_id,
                            );
                        let default_iv = match inst_type {
                            pandora_instruments::ial::InstrumentType::Dut => {
                                app.config.cal_spec_interval
                            }
                            _ => app.config.ref_spec_interval,
                        };
                        let prof = app
                            .evaluation_profile
                            .footprint_profiles
                            .entry(fp_id.clone())
                            .or_insert_with(|| {
                                let iv = supported
                                    .iter()
                                    .find(|(k, _)| *k == default_iv)
                                    .or_else(|| supported.first())
                                    .map(|(k, _)| *k)
                                    .unwrap_or(default_iv);
                                let mut p = pandora_core::FootprintSpecProfile::published(
                                    fp_id.clone(),
                                    driver_id.clone(),
                                    iv,
                                );
                                p.spec_confidence = app.config.uncertainty_budget.spec_confidence;
                                p.include_factory_cal_uncert = app
                                    .config
                                    .uncertainty_budget
                                    .include_datron_factory_cal_uncert;
                                if driver_id == "hp_3458a" {
                                    p.meter_3458a_tier = Some(app.config.meter_ref_tier);
                                }
                                p
                            });

                        let (role_fg, role_bg) = match inst_type {
                            pandora_instruments::ial::InstrumentType::Dut => {
                                (pal.accent_fg(), pal.accent_soft_bg)
                            }
                            pandora_instruments::ial::InstrumentType::MeasurementReference => {
                                (pal.good, pal.card_alt_bg)
                            }
                            pandora_instruments::ial::InstrumentType::Standard => {
                                (pal.weak, pal.card_alt_bg)
                            }
                            pandora_instruments::ial::InstrumentType::Auxiliary => {
                                (pal.text_secondary, pal.card_alt_bg)
                            }
                        };
                        draw_pill(ui, inst_type.label(), role_fg, role_bg);
                        ui.label(RichText::new(name_lbl).strong());

                        let cur_sel_label = match prof.selection {
                            pandora_core::FootprintSpecSelection::PublishedInterval(iv) => {
                                supported
                                    .iter()
                                    .find(|(k, _)| *k == iv)
                                    .map(|(_, l)| l.clone())
                                    .unwrap_or_else(|| iv.as_str().to_string())
                            }
                            pandora_core::FootprintSpecSelection::AsCalibratedReport => {
                                "Cal Certificate".to_string()
                            }
                            pandora_core::FootprintSpecSelection::CustomFixedPpm(ppm) => {
                                format!("Custom ({ppm:.2} ppm)")
                            }
                        };
                        egui::ComboBox::from_id_salt(("uncert_ed_ial_iv", fp_id.as_str()))
                            .width(155.0)
                            .selected_text(cur_sel_label)
                            .show_ui(ui, |ui| {
                                for (intv, lbl) in &supported {
                                    let target =
                                        pandora_core::FootprintSpecSelection::PublishedInterval(
                                            *intv,
                                        );
                                    if ui
                                        .selectable_value(&mut prof.selection, target, lbl)
                                        .changed()
                                    {
                                        any_spec_changed = true;
                                    }
                                }
                            });

                        ui.horizontal(|ui| {
                            if driver_id == "hp_3458a" {
                                let mut tier =
                                    prof.meter_3458a_tier.unwrap_or(app.config.meter_ref_tier);
                                egui::ComboBox::from_id_salt(("uncert_ed_3458_tier", fp_id.as_str()))
                                    .width(135.0)
                                    .selected_text(tier.short_label())
                                    .show_ui(ui, |ui| {
                                        for t in [
                                            pandora_core::manual_specs::Meter3458ARefTier::Standard,
                                            pandora_core::manual_specs::Meter3458ARefTier::Opt002,
                                            pandora_core::manual_specs::Meter3458ARefTier::Hfl,
                                        ] {
                                            if ui
                                                .selectable_value(&mut tier, t, t.short_label())
                                                .changed()
                                            {
                                                prof.meter_3458a_tier = Some(tier);
                                                app.config.meter_ref_tier = tier;
                                                app.config.meter_has_opt002 =
                                                    tier != pandora_core::manual_specs::Meter3458ARefTier::Standard;
                                                any_spec_changed = true;
                                            }
                                        }
                                    });
                            } else if matches!(
                                driver_id.as_str(),
                                "datron_4708" | "datron_4808"
                            ) {
                                if ui
                                    .checkbox(
                                        &mut prof.include_factory_cal_uncert,
                                        "Include Sec. 6 Cal Uncert (RSS)",
                                    )
                                    .changed()
                                {
                                    app.config
                                        .uncertainty_budget
                                        .include_datron_factory_cal_uncert =
                                        prof.include_factory_cal_uncert;
                                    any_spec_changed = true;
                                }
                            } else if matches!(
                                driver_id.as_str(),
                                "fluke_5700a" | "fluke_5700aep" | "fluke_5720a" | "fluke_5730a"
                            ) {
                                egui::ComboBox::from_id_salt(("uncert_ed_ial_conf", fp_id.as_str()))
                                    .width(130.0)
                                    .selected_text(prof.spec_confidence.label())
                                    .show_ui(ui, |ui| {
                                        for conf in SpecConfidence::ALL {
                                            if ui
                                                .selectable_value(
                                                    &mut prof.spec_confidence,
                                                    conf,
                                                    conf.label(),
                                                )
                                                .changed()
                                            {
                                                app.config.uncertainty_budget.spec_confidence =
                                                    prof.spec_confidence;
                                                any_spec_changed = true;
                                            }
                                        }
                                    });
                            } else {
                                ui.label(
                                    RichText::new("Published OEM Spec")
                                        .size(11.5)
                                        .color(pal.text_secondary),
                                );
                            }
                        });

                        // Keep legacy RunConfiguration intervals synchronized for pre-run plan evaluation.
                        if let pandora_core::FootprintSpecSelection::PublishedInterval(iv) =
                            prof.selection
                        {
                            if *inst_type == pandora_instruments::ial::InstrumentType::Dut {
                                app.config.cal_spec_interval = iv;
                            } else if *inst_type
                                == pandora_instruments::ial::InstrumentType::MeasurementReference
                                && driver_id != "fluke_5790a"
                                && driver_id != "mil_6010b"
                            {
                                app.config.ref_spec_interval = iv;
                            }
                        }
                        ui.end_row();
                    }
                });

            if any_spec_changed {
                app.sync_ial_context_to_config();
                app.recalculate_all_results();
            }
        });

        ui.add_space(8.0);
        let breakdowns = evaluate_plan_uncertainty(&app.config, active_points);
        let mut any_override_changed = false;
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Per-Point Recalculated Uncertainty Budget ({} enabled points)",
                        breakdowns.len()
                    ))
                    .size(14.5)
                    .strong(),
                );
                if ui.button("Clear All Point Overrides").clicked() {
                    app.config
                        .uncertainty_budget
                        .per_point_source_overrides
                        .clear();
                    app.config
                        .uncertainty_budget
                        .per_point_source_abs_overrides
                        .clear();
                    app.config
                        .uncertainty_budget
                        .per_point_ref_overrides
                        .clear();
                    app.config
                        .uncertainty_budget
                        .per_point_ref_abs_overrides
                        .clear();
                    app.config
                        .uncertainty_budget
                        .per_point_extra_overrides
                        .clear();
                    any_override_changed = true;
                }
            });
            ui.add_space(4.0);

            egui::ScrollArea::horizontal()
                .id_salt("tp_uncertainty_table_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("tp_uncertainty_budget_grid")
                        .striped(true)
                        .min_col_width(64.0)
                        .show(ui, |ui| {
                            for h in [
                                "Function",
                                "Applied Value",
                                "Frequency",
                                "Printed Source",
                                "Source Override",
                                "Effective Source",
                                "Absolute Tolerance",
                                "Printed Reference",
                                "Reference Override",
                                "Extra Override",
                                "Combined Reference",
                                "TUR",
                                "Formula",
                            ] {
                                ui.label(RichText::new(h).strong().size(12.0));
                            }
                            ui.end_row();

                            for row in &breakdowns {
                                let is_zero = row.nominal_si.abs() <= 1e-15;
                                let src_abs_fmt = || -> String {
                                    row.source_tolerance_abs_si
                                        .map(|v| {
                                            format!("±{}", format_engineering_si(v, &row.unit))
                                        })
                                        .unwrap_or_else(|| "—".to_string())
                                };
                                let ref_abs_fmt = || -> String {
                                    row.ref_tolerance_abs_si
                                        .map(|v| {
                                            format!("±{}", format_engineering_si(v, &row.unit))
                                        })
                                        .unwrap_or_else(|| "—".to_string())
                                };
                                let rel_fmt_src = |opt: Option<f64>| -> String {
                                    if is_zero {
                                        return src_abs_fmt();
                                    }
                                    match opt {
                                        Some(v) => format_ppm_or_percent(v),
                                        None => "—".to_string(),
                                    }
                                };
                                let rel_fmt_ref = |opt: Option<f64>| -> String {
                                    if is_zero {
                                        return ref_abs_fmt();
                                    }
                                    match opt {
                                        Some(v) => format_ppm_or_percent(v),
                                        None => "—".to_string(),
                                    }
                                };
                                ui.label(&row.function);
                                ui.label(format_engineering_si(row.nominal_si, &row.unit));
                                ui.label(if row.freq_hz > 0.0 {
                                    format_engineering_si(row.freq_hz, "Hz")
                                } else {
                                    "DC".to_string()
                                });
                                ui.label(rel_fmt_src(row.source_printed_ppm));

                                // Editable per-point Source Override (supports ppm, %, or absolute SI / exponent e.g. "5 uV", "1e-6 V", "2 mOhm")
                                let buf_id = ui.make_persistent_id(("src_ov_txt", &row.point_key));
                                let current_display = if let Some(&abs_v) = app
                                    .config
                                    .uncertainty_budget
                                    .per_point_source_abs_overrides
                                    .get(&row.point_key)
                                {
                                    format_engineering_si(abs_v, &row.unit)
                                } else if let Some(&ppm_v) = app
                                    .config
                                    .uncertainty_budget
                                    .per_point_source_overrides
                                    .get(&row.point_key)
                                {
                                    format!("{ppm_v:.3} ppm")
                                } else {
                                    String::new()
                                };
                                let mut edit_buf: String = ui
                                    .ctx()
                                    .data_mut(|d| d.get_temp::<String>(buf_id))
                                    .unwrap_or(current_display);
                                let resp_s = ui
                                    .add(
                                        egui::TextEdit::singleline(&mut edit_buf)
                                            .desired_width(88.0)
                                            .hint_text(if is_zero { "e.g. 5 uV" } else { "ppm / % / SI" }),
                                    )
                                    .on_hover_text(
                                        "Override source uncertainty using relative ppm (e.g. 12.5 ppm), percent (0.01%), or absolute SI / exponent (e.g. 5 uV, 2 mOhm, 1e-6 V). Clear to restore published spec.",
                                    );
                                if resp_s.changed() {
                                    let trimmed = edit_buf.trim();
                                    if trimmed.is_empty() {
                                        app.config
                                            .uncertainty_budget
                                            .per_point_source_overrides
                                            .remove(&row.point_key);
                                        app.config
                                            .uncertainty_budget
                                            .per_point_source_abs_overrides
                                            .remove(&row.point_key);
                                        any_override_changed = true;
                                    } else if let Some(parsed) =
                                        pandora_core::uncertainty_budget::parse_uncertainty_override_input(
                                            trimmed, is_zero,
                                        )
                                    {
                                        match parsed {
                                            pandora_core::uncertainty_budget::UncertaintyOverrideValue::RelativePpm(p) => {
                                                app.config
                                                    .uncertainty_budget
                                                    .per_point_source_abs_overrides
                                                    .remove(&row.point_key);
                                                app.config
                                                    .uncertainty_budget
                                                    .per_point_source_overrides
                                                    .insert(row.point_key.clone(), p);
                                            }
                                            pandora_core::uncertainty_budget::UncertaintyOverrideValue::AbsoluteSi(a) => {
                                                app.config
                                                    .uncertainty_budget
                                                    .per_point_source_overrides
                                                    .remove(&row.point_key);
                                                app.config
                                                    .uncertainty_budget
                                                    .per_point_source_abs_overrides
                                                    .insert(row.point_key.clone(), a);
                                            }
                                        }
                                        any_override_changed = true;
                                    }
                                    ui.ctx().data_mut(|d| d.insert_temp(buf_id, edit_buf));
                                } else if !resp_s.has_focus() {
                                    ui.ctx().data_mut(|d| d.remove::<String>(buf_id));
                                }

                                ui.label(
                                    RichText::new(rel_fmt_src(row.effective_source_ppm)).strong(),
                                );

                                // Engineering absolute tolerance column (essential for zero points!)
                                let abs_tol_text = row
                                    .source_tolerance_abs_si
                                    .map(|v| format!("±{}", format_engineering_si(v, &row.unit)))
                                    .unwrap_or_else(|| "—".to_string());
                                let abs_lbl = ui.label(RichText::new(abs_tol_text).strong().color(
                                    if is_zero {
                                        pal.accent_fg()
                                    } else {
                                        pal.text_primary
                                    },
                                ));
                                if let Some(ref_abs) = row.ref_tolerance_abs_si {
                                    abs_lbl.on_hover_text(format!(
                                        "Reference absolute uncertainty: ±{}",
                                        format_engineering_si(ref_abs, &row.unit)
                                    ));
                                }

                                ui.label(rel_fmt_ref(row.ref_printed_ppm));

                                // Editable per-point Reference Override (supports ppm, %, or absolute SI / exponent)
                                let ref_buf_id =
                                    ui.make_persistent_id(("ref_ov_txt", &row.point_key));
                                let ref_current_display = if let Some(&abs_v) = app
                                    .config
                                    .uncertainty_budget
                                    .per_point_ref_abs_overrides
                                    .get(&row.point_key)
                                {
                                    format_engineering_si(abs_v, &row.unit)
                                } else if let Some(&ppm_v) = app
                                    .config
                                    .uncertainty_budget
                                    .per_point_ref_overrides
                                    .get(&row.point_key)
                                {
                                    format!("{ppm_v:.3} ppm")
                                } else {
                                    String::new()
                                };
                                let mut ref_edit_buf: String = ui
                                    .ctx()
                                    .data_mut(|d| d.get_temp::<String>(ref_buf_id))
                                    .unwrap_or(ref_current_display);
                                let resp_r = ui
                                    .add(
                                        egui::TextEdit::singleline(&mut ref_edit_buf)
                                            .desired_width(88.0)
                                            .hint_text(if is_zero {
                                                "e.g. 2 uV"
                                            } else {
                                                "ppm / % / SI"
                                            }),
                                    )
                                    .on_hover_text(
                                        "Override reference uncertainty using relative ppm (e.g. 4.5 ppm), percent (0.005%), or absolute SI / exponent (e.g. 2 uV, 1 mOhm, 1e-6 V). Clear to restore published spec.",
                                    );
                                if resp_r.changed() {
                                    let trimmed = ref_edit_buf.trim();
                                    if trimmed.is_empty() {
                                        app.config
                                            .uncertainty_budget
                                            .per_point_ref_overrides
                                            .remove(&row.point_key);
                                        app.config
                                            .uncertainty_budget
                                            .per_point_ref_abs_overrides
                                            .remove(&row.point_key);
                                        any_override_changed = true;
                                    } else if let Some(parsed) =
                                        pandora_core::uncertainty_budget::parse_uncertainty_override_input(
                                            trimmed, is_zero,
                                        )
                                    {
                                        match parsed {
                                            pandora_core::uncertainty_budget::UncertaintyOverrideValue::RelativePpm(p) => {
                                                app.config
                                                    .uncertainty_budget
                                                    .per_point_ref_abs_overrides
                                                    .remove(&row.point_key);
                                                app.config
                                                    .uncertainty_budget
                                                    .per_point_ref_overrides
                                                    .insert(row.point_key.clone(), p);
                                            }
                                            pandora_core::uncertainty_budget::UncertaintyOverrideValue::AbsoluteSi(a) => {
                                                app.config
                                                    .uncertainty_budget
                                                    .per_point_ref_overrides
                                                    .remove(&row.point_key);
                                                app.config
                                                    .uncertainty_budget
                                                    .per_point_ref_abs_overrides
                                                    .insert(row.point_key.clone(), a);
                                            }
                                        }
                                        any_override_changed = true;
                                    }
                                    ui.ctx().data_mut(|d| d.insert_temp(ref_buf_id, ref_edit_buf));
                                } else if !resp_r.has_focus() {
                                    ui.ctx().data_mut(|d| d.remove::<String>(ref_buf_id));
                                }

                                // Editable per-point Extra Contributor Override
                                let mut ext_ov = app
                                    .config
                                    .uncertainty_budget
                                    .per_point_extra_overrides
                                    .get(&row.point_key)
                                    .copied()
                                    .unwrap_or(0.0);
                                let resp_e = ui.add(
                                    egui::DragValue::new(&mut ext_ov)
                                        .range(0.0..=100_000.0)
                                        .speed(0.1),
                                );
                                if resp_e.changed() {
                                    if ext_ov > 0.0 {
                                        app.config
                                            .uncertainty_budget
                                            .per_point_extra_overrides
                                            .insert(row.point_key.clone(), ext_ov);
                                    } else {
                                        app.config
                                            .uncertainty_budget
                                            .per_point_extra_overrides
                                            .remove(&row.point_key);
                                    }
                                    any_override_changed = true;
                                }

                                ui.label(rel_fmt_ref(row.combined_ref_ppm));

                                let tur_text = row
                                    .tur
                                    .map(|t| format!("{t:.2}:1"))
                                    .unwrap_or_else(|| "—".to_string());
                                let tur_col = match row.tur {
                                    Some(t) if t >= 4.0 => pal.pass,
                                    Some(t) if t >= 1.0 => pal.weak,
                                    Some(_) => pal.fail,
                                    None => pal.text_secondary,
                                };
                                ui.label(RichText::new(tur_text).color(tur_col).strong());
                                ui.label(
                                    RichText::new(&row.formula_summary)
                                        .size(11.0)
                                        .color(pal.text_secondary),
                                );
                                ui.end_row();
                            }
                        });
                });
        });

        if any_override_changed {
            app.sync_ial_context_to_config();
            app.recalculate_all_results();
        }
    }
}

#[cfg(test)]
mod test_point_context_menu_tests {
    use super::*;

    fn sample_points(n: usize) -> Vec<EditableTestPoint> {
        (0..n)
            .map(|i| EditableTestPoint {
                enabled: true,
                function: "ACV".to_string(),
                range_token: "R4".to_string(),
                value: (i as f64) + 1.0,
                unit: "V".to_string(),
                freq_hz: 1000.0 * ((i as f64) + 1.0),
                soak_delay_secs: None,
                nplc_override: None,
                aper_override: None,
                samples_override: None,
                reject_override: None,
                detector_override: PointDetectorChoice::Auto,
                sense_mode: pandora_core::SenseModeChoice::Auto,
                mil6010b_override: None,
                source_footprint_id: None,
                zero_null_action: Default::default(),
                custom_ref_uncert_ppm: None,
                dmm_range_override: None,
                range_lock_from: None,
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                max_retries: pandora_core::protocol::default_point_retries(),
            })
            .collect()
    }

    #[test]
    fn context_menu_disable_enable_copy_cut_paste_delete_multi_row() {
        let mut pts = sample_points(5);
        let mut clip = Vec::new();

        // Disable non-contiguous rows (1 and 3)
        let sel = apply_test_point_context_action(
            &mut pts,
            &mut clip,
            TestPointContextAction::Disable(vec![3, 1, 1, 99]),
        );
        assert_eq!(sel, Some(3));
        assert!(pts[0].enabled);
        assert!(!pts[1].enabled);
        assert!(pts[2].enabled);
        assert!(!pts[3].enabled);
        assert!(pts[4].enabled);

        // Enable rows 1 and 3 back
        apply_test_point_context_action(
            &mut pts,
            &mut clip,
            TestPointContextAction::Enable(vec![1, 3]),
        );
        assert!(pts.iter().all(|p| p.enabled));

        // Copy rows 0 and 2, then paste after row 4
        apply_test_point_context_action(
            &mut pts,
            &mut clip,
            TestPointContextAction::Copy(vec![2, 0]),
        );
        assert_eq!(clip.len(), 2);
        assert!((clip[0].value - 1.0).abs() < 1e-9);
        assert!((clip[1].value - 3.0).abs() < 1e-9);

        let sel_paste = apply_test_point_context_action(
            &mut pts,
            &mut clip,
            TestPointContextAction::PasteAfter(4),
        );
        assert_eq!(sel_paste, Some(6));
        assert_eq!(pts.len(), 7);
        assert!((pts[5].value - 1.0).abs() < 1e-9);
        assert!((pts[6].value - 3.0).abs() < 1e-9);

        // Cut rows 1 and 2, then paste after row 0
        apply_test_point_context_action(
            &mut pts,
            &mut clip,
            TestPointContextAction::Cut(vec![1, 2]),
        );
        assert_eq!(pts.len(), 5);
        assert_eq!(clip.len(), 2);
        assert!((clip[0].value - 2.0).abs() < 1e-9);
        assert!((clip[1].value - 3.0).abs() < 1e-9);

        apply_test_point_context_action(&mut pts, &mut clip, TestPointContextAction::PasteAfter(0));
        assert_eq!(pts.len(), 7);
        assert!((pts[1].value - 2.0).abs() < 1e-9);
        assert!((pts[2].value - 3.0).abs() < 1e-9);

        // Delete rows 5 and 6
        let sel_del = apply_test_point_context_action(
            &mut pts,
            &mut clip,
            TestPointContextAction::Delete(vec![5, 6]),
        );
        assert_eq!(pts.len(), 5);
        assert_eq!(sel_del, Some(4));
    }

    #[test]
    fn gate_row_prompt_spans_from_range_through_gate_column() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(2200.0, 400.0),
            )),
            ..Default::default()
        };
        let mut gate_msg = "Connect high-voltage 1000 V test leads and verify guard".to_string();
        let mut col2_left = 0.0_f32;
        let mut col15_right = 0.0_f32;
        let mut edit_rect = egui::Rect::NOTHING;

        for _ in 0..2 {
            let _ = ctx.run(raw.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let table_viewport_clip = ui.clip_rect();
                    TableBuilder::new(ui)
                        .id_salt("gate_span_test_tbl")
                        .striped(true)
                        .resizable(true)
                        .column(Column::initial(38.0))
                        .column(Column::initial(70.0))
                        .column(Column::initial(92.0))
                        .column(Column::initial(108.0))
                        .column(Column::initial(48.0))
                        .column(Column::initial(88.0))
                        .column(Column::initial(124.0))
                        .column(Column::initial(64.0))
                        .column(Column::initial(92.0))
                        .column(Column::initial(96.0))
                        .column(Column::initial(108.0))
                        .column(Column::initial(76.0))
                        .column(Column::initial(72.0))
                        .column(Column::initial(68.0))
                        .column(Column::initial(200.0))
                        .column(Column::initial(128.0))
                        .column(Column::remainder().at_least(150.0))
                        .body(|body| {
                            body.heterogeneous_rows([44.0_f32].into_iter(), |mut row| {
                                row.col(|ui| {
                                    ui.label("On");
                                });
                                row.col(|ui| {
                                    ui.label("GATE");
                                });
                                let mut span_min = egui::Pos2::ZERO;
                                row.col(|ui| {
                                    span_min = ui.max_rect().min;
                                    col2_left = span_min.x;
                                });
                                for _ in 3..=14 {
                                    row.col(|_ui| {});
                                }
                                row.col(|ui| {
                                    let span_max = ui.max_rect().max;
                                    col15_right = span_max.x;
                                    let full_span = egui::Rect::from_min_max(span_min, span_max);
                                    let span_rect = egui::Rect::from_min_max(
                                        egui::pos2(full_span.left() + 2.0, full_span.top() + 2.0),
                                        egui::pos2(
                                            full_span.right() - 2.0,
                                            full_span.bottom() - 2.0,
                                        ),
                                    );
                                    let span_clip = table_viewport_clip.intersect(full_span);
                                    let mut child = ui.new_child(
                                        egui::UiBuilder::new().max_rect(span_rect).layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                        ),
                                    );
                                    child.set_clip_rect(span_clip);
                                    let resp = child.add(
                                        egui::TextEdit::multiline(&mut gate_msg)
                                            .desired_rows(2)
                                            .desired_width((span_rect.width() - 4.0).max(120.0)),
                                    );
                                    edit_rect = resp.rect;
                                });
                                row.col(|ui| {
                                    ui.label("Action");
                                });
                            });
                        });
                });
            });
        }

        let expected_span = col15_right - col2_left;
        assert!(
            expected_span > 1200.0,
            "columns 2..=15 should span >1200px, got {expected_span}"
        );
        assert!(
            edit_rect.width() >= expected_span - 20.0,
            "Gate TextEdit width ({}) must span from Range (col 2) through Gate (col 15) ({expected_span})",
            edit_rect.width()
        );
    }

    #[test]
    fn resistance_range_dropdown_choices_match_human_labels_without_reverting() {
        for func in ["OHM", "OHM2W", "OHM-DCC"] {
            for &(tok, lbl) in custom_range_choices_for(func, true) {
                let cal_fn = if func == "OHM2W" {
                    pandora_instruments::CalFunction::Resistance2W
                } else {
                    pandora_instruments::CalFunction::Resistance4W
                };
                let disp = pandora_instruments::units::human_datron_range_label(cal_fn, tok);
                assert!(
                    lbl.starts_with(&disp),
                    "Datron {func} token {tok} dropdown label '{lbl}' must match displayed '{disp}'"
                );
            }
            for &(tok, lbl) in custom_range_choices_for(func, false) {
                let disp = pandora_instruments::units::human_calibrator_range_label(tok);
                assert!(
                    lbl.starts_with(&disp),
                    "Fluke {func} token {tok} dropdown label '{lbl}' must match displayed '{disp}'"
                );
            }
        }
    }
}
