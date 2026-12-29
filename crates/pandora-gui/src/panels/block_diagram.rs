//! Full-page interactive Point-to-Point Block Diagram workspace for Pandora 0.8.x.
//!
//! Replaces legacy floating wiring-change modal popups with a permanent, inspectable full-page
//! Block Diagram showing all active bench instruments (1-instrument standalone self-test through
//! 8+ instrument multi-standard setups), point-to-point terminal wires, passive interconnect
//! footprints, live netlist diffs during connection gates, a pinned Gate Action Bar, and lossless
//! draw.io XML (`.drawio`) export/import.

use crate::app::Cal5700App;
use crate::file_dialog::{pick_open_drawio_xml, pick_save_drawio_xml, DialogOutcome};
use crate::theme::{draw_pill, Palette};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RichText, Sense,
    Stroke, StrokeKind, Vec2,
};
use pandora_core::{
    default_layout_for_bench, describe_wiring_group, export_drawio_xml,
    help_anchor_for_wiring_group, import_drawio_xml, synthesize_netlist_for_wiring_group,
    terminals_for_footprint, CableHarnessMode, CalibratorFamily, ConnectionNetlist, EngineCommand,
    GateCalibrator, GateDecision, NetlistDiff, NetlistEdge, NetlistNodeLayout, OperatorGate,
    PrimaryReferenceDmm, SignalRole, TerminalRef, WiringGroup,
};
use pandora_instruments::{
    BenchSetup, FootprintId, FootprintInventory, InstrumentFamily, InstrumentFootprint,
    InstrumentInstance, InstrumentType, InterconnectMetadata,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Persistent UI state for the full-page Block Diagram workspace.
#[derive(Debug, Clone)]
pub struct BlockDiagramState {
    pub bench_setup: BenchSetup,
    pub inventory: FootprintInventory,
    /// Active point-to-point netlist currently displayed (and editable) on the canvas.
    pub active_netlist: ConnectionNetlist,
    /// Last operator-confirmed physical bench netlist, used to highlight leads to disconnect/connect.
    pub confirmed_netlist: ConnectionNetlist,
    /// True once the user drags blocks, edits wires, or imports a `.drawio` diagram.
    pub user_customized: bool,
    /// Fingerprint of the bench config last synced so config changes in Bench Connection auto-sync.
    last_bench_signature: String,
    /// Selected instrument footprint in the right-hand Inspector.
    pub selected_footprint: Option<FootprintId>,
    /// Selected wire edge ID in the right-hand Inspector.
    pub selected_edge_id: Option<String>,
    /// Footprint currently being dragged on the canvas.
    dragging_footprint: Option<FootprintId>,
    /// Canvas zoom factor (`0.6..=1.8`).
    pub zoom: f32,
    /// Whether the right-hand Inspector / Netlist & Interconnects side panel is open.
    pub show_inspector: bool,
    /// Quick-add wire form fields.
    pub new_wire_from_fp: String,
    pub new_wire_from_term: String,
    pub new_wire_to_fp: String,
    pub new_wire_to_term: String,
    pub new_wire_role: SignalRole,
    pub new_wire_via: String,
    /// Quick-add interconnect footprint form fields.
    pub new_ic_id: String,
    pub new_ic_tag: String,
    pub new_ic_wire_type: String,
    pub new_ic_length: String,
    pub new_ic_serial: String,
    pub new_ic_notes: String,
    /// Inline status banner `(is_error, message)`.
    pub status_banner: Option<(bool, String)>,
    /// Fallback file path text for draw.io export/import when native file dialog is unavailable.
    pub drawio_path_text: String,
    /// Whether the inline fallback path bar is visible.
    pub show_path_bar: bool,
}

impl Default for BlockDiagramState {
    fn default() -> Self {
        Self {
            bench_setup: BenchSetup::default(),
            inventory: FootprintInventory::default(),
            active_netlist: ConnectionNetlist::default(),
            confirmed_netlist: ConnectionNetlist::default(),
            user_customized: false,
            last_bench_signature: String::new(),
            selected_footprint: None,
            selected_edge_id: None,
            dragging_footprint: None,
            zoom: 1.0,
            show_inspector: true,
            new_wire_from_fp: String::new(),
            new_wire_from_term: "HI".to_string(),
            new_wire_to_fp: String::new(),
            new_wire_to_term: "INPUT_HI".to_string(),
            new_wire_role: SignalRole::ForceHi,
            new_wire_via: String::new(),
            new_ic_id: "FP_LEAD_CUSTOM_1".to_string(),
            new_ic_tag: "Low-Thermal Lead Set".to_string(),
            new_ic_wire_type: "PTFE Silver-Plated Copper".to_string(),
            new_ic_length: "1.0".to_string(),
            new_ic_serial: String::new(),
            new_ic_notes: String::new(),
            status_banner: None,
            drawio_path_text: "pandora_block_diagram.drawio".to_string(),
            show_path_bar: false,
        }
    }
}

fn calibrator_footprint_meta(
    family: CalibratorFamily,
) -> (&'static str, &'static str, &'static str, &'static str) {
    match family {
        CalibratorFamily::Fluke5700A => ("FP_CAL_5700A_A", "Fluke", "5700A", "fluke_5700a"),
        CalibratorFamily::Fluke5700Aep => {
            ("FP_CAL_5700AEP_A", "Fluke", "5700A EP", "fluke_5700aep")
        }
        CalibratorFamily::Fluke5720A => ("FP_CAL_5720A_A", "Fluke", "5720A", "fluke_5720a"),
        CalibratorFamily::Fluke5730A => ("FP_CAL_5730A_A", "Fluke", "5730A", "fluke_5730a"),
        CalibratorFamily::Datron4808 => {
            ("FP_CAL_4808_A", "Datron / Wavetek", "4808", "datron_4808")
        }
        CalibratorFamily::Datron4708 => {
            ("FP_CAL_4708_A", "Datron / Wavetek", "4708", "datron_4708")
        }
    }
}

fn dmm_footprint_meta(
    dmm: PrimaryReferenceDmm,
) -> (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    InstrumentFamily,
) {
    match dmm {
        PrimaryReferenceDmm::Hp3458A => (
            "FP_DMM_3458A_A",
            "HP / Keysight",
            "3458A",
            "hp_3458a",
            InstrumentFamily::Multimeter,
        ),
        PrimaryReferenceDmm::Datron1271 => (
            "FP_DMM_1271_A",
            "Datron / Wavetek",
            "1271",
            "datron_1271",
            InstrumentFamily::Multimeter,
        ),
        PrimaryReferenceDmm::Datron1281 => (
            "FP_DMM_1281_A",
            "Datron / Wavetek",
            "1281",
            "datron_1281",
            InstrumentFamily::Multimeter,
        ),
        PrimaryReferenceDmm::Datron4950 => (
            "FP_DMM_4950_A",
            "Datron / Wavetek",
            "4950",
            "datron_4950",
            InstrumentFamily::Multimeter,
        ),
        PrimaryReferenceDmm::Fluke8508a => (
            "FP_DMM_8508A_A",
            "Fluke",
            "8508A",
            "fluke_8508a",
            InstrumentFamily::Multimeter,
        ),
        PrimaryReferenceDmm::Keithley2001 => (
            "FP_DMM_K2001_A",
            "Keithley",
            "2001",
            "keithley_2001",
            InstrumentFamily::Multimeter,
        ),
        PrimaryReferenceDmm::Keithley2002 => (
            "FP_DMM_K2002_A",
            "Keithley",
            "2002",
            "keithley_2002",
            InstrumentFamily::Multimeter,
        ),
        PrimaryReferenceDmm::Hp34420a => (
            "FP_NVM_34420A_A",
            "HP / Agilent",
            "34420A",
            "hp_34420a",
            InstrumentFamily::Voltmeter,
        ),
        PrimaryReferenceDmm::Keithley182 => (
            "FP_NVM_K182_A",
            "Keithley",
            "182",
            "keithley_182",
            InstrumentFamily::Voltmeter,
        ),
        PrimaryReferenceDmm::Keithley2182 => (
            "FP_NVM_K2182_A",
            "Keithley",
            "2182A",
            "keithley_2182",
            InstrumentFamily::Voltmeter,
        ),
        PrimaryReferenceDmm::SiglentSdm3065x => (
            "FP_DMM_SDM3065X_A",
            "Siglent",
            "SDM3065X",
            "siglent_sdm3065x",
            InstrumentFamily::Multimeter,
        ),
    }
}

impl BlockDiagramState {
    fn bench_signature(
        config: &pandora_core::RunConfiguration,
        meter_5790a_enabled: bool,
        mil6010b_active: bool,
    ) -> String {
        format!(
            "{:?}|{}|{:?}|{}|{}|{:?}",
            config.calibrator_family,
            config.meter_3458a_enabled,
            config.primary_dmm,
            meter_5790a_enabled,
            mil6010b_active,
            config.cable_harness,
        )
    }

    /// Rebuilds the active zero-bleed `BenchSetup` and `FootprintInventory` from the currently
    /// enabled instruments in `config` (preserving any user-added interconnect footprints).
    pub fn sync_from_config(
        &mut self,
        config: &pandora_core::RunConfiguration,
        calibrator_serial: Option<&str>,
        meter_5790a_enabled: bool,
        meter_5790a_serial: Option<&str>,
        mil6010b_active: bool,
        force: bool,
    ) {
        let sig = Self::bench_signature(config, meter_5790a_enabled, mil6010b_active);
        if !force && self.last_bench_signature == sig && !self.bench_setup.instances.is_empty() {
            return;
        }
        self.last_bench_signature = sig;

        // Preserve any user-created interconnect footprints across bench resyncs.
        let preserved_interconnects: Vec<InstrumentFootprint> = self
            .inventory
            .footprints
            .values()
            .filter(|f| f.family == InstrumentFamily::Interconnect)
            .cloned()
            .collect();

        let mut inv = FootprintInventory::default();
        let mut instances: Vec<InstrumentInstance> = Vec::new();

        // 1. Primary Calibrator (DUT)
        let (cal_id_raw, cal_mfg, cal_model, cal_drv) =
            calibrator_footprint_meta(config.calibrator_family);
        if let Ok(cal_fp) = FootprintId::new(cal_id_raw) {
            inv.upsert(InstrumentFootprint {
                footprint_id: cal_fp.clone(),
                display_tag: format!("{cal_mfg} {cal_model}"),
                serial_number: calibrator_serial.unwrap_or("").to_string(),
                manufacturer: cal_mfg.to_string(),
                model: cal_model.to_string(),
                family: InstrumentFamily::Calibrator,
                driver_id: cal_drv.to_string(),
                user_notes: String::new(),
                pdf_report_path: None,
                pdf_report_sha256: None,
                cal_report_id: None,
                interconnect: None,
            });
            instances.push(InstrumentInstance {
                footprint_id: cal_fp,
                instrument_type: InstrumentType::Dut,
                enabled: true,
                selected_spec_interval: None,
                pre_commands: None,
                endpoint_override: None,
            });
        }

        // 2. Primary Reference DMM / Nanovoltmeter (only when enabled)
        if config.meter_3458a_enabled {
            let (dmm_id_raw, dmm_mfg, dmm_model, dmm_drv, dmm_fam) =
                dmm_footprint_meta(config.primary_dmm);
            if let Ok(dmm_fp) = FootprintId::new(dmm_id_raw) {
                inv.upsert(InstrumentFootprint {
                    footprint_id: dmm_fp.clone(),
                    display_tag: format!("{dmm_mfg} {dmm_model}"),
                    serial_number: String::new(),
                    manufacturer: dmm_mfg.to_string(),
                    model: dmm_model.to_string(),
                    family: dmm_fam,
                    driver_id: dmm_drv.to_string(),
                    user_notes: String::new(),
                    pdf_report_path: None,
                    pdf_report_sha256: None,
                    cal_report_id: None,
                    interconnect: None,
                });
                instances.push(InstrumentInstance {
                    footprint_id: dmm_fp,
                    instrument_type: InstrumentType::MeasurementReference,
                    enabled: true,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: None,
                });
            }
        }

        // 3. Optional AC Measurement Standard (Fluke 5790A — only when enabled)
        if meter_5790a_enabled {
            if let Ok(ac_fp) = FootprintId::new("FP_AC_5790A_A") {
                inv.upsert(InstrumentFootprint {
                    footprint_id: ac_fp.clone(),
                    display_tag: "Fluke 5790A".to_string(),
                    serial_number: meter_5790a_serial.unwrap_or("").to_string(),
                    manufacturer: "Fluke".to_string(),
                    model: "5790A".to_string(),
                    family: InstrumentFamily::Multimeter,
                    driver_id: "fluke_5790a".to_string(),
                    user_notes: String::new(),
                    pdf_report_path: None,
                    pdf_report_sha256: None,
                    cal_report_id: None,
                    interconnect: None,
                });
                instances.push(InstrumentInstance {
                    footprint_id: ac_fp,
                    instrument_type: InstrumentType::MeasurementReference,
                    enabled: true,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: None,
                });
            }
        }

        // 4. Optional MIL 6010B DCC Bridge (only when active)
        if mil6010b_active {
            if let Ok(dcc_fp) = FootprintId::new("FP_DCC_6010B_A") {
                inv.upsert(InstrumentFootprint {
                    footprint_id: dcc_fp.clone(),
                    display_tag: "MIL 6010B DCC Bridge".to_string(),
                    serial_number: String::new(),
                    manufacturer: "Measurements International".to_string(),
                    model: "6010B".to_string(),
                    family: InstrumentFamily::Multimeter,
                    driver_id: "mil_6010b".to_string(),
                    user_notes: String::new(),
                    pdf_report_path: None,
                    pdf_report_sha256: None,
                    cal_report_id: None,
                    interconnect: None,
                });
                instances.push(InstrumentInstance {
                    footprint_id: dcc_fp,
                    instrument_type: InstrumentType::MeasurementReference,
                    enabled: true,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: None,
                });
            }
        }

        // 5. Interconnect footprints (default lead set + preserved user interconnects)
        if preserved_interconnects.is_empty() {
            if let Ok(lead_fp) = FootprintId::new("FP_LEAD_SET_1") {
                inv.upsert(InstrumentFootprint {
                    footprint_id: lead_fp.clone(),
                    display_tag: "Primary Low-Thermal Lead Set".to_string(),
                    serial_number: String::new(),
                    manufacturer: "Bench".to_string(),
                    model: "Low-Thermal Leads".to_string(),
                    family: InstrumentFamily::Interconnect,
                    driver_id: "interconnect_generic".to_string(),
                    user_notes: "Default calibration interconnect".to_string(),
                    pdf_report_path: None,
                    pdf_report_sha256: None,
                    cal_report_id: None,
                    interconnect: Some(InterconnectMetadata {
                        wire_type: "PTFE Silver-Plated Copper".to_string(),
                        length_m: Some(1.0),
                        connector_type: "Low-Thermal Spade / Banana".to_string(),
                        thermal_emf_uv: Some(0.5),
                        lead_resistance_ohm: Some(0.05),
                    }),
                });
                instances.push(InstrumentInstance {
                    footprint_id: lead_fp,
                    instrument_type: InstrumentType::Auxiliary,
                    enabled: true,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: None,
                });
            }
        } else {
            for ic in preserved_interconnects {
                let id = ic.footprint_id.clone();
                inv.upsert(ic);
                instances.push(InstrumentInstance {
                    footprint_id: id,
                    instrument_type: InstrumentType::Auxiliary,
                    enabled: true,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: None,
                });
            }
        }

        self.inventory = inv;
        self.bench_setup = BenchSetup {
            name: format!("{} Bench Setup", config.calibrator_family.label()),
            description: String::new(),
            instances,
        };

        if force || !self.user_customized {
            let default_group = if config.meter_3458a_enabled {
                WiringGroup::DmmVoltageLeads
            } else {
                WiringGroup::OpenTerminals
            };
            self.active_netlist = synthesize_netlist_for_wiring_group(
                default_group,
                &self.bench_setup,
                &self.inventory,
                config.cable_harness,
            );
            if force {
                self.user_customized = false;
            }
        }

        // Seed quick-add wire dropdowns if empty.
        let non_ic: Vec<String> = self
            .bench_setup
            .active_instances()
            .into_iter()
            .filter(|i| {
                self.inventory
                    .get(&i.footprint_id)
                    .map_or(true, |f| f.family != InstrumentFamily::Interconnect)
            })
            .map(|i| i.footprint_id.as_str().to_string())
            .collect();
        if self.new_wire_from_fp.is_empty() || !non_ic.contains(&self.new_wire_from_fp) {
            self.new_wire_from_fp = non_ic.first().cloned().unwrap_or_default();
        }
        if self.new_wire_to_fp.is_empty() || !non_ic.contains(&self.new_wire_to_fp) {
            self.new_wire_to_fp = non_ic
                .get(1)
                .or_else(|| non_ic.first())
                .cloned()
                .unwrap_or_default();
        }
    }

    /// Updates `active_netlist` for an incoming connection gate while preserving any custom block
    /// layout positions the operator already arranged.
    pub fn apply_connection_gate(
        &mut self,
        config: &pandora_core::RunConfiguration,
        calibrator_serial: Option<&str>,
        meter_5790a_enabled: bool,
        meter_5790a_serial: Option<&str>,
        mil6010b_active: bool,
        group: WiringGroup,
    ) {
        self.sync_from_config(
            config,
            calibrator_serial,
            meter_5790a_enabled,
            meter_5790a_serial,
            mil6010b_active,
            false,
        );
        let prev_layout: BTreeMap<FootprintId, NetlistNodeLayout> = self
            .active_netlist
            .nodes
            .iter()
            .map(|n| (n.footprint_id.clone(), n.clone()))
            .collect();
        let mut required = synthesize_netlist_for_wiring_group(
            group,
            &self.bench_setup,
            &self.inventory,
            config.cable_harness,
        );
        for node in &mut required.nodes {
            if let Some(prev) = prev_layout.get(&node.footprint_id) {
                node.x = prev.x;
                node.y = prev.y;
                node.width = prev.width;
                node.height = prev.height;
            }
        }
        self.active_netlist = required;
    }

    /// Snapshots `active_netlist` as the confirmed physical bench wiring after the operator clicks
    /// "Confirmed — PROCEED" on a connection gate.
    pub fn mark_active_netlist_confirmed(&mut self) {
        self.confirmed_netlist = self.active_netlist.clone();
    }

    /// Resets block coordinates to the clean column layout.
    pub fn auto_arrange(&mut self) {
        self.active_netlist.nodes = default_layout_for_bench(&self.bench_setup, &self.inventory);
    }

    /// Exports the active Block Diagram to uncompressed draw.io XML (`<mxfile>`).
    pub fn export_drawio_string(&self) -> String {
        export_drawio_xml(&self.active_netlist, &self.bench_setup, &self.inventory)
    }

    /// Imports a draw.io XML string, updating the active netlist (positions + wires) and any
    /// newly discovered instrument footprints.
    pub fn import_drawio_str(&mut self, xml: &str) -> Result<Vec<String>, String> {
        let imported = import_drawio_xml(xml)?;
        for node in &imported.nodes {
            if self.inventory.get(&node.footprint_id).is_none() {
                self.inventory.upsert(InstrumentFootprint {
                    footprint_id: node.footprint_id.clone(),
                    display_tag: node.label.lines().next().unwrap_or("").trim().to_string(),
                    serial_number: String::new(),
                    manufacturer: String::new(),
                    model: String::new(),
                    family: node.family.unwrap_or(InstrumentFamily::ManualDevice),
                    driver_id: node
                        .driver_id
                        .clone()
                        .unwrap_or_else(|| "manual_generic".to_string()),
                    user_notes: "Imported from draw.io XML".to_string(),
                    pdf_report_path: None,
                    pdf_report_sha256: None,
                    cal_report_id: None,
                    interconnect: None,
                });
            }
            if !self
                .bench_setup
                .instances
                .iter()
                .any(|i| i.footprint_id == node.footprint_id)
            {
                self.bench_setup.instances.push(InstrumentInstance {
                    footprint_id: node.footprint_id.clone(),
                    instrument_type: node.instrument_type.unwrap_or(InstrumentType::Auxiliary),
                    enabled: true,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: None,
                });
            }
        }
        self.active_netlist = imported.netlist;
        self.user_customized = true;
        Ok(imported.warnings)
    }
}

pub struct BlockDiagramPanel;

fn parse_hex_color(hex: &str) -> Color32 {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return Color32::from_rgb(r, g, b);
        }
    }
    Color32::from_rgb(100, 116, 139)
}

fn instrument_type_colors(inst_type: InstrumentType, is_dark: bool) -> (Color32, Color32, Color32) {
    // Returns (fill, stroke, badge_bg)
    match (inst_type, is_dark) {
        (InstrumentType::Dut, true) => (
            Color32::from_rgb(23, 37, 64),
            Color32::from_rgb(56, 189, 248),
            Color32::from_rgb(2, 132, 199),
        ),
        (InstrumentType::Dut, false) => (
            Color32::from_rgb(219, 234, 254),
            Color32::from_rgb(37, 99, 235),
            Color32::from_rgb(37, 99, 235),
        ),
        (InstrumentType::MeasurementReference, true) => (
            Color32::from_rgb(20, 48, 38),
            Color32::from_rgb(52, 211, 153),
            Color32::from_rgb(5, 150, 105),
        ),
        (InstrumentType::MeasurementReference, false) => (
            Color32::from_rgb(209, 250, 229),
            Color32::from_rgb(5, 150, 105),
            Color32::from_rgb(5, 150, 105),
        ),
        (InstrumentType::Standard, true) => (
            Color32::from_rgb(58, 42, 16),
            Color32::from_rgb(251, 191, 36),
            Color32::from_rgb(217, 119, 6),
        ),
        (InstrumentType::Standard, false) => (
            Color32::from_rgb(254, 243, 199),
            Color32::from_rgb(217, 119, 6),
            Color32::from_rgb(217, 119, 6),
        ),
        (InstrumentType::Auxiliary, true) => (
            Color32::from_rgb(36, 44, 58),
            Color32::from_rgb(148, 163, 184),
            Color32::from_rgb(71, 85, 105),
        ),
        (InstrumentType::Auxiliary, false) => (
            Color32::from_rgb(241, 245, 249),
            Color32::from_rgb(100, 116, 139),
            Color32::from_rgb(71, 85, 105),
        ),
    }
}

/// Draws a smooth orthogonal routed wire with optional dashed style for disconnected edges.
fn draw_routed_wire(
    painter: &egui::Painter,
    from: Pos2,
    to: Pos2,
    mid_x: f32,
    col: Color32,
    width: f32,
    dashed: bool,
) {
    let pts = if (from.y - to.y).abs() < 1.5 {
        vec![from, to]
    } else {
        vec![from, Pos2::new(mid_x, from.y), Pos2::new(mid_x, to.y), to]
    };

    if dashed {
        for seg in pts.windows(2) {
            let a = seg[0];
            let b = seg[1];
            let v = b - a;
            let len = v.length();
            if len < 1.0 {
                continue;
            }
            let dir = v / len;
            let mut d = 0.0_f32;
            while d < len {
                let d_end = (d + 8.0).min(len);
                painter.line_segment([a + dir * d, a + dir * d_end], Stroke::new(width, col));
                d += 14.0;
            }
        }
    } else {
        painter.add(egui::Shape::line(
            pts.clone(),
            Stroke::new(width + 2.2, Color32::from_black_alpha(120)),
        ));
        painter.add(egui::Shape::line(pts, Stroke::new(width, col)));
    }
}

impl BlockDiagramPanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        app.sync_block_diagram(false);

        // Compute live NetlistDiff when a connection gate is active.
        let active_connection_gate = app
            .pending_gate
            .clone()
            .filter(|(_, g)| g.is_connection_gate());

        let active_diff: Option<NetlistDiff> = active_connection_gate.as_ref().map(|_| {
            app.block_diagram
                .confirmed_netlist
                .diff(&app.block_diagram.active_netlist)
        });

        // 1. Pinned Gate Action Bar (replaces legacy modal wiring popups)
        if let Some((gate_id, gate)) = active_connection_gate {
            Self::show_pinned_gate_action_bar(app, ui, pal, gate_id, gate, active_diff.as_ref());
            ui.add_space(8.0);
        }

        // 2. Top Toolbar (Netlist info, Sync, Auto-Arrange, Zoom, Export/Import draw.io, Inspector)
        Self::show_toolbar(app, ui, pal);

        if let Some((is_err, msg)) = app.block_diagram.status_banner.clone() {
            ui.add_space(4.0);
            Frame::NONE
                .fill(if is_err {
                    pal.hv_danger.gamma_multiply(0.18)
                } else {
                    pal.good.gamma_multiply(0.16)
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if is_err { pal.hv_danger } else { pal.good },
                ))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&msg).size(12.5).color(if is_err {
                            pal.bad
                        } else {
                            pal.text_primary
                        }));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                app.block_diagram.status_banner = None;
                            }
                        });
                    });
                });
        }

        if app.block_diagram.show_path_bar {
            ui.add_space(4.0);
            Self::show_drawio_path_bar(app, ui, pal);
        }

        ui.add_space(6.0);

        // 3. Main Split: Interactive Point-to-Point Canvas + Optional Right-Hand Inspector
        let avail = ui.available_size();
        let inspector_w = if app.block_diagram.show_inspector && avail.x > 760.0 {
            330.0
        } else {
            0.0
        };
        let canvas_w =
            (avail.x - inspector_w - if inspector_w > 0.0 { 10.0 } else { 0.0 }).max(300.0);
        let canvas_h = avail.y.max(360.0);

        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(canvas_w, canvas_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    Self::show_canvas(app, ui, pal, active_diff.as_ref());
                },
            );

            if inspector_w > 0.0 {
                ui.add_space(6.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(inspector_w, canvas_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        Self::show_inspector(app, ui, pal);
                    },
                );
            }
        });
    }

    fn show_pinned_gate_action_bar(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        gate_id: u64,
        gate: OperatorGate,
        diff: Option<&NetlistDiff>,
    ) {
        let gate_ctx = app.pending_gate_context;
        let is_datron = gate_ctx.calibrator == GateCalibrator::Datron;

        let (eff_group, eff_title, eff_instructions, is_protocol_step, is_selectable) = match gate {
            OperatorGate::WiringChange {
                group,
                title,
                instructions,
            } => {
                let selectable = !is_datron && group.is_selectable_dmm_harness_group();
                let eff = if selectable {
                    group.for_harness_mode(app.config.cable_harness)
                } else {
                    group
                };
                let (t, i) = if eff == group {
                    (title, instructions)
                } else {
                    describe_wiring_group(eff)
                };
                (eff, t, i, false, selectable)
            }
            OperatorGate::ProtocolStepGate {
                point_label,
                message,
                wiring_group: Some(group),
            } => {
                let selectable = !is_datron && group.is_selectable_dmm_harness_group();
                let eff = if selectable {
                    group.for_harness_mode(app.config.cable_harness)
                } else {
                    group
                };
                (
                    eff,
                    format!("Protocol Gate — {point_label}"),
                    message,
                    true,
                    selectable,
                )
            }
            _ => return,
        };

        let help_anchor = help_anchor_for_wiring_group(eff_group);
        let standby_color = match (gate_ctx.calibrator, gate_ctx.standby_confirmed) {
            (GateCalibrator::NotUsed, _) => pal.accent,
            (_, true) => pal.good,
            (_, false) => pal.hv_danger,
        };

        Frame::NONE
            .fill(pal.card_bg)
            .stroke(Stroke::new(2.0_f32, pal.accent))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if gate_ctx.simulated {
                        draw_pill(ui, "SIMULATION", Color32::WHITE, pal.hv_danger);
                    }
                    draw_pill(ui, gate_ctx.standby_label(), Color32::WHITE, standby_color);
                    draw_pill(
                        ui,
                        if is_protocol_step {
                            "PROTOCOL CONNECTION GATE"
                        } else {
                            "CONNECTION GATE REQUIRED"
                        },
                        Color32::WHITE,
                        pal.accent,
                    );
                    if let Some(d) = diff {
                        if !d.edges_to_disconnect.is_empty() {
                            draw_pill(
                                ui,
                                &format!("DISCONNECT {}", d.edges_to_disconnect.len()),
                                Color32::WHITE,
                                pal.hv_danger,
                            );
                        }
                        if !d.edges_to_connect.is_empty() {
                            draw_pill(
                                ui,
                                &format!("CONNECT {}", d.edges_to_connect.len()),
                                Color32::WHITE,
                                pal.good,
                            );
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(
                                RichText::new("Wiring & Procedure Help ↗")
                                    .size(12.0)
                                    .strong()
                                    .color(pal.accent_fg()),
                            )
                            .clicked()
                        {
                            let ctx = ui.ctx().clone();
                            app.open_wiring_help_guide(&ctx, help_anchor);
                        }
                    });
                });

                ui.add_space(4.0);
                ui.label(
                    RichText::new(&eff_title)
                        .strong()
                        .size(16.0)
                        .color(pal.text_primary),
                );
                if !eff_instructions.trim().is_empty() {
                    ui.add_space(2.0);
                    for line in eff_instructions.lines().take(5) {
                        ui.label(RichText::new(line).size(12.8).color(pal.text_secondary));
                    }
                }

                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if is_selectable {
                        ui.label(RichText::new("Harness:").size(12.5).strong());
                        let prev_harness = app.config.cable_harness;
                        egui::ComboBox::from_id_salt("block_diagram_gate_harness")
                            .selected_text(match app.config.cable_harness {
                                CableHarnessMode::IndividualLeads => "Individual Leads",
                                CableHarnessMode::ShieldedServiceManual => {
                                    "Shielded Service (Manual)"
                                }
                                CableHarnessMode::Pentahose5Wire => "5-Wire Pentahose",
                                CableHarnessMode::Hexahose6WireGuard => "6-Wire Hexahose (Guarded)",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut app.config.cable_harness,
                                    CableHarnessMode::IndividualLeads,
                                    "Individual Leads",
                                );
                                ui.selectable_value(
                                    &mut app.config.cable_harness,
                                    CableHarnessMode::ShieldedServiceManual,
                                    "Shielded Service (Manual)",
                                );
                                ui.selectable_value(
                                    &mut app.config.cable_harness,
                                    CableHarnessMode::Pentahose5Wire,
                                    "5-Wire Pentahose",
                                );
                                ui.selectable_value(
                                    &mut app.config.cable_harness,
                                    CableHarnessMode::Hexahose6WireGuard,
                                    "6-Wire Hexahose (Guarded)",
                                );
                            });
                        if app.config.cable_harness != prev_harness {
                            app.apply_block_diagram_connection_gate(eff_group);
                        }
                        ui.add_space(8.0);
                    }

                    let ok_btn = egui::Button::new(
                        RichText::new("Confirmed — PROCEED")
                            .size(14.0)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.good)
                    .min_size(egui::vec2(220.0, 34.0));
                    if ui.add(ok_btn).clicked() {
                        app.block_diagram.mark_active_netlist_confirmed();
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

                    if is_protocol_step {
                        let skip_btn =
                            egui::Button::new(RichText::new("Skip Step").size(13.5).strong())
                                .min_size(egui::vec2(110.0, 34.0));
                        if ui.add(skip_btn).clicked() {
                            let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                                gate_id,
                                decision: GateDecision::SkipStep,
                            });
                            app.pending_gate = None;
                        }
                    }

                    let abort_btn = egui::Button::new(
                        RichText::new("ABORT (STBY)")
                            .size(13.5)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.hv_danger)
                    .min_size(egui::vec2(140.0, 34.0));
                    if ui.add(abort_btn).clicked() {
                        let _ = app.channels.cmd_tx.send(EngineCommand::ResolveGate {
                            gate_id,
                            decision: GateDecision::AbortToStandby,
                        });
                        app.pending_gate = None;
                    }
                });
            });
    }

    fn show_toolbar(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let active_units = app
            .block_diagram
            .bench_setup
            .active_instances()
            .into_iter()
            .filter(|i| {
                app.block_diagram
                    .inventory
                    .get(&i.footprint_id)
                    .map_or(true, |f| f.family != InstrumentFamily::Interconnect)
            })
            .count();
        let wire_count = app.block_diagram.active_netlist.edges.len();

        Frame::NONE
            .fill(pal.card_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Block Diagram")
                            .strong()
                            .size(15.5)
                            .color(pal.text_primary),
                    );
                    let subtitle = if app.block_diagram.active_netlist.name.is_empty() {
                        format!("{active_units} instrument(s) • {wire_count} wire(s)")
                    } else {
                        format!(
                            "{}  •  {active_units} instrument(s) • {wire_count} wire(s)",
                            app.block_diagram.active_netlist.name
                        )
                    };
                    ui.label(RichText::new(subtitle).size(12.5).color(pal.text_secondary));

                    ui.separator();

                    if ui
                        .button("Sync from Bench")
                        .on_hover_text("Rebuild instrument blocks and default leads from current Bench Connection setup")
                        .clicked()
                    {
                        app.sync_block_diagram(true);
                        app.block_diagram.status_banner = Some((
                            false,
                            "Block Diagram synced from active Bench Connection setup.".to_string(),
                        ));
                    }

                    if ui
                        .button("Auto-Arrange")
                        .on_hover_text("Reset instrument block coordinates to default column layout")
                        .clicked()
                    {
                        app.block_diagram.auto_arrange();
                    }

                    if ui.small_button("−").clicked() {
                        app.block_diagram.zoom = (app.block_diagram.zoom - 0.1).clamp(0.6, 1.8);
                    }
                    ui.label(
                        RichText::new(format!("{:.0}%", app.block_diagram.zoom * 100.0))
                            .monospace()
                            .size(12.0),
                    );
                    if ui.small_button("+").clicked() {
                        app.block_diagram.zoom = (app.block_diagram.zoom + 0.1).clamp(0.6, 1.8);
                    }

                    ui.separator();

                    if ui
                        .button(
                            RichText::new("Export .drawio")
                                .strong()
                                .color(pal.accent_fg()),
                        )
                        .on_hover_text(
                            "Export this Block Diagram to uncompressed draw.io XML (.drawio) with Pandora metadata preserved",
                        )
                        .clicked()
                    {
                        let init_dir = PathBuf::from(app.output_dir_text.trim());
                        let dir_opt = init_dir.exists().then_some(init_dir.as_path());
                        match pick_save_drawio_xml(dir_opt, "pandora_block_diagram.drawio") {
                            DialogOutcome::Selected(path) => {
                                let xml = app.block_diagram.export_drawio_string();
                                match std::fs::write(&path, xml) {
                                    Ok(()) => {
                                        app.block_diagram.drawio_path_text =
                                            path.display().to_string();
                                        app.block_diagram.status_banner = Some((
                                            false,
                                            format!("Exported draw.io XML to {}", path.display()),
                                        ));
                                    }
                                    Err(e) => {
                                        app.block_diagram.status_banner = Some((
                                            true,
                                            format!("Failed to write .drawio file: {e}"),
                                        ));
                                    }
                                }
                            }
                            DialogOutcome::Cancelled => {}
                            DialogOutcome::FallbackModalNeeded => {
                                app.block_diagram.show_path_bar = true;
                            }
                        }
                    }

                    if ui
                        .button("Import .drawio")
                        .on_hover_text(
                            "Import an uncompressed draw.io XML (.drawio) diagram back into Pandora",
                        )
                        .clicked()
                    {
                        let init_dir = PathBuf::from(app.output_dir_text.trim());
                        let dir_opt = init_dir.exists().then_some(init_dir.as_path());
                        match pick_open_drawio_xml(dir_opt) {
                            DialogOutcome::Selected(path) => match std::fs::read_to_string(&path) {
                                Ok(xml) => match app.block_diagram.import_drawio_str(&xml) {
                                    Ok(warnings) => {
                                        app.block_diagram.drawio_path_text =
                                            path.display().to_string();
                                        let warn_note = if warnings.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" ({} warning(s))", warnings.len())
                                        };
                                        app.block_diagram.status_banner = Some((
                                            false,
                                            format!(
                                                "Imported {} node(s), {} wire(s) from {}{warn_note}",
                                                app.block_diagram.active_netlist.nodes.len(),
                                                app.block_diagram.active_netlist.edges.len(),
                                                path.display()
                                            ),
                                        ));
                                    }
                                    Err(e) => {
                                        app.block_diagram.status_banner = Some((
                                            true,
                                            format!("draw.io XML import error: {e}"),
                                        ));
                                    }
                                },
                                Err(e) => {
                                    app.block_diagram.status_banner = Some((
                                        true,
                                        format!("Failed to read .drawio file: {e}"),
                                    ));
                                }
                            },
                            DialogOutcome::Cancelled => {}
                            DialogOutcome::FallbackModalNeeded => {
                                app.block_diagram.show_path_bar = true;
                            }
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let lbl = if app.block_diagram.show_inspector {
                            "Hide Inspector ▶"
                        } else {
                            "◀ Inspector"
                        };
                        if ui.button(lbl).clicked() {
                            app.block_diagram.show_inspector = !app.block_diagram.show_inspector;
                        }
                    });
                });
            });
    }

    fn show_drawio_path_bar(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        Frame::NONE
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("draw.io path:").size(12.0));
                    ui.add(
                        egui::TextEdit::singleline(&mut app.block_diagram.drawio_path_text)
                            .desired_width(340.0),
                    );
                    if ui.button("Save XML").clicked() {
                        let p = PathBuf::from(app.block_diagram.drawio_path_text.trim());
                        let xml = app.block_diagram.export_drawio_string();
                        match std::fs::write(&p, xml) {
                            Ok(()) => {
                                app.block_diagram.status_banner = Some((
                                    false,
                                    format!("Exported draw.io XML to {}", p.display()),
                                ));
                            }
                            Err(e) => {
                                app.block_diagram.status_banner =
                                    Some((true, format!("Failed to write .drawio: {e}")));
                            }
                        }
                    }
                    if ui.button("Load XML").clicked() {
                        let p = PathBuf::from(app.block_diagram.drawio_path_text.trim());
                        match std::fs::read_to_string(&p) {
                            Ok(xml) => match app.block_diagram.import_drawio_str(&xml) {
                                Ok(warnings) => {
                                    app.block_diagram.status_banner = Some((
                                        false,
                                        format!(
                                            "Imported draw.io XML ({} warning(s))",
                                            warnings.len()
                                        ),
                                    ));
                                }
                                Err(e) => {
                                    app.block_diagram.status_banner =
                                        Some((true, format!("Import failed: {e}")));
                                }
                            },
                            Err(e) => {
                                app.block_diagram.status_banner =
                                    Some((true, format!("Failed to read .drawio: {e}")));
                            }
                        }
                    }
                    if ui.small_button("Close").clicked() {
                        app.block_diagram.show_path_bar = false;
                    }
                });
            });
    }

    fn show_canvas(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        active_diff: Option<&NetlistDiff>,
    ) {
        let canvas_bg = if pal.is_dark {
            Color32::from_rgb(13, 19, 32)
        } else {
            Color32::from_rgb(248, 250, 252)
        };
        let grid_col = if pal.is_dark {
            Color32::from_rgb(26, 36, 56)
        } else {
            Color32::from_rgb(226, 232, 240)
        };

        Frame::NONE
            .fill(canvas_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(8))
            .show(ui, |ui| {
                let avail = ui.available_size();
                let (rect, response) =
                    ui.allocate_exact_size(avail.max(Vec2::new(320.0, 320.0)), Sense::click_and_drag());
                let painter = ui.painter_at(rect);
                let zoom = app.block_diagram.zoom;
                let origin = rect.min;

                // Subtle 24px engineering grid
                let step = (24.0 * zoom).max(12.0);
                let mut gx = rect.left();
                while gx <= rect.right() {
                    painter.line_segment(
                        [Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())],
                        Stroke::new(0.7_f32, grid_col),
                    );
                    gx += step;
                }
                let mut gy = rect.top();
                while gy <= rect.bottom() {
                    painter.line_segment(
                        [Pos2::new(rect.left(), gy), Pos2::new(rect.right(), gy)],
                        Stroke::new(0.7_f32, grid_col),
                    );
                    gy += step;
                }

                // Ensure every active non-interconnect instrument has a layout entry.
                let active_non_ic: Vec<InstrumentInstance> = app
                    .block_diagram
                    .bench_setup
                    .active_instances()
                    .into_iter()
                    .filter(|i| {
                        app.block_diagram
                            .inventory
                            .get(&i.footprint_id)
                            .map_or(true, |f| f.family != InstrumentFamily::Interconnect)
                    })
                    .cloned()
                    .collect();

                for (idx, inst) in active_non_ic.iter().enumerate() {
                    if !app
                        .block_diagram
                        .active_netlist
                        .nodes
                        .iter()
                        .any(|n| n.footprint_id == inst.footprint_id)
                    {
                        app.block_diagram
                            .active_netlist
                            .nodes
                            .push(NetlistNodeLayout {
                                footprint_id: inst.footprint_id.clone(),
                                x: 80.0 + ((idx % 3) as f64) * 300.0,
                                y: 80.0 + ((idx / 3) as f64) * 165.0,
                                width: 240.0,
                                height: 112.0,
                            });
                    }
                }

                // Handle pointer drag on instrument blocks.
                if response.drag_started() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        app.block_diagram.dragging_footprint = None;
                        for node in app.block_diagram.active_netlist.nodes.iter().rev() {
                            let r = Rect::from_min_size(
                                origin + Vec2::new(node.x as f32 * zoom, node.y as f32 * zoom),
                                Vec2::new(node.width as f32 * zoom, node.height as f32 * zoom),
                            );
                            if r.contains(pos) {
                                app.block_diagram.dragging_footprint =
                                    Some(node.footprint_id.clone());
                                app.block_diagram.selected_footprint =
                                    Some(node.footprint_id.clone());
                                app.block_diagram.selected_edge_id = None;
                                break;
                            }
                        }
                    }
                }
                if response.dragged() {
                    if let Some(ref drag_fp) = app.block_diagram.dragging_footprint {
                        let delta = response.drag_delta() / zoom;
                        if let Some(node) = app
                            .block_diagram
                            .active_netlist
                            .nodes
                            .iter_mut()
                            .find(|n| &n.footprint_id == drag_fp)
                        {
                            node.x = (node.x + delta.x as f64).max(12.0);
                            node.y = (node.y + delta.y as f64).max(12.0);
                            app.block_diagram.user_customized = true;
                        }
                    }
                }
                if response.drag_stopped() {
                    app.block_diagram.dragging_footprint = None;
                }
                if response.clicked() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        let mut hit = None;
                        for node in app.block_diagram.active_netlist.nodes.iter().rev() {
                            let r = Rect::from_min_size(
                                origin + Vec2::new(node.x as f32 * zoom, node.y as f32 * zoom),
                                Vec2::new(node.width as f32 * zoom, node.height as f32 * zoom),
                            );
                            if r.contains(pos) {
                                hit = Some(node.footprint_id.clone());
                                break;
                            }
                        }
                        if hit.is_some() {
                            app.block_diagram.selected_footprint = hit;
                            app.block_diagram.selected_edge_id = None;
                        }
                    }
                }

                // Compute screen-space terminal anchor positions for every block.
                let mut block_rects: BTreeMap<FootprintId, Rect> = BTreeMap::new();
                let mut terminal_pos: BTreeMap<(FootprintId, String), Pos2> = BTreeMap::new();

                for inst in &active_non_ic {
                    let Some(node) = app
                        .block_diagram
                        .active_netlist
                        .nodes
                        .iter()
                        .find(|n| n.footprint_id == inst.footprint_id)
                    else {
                        continue;
                    };
                    let fp = app.block_diagram.inventory.get(&inst.footprint_id);
                    let terms = terminals_for_footprint(
                        &app.block_diagram.active_netlist,
                        &inst.footprint_id,
                        fp.map(|f| f.family),
                    );
                    let min_h = (56.0 + (terms.len().max(2) as f64) * 20.0).max(node.height);
                    let r = Rect::from_min_size(
                        origin + Vec2::new(node.x as f32 * zoom, node.y as f32 * zoom),
                        Vec2::new(node.width as f32 * zoom, min_h as f32 * zoom),
                    );
                    block_rects.insert(inst.footprint_id.clone(), r);

                    // DUTs put terminals on the right edge; Measurement References on the left edge.
                    let on_right = matches!(inst.instrument_type, InstrumentType::Dut);
                    let pin_x = if on_right { r.right() } else { r.left() };
                    let top_pad = 44.0 * zoom;
                    let spacing = ((r.height() - top_pad - 12.0 * zoom)
                        / (terms.len().max(1) as f32))
                        .clamp(14.0 * zoom, 24.0 * zoom);
                    for (t_idx, term) in terms.iter().enumerate() {
                        let py = r.top() + top_pad + (t_idx as f32 + 0.5) * spacing;
                        terminal_pos
                            .insert((inst.footprint_id.clone(), term.clone()), Pos2::new(pin_x, py));
                    }
                }

                // Draw ghost dashed wires for edges to disconnect during a connection gate.
                if let Some(diff) = active_diff {
                    for (idx, edge) in diff.edges_to_disconnect.iter().enumerate() {
                        if let (Some(&p1), Some(&p2)) = (
                            terminal_pos
                                .get(&(edge.from.footprint_id.clone(), edge.from.terminal.clone()))
                                .or_else(|| {
                                    block_rects
                                        .get(&edge.from.footprint_id)
                                        .map(|r| &r.max)
                                }),
                            terminal_pos
                                .get(&(edge.to.footprint_id.clone(), edge.to.terminal.clone()))
                                .or_else(|| {
                                    block_rects.get(&edge.to.footprint_id).map(|r| &r.min)
                                }),
                        ) {
                            let mid_x = (p1.x + p2.x) * 0.5 + ((idx as f32) - 1.5) * 14.0 * zoom;
                            draw_routed_wire(&painter, p1, p2, mid_x, pal.hv_danger, 2.2, true);
                            let mid = Pos2::new(mid_x, (p1.y + p2.y) * 0.5);
                            painter.text(
                                mid,
                                Align2::CENTER_CENTER,
                                "✕ DISCONNECT",
                                FontId::monospace(10.0 * zoom),
                                pal.hv_danger,
                            );
                        }
                    }
                }

                // Draw active point-to-point netlist wires.
                let connect_ids: Vec<&str> = active_diff
                    .map(|d| d.edges_to_connect.iter().map(|e| e.id.as_str()).collect())
                    .unwrap_or_default();

                for (idx, edge) in app.block_diagram.active_netlist.edges.iter().enumerate() {
                    let Some(&p1) =
                        terminal_pos.get(&(edge.from.footprint_id.clone(), edge.from.terminal.clone()))
                    else {
                        continue;
                    };
                    let Some(&p2) =
                        terminal_pos.get(&(edge.to.footprint_id.clone(), edge.to.terminal.clone()))
                    else {
                        continue;
                    };
                    let is_selected = app
                        .block_diagram
                        .selected_edge_id
                        .as_deref()
                        == Some(edge.id.as_str());
                    let is_new_connect = connect_ids.contains(&edge.id.as_str());
                    let base_col = parse_hex_color(edge.signal_role.stroke_color());
                    let stroke_w = if is_selected {
                        4.2
                    } else if is_new_connect {
                        3.5
                    } else {
                        2.5
                    };

                    // Self-loop (e.g. 4-terminal low-thermal zero short on a single instrument)
                    let mid_x = if edge.from.footprint_id == edge.to.footprint_id {
                        p1.x - 36.0 * zoom
                    } else {
                        let spread = (idx as f32 - (app.block_diagram.active_netlist.edges.len() as f32 - 1.0) * 0.5)
                            * 16.0
                            * zoom;
                        (p1.x + p2.x) * 0.5 + spread
                    };

                    draw_routed_wire(&painter, p1, p2, mid_x, base_col, stroke_w, false);

                    let lbl = edge.label.clone().unwrap_or_else(|| {
                        if let Some(ref via) = edge.via_interconnect {
                            format!("{} ({via})", edge.signal_role.pps_code())
                        } else {
                            edge.signal_role.pps_code().to_string()
                        }
                    });
                    let tag = if is_new_connect {
                        format!("+ {lbl}")
                    } else {
                        lbl
                    };
                    let label_pos = Pos2::new(mid_x, (p1.y + p2.y) * 0.5 - 8.0 * zoom);
                    painter.text(
                        label_pos,
                        Align2::CENTER_CENTER,
                        tag,
                        FontId::monospace((10.5 * zoom).clamp(8.5, 14.0)),
                        if is_new_connect {
                            pal.good
                        } else {
                            pal.text_primary
                        },
                    );
                }

                // Draw instrument blocks and their terminal pins on top of wires.
                for inst in &active_non_ic {
                    let Some(&r) = block_rects.get(&inst.footprint_id) else {
                        continue;
                    };
                    let fp = app.block_diagram.inventory.get(&inst.footprint_id);
                    let (fill, stroke_col, badge_col) =
                        instrument_type_colors(inst.instrument_type, pal.is_dark);
                    let is_selected = app.block_diagram.selected_footprint.as_ref()
                        == Some(&inst.footprint_id);

                    painter.rect_filled(r, CornerRadius::same(8), fill);
                    painter.rect_stroke(
                        r,
                        CornerRadius::same(8),
                        Stroke::new(if is_selected { 2.8_f32 } else { 1.6_f32 }, stroke_col),
                        StrokeKind::Inside,
                    );

                    // Top role header bar
                    let hdr_rect = Rect::from_min_size(r.min, Vec2::new(r.width(), 24.0 * zoom));
                    painter.rect_filled(hdr_rect, CornerRadius::same(6), badge_col);
                    let role_txt = format!(
                        "{} • {}",
                        inst.instrument_type.label(),
                        fp.map(|f| f.family.label()).unwrap_or("Instrument")
                    );
                    painter.text(
                        Pos2::new(hdr_rect.left() + 8.0 * zoom, hdr_rect.center().y),
                        Align2::LEFT_CENTER,
                        role_txt,
                        FontId::proportional((11.0 * zoom).clamp(9.0, 14.0)),
                        Color32::WHITE,
                    );

                    // Instrument title & Footprint ID
                    let title = fp
                        .map(|f| {
                            if !f.display_tag.trim().is_empty() {
                                f.display_tag.clone()
                            } else {
                                format!("{} {}", f.manufacturer, f.model).trim().to_string()
                            }
                        })
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| inst.footprint_id.as_str().to_string());

                    painter.text(
                        Pos2::new(r.left() + 10.0 * zoom, r.top() + 34.0 * zoom),
                        Align2::LEFT_CENTER,
                        title,
                        FontId::proportional((13.0 * zoom).clamp(10.0, 16.0)),
                        pal.text_primary,
                    );

                    let meta_line = fp
                        .map(|f| {
                            if f.serial_number.trim().is_empty() {
                                f.footprint_id.as_str().to_string()
                            } else {
                                format!("{} • S/N {}", f.footprint_id, f.serial_number)
                            }
                        })
                        .unwrap_or_else(|| inst.footprint_id.as_str().to_string());
                    painter.text(
                        Pos2::new(r.left() + 10.0 * zoom, r.bottom() - 10.0 * zoom),
                        Align2::LEFT_CENTER,
                        meta_line,
                        FontId::monospace((9.5 * zoom).clamp(8.0, 12.0)),
                        pal.text_secondary,
                    );

                    // Terminal binding posts
                    let terms = terminals_for_footprint(
                        &app.block_diagram.active_netlist,
                        &inst.footprint_id,
                        fp.map(|f| f.family),
                    );
                    let on_right = matches!(inst.instrument_type, InstrumentType::Dut);
                    for term in &terms {
                        if let Some(&pin_pos) =
                            terminal_pos.get(&(inst.footprint_id.clone(), term.clone()))
                        {
                            let connected = app.block_diagram.active_netlist.edges.iter().any(|e| {
                                (e.from.footprint_id == inst.footprint_id
                                    && &e.from.terminal == term)
                                    || (e.to.footprint_id == inst.footprint_id
                                        && &e.to.terminal == term)
                            });
                            let pin_col = if connected {
                                stroke_col
                            } else {
                                Color32::from_rgb(100, 116, 139)
                            };
                            painter.circle_filled(pin_pos, 5.0 * zoom, pin_col);
                            painter.circle_stroke(
                                pin_pos,
                                5.0 * zoom,
                                Stroke::new(1.2_f32, Color32::from_rgb(15, 23, 42)),
                            );
                            let lbl_pos = if on_right {
                                Pos2::new(pin_pos.x - 9.0 * zoom, pin_pos.y)
                            } else {
                                Pos2::new(pin_pos.x + 9.0 * zoom, pin_pos.y)
                            };
                            painter.text(
                                lbl_pos,
                                if on_right {
                                    Align2::RIGHT_CENTER
                                } else {
                                    Align2::LEFT_CENTER
                                },
                                term,
                                FontId::monospace((10.0 * zoom).clamp(8.0, 13.0)),
                                if connected {
                                    pal.text_primary
                                } else {
                                    pal.text_secondary
                                },
                            );
                        }
                    }
                }

                // Helpful watermark for 1-instrument open-terminal standalone setups
                if active_non_ic.len() <= 1 && app.block_diagram.active_netlist.edges.is_empty() {
                    painter.text(
                        Pos2::new(rect.center().x, rect.bottom() - 24.0),
                        Align2::CENTER_CENTER,
                        "Standalone / Open-Terminals Configuration — drag blocks or add point-to-point wires in Inspector",
                        FontId::proportional(12.0),
                        pal.text_secondary,
                    );
                }
            });
    }

    fn show_inspector(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        Frame::NONE
            .fill(pal.card_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 10))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("block_diagram_inspector_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // A. Selected Instrument Details
                        ui.label(RichText::new("Instrument Inspector").strong().size(13.5));
                        ui.add_space(4.0);
                        if let Some(ref sel_fp) = app.block_diagram.selected_footprint {
                            if let Some(fp) = app.block_diagram.inventory.get(sel_fp) {
                                ui.label(
                                    RichText::new(format!("{} ({})", fp.display_tag, fp.footprint_id))
                                        .strong()
                                        .size(12.5),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Family: {}  •  Driver: {}",
                                        fp.family.label(),
                                        fp.driver_id
                                    ))
                                    .size(11.5)
                                    .color(pal.text_secondary),
                                );
                                if !fp.serial_number.trim().is_empty() {
                                    ui.label(
                                        RichText::new(format!("Serial: {}", fp.serial_number))
                                            .monospace()
                                            .size(11.5),
                                    );
                                }
                            }
                        } else {
                            ui.label(
                                RichText::new("Click any instrument block on the canvas to inspect or drag to reposition.")
                                    .size(11.5)
                                    .color(pal.text_secondary),
                            );
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // B. Point-to-Point Wires List
                        ui.label(
                            RichText::new(format!(
                                "Point-to-Point Netlist ({})",
                                app.block_diagram.active_netlist.edges.len()
                            ))
                            .strong()
                            .size(13.5),
                        );
                        ui.add_space(4.0);

                        let mut remove_idx: Option<usize> = None;
                        for (idx, edge) in app.block_diagram.active_netlist.edges.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let selected = app.block_diagram.selected_edge_id.as_deref()
                                    == Some(edge.id.as_str());
                                let txt = format!(
                                    "{}: {} -> {}",
                                    edge.id, edge.from.terminal, edge.to.terminal
                                );
                                if ui.selectable_label(selected, RichText::new(txt).monospace().size(11.5)).clicked() {
                                    app.block_diagram.selected_edge_id = Some(edge.id.clone());
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("✕").clicked() {
                                            remove_idx = Some(idx);
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(idx) = remove_idx {
                            app.block_diagram.active_netlist.edges.remove(idx);
                            app.block_diagram.user_customized = true;
                        }

                        // Quick Add Wire
                        ui.add_space(6.0);
                        egui::CollapsingHeader::new("Add Point-to-Point Wire")
                            .default_open(false)
                            .show(ui, |ui| {
                                let non_ic: Vec<String> = app
                                    .block_diagram
                                    .bench_setup
                                    .active_instances()
                                    .into_iter()
                                    .filter(|i| {
                                        app.block_diagram
                                            .inventory
                                            .get(&i.footprint_id)
                                            .map_or(true, |f| f.family != InstrumentFamily::Interconnect)
                                    })
                                    .map(|i| i.footprint_id.as_str().to_string())
                                    .collect();
                                egui::Grid::new("add_wire_grid").num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
                                    ui.label("From:");
                                    egui::ComboBox::from_id_salt("wire_from_fp")
                                        .selected_text(&app.block_diagram.new_wire_from_fp)
                                        .show_ui(ui, |ui| {
                                            for id in &non_ic {
                                                ui.selectable_value(
                                                    &mut app.block_diagram.new_wire_from_fp,
                                                    id.clone(),
                                                    id,
                                                );
                                            }
                                        });
                                    ui.end_row();

                                    ui.label("From Term:");
                                    ui.text_edit_singleline(&mut app.block_diagram.new_wire_from_term);
                                    ui.end_row();

                                    ui.label("To:");
                                    egui::ComboBox::from_id_salt("wire_to_fp")
                                        .selected_text(&app.block_diagram.new_wire_to_fp)
                                        .show_ui(ui, |ui| {
                                            for id in &non_ic {
                                                ui.selectable_value(
                                                    &mut app.block_diagram.new_wire_to_fp,
                                                    id.clone(),
                                                    id,
                                                );
                                            }
                                        });
                                    ui.end_row();

                                    ui.label("To Term:");
                                    ui.text_edit_singleline(&mut app.block_diagram.new_wire_to_term);
                                    ui.end_row();

                                    ui.label("Signal:");
                                    egui::ComboBox::from_id_salt("wire_signal_role")
                                        .selected_text(app.block_diagram.new_wire_role.pps_code())
                                        .show_ui(ui, |ui| {
                                            for role in [
                                                SignalRole::ForceHi,
                                                SignalRole::ForceLo,
                                                SignalRole::SenseHi,
                                                SignalRole::SenseLo,
                                                SignalRole::Guard,
                                                SignalRole::CurrentHi,
                                                SignalRole::CurrentLo,
                                                SignalRole::Coax,
                                                SignalRole::Short,
                                            ] {
                                                let code = role.pps_code().to_string();
                                                ui.selectable_value(
                                                    &mut app.block_diagram.new_wire_role,
                                                    role,
                                                    code,
                                                );
                                            }
                                        });
                                    ui.end_row();
                                });

                                if ui.button("+ Add Wire").clicked() {
                                    if let (Ok(from_fp), Ok(to_fp)) = (
                                        FootprintId::new(&app.block_diagram.new_wire_from_fp),
                                        FootprintId::new(&app.block_diagram.new_wire_to_fp),
                                    ) {
                                        if let (Ok(from), Ok(to)) = (
                                            TerminalRef::new(
                                                from_fp,
                                                &app.block_diagram.new_wire_from_term,
                                            ),
                                            TerminalRef::new(
                                                to_fp,
                                                &app.block_diagram.new_wire_to_term,
                                            ),
                                        ) {
                                            let next_n =
                                                app.block_diagram.active_netlist.edges.len() + 1;
                                            let via = FootprintId::new(&app.block_diagram.new_wire_via)
                                                .ok();
                                            app.block_diagram.active_netlist.edges.push(NetlistEdge {
                                                id: format!("W{next_n}"),
                                                from,
                                                to,
                                                via_interconnect: via,
                                                signal_role: app.block_diagram.new_wire_role.clone(),
                                                label: None,
                                            });
                                            app.block_diagram.user_customized = true;
                                        }
                                    }
                                }
                            });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // C. Interconnect Footprints (cables, harnesses, low-thermal leads)
                        let interconnects: Vec<InstrumentFootprint> = app
                            .block_diagram
                            .inventory
                            .footprints
                            .values()
                            .filter(|f| f.family == InstrumentFamily::Interconnect)
                            .cloned()
                            .collect();
                        ui.label(
                            RichText::new(format!(
                                "Interconnect Footprints ({})",
                                interconnects.len()
                            ))
                            .strong()
                            .size(13.5),
                        );
                        ui.add_space(4.0);
                        for ic in &interconnects {
                            ui.label(
                                RichText::new(format!("• {} — {}", ic.footprint_id, ic.display_tag))
                                    .size(11.8),
                            );
                            if let Some(ref meta) = ic.interconnect {
                                let len_s = meta
                                    .length_m
                                    .map(|l| format!("{l} m"))
                                    .unwrap_or_else(|| "—".to_string());
                                ui.label(
                                    RichText::new(format!(
                                        "   {} • {}",
                                        meta.wire_type, len_s
                                    ))
                                    .size(10.8)
                                    .color(pal.text_secondary),
                                );
                            }
                        }

                        ui.add_space(4.0);
                        egui::CollapsingHeader::new("Add Interconnect Footprint")
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.label("Footprint ID:");
                                ui.text_edit_singleline(&mut app.block_diagram.new_ic_id);
                                ui.label("Label / Tag:");
                                ui.text_edit_singleline(&mut app.block_diagram.new_ic_tag);
                                ui.label("Wire Type:");
                                ui.text_edit_singleline(&mut app.block_diagram.new_ic_wire_type);
                                ui.label("Length (m):");
                                ui.text_edit_singleline(&mut app.block_diagram.new_ic_length);
                                ui.label("Serial Number:");
                                ui.text_edit_singleline(&mut app.block_diagram.new_ic_serial);
                                ui.label("Notes:");
                                ui.text_edit_singleline(&mut app.block_diagram.new_ic_notes);
                                if ui.button("+ Save Interconnect").clicked() {
                                    if let Ok(fp_id) = FootprintId::new(&app.block_diagram.new_ic_id) {
                                        let len_m = app
                                            .block_diagram
                                            .new_ic_length
                                            .trim()
                                            .parse::<f64>()
                                            .ok();
                                        app.block_diagram.inventory.upsert(InstrumentFootprint {
                                            footprint_id: fp_id.clone(),
                                            display_tag: app.block_diagram.new_ic_tag.clone(),
                                            serial_number: app.block_diagram.new_ic_serial.clone(),
                                            manufacturer: "Bench".to_string(),
                                            model: "Interconnect".to_string(),
                                            family: InstrumentFamily::Interconnect,
                                            driver_id: "interconnect_generic".to_string(),
                                            user_notes: app.block_diagram.new_ic_notes.clone(),
                                            pdf_report_path: None,
                                            pdf_report_sha256: None,
                                            cal_report_id: None,
                                            interconnect: Some(InterconnectMetadata {
                                                wire_type: app.block_diagram.new_ic_wire_type.clone(),
                                                length_m: len_m,
                                                connector_type: String::new(),
                                                thermal_emf_uv: None,
                                                lead_resistance_ohm: None,
                                            }),
                                        });
                                        if !app
                                            .block_diagram
                                            .bench_setup
                                            .instances
                                            .iter()
                                            .any(|i| i.footprint_id == fp_id)
                                        {
                                            app.block_diagram.bench_setup.instances.push(
                                                InstrumentInstance {
                                                    footprint_id: fp_id,
                                                    instrument_type: InstrumentType::Auxiliary,
                                                    enabled: true,
                                                    selected_spec_interval: None,
                                                    pre_commands: None,
                                                    endpoint_override: None,
                                                },
                                            );
                                        }
                                        app.block_diagram.status_banner = Some((
                                            false,
                                            "Saved interconnect footprint.".to_string(),
                                        ));
                                    }
                                }
                            });
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppFlavor, WorkspaceTab};
    use pandora_core::{EngineChannels, EngineEvent, GateContext};

    #[test]
    fn block_diagram_datron_zero_bleed_and_drawio_round_trip() {
        let mut app =
            Cal5700App::new_for_flavor(AppFlavor::Calibration, EngineChannels::dummy().0, true);
        app.config.calibrator_family = CalibratorFamily::Datron4808;
        app.config.primary_dmm = PrimaryReferenceDmm::Datron1281;
        app.config.meter_3458a_enabled = true;
        app.meter_5790a_enabled = false;
        app.sync_block_diagram(true);

        let xml = app.block_diagram.export_drawio_string();
        assert!(xml.contains("FP_CAL_4808_A"));
        assert!(xml.contains("FP_DMM_1281_A"));
        assert!(
            !xml.contains("3458A") && !xml.contains("5720A"),
            "Datron 4808 + 1281 Block Diagram must have zero 3458A/5720A bleed"
        );

        let edited = xml.replace("x=\"500.0\"", "x=\"615.0\"");
        let warnings = app
            .block_diagram
            .import_drawio_str(&edited)
            .expect("re-import edited draw.io XML");
        assert!(warnings.is_empty());
        assert_eq!(app.block_diagram.active_netlist.edges.len(), 2);
        let dmm_node = app
            .block_diagram
            .active_netlist
            .nodes
            .iter()
            .find(|n| n.footprint_id.as_str() == "FP_DMM_1281_A")
            .expect("Datron 1281 node");
        assert_eq!(dmm_node.x, 615.0);
    }

    #[test]
    fn connection_gate_auto_switches_to_block_diagram_while_hv_gate_stays_modal() {
        let (channels, _cmd_rx, evt_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Calibration, channels, true);
        app.active_workspace = WorkspaceTab::Workflow;

        // 1. Send a WiringChange connection gate -> must switch to BlockDiagram with NO modal popup.
        evt_tx
            .send(EngineEvent::GatePending {
                gate_id: 42,
                gate: OperatorGate::WiringChange {
                    group: WiringGroup::DmmResistance4WLeads,
                    title: "Connect 4-Wire Kelvin Leads".into(),
                    instructions: "Connect HI/LO and SENSE HI/LO.".into(),
                },
                context: GateContext {
                    calibrator: GateCalibrator::Fluke57xx,
                    standby_confirmed: true,
                    simulated: true,
                },
            })
            .unwrap();

        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );

        assert_eq!(app.active_workspace, WorkspaceTab::BlockDiagram);
        assert_eq!(app.block_diagram.active_netlist.edges.len(), 4);
        assert!(
            !app.last_modal_rects.contains_key("safety_gate"),
            "WiringChange gate must NOT render as a floating modal popup"
        );

        // 2. Send a ConfirmHighVoltage critical safety gate -> MUST still render modal safety dialog!
        evt_tx
            .send(EngineEvent::GatePending {
                gate_id: 43,
                gate: OperatorGate::ConfirmHighVoltage {
                    max_voltage_v: 1000.0,
                    function: "DCV".into(),
                },
                context: GateContext {
                    calibrator: GateCalibrator::Fluke57xx,
                    standby_confirmed: true,
                    simulated: true,
                },
            })
            .unwrap();

        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );
        assert!(
            app.last_modal_rects.contains_key("safety_gate"),
            "ConfirmHighVoltage safety interlock must remain a modal dialog"
        );
    }
}
