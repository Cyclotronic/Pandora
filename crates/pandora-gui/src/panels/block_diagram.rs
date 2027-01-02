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
    classify_pin_side, compute_orthogonal_wire_waypoints, default_layout_for_bench,
    describe_wiring_group, export_drawio_xml, export_drawio_xml_with_registry, format_hex_rgb,
    help_anchor_for_wiring_group, import_drawio_xml, parse_hex_rgb,
    predefined_terminals_for_footprint, synthesize_netlist_for_wiring_group, CableHarnessMode,
    CalibratorFamily, ConnectionNetlist, EngineCommand, GateCalibrator, GateDecision, NetlistDiff,
    NetlistEdge, NetlistNodeLayout, OperatorGate, PinSide, PrimaryReferenceDmm, SignalRole,
    TerminalRef, WiringGroup,
};
use pandora_instruments::{
    BenchSetup, DriverRegistry, FootprintId, FootprintInventory, InstrumentDriver,
    InstrumentDriverMeta, InstrumentFamily, InstrumentFootprint, InstrumentInstance,
    InstrumentType, InterconnectMetadata,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Operator overrides on an instrument footprint preserved across automatic bench resyncs.
#[derive(Debug, Clone, Default)]
pub struct FootprintUserOverride {
    pub display_tag: Option<String>,
    pub serial_number: Option<String>,
    pub enabled: Option<bool>,
    pub instrument_type: Option<InstrumentType>,
}

/// Target hit by a right-click on the Block Diagram canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockDiagramContextTarget {
    Canvas,
    Instrument(FootprintId),
    Wire(String),
}

/// Small inline popup modal triggered from an instrument right-click menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FootprintEditModal {
    Rename {
        footprint_id: FootprintId,
        buffer: String,
    },
    Serial {
        footprint_id: FootprintId,
        buffer: String,
    },
}

/// Test functions enabled by the active wired netlist and enabled bench instruments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetlistEnabledTests {
    pub dcv: bool,
    pub acv: bool,
    pub dci: bool,
    pub aci: bool,
    pub ohm_4w: bool,
    pub ohm_2w: bool,
    pub ohm_dcc: bool,
    pub wbv: bool,
}

impl NetlistEnabledTests {
    pub fn active_badges(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.dcv {
            out.push("DCV");
        }
        if self.acv {
            out.push("ACV");
        }
        if self.dci {
            out.push("DCI");
        }
        if self.aci {
            out.push("ACI");
        }
        if self.ohm_4w {
            out.push("OHM 4W");
        }
        if self.ohm_2w {
            out.push("OHM 2W");
        }
        if self.ohm_dcc {
            out.push("OHM-DCC");
        }
        if self.wbv {
            out.push("WBV");
        }
        out
    }
}

/// Infers the most appropriate `SignalRole` when wiring two terminal pins manually with the mouse.
pub fn infer_signal_role(from_term: &str, to_term: &str) -> SignalRole {
    let f = from_term.to_ascii_uppercase();
    let t = to_term.to_ascii_uppercase();
    let any = |k: &str| f.contains(k) || t.contains(k);
    if any("IEEE-488") || any("GPIB") || any("LAN") || any("RS232") || any("USB") || any("HOST") {
        SignalRole::InterfaceBus
    } else if any("EARTH") || any("GND") {
        SignalRole::Ground
    } else if any("WB")
        || any("RF")
        || any("COAX")
        || any("N_TYPE")
        || any("CENTER")
        || any("SHIELD")
    {
        SignalRole::Coax
    } else if any("GUARD") || any("GRD") {
        SignalRole::Guard
    } else if any("SENSE_HI") || any("S_HI") || (any("SENSE") && any("HI")) {
        SignalRole::SenseHi
    } else if any("SENSE_LO") || any("S_LO") || (any("SENSE") && any("LO")) {
        SignalRole::SenseLo
    } else if any("CURRENT") || any("I_HI") || any("I_IN") || any("AMPS") || any("SHUNT") {
        if any("LO") {
            SignalRole::CurrentLo
        } else {
            SignalRole::CurrentHi
        }
    } else if any("I_LO") {
        SignalRole::CurrentLo
    } else if any("LO") || any("COM") {
        SignalRole::ForceLo
    } else {
        SignalRole::ForceHi
    }
}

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
    /// When true, automatic wiring regeneration on Bench Connection / Test Point changes is paused
    /// (block positions and port rotations are always preserved regardless).
    pub lock_custom_wiring: bool,
    /// Fingerprint of the bench config last synced so config changes in Bench Connection auto-sync.
    last_bench_signature: String,
    /// Selected instrument footprint in the right-hand Inspector.
    pub selected_footprint: Option<FootprintId>,
    /// Multi-selected instrument footprints (populated via right-click drag selection box).
    pub selected_footprints: Vec<FootprintId>,
    /// Active right-click drag marquee selection origin in screen coordinates.
    marquee_select_origin: Option<Pos2>,
    /// Selected wire edge ID in the right-hand Inspector.
    pub selected_edge_id: Option<String>,
    /// Footprint currently being dragged on the canvas.
    dragging_footprint: Option<FootprintId>,
    /// Active wire pivot being dragged `(edge_id, waypoint_index)`.
    dragging_wire_pivot: Option<(String, usize)>,
    /// Active wire text label being dragged (`edge_id`).
    dragging_wire_label: Option<String>,
    /// Screen-space pointer origin when a wire label drag started.
    dragging_wire_label_start_pos: Option<Pos2>,
    /// Initial unscaled canvas `[dx, dy]` label offset when a wire label drag started.
    dragging_wire_label_start_offset: [i32; 2],
    /// Active manual mouse-wiring origin `(footprint_id, terminal_name)` while dragging from a pin.
    pub wiring_from: Option<(FootprintId, String)>,
    /// Whether the draw.io-style left IAL Library pane is open.
    pub show_library: bool,
    /// Search filter text for the left IAL Library pane.
    pub library_filter: String,
    /// Most recent right-click target on the canvas.
    pub context_menu_target: Option<BlockDiagramContextTarget>,
    /// Active small edit popup (Rename / Assign Serial) opened from an instrument right-click menu.
    pub edit_modal: Option<FootprintEditModal>,
    /// Whether the small "Add Interconnect" popup opened from the diagram right-click menu is open.
    pub add_interconnect_popup: bool,
    /// User-edited footprint overrides preserved across automatic bench resyncs.
    pub user_overrides: BTreeMap<FootprintId, FootprintUserOverride>,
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
    /// Whether the in-app IAL Driver & Instrument Library Audit panel is open.
    pub show_ial_audit: bool,
}

impl Default for BlockDiagramState {
    fn default() -> Self {
        Self {
            bench_setup: BenchSetup::default(),
            inventory: FootprintInventory::default(),
            active_netlist: ConnectionNetlist::default(),
            confirmed_netlist: ConnectionNetlist::default(),
            user_customized: false,
            lock_custom_wiring: false,
            last_bench_signature: String::new(),
            selected_footprint: None,
            selected_footprints: Vec::new(),
            marquee_select_origin: None,
            selected_edge_id: None,
            dragging_footprint: None,
            dragging_wire_pivot: None,
            dragging_wire_label: None,
            dragging_wire_label_start_pos: None,
            dragging_wire_label_start_offset: [0, 0],
            wiring_from: None,
            show_library: true,
            library_filter: String::new(),
            context_menu_target: None,
            edit_modal: None,
            add_interconnect_popup: false,
            user_overrides: BTreeMap::new(),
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
            show_ial_audit: false,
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
        CalibratorFamily::Datron4200A => (
            "FP_CAL_4200A_A",
            "Datron / Wavetek",
            "4200A",
            "datron_4200a",
        ),
        CalibratorFamily::Fluke5440B => ("FP_CAL_5440B_A", "Fluke", "5440A/B", "fluke_5440b"),
        CalibratorFamily::Fluke5450A => ("FP_CAL_5450A_A", "Fluke", "5450A", "fluke_5450a"),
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

/// Strips any internal `FP_` prefix when displaying a footprint identifier on Block Diagram blocks
/// and menus while keeping the serialized `FootprintId` key unchanged.
fn display_footprint_id(id: &str) -> &str {
    id.strip_prefix("FP_").unwrap_or(id)
}

/// Formats compact IAL parameter lines shown directly on Block Diagram instrument boxes
/// (e.g. Fixed Point Standard calibrated value / uncertainty / TC / cal date, Interconnect
/// wire properties, or user notes).
pub(crate) fn format_ial_block_param_lines(fp: &InstrumentFootprint) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(ref meta) = fp.fixed_point_standard {
        let unit_sym = match meta.function.trim().to_ascii_uppercase().as_str() {
            "DCV" | "ACV" => "V",
            "DCI" | "ACI" => "A",
            _ => "Ω",
        };
        let val = if meta.calibrated_value_si.is_finite() && meta.calibrated_value_si.abs() > 0.0 {
            meta.calibrated_value_si
        } else {
            meta.nominal_value_si
        };
        let val_str = pandora_instruments::units::format_trimmed_value(val, 7);
        lines.push(format!(
            "{} {val_str} {unit_sym} • ±{:.2} ppm (k=2)",
            meta.function.trim(),
            meta.uncertainty_ppm
        ));
        let mut detail_parts = Vec::new();
        if meta.tc_alpha_ppm_per_c.abs() > 0.0 || meta.tc_beta_ppm_per_c2.abs() > 0.0 {
            detail_parts.push(format!("α={:+.2} ppm/°C", meta.tc_alpha_ppm_per_c));
        }
        detail_parts.push(format!("Tref={:.1}°C", meta.ref_temp_c));
        if !meta.calibration_date.trim().is_empty() {
            detail_parts.push(format!("Cal {}", meta.calibration_date.trim()));
        }
        if let Some(p_w) = meta.max_power_w.filter(|p| *p > 0.0) {
            detail_parts.push(format!("Pmax={p_w:.2}W"));
        }
        if !detail_parts.is_empty() {
            lines.push(detail_parts.join(" • "));
        }
    } else if let Some(ref ic) = fp.interconnect {
        let mut parts = Vec::new();
        if !ic.wire_type.trim().is_empty() {
            parts.push(ic.wire_type.trim().to_string());
        }
        if let Some(len) = ic.length_m.filter(|v| *v > 0.0) {
            parts.push(format!("{len:.2} m"));
        }
        if let Some(r) = ic.lead_resistance_ohm.filter(|v| *v > 0.0) {
            parts.push(format!("{r:.3} Ω"));
        }
        if let Some(emf) = ic.thermal_emf_uv.filter(|v| *v > 0.0) {
            parts.push(format!("{emf:.2} µV"));
        }
        if !parts.is_empty() {
            lines.push(parts.join(" • "));
        }
    }
    if !fp.user_notes.trim().is_empty() && lines.len() < 2 {
        let note = fp.user_notes.trim();
        let clipped = if note.chars().count() > 34 {
            let s: String = note.chars().take(33).collect();
            format!("{s}…")
        } else {
            note.to_string()
        };
        lines.push(clipped);
    }
    lines
}

impl BlockDiagramState {
    fn bench_signature(
        config: &pandora_core::RunConfiguration,
        ac_transfer_enabled: bool,
        mil6010b_active: bool,
    ) -> String {
        let fixed_stds: Vec<&str> = config
            .custom_points
            .iter()
            .filter(|p| p.enabled)
            .filter_map(|p| p.source_footprint_id.as_deref())
            .collect();
        format!(
            "{:?}|{}|{:?}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            config.calibrator_family,
            config.has_reference_dmm(),
            config.primary_dmm,
            ac_transfer_enabled,
            mil6010b_active,
            config.cable_harness,
            config.calibrator_endpoint,
            config.meter_endpoint,
            config.meter_5790a_endpoint,
            config.mil6010b_endpoint,
            config.operation_mode,
            config.disciplined_dut_dmm,
            config.disciplined_dut_endpoint,
            config.enabled_functions,
            fixed_stds,
        )
    }

    /// Rebuilds the active zero-bleed `BenchSetup` and `FootprintInventory` from the currently
    /// enabled instruments in `config` (preserving user-added interconnect & fixed-standard footprints
    /// as well as custom block positions and port rotations).
    pub fn sync_from_config(
        &mut self,
        config: &pandora_core::RunConfiguration,
        calibrator_serial: Option<&str>,
        ac_transfer_enabled: bool,
        meter_5790a_serial: Option<&str>,
        mil6010b_active: bool,
        force: bool,
    ) {
        let sig = Self::bench_signature(config, ac_transfer_enabled, mil6010b_active);
        if !force && self.last_bench_signature == sig && !self.bench_setup.instances.is_empty() {
            return;
        }
        self.last_bench_signature = sig;

        // Preserve any user-created interconnect & fixed-point standard footprints across resyncs.
        let preserved_interconnects: Vec<InstrumentFootprint> = self
            .inventory
            .footprints
            .values()
            .filter(|f| f.family == InstrumentFamily::Interconnect)
            .cloned()
            .collect();
        let preserved_fixed_stds: Vec<InstrumentFootprint> = self
            .inventory
            .footprints
            .values()
            .filter(|f| f.family == InstrumentFamily::FixedPointStandard)
            .cloned()
            .collect();
        // Always preserve existing block positions & port rotations across automatic resyncs.
        let prev_nodes: std::collections::BTreeMap<FootprintId, NetlistNodeLayout> = self
            .active_netlist
            .nodes
            .iter()
            .map(|n| (n.footprint_id.clone(), n.clone()))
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
                fixed_point_standard: None,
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
        if config.has_reference_dmm() {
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
                    fixed_point_standard: None,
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
        if ac_transfer_enabled {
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
                    fixed_point_standard: None,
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
                    fixed_point_standard: None,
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

        // 5. Interconnect footprints (default PTFE Combined 5W lead set + preserved user interconnects)
        if preserved_interconnects.is_empty() {
            if let Ok(lead_fp) = FootprintId::new("FP_LEAD_SET_1") {
                inv.upsert(InstrumentFootprint {
                    footprint_id: lead_fp.clone(),
                    display_tag: "PTFE Combined 5W".to_string(),
                    serial_number: String::new(),
                    manufacturer: "Interconnect".to_string(),
                    model: "PTFE Combined 5W (HI/LO/SENSE_HI/SENSE_LO/AUX_I-GUARD)".to_string(),
                    family: InstrumentFamily::Interconnect,
                    driver_id: "interconnect_ptfe_kelvin_4w".to_string(),
                    user_notes:
                        "Default 5-wire PTFE interconnect: HI, LO, SENSE_HI, SENSE_LO, AUX_I/GUARD"
                            .to_string(),
                    pdf_report_path: None,
                    pdf_report_sha256: None,
                    cal_report_id: None,
                    interconnect: Some(InterconnectMetadata {
                        wire_type: "PTFE Combined 5W (HI, LO, SENSE_HI, SENSE_LO, AUX_I/GUARD)"
                            .to_string(),
                        length_m: Some(1.0),
                        connector_type: "Low-Thermal Spade / Banana + Guard".to_string(),
                        thermal_emf_uv: Some(0.5),
                        lead_resistance_ohm: Some(0.05),
                    }),
                    fixed_point_standard: None,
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

        for fs in preserved_fixed_stds {
            let id = fs.footprint_id.clone();
            inv.upsert(fs);
            instances.push(InstrumentInstance {
                footprint_id: id,
                instrument_type: InstrumentType::Standard,
                enabled: true,
                selected_spec_interval: None,
                pre_commands: None,
                endpoint_override: None,
            });
        }

        // 6. Communications Transport Backend Interface blocks (deduplicated by backend key so
        // multiple instruments sharing one VXI-11 / Prologix / VISA bus form a single IEEE-488 tree).
        let endpoint_interface_meta =
            |ep: &pandora_transport::EndpointConfig| -> (String, &'static str, String, String) {
                match ep {
                    pandora_transport::EndpointConfig::Vxi11Lan { host, pad, .. } => (
                        format!("VXI11_{}", host.replace(['.', ':'], "_")),
                        "interface_vxi11",
                        format!("VXI-11 Gateway ({host})"),
                        format!("GPIB PAD {pad}"),
                    ),
                    pandora_transport::EndpointConfig::PrologixEthernet {
                        host, port, pad, ..
                    } => (
                        format!("PLX_LAN_{}_{}", host.replace(['.', ':'], "_"), port),
                        "interface_prologix_lan",
                        format!("Prologix LAN ({host}:{port})"),
                        format!("GPIB PAD {pad}"),
                    ),
                    pandora_transport::EndpointConfig::PrologixUsb { port_name, pad, .. } => (
                        format!("PLX_USB_{}", port_name.replace(['/', '\\', ':'], "_")),
                        "interface_prologix_usb",
                        format!("Prologix USB ({port_name})"),
                        format!("GPIB PAD {pad}"),
                    ),
                    pandora_transport::EndpointConfig::Visa { resource, .. } => {
                        let bus = resource.split("::").next().unwrap_or("GPIB0");
                        let pad_part = resource
                            .split("::")
                            .nth(1)
                            .map(|p| format!("GPIB PAD {p}"))
                            .unwrap_or_else(|| "VISA".to_string());
                        (
                            format!("VISA_{bus}"),
                            "interface_visa_gpib",
                            format!("NI-VISA Bus ({bus})"),
                            pad_part,
                        )
                    }
                    pandora_transport::EndpointConfig::LxiRaw { host, port, .. } => (
                        format!("LXI_{}_{}", host.replace(['.', ':'], "_"), port),
                        "interface_vxi11",
                        format!("LXI LAN ({host}:{port})"),
                        format!("TCP:{port}"),
                    ),
                    pandora_transport::EndpointConfig::Simulated { .. } => (
                        "SIM_BUS".to_string(),
                        "interface_simulation",
                        "Pandora Simulation Bus".to_string(),
                        "SIM".to_string(),
                    ),
                    _ => (
                        "BUS_GENERIC".to_string(),
                        "interface_vxi11",
                        "Lab Transport Interface".to_string(),
                        "GPIB/Bus".to_string(),
                    ),
                }
            };

        let mut iface_links: Vec<(FootprintId, FootprintId, String)> = Vec::new();
        let mut seen_ifaces: std::collections::BTreeMap<String, FootprintId> =
            std::collections::BTreeMap::new();
        let mut register_iface = |ep: &pandora_transport::EndpointConfig, target_fp_str: &str| {
            let (key, drv_id, tag, pad_label) = endpoint_interface_meta(ep);
            let iface_fp = seen_ifaces
                .entry(key.clone())
                .or_insert_with(|| {
                    let clean: String = key
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .take(24)
                        .collect();
                    let fp_id = FootprintId::new(format!("FP_IFACE_{clean}"))
                        .unwrap_or_else(|_| FootprintId::new("FP_IFACE_1").unwrap());
                    inv.upsert(InstrumentFootprint {
                        footprint_id: fp_id.clone(),
                        display_tag: tag.clone(),
                        serial_number: String::new(),
                        manufacturer: "Interface".to_string(),
                        model: tag,
                        family: InstrumentFamily::Interface,
                        driver_id: drv_id.to_string(),
                        user_notes: "Communications transport backend".to_string(),
                        pdf_report_path: None,
                        pdf_report_sha256: None,
                        cal_report_id: None,
                        interconnect: None,
                        fixed_point_standard: None,
                    });
                    instances.push(InstrumentInstance {
                        footprint_id: fp_id.clone(),
                        instrument_type: InstrumentType::Auxiliary,
                        enabled: true,
                        selected_spec_interval: None,
                        pre_commands: None,
                        endpoint_override: None,
                    });
                    fp_id
                })
                .clone();
            if let Ok(tgt) = FootprintId::new(target_fp_str) {
                if !iface_links
                    .iter()
                    .any(|(src, dst, _)| src == &iface_fp && dst == &tgt)
                {
                    iface_links.push((iface_fp, tgt, pad_label));
                }
            }
        };

        let (cal_fp_id_s, _, _, _) = calibrator_footprint_meta(config.calibrator_family);
        register_iface(&config.calibrator_endpoint, cal_fp_id_s);
        if config.has_reference_dmm() {
            let (dmm_fp_id_s, _, _, _, _) = dmm_footprint_meta(config.primary_dmm);
            register_iface(&config.meter_endpoint, dmm_fp_id_s);
        }
        if ac_transfer_enabled {
            if let Some(ref ep) = config.meter_5790a_endpoint {
                register_iface(ep, "FP_AC_5790A_A");
            }
        }
        if mil6010b_active {
            if let Some(ref ep) = config.mil6010b_endpoint {
                register_iface(ep, "FP_DCC_6010B_A");
            }
        }

        self.inventory = inv;
        self.bench_setup = BenchSetup {
            name: format!("{} Bench Setup", config.calibrator_family.label()),
            description: String::new(),
            instances,
        };

        // Re-apply user overrides (custom tag, serial, enabled state, role) across automatic syncs.
        for inst in &mut self.bench_setup.instances {
            if let Some(ov) = self.user_overrides.get(&inst.footprint_id) {
                if let Some(en) = ov.enabled {
                    inst.enabled = en;
                }
                if let Some(role) = ov.instrument_type {
                    inst.instrument_type = role;
                }
                if let Some(fp) = self.inventory.footprints.get_mut(&inst.footprint_id) {
                    if let Some(ref tag) = ov.display_tag {
                        fp.display_tag = tag.clone();
                    }
                    if let Some(ref sn) = ov.serial_number {
                        fp.serial_number = sn.clone();
                    }
                }
            }
        }

        if force || !self.lock_custom_wiring {
            let default_group = if !config.has_reference_dmm() {
                WiringGroup::OpenTerminals
            } else if config
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("OHM") || f.eq_ignore_ascii_case("OHM4W"))
            {
                WiringGroup::DmmResistance4WLeads
            } else if config
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("DCI") || f.eq_ignore_ascii_case("ACI"))
            {
                WiringGroup::DmmCurrentLeads {
                    external_shunt_ohms: config.external_shunt_ohms,
                }
            } else {
                WiringGroup::DmmVoltageLeads
            };
            let mut next_netlist = synthesize_netlist_for_wiring_group(
                default_group,
                &self.bench_setup,
                &self.inventory,
                config.cable_harness,
            );
            // Preserve operator's block positions and port rotations unless `force` reset was clicked.
            if !force && !prev_nodes.is_empty() {
                for node in &mut next_netlist.nodes {
                    if let Some(prev) = prev_nodes.get(&node.footprint_id) {
                        node.x = prev.x;
                        node.y = prev.y;
                        node.width = prev.width;
                        node.height = prev.height;
                        node.port_rotation_deg = prev.port_rotation_deg;
                    }
                }
            }
            self.active_netlist = next_netlist;
            // Attach thin golden/blue InterfaceBus edges from each Interface block to its instruments.
            for (bus_idx, (iface_fp, inst_fp, pad_lbl)) in iface_links.into_iter().enumerate() {
                if let (Ok(from), Ok(to)) = (
                    TerminalRef::new(iface_fp, "IEEE-488"),
                    TerminalRef::new(inst_fp, "IEEE-488"),
                ) {
                    self.active_netlist.edges.push(NetlistEdge {
                        id: format!("BUS{}", bus_idx + 1),
                        from,
                        to,
                        via_interconnect: None,
                        signal_role: SignalRole::InterfaceBus,
                        label: Some(pad_lbl),
                        waypoints: Vec::new(),
                        custom_color: None,
                        label_offset: None,
                    });
                }
            }
            if force {
                self.user_customized = false;
                self.lock_custom_wiring = false;
            }
        } else {
            // Even when custom analog wiring is locked, always reconcile Bench Connection
            // InterfaceBus edges so shared VXI-11 / GPIB PAD changes stay in sync.
            self.active_netlist
                .edges
                .retain(|e| e.signal_role != SignalRole::InterfaceBus);
            for (bus_idx, (iface_fp, inst_fp, pad_lbl)) in iface_links.into_iter().enumerate() {
                if let (Ok(from), Ok(to)) = (
                    TerminalRef::new(iface_fp, "IEEE-488"),
                    TerminalRef::new(inst_fp, "IEEE-488"),
                ) {
                    self.active_netlist.edges.push(NetlistEdge {
                        id: format!("BUS{}", bus_idx + 1),
                        from,
                        to,
                        via_interconnect: None,
                        signal_role: SignalRole::InterfaceBus,
                        label: Some(pad_lbl),
                        waypoints: Vec::new(),
                        custom_color: None,
                        label_offset: None,
                    });
                }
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
        ac_transfer_enabled: bool,
        meter_5790a_serial: Option<&str>,
        mil6010b_active: bool,
        group: WiringGroup,
    ) {
        self.sync_from_config(
            config,
            calibrator_serial,
            ac_transfer_enabled,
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

    /// Renames a footprint's display tag and persists it across automatic bench resyncs.
    pub fn rename_footprint(&mut self, fp_id: &FootprintId, new_tag: String) {
        let trimmed = new_tag.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        if let Some(fp) = self.inventory.footprints.get_mut(fp_id) {
            fp.display_tag = trimmed.clone();
        }
        self.user_overrides
            .entry(fp_id.clone())
            .or_default()
            .display_tag = Some(trimmed);
        self.user_customized = true;
    }

    /// Assigns a serial number to a footprint and persists it across automatic bench resyncs.
    pub fn set_footprint_serial(&mut self, fp_id: &FootprintId, serial: String) {
        let trimmed = serial.trim().to_string();
        if let Some(fp) = self.inventory.footprints.get_mut(fp_id) {
            fp.serial_number = trimmed.clone();
        }
        self.user_overrides
            .entry(fp_id.clone())
            .or_default()
            .serial_number = Some(trimmed);
        self.user_customized = true;
    }

    /// Toggles an instrument's enabled/disabled status and persists it across automatic resyncs.
    pub fn set_footprint_enabled(&mut self, fp_id: &FootprintId, enabled: bool) {
        if let Some(inst) = self
            .bench_setup
            .instances
            .iter_mut()
            .find(|i| &i.footprint_id == fp_id)
        {
            inst.enabled = enabled;
        }
        self.user_overrides
            .entry(fp_id.clone())
            .or_default()
            .enabled = Some(enabled);
        self.user_customized = true;
    }

    /// Changes an instrument's role/type (DUT, Reference, Standard, Auxiliary).
    pub fn set_footprint_type(&mut self, fp_id: &FootprintId, role: InstrumentType) {
        if let Some(inst) = self
            .bench_setup
            .instances
            .iter_mut()
            .find(|i| &i.footprint_id == fp_id)
        {
            inst.instrument_type = role;
        }
        self.user_overrides
            .entry(fp_id.clone())
            .or_default()
            .instrument_type = Some(role);
        self.user_customized = true;
    }

    /// Manually wires two terminal pins, validating both endpoints and avoiding duplicate edges.
    pub fn connect_ports(
        &mut self,
        from_fp: FootprintId,
        from_term: String,
        to_fp: FootprintId,
        to_term: String,
    ) -> Result<String, String> {
        if from_fp == to_fp && from_term.eq_ignore_ascii_case(&to_term) {
            return Err("Cannot connect a terminal pin to itself.".to_string());
        }
        let is_enabled = |id: &FootprintId| {
            self.bench_setup
                .instances
                .iter()
                .any(|i| &i.footprint_id == id && i.enabled)
        };
        if !is_enabled(&from_fp) || !is_enabled(&to_fp) {
            return Err("Both instruments must be enabled before wiring their ports.".to_string());
        }
        let duplicate = self.active_netlist.edges.iter().any(|e| {
            (e.from.footprint_id == from_fp
                && e.from.terminal.eq_ignore_ascii_case(&from_term)
                && e.to.footprint_id == to_fp
                && e.to.terminal.eq_ignore_ascii_case(&to_term))
                || (e.from.footprint_id == to_fp
                    && e.from.terminal.eq_ignore_ascii_case(&to_term)
                    && e.to.footprint_id == from_fp
                    && e.to.terminal.eq_ignore_ascii_case(&from_term))
        });
        if duplicate {
            return Err(format!(
                "Connection {from_fp}:{from_term} <-> {to_fp}:{to_term} already exists."
            ));
        }

        let role = infer_signal_role(&from_term, &to_term);
        let mut next_num = self.active_netlist.edges.len() + 1;
        while self
            .active_netlist
            .edges
            .iter()
            .any(|e| e.id == format!("W{next_num}"))
        {
            next_num += 1;
        }
        let id = format!("W{next_num}");
        let from_ref = TerminalRef::new(from_fp.clone(), &from_term)
            .map_err(|e| format!("Invalid source terminal: {e}"))?;
        let to_ref = TerminalRef::new(to_fp.clone(), &to_term)
            .map_err(|e| format!("Invalid target terminal: {e}"))?;
        self.active_netlist.edges.push(NetlistEdge {
            id: id.clone(),
            from: from_ref,
            to: to_ref,
            via_interconnect: None,
            signal_role: role.clone(),
            label: None,
            waypoints: Vec::new(),
            custom_color: None,
            label_offset: None,
        });
        self.selected_edge_id = Some(id.clone());
        self.user_customized = true;
        Ok(format!(
            "Wired {id}: {from_fp}:{from_term} -> {to_fp}:{to_term} ({})",
            role.pps_code()
        ))
    }

    /// Adds a new instance of any registered IAL driver (Instrument, Interface, or Interconnect)
    /// from the draw.io-style left Library Pane onto the Block Diagram canvas.
    pub fn add_driver_instance(&mut self, meta: &InstrumentDriverMeta) -> FootprintId {
        let is_aux_driver = meta.driver_id == "arroyo_5300"
            || (!meta.supported_functions.is_empty()
                && meta.supported_functions.iter().all(|f| {
                    matches!(
                        f,
                        pandora_instruments::ial::DriverFunction::Temperature
                            | pandora_instruments::ial::DriverFunction::Humidity
                            | pandora_instruments::ial::DriverFunction::Pressure
                    )
                }));
        let prefix = if is_aux_driver {
            "FP_AUX"
        } else {
            match meta.family {
                InstrumentFamily::Interface => "FP_IFACE",
                InstrumentFamily::Interconnect => "FP_LEAD",
                InstrumentFamily::Calibrator | InstrumentFamily::Source => "FP_SRC",
                InstrumentFamily::Smu => "FP_SMU",
                InstrumentFamily::Electrometer => "FP_ELEC",
                InstrumentFamily::Multimeter | InstrumentFamily::Voltmeter => "FP_DMM",
                InstrumentFamily::FixedPointStandard => "FP_STD",
                InstrumentFamily::ManualDevice => "FP_MAN",
            }
        };
        let short_drv: String = meta
            .driver_id
            .to_ascii_uppercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(10)
            .collect();
        let mut idx = 1usize;
        let fp_id = loop {
            let candidate = format!("{prefix}_{short_drv}_{idx}");
            if let Ok(id) = FootprintId::new(&candidate) {
                if self.inventory.get(&id).is_none() {
                    break id;
                }
            }
            idx += 1;
        };
        let inst_type = if is_aux_driver {
            InstrumentType::Auxiliary
        } else {
            match meta.family {
                InstrumentFamily::Calibrator | InstrumentFamily::Source | InstrumentFamily::Smu => {
                    InstrumentType::Dut
                }
                InstrumentFamily::Multimeter
                | InstrumentFamily::Voltmeter
                | InstrumentFamily::Electrometer => InstrumentType::MeasurementReference,
                InstrumentFamily::FixedPointStandard => InstrumentType::Standard,
                InstrumentFamily::ManualDevice
                | InstrumentFamily::Interconnect
                | InstrumentFamily::Interface => InstrumentType::Auxiliary,
            }
        };
        let display_tag = if meta.family == InstrumentFamily::Interconnect {
            meta.model.clone()
        } else {
            format!("{} {}", meta.manufacturer, meta.model)
                .trim()
                .to_string()
        };
        self.inventory.upsert(InstrumentFootprint {
            footprint_id: fp_id.clone(),
            display_tag,
            serial_number: String::new(),
            manufacturer: meta.manufacturer.clone(),
            model: meta.model.clone(),
            family: meta.family,
            driver_id: meta.driver_id.clone(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: (meta.family == InstrumentFamily::Interconnect).then(|| {
                InterconnectMetadata {
                    wire_type: meta.model.clone(),
                    length_m: Some(1.0),
                    connector_type: "Standard".to_string(),
                    thermal_emf_uv: None,
                    lead_resistance_ohm: None,
                }
            }),
            fixed_point_standard: (meta.family == InstrumentFamily::FixedPointStandard)
                .then(pandora_instruments::ial::FixedPointStandardMetadata::default),
        });
        self.bench_setup.instances.push(InstrumentInstance {
            footprint_id: fp_id.clone(),
            instrument_type: inst_type,
            enabled: true,
            selected_spec_interval: meta.spec_intervals.first().map(|s| s.code.clone()),
            pre_commands: None,
            endpoint_override: None,
        });
        let n_nodes = self.active_netlist.nodes.len();
        let (x, y, w) = match meta.family {
            InstrumentFamily::Interface => (80.0 + (n_nodes % 3) as f64 * 260.0, 24.0, 220.0),
            InstrumentFamily::Interconnect => (340.0, 120.0 + (n_nodes % 4) as f64 * 120.0, 210.0),
            _ => (
                90.0 + (n_nodes % 3) as f64 * 280.0,
                140.0 + (n_nodes / 3) as f64 * 170.0,
                240.0,
            ),
        };
        self.active_netlist.nodes.push(NetlistNodeLayout {
            footprint_id: fp_id.clone(),
            x,
            y,
            width: w,
            height: 112.0,
            port_rotation_deg: 0,
        });
        self.selected_footprint = Some(fp_id.clone());
        self.user_customized = true;
        fp_id
    }

    /// Removes a footprint block (Interconnect, Interface, or library instrument) and all
    /// wires attached to it from the Block Diagram.
    pub fn remove_footprint(&mut self, fp_id: &FootprintId) {
        self.bench_setup
            .instances
            .retain(|i| &i.footprint_id != fp_id);
        self.inventory.footprints.remove(fp_id);
        self.active_netlist
            .nodes
            .retain(|n| &n.footprint_id != fp_id);
        self.active_netlist
            .edges
            .retain(|e| &e.from.footprint_id != fp_id && &e.to.footprint_id != fp_id);
        self.user_overrides.remove(fp_id);
        if self.selected_footprint.as_ref() == Some(fp_id) {
            self.selected_footprint = None;
        }
        self.user_customized = true;
    }

    /// Switches an Interconnect footprint's cable type among the 12 registered IAL interconnect
    /// drivers and prunes any wires attached to terminals no longer present on the new type.
    pub fn set_interconnect_driver(
        &mut self,
        fp_id: &FootprintId,
        new_driver_id: &str,
        registry: &DriverRegistry,
    ) {
        let Some(drv) = registry.get(new_driver_id) else {
            return;
        };
        let meta = drv.metadata();
        let valid_terms: std::collections::BTreeSet<&str> =
            meta.terminals.iter().map(|t| t.id.as_str()).collect();
        if let Some(fp) = self.inventory.footprints.get_mut(fp_id) {
            fp.driver_id = meta.driver_id.clone();
            fp.model = meta.model.clone();
            fp.display_tag = meta.model.clone();
            if let Some(ref mut ic) = fp.interconnect {
                ic.wire_type = meta.model.clone();
            }
        }
        self.active_netlist.edges.retain(|e| {
            let from_ok =
                &e.from.footprint_id != fp_id || valid_terms.contains(e.from.terminal.as_str());
            let to_ok = &e.to.footprint_id != fp_id || valid_terms.contains(e.to.terminal.as_str());
            from_ok && to_ok
        });
        self.user_customized = true;
    }

    /// Evaluates valid wired connections between enabled instruments and derives which calibration
    /// test functions are physically supported by the current Block Diagram netlist.
    pub fn derive_enabled_tests(&self, cal_family: CalibratorFamily) -> NetlistEnabledTests {
        let mut out = NetlistEnabledTests::default();
        let enabled_ids: std::collections::BTreeSet<&FootprintId> = self
            .bench_setup
            .instances
            .iter()
            .filter(|i| i.enabled)
            .map(|i| &i.footprint_id)
            .collect();

        let mut has_force_hi = false;
        let mut has_force_lo = false;
        let mut has_sense_hi = false;
        let mut has_sense_lo = false;
        let mut has_current = false;
        let mut has_coax = false;
        let mut has_dcc_wired = false;
        let mut has_dmm_wired = false;
        let mut has_5790_wired = false;

        for edge in &self.active_netlist.edges {
            if !enabled_ids.contains(&edge.from.footprint_id)
                || !enabled_ids.contains(&edge.to.footprint_id)
            {
                continue;
            }
            if edge.from.footprint_id == edge.to.footprint_id {
                continue;
            }
            let from_drv = self
                .inventory
                .get(&edge.from.footprint_id)
                .map(|f| f.driver_id.as_str())
                .unwrap_or("");
            let to_drv = self
                .inventory
                .get(&edge.to.footprint_id)
                .map(|f| f.driver_id.as_str())
                .unwrap_or("");
            if from_drv == "mil_6010b" || to_drv == "mil_6010b" {
                has_dcc_wired = true;
            }
            if from_drv == "fluke_5790a" || to_drv == "fluke_5790a" {
                has_5790_wired = true;
            }
            let is_dmm = |drv: &str| {
                matches!(
                    drv,
                    "hp_3458a"
                        | "datron_1281"
                        | "datron_1271"
                        | "datron_4950"
                        | "fluke_8508a"
                        | "keithley_2002"
                        | "keithley_2001"
                        | "keithley_2182"
                        | "keithley_2182a"
                        | "keithley_182"
                        | "hp_34420a"
                        | "siglent_sdm3065x"
                )
            };
            if is_dmm(from_drv) || is_dmm(to_drv) {
                has_dmm_wired = true;
            }

            match edge.signal_role {
                SignalRole::ForceHi => has_force_hi = true,
                SignalRole::ForceLo => has_force_lo = true,
                SignalRole::SenseHi => has_sense_hi = true,
                SignalRole::SenseLo => has_sense_lo = true,
                SignalRole::CurrentHi | SignalRole::CurrentLo => has_current = true,
                SignalRole::Coax => has_coax = true,
                _ => {}
            }
        }

        let voltage_pair = has_force_hi && has_force_lo;
        let kelvin_4w = voltage_pair && has_sense_hi && has_sense_lo;

        if cal_family.is_resistance_only() {
            out.ohm_2w = has_dmm_wired && voltage_pair;
            out.ohm_4w = has_dmm_wired && kelvin_4w;
            out.ohm_dcc = has_dcc_wired && voltage_pair;
        } else if cal_family.is_dcv_only() {
            out.dcv = has_dmm_wired && voltage_pair;
        } else if cal_family.is_ac_only() {
            out.acv = (has_dmm_wired || has_5790_wired) && (voltage_pair || has_coax);
            out.aci = (has_dmm_wired || has_5790_wired) && has_current;
        } else {
            out.dcv = (has_dmm_wired || has_5790_wired) && voltage_pair;
            out.acv = (has_dmm_wired || has_5790_wired) && (voltage_pair || has_coax);
            out.dci = (has_dmm_wired || has_5790_wired) && has_current;
            out.aci = (has_dmm_wired || has_5790_wired) && has_current;
            out.ohm_2w = has_dmm_wired && voltage_pair;
            out.ohm_4w = has_dmm_wired && kelvin_4w;
            out.ohm_dcc = has_dcc_wired && voltage_pair;
            out.wbv = has_coax;
        }
        out
    }

    /// Exports the active Block Diagram to uncompressed draw.io XML (`<mxfile>`).
    pub fn export_drawio_string(&self) -> String {
        export_drawio_xml(&self.active_netlist, &self.bench_setup, &self.inventory)
    }

    /// Exports the active Block Diagram to uncompressed draw.io XML (`<mxfile>`) using the
    /// live IAL [`DriverRegistry`] so terminal pin anchors match the canvas 1-to-1.
    pub fn export_drawio_string_with_registry(&self, registry: &DriverRegistry) -> String {
        export_drawio_xml_with_registry(
            &self.active_netlist,
            &self.bench_setup,
            &self.inventory,
            registry,
        )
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
                    fixed_point_standard: None,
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

/// Theme-contrasted signal wire colors: light vivid tones on dark themes, deep tones on light
/// themes. Returns `(primary_color, optional_secondary_stripe_color)`.
/// - Force HI: Red
/// - Force LO: White (dark theme) / Black (light theme)
/// - Sense HI: Yellow / Ochre
/// - Sense LO: Green
/// - Guard: Blue
/// - Earth / Ground: Orange + Green alternating stripes
/// - InterfaceBus: Thin golden (GPIB/VXI-11/Prologix) / steel-blue
pub fn signal_role_theme_colors(role: &SignalRole, is_dark: bool) -> (Color32, Option<Color32>) {
    match (role, is_dark) {
        (SignalRole::ForceHi | SignalRole::CurrentHi, true) => {
            (Color32::from_rgb(255, 92, 92), None)
        }
        (SignalRole::ForceHi | SignalRole::CurrentHi, false) => {
            (Color32::from_rgb(198, 28, 28), None)
        }
        (SignalRole::ForceLo | SignalRole::CurrentLo, true) => {
            (Color32::from_rgb(235, 240, 248), None)
        }
        (SignalRole::ForceLo | SignalRole::CurrentLo, false) => {
            (Color32::from_rgb(24, 28, 34), None)
        }
        (SignalRole::SenseHi, true) => (Color32::from_rgb(255, 214, 64), None),
        (SignalRole::SenseHi, false) => (Color32::from_rgb(180, 128, 0), None),
        (SignalRole::SenseLo, true) => (Color32::from_rgb(74, 222, 128), None),
        (SignalRole::SenseLo, false) => (Color32::from_rgb(21, 128, 61), None),
        (SignalRole::Guard, true) => (Color32::from_rgb(96, 165, 250), None),
        (SignalRole::Guard, false) => (Color32::from_rgb(29, 78, 216), None),
        (SignalRole::Ground, true) => (
            Color32::from_rgb(251, 146, 60),
            Some(Color32::from_rgb(74, 222, 128)),
        ),
        (SignalRole::Ground, false) => (
            Color32::from_rgb(217, 119, 6),
            Some(Color32::from_rgb(21, 128, 61)),
        ),
        (SignalRole::InterfaceBus, true) => (
            Color32::from_rgb(245, 197, 66),
            Some(Color32::from_rgb(96, 165, 250)),
        ),
        (SignalRole::InterfaceBus, false) => (
            Color32::from_rgb(180, 130, 10),
            Some(Color32::from_rgb(37, 99, 235)),
        ),
        (SignalRole::Coax, true) => (Color32::from_rgb(192, 132, 252), None),
        (SignalRole::Coax, false) => (Color32::from_rgb(107, 33, 168), None),
        (SignalRole::Short, true) => (Color32::from_rgb(34, 211, 238), None),
        (SignalRole::Short, false) => (Color32::from_rgb(14, 116, 144), None),
        (SignalRole::Aux | SignalRole::Custom(_), true) => (Color32::from_rgb(148, 163, 184), None),
        (SignalRole::Aux | SignalRole::Custom(_), false) => (Color32::from_rgb(71, 85, 105), None),
    }
}

/// Curated quick-pick metrology wire color swatches for the Block Diagram wire color picker.
const WIRE_COLOR_SWATCHES: [(&str, [u8; 3]); 10] = [
    ("Red (HI)", [211, 47, 47]),
    ("Orange (Earth)", [230, 126, 34]),
    ("Amber (Sense HI)", [234, 179, 8]),
    ("Green (Sense LO)", [34, 197, 94]),
    ("Teal (Short)", [6, 182, 212]),
    ("Blue (Guard)", [59, 130, 246]),
    ("Purple (Coax)", [168, 85, 247]),
    ("Pink", [236, 72, 153]),
    ("Light Grey (LO Dark)", [226, 232, 240]),
    ("Charcoal (LO Light)", [30, 41, 59]),
];

/// Resolves the effective `(primary, optional_secondary)` canvas stroke colors for a wire,
/// honoring any user-selected `edge.custom_color` override.
fn effective_wire_colors(edge: &NetlistEdge, is_dark: bool) -> (Color32, Option<Color32>) {
    if let Some(ref hex) = edge.custom_color {
        if let Some([r, g, b]) = parse_hex_rgb(hex) {
            return (Color32::from_rgb(r, g, b), None);
        }
    }
    signal_role_theme_colors(&edge.signal_role, is_dark)
}

/// Renders an inline wire color swatch palette + full sRGB color picker + reset button.
fn show_wire_color_picker_ui(
    ui: &mut egui::Ui,
    edge: &mut NetlistEdge,
    is_dark: bool,
    user_customized: &mut bool,
) {
    ui.label(RichText::new("Wire Color").small().strong());
    let (cur_col, _) = effective_wire_colors(edge, is_dark);
    let mut rgb = [cur_col.r(), cur_col.g(), cur_col.b()];

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
        for (name, sw_rgb) in WIRE_COLOR_SWATCHES {
            let sw_col = Color32::from_rgb(sw_rgb[0], sw_rgb[1], sw_rgb[2]);
            let is_active = edge.custom_color.as_deref().and_then(parse_hex_rgb) == Some(sw_rgb);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
            ui.painter()
                .rect_filled(rect, CornerRadius::same(3), sw_col);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(3),
                Stroke::new(
                    if is_active { 2.0_f32 } else { 1.0_f32 },
                    if is_active {
                        Color32::WHITE
                    } else {
                        Color32::from_gray(120)
                    },
                ),
                StrokeKind::Inside,
            );
            if resp.on_hover_text(name).clicked() {
                edge.custom_color = Some(format_hex_rgb(sw_rgb));
                *user_customized = true;
            }
        }
    });

    ui.horizontal(|ui| {
        ui.label(RichText::new("Custom:").small());
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            edge.custom_color = Some(format_hex_rgb(rgb));
            *user_customized = true;
        }
        if edge.custom_color.is_some() && ui.small_button("Reset").clicked() {
            edge.custom_color = None;
            *user_customized = true;
        }
    });
}

/// Builds a rounded-corner polyline from `raw_pts` by replacing interior pivot vertices with
/// quadratic Bezier fillet arcs of radius up to `corner_radius`.
fn rounded_polyline_points(raw_pts: &[Pos2], corner_radius: f32) -> Vec<Pos2> {
    if raw_pts.len() <= 2 {
        return raw_pts.to_vec();
    }
    let mut out = Vec::with_capacity(raw_pts.len() * 6);
    out.push(raw_pts[0]);
    for i in 1..raw_pts.len() - 1 {
        let prev = raw_pts[i - 1];
        let curr = raw_pts[i];
        let next = raw_pts[i + 1];
        let v1 = prev - curr;
        let v2 = next - curr;
        let l1 = v1.length();
        let l2 = v2.length();
        if l1 < 1.0 || l2 < 1.0 {
            out.push(curr);
            continue;
        }
        let r = corner_radius.min(l1 * 0.42).min(l2 * 0.42);
        let p_in = curr + (v1 / l1) * r;
        let p_out = curr + (v2 / l2) * r;
        let steps = 6usize;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let mt = 1.0 - t;
            let x = mt * mt * p_in.x + 2.0 * mt * t * curr.x + t * t * p_out.x;
            let y = mt * mt * p_in.y + 2.0 * mt * t * curr.y + t * t * p_out.y;
            out.push(Pos2::new(x, y));
        }
    }
    out.push(*raw_pts.last().unwrap());
    out
}

/// Draws a direct straight wire when `waypoints` is empty, or a rounded-corner pivoted wire
/// when `waypoints` is non-empty. Supports dashed disconnect previews and dual-color striped
/// rendering (e.g. Orange+Green for Earth, thin golden/blue for Interface bus).
#[allow(clippy::too_many_arguments)]
fn draw_direct_or_pivoted_wire(
    painter: &egui::Painter,
    from: Pos2,
    to: Pos2,
    waypoints: &[Pos2],
    col: Color32,
    secondary_col: Option<Color32>,
    width: f32,
    dashed: bool,
    is_dark: bool,
) {
    let mut raw_pts = Vec::with_capacity(waypoints.len() + 2);
    raw_pts.push(from);
    raw_pts.extend_from_slice(waypoints);
    raw_pts.push(to);
    let pts = rounded_polyline_points(&raw_pts, 14.0);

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
        return;
    }

    let halo = if is_dark {
        Color32::from_black_alpha(120)
    } else {
        Color32::from_white_alpha(150)
    };
    painter.add(egui::Shape::line(
        pts.clone(),
        Stroke::new(width + 1.8, halo),
    ));
    painter.add(egui::Shape::line(pts.clone(), Stroke::new(width, col)));

    if let Some(col2) = secondary_col {
        // Overlay alternating dashes in the secondary color (Orange+Green Earth / Golden+Blue Bus).
        let dash_len = 9.0_f32;
        let period = 18.0_f32;
        let mut accum = 0.0_f32;
        for seg in pts.windows(2) {
            let a = seg[0];
            let b = seg[1];
            let v = b - a;
            let len = v.length();
            if len < 0.5 {
                continue;
            }
            let dir = v / len;
            let mut d = 0.0_f32;
            while d < len {
                let phase = (accum + d) % period;
                if phase < dash_len {
                    let step = (dash_len - phase).min(len - d);
                    painter.line_segment(
                        [a + dir * d, a + dir * (d + step)],
                        Stroke::new(width, col2),
                    );
                    d += step;
                } else {
                    d += (period - phase).min(len - d);
                }
            }
            accum += len;
        }
    }
}

/// Shortest distance from point `p` to line segment `a..b`.
fn point_to_segment_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq < 1e-4 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.distance(proj)
}

/// Returns the index `0..=waypoints.len()` of the polyline segment `[p1, wp0, ..., wpN-1, p2]`
/// nearest to `pos` within `radius` (so inserting a new pivot at `waypoints.insert(seg_idx, pt)`
/// places the pivot cleanly between the two endpoints of the grabbed segment, matching draw.io).
fn find_nearest_segment_index(
    p1: Pos2,
    waypoints: &[Pos2],
    p2: Pos2,
    pos: Pos2,
    radius: f32,
) -> Option<(usize, f32)> {
    let mut seg_pts = Vec::with_capacity(waypoints.len() + 2);
    seg_pts.push(p1);
    seg_pts.extend_from_slice(waypoints);
    seg_pts.push(p2);
    let mut best: Option<(usize, f32)> = None;
    for (seg_idx, seg) in seg_pts.windows(2).enumerate() {
        let d = point_to_segment_dist(pos, seg[0], seg[1]);
        if d <= radius && best.map_or(true, |(_, bd)| d < bd) {
            best = Some((seg_idx, d));
        }
    }
    best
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
            Color32::from_rgb(50, 50, 54),
            Color32::from_rgb(156, 156, 162),
            Color32::from_rgb(94, 94, 100),
        ),
        (InstrumentType::Auxiliary, false) => (
            Color32::from_rgb(236, 236, 238),
            Color32::from_rgb(112, 112, 118),
            Color32::from_rgb(92, 92, 98),
        ),
    }
}

/// Draws a smooth orthogonal routed wire with optional dashed style for disconnected edges.
#[allow(dead_code)]
fn draw_routed_wire(
    painter: &egui::Painter,
    from: Pos2,
    to: Pos2,
    _mid_x: f32,
    col: Color32,
    width: f32,
    dashed: bool,
) {
    draw_direct_or_pivoted_wire(painter, from, to, &[], col, None, width, dashed, true);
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
                            if ui.button("Dismiss").clicked() {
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

        if app.block_diagram.show_ial_audit {
            ui.add_space(4.0);
            Self::show_ial_driver_audit(app, ui, pal);
        }

        ui.add_space(6.0);

        // 3. Main 3-Pane Draw.io-Style Split: Left IAL Library Pane + Interactive Canvas + Right Inspector
        let avail = ui.available_size();
        let library_w = if app.block_diagram.show_library && avail.x > 640.0 {
            225.0
        } else {
            0.0
        };
        let inspector_w = if app.block_diagram.show_inspector && avail.x > 920.0 {
            320.0
        } else {
            0.0
        };
        let gaps =
            if library_w > 0.0 { 8.0 } else { 0.0 } + if inspector_w > 0.0 { 8.0 } else { 0.0 };
        let canvas_w = (avail.x - library_w - inspector_w - gaps).max(280.0);
        let canvas_h = avail.y.max(380.0);

        ui.horizontal_top(|ui| {
            if library_w > 0.0 {
                ui.allocate_ui_with_layout(
                    Vec2::new(library_w, canvas_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        Self::show_library_pane(app, ui, pal);
                    },
                );
                ui.add_space(6.0);
            }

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

    /// Draw.io-style left IAL Library Pane listing all supported Interfaces, Interconnects (12
    /// types), Calibrators, Sources, Multimeters, Voltmeters, SMUs, Electrometers, and Standards.
    fn show_library_pane(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        Frame::NONE
            .fill(pal.card_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(8, 8))
            .show(ui, |ui| {
                ui.label(RichText::new("IAL Library").strong().size(13.5));
                ui.label(
                    RichText::new("Click any device to add to canvas")
                        .size(10.8)
                        .color(pal.text_muted),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut app.block_diagram.library_filter)
                        .hint_text("Filter instruments / cables...")
                        .desired_width(ui.available_width()),
                );
                ui.add_space(6.0);

                let filter = app.block_diagram.library_filter.trim().to_ascii_lowercase();
                let mut add_meta: Option<InstrumentDriverMeta> = None;

                let is_aux_meta = |m: &InstrumentDriverMeta| -> bool {
                    m.driver_id == "arroyo_5300"
                        || (!m.supported_functions.is_empty()
                            && m.supported_functions.iter().all(|f| {
                                matches!(
                                    f,
                                    pandora_instruments::ial::DriverFunction::Temperature
                                        | pandora_instruments::ial::DriverFunction::Humidity
                                        | pandora_instruments::ial::DriverFunction::Pressure
                                )
                            }))
                };
                let categories: &[(&str, &[InstrumentFamily], bool, bool)] = &[
                    (
                        "Interfaces (Backends)",
                        &[InstrumentFamily::Interface],
                        true,
                        false,
                    ),
                    (
                        "Interconnects (12 Types)",
                        &[InstrumentFamily::Interconnect],
                        true,
                        false,
                    ),
                    (
                        "Calibrators & Sources",
                        &[InstrumentFamily::Calibrator, InstrumentFamily::Source],
                        false,
                        false,
                    ),
                    (
                        "Multimeters & Voltmeters",
                        &[InstrumentFamily::Multimeter, InstrumentFamily::Voltmeter],
                        false,
                        false,
                    ),
                    (
                        "SMUs & Electrometers",
                        &[InstrumentFamily::Smu, InstrumentFamily::Electrometer],
                        false,
                        false,
                    ),
                    (
                        "Standards & Manual",
                        &[
                            InstrumentFamily::FixedPointStandard,
                            InstrumentFamily::ManualDevice,
                        ],
                        false,
                        false,
                    ),
                    ("Auxiliary", &[], false, true),
                ];

                egui::ScrollArea::vertical()
                    .id_salt("block_diagram_library_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (cat_name, families, default_open, aux_only) in categories {
                            let mut items: Vec<&InstrumentDriverMeta> = app
                                .driver_registry
                                .all()
                                .map(|d| d.metadata())
                                .filter(|m| {
                                    if *aux_only {
                                        is_aux_meta(m)
                                    } else {
                                        !is_aux_meta(m) && families.contains(&m.family)
                                    }
                                })
                                .filter(|m| {
                                    filter.is_empty()
                                        || m.model.to_ascii_lowercase().contains(&filter)
                                        || m.manufacturer.to_ascii_lowercase().contains(&filter)
                                        || m.driver_id.to_ascii_lowercase().contains(&filter)
                                })
                                .collect();
                            items.sort_by(|a, b| a.model.cmp(&b.model));
                            if items.is_empty() && !filter.is_empty() {
                                continue;
                            }
                            egui::CollapsingHeader::new(
                                RichText::new(format!("{cat_name} ({})", items.len()))
                                    .size(11.8)
                                    .strong(),
                            )
                            .id_salt(("bd_lib_cat", *cat_name))
                            .default_open(*default_open || !filter.is_empty())
                            .show(ui, |ui| {
                                for m in items {
                                    let btn_lbl = if m.family == InstrumentFamily::Interconnect
                                        || m.family == InstrumentFamily::Interface
                                    {
                                        format!("+ {}", m.model)
                                    } else {
                                        format!("+ {} {}", m.manufacturer, m.model)
                                    };
                                    let resp = ui.add(
                                        egui::Button::new(RichText::new(btn_lbl).size(11.2))
                                            .min_size(Vec2::new(
                                                ui.available_width(),
                                                crate::theme::UNIFORM_CONTROL_HEIGHT,
                                            )),
                                    );
                                    if resp
                                        .on_hover_text(format!(
                                            "{} • {} ports",
                                            m.driver_id,
                                            m.terminals.len()
                                        ))
                                        .clicked()
                                    {
                                        add_meta = Some(m.clone());
                                    }
                                }
                            });
                        }
                    });

                if let Some(meta) = add_meta {
                    let fp_id = app.block_diagram.add_driver_instance(&meta);
                    app.block_diagram.status_banner = Some((
                        false,
                        format!("Added {} ({}) to Block Diagram.", meta.model, fp_id),
                    ));
                    app.propagate_diagram_to_bench_and_params();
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

        let _help_anchor = help_anchor_for_wiring_group(eff_group);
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
                    .min_size(egui::vec2(220.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    let ok_resp = ui.add(ok_btn);
                    crate::theme::novice_datatip(
                        &ok_resp,
                        app.novice_mode,
                        "Confirmed — PROCEED",
                        "Confirms that the physical cables on the bench match the Block Diagram shown above, releases the campaign gate, and switches to Results & Plots.",
                    );
                    if ok_resp.clicked() {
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
                        app.active_workspace = crate::app::WorkspaceTab::GraphAndResults;
                    }

                    if is_protocol_step {
                        let skip_btn =
                            egui::Button::new(RichText::new("Skip Step").size(13.5).strong())
                                .min_size(egui::vec2(110.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        let skip_resp = ui.add(skip_btn);
                        crate::theme::novice_datatip(
                            &skip_resp,
                            app.novice_mode,
                            "Skip Step",
                            "Skips the current test point or wiring group without energizing the calibrator and moves to the next scheduled step.",
                        );
                        if skip_resp.clicked() {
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
                    .min_size(egui::vec2(140.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    let abort_resp = ui.add(abort_btn);
                    crate::theme::novice_datatip(
                        &abort_resp,
                        app.novice_mode,
                        "ABORT (STBY)",
                        "Immediately cancels the active campaign and places the calibrator safely into STANDBY.",
                    );
                    if abort_resp.clicked() {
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

                    draw_pill(ui, "LIVE SYNC", Color32::WHITE, pal.good);
                    let enabled_tests = app
                        .block_diagram
                        .derive_enabled_tests(app.config.calibrator_family);
                    let badges = enabled_tests.active_badges();
                    if badges.is_empty() {
                        ui.label(
                            RichText::new("No wired test paths")
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                    } else {
                        for b in badges {
                            draw_pill(ui, b, Color32::WHITE, pal.accent);
                        }
                    }

                    ui.separator();

                    let lib_lbl = if app.block_diagram.show_library {
                        "Hide Library"
                    } else {
                        "Show Library"
                    };
                    if ui
                        .button(lib_lbl)
                        .on_hover_text("Toggle draw.io-style left IAL instrument, interface & interconnect library")
                        .clicked()
                    {
                        app.block_diagram.show_library = !app.block_diagram.show_library;
                    }

                    ui.checkbox(&mut app.block_diagram.lock_custom_wiring, "Lock Custom Wiring")
                        .on_hover_text(
                            "When unchecked (default), wiring automatically regenerates when Bench Connection or Test Points change while preserving block positions and port rotations.",
                        );

                    if ui
                        .button("Regenerate System")
                        .on_hover_text(
                            "Rebuild Block Diagram instruments and default wiring from Bench Connection and Calibration Parameters",
                        )
                        .clicked()
                    {
                        app.block_diagram.user_customized = false;
                        app.block_diagram.lock_custom_wiring = false;
                        app.block_diagram.last_bench_signature.clear();
                        let cal_sn = app
                            .calibrator_state
                            .as_ref()
                            .map(|c| c.serial.clone())
                            .filter(|s| !s.trim().is_empty());
                        let m5790_sn = app
                            .meter_5790a_state
                            .as_ref()
                            .map(|m| m.serial.clone())
                            .filter(|s| !s.trim().is_empty());
                        let mil6010b_active = app.config.has_dcc_bridge()
                            || app.mil6010b_state.connected
                            || app.mil6010b_running;
                        app.block_diagram.sync_from_config(
                            &app.config,
                            cal_sn.as_deref(),
                            app.config.has_ac_transfer_standard(),
                            m5790_sn.as_deref(),
                            mil6010b_active,
                            true,
                        );
                        app.block_diagram.auto_arrange();
                        app.block_diagram.status_banner = Some((
                            false,
                            format!(
                                "Regenerated system from Bench Connection & Calibration Parameters ({} node(s), {} wire(s)).",
                                app.block_diagram.active_netlist.nodes.len(),
                                app.block_diagram.active_netlist.edges.len(),
                            ),
                        ));
                    }

                    if ui
                        .button("Auto-Arrange")
                        .on_hover_text("Reset instrument block coordinates to default column layout")
                        .clicked()
                    {
                        app.block_diagram.auto_arrange();
                    }

                    let audit_lbl = if app.block_diagram.show_ial_audit {
                        "Hide IAL Audit"
                    } else {
                        "IAL Library Audit"
                    };
                    if ui
                        .button(audit_lbl)
                        .on_hover_text(
                            "Show all registered IAL instrument drivers, families, functions, and fixed terminals",
                        )
                        .clicked()
                    {
                        app.block_diagram.show_ial_audit = !app.block_diagram.show_ial_audit;
                    }

                    if ui.button("−").clicked() {
                        app.block_diagram.zoom = (app.block_diagram.zoom - 0.1).clamp(0.6, 1.8);
                    }
                    ui.label(
                        RichText::new(format!("{:.0}%", app.block_diagram.zoom * 100.0))
                            .monospace()
                            .size(12.0),
                    );
                    if ui.button("+").clicked() {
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
                                let xml = app
                            .block_diagram
                            .export_drawio_string_with_registry(&app.driver_registry);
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

    fn show_ial_driver_audit(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let reg = pandora_instruments::DriverRegistry::with_builtin_drivers();
        Frame::NONE
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "IAL Driver & Instrument Library Audit ({} registered drivers across {} families)",
                            reg.all().count(),
                            InstrumentFamily::ALL.len(),
                        ))
                        .strong()
                        .size(13.0)
                        .color(pal.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            app.block_diagram.show_ial_audit = false;
                        }
                    });
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("ial_driver_audit_scroll")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for family in InstrumentFamily::ALL {
                            let drivers = reg.by_family(family);
                            if drivers.is_empty() {
                                continue;
                            }
                            egui::CollapsingHeader::new(
                                RichText::new(format!(
                                    "{} ({})",
                                    family.label(),
                                    drivers.len()
                                ))
                                .strong()
                                .color(pal.accent),
                            )
                            .id_salt(format!("ial_audit_fam_{}", family.pps_code()))
                            .default_open(true)
                            .show(ui, |ui| {
                                egui::Grid::new(format!(
                                    "ial_audit_grid_{}",
                                    family.pps_code()
                                ))
                                .striped(true)
                                .spacing([12.0, 3.0])
                                .show(ui, |ui| {
                                    ui.label(RichText::new("Driver ID").strong().size(11.5));
                                    ui.label(RichText::new("Model").strong().size(11.5));
                                    ui.label(RichText::new("Mode").strong().size(11.5));
                                    ui.label(RichText::new("PAD").strong().size(11.5));
                                    ui.label(RichText::new("Fixed Terminals").strong().size(11.5));
                                    ui.end_row();
                                    for drv in drivers {
                                        let m = pandora_instruments::InstrumentDriver::metadata(drv);
                                        ui.label(
                                            RichText::new(&m.driver_id)
                                                .monospace()
                                                .size(11.5),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}",
                                                m.manufacturer, m.model
                                            ))
                                            .size(11.5),
                                        );
                                        ui.label(
                                            RichText::new(format!("{:?}", m.control_mode))
                                                .size(11.5)
                                                .color(pal.text_secondary),
                                        );
                                        let pad_s = m
                                            .default_gpib_pad
                                            .map(|p| p.to_string())
                                            .unwrap_or_else(|| "—".to_string());
                                        ui.label(RichText::new(pad_s).monospace().size(11.5));
                                        let terms: Vec<&str> =
                                            m.terminals.iter().map(|t| t.id.as_str()).collect();
                                        ui.label(
                                            RichText::new(terms.join(", "))
                                                .monospace()
                                                .size(11.0)
                                                .color(pal.text_secondary),
                                        );
                                        ui.end_row();
                                    }
                                });
                            });
                        }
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
                        let xml = app
                            .block_diagram
                            .export_drawio_string_with_registry(&app.driver_registry);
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
                    if ui.button("Close").clicked() {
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
                if response.hovered() {
                    let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll_y.abs() > 0.1 {
                        let factor = (1.0 + scroll_y * 0.0025).clamp(0.85, 1.18);
                        app.block_diagram.zoom = (app.block_diagram.zoom * factor).clamp(0.45, 2.4);
                    }
                }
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

                // Render ALL bench instances on the canvas: Instruments, Interfaces (transport
                // backends), and first-class Interconnect cable blocks (including disabled ones).
                let all_blocks: Vec<InstrumentInstance> = app
                    .block_diagram
                    .bench_setup
                    .instances
                    .clone();

                for (idx, inst) in all_blocks.iter().enumerate() {
                    if !app
                        .block_diagram
                        .active_netlist
                        .nodes
                        .iter()
                        .any(|n| n.footprint_id == inst.footprint_id)
                    {
                        let fam = app
                            .block_diagram
                            .inventory
                            .get(&inst.footprint_id)
                            .map(|f| f.family);
                        let (x, y, w) = match fam {
                            Some(InstrumentFamily::Interface) => {
                                (80.0 + ((idx % 3) as f64) * 260.0, 20.0, 220.0)
                            }
                            Some(InstrumentFamily::Interconnect) => {
                                (340.0, 120.0 + ((idx % 4) as f64) * 120.0, 205.0)
                            }
                            _ => (
                                80.0 + ((idx % 3) as f64) * 300.0,
                                130.0 + ((idx / 3) as f64) * 165.0,
                                240.0,
                            ),
                        };
                        app.block_diagram
                            .active_netlist
                            .nodes
                            .push(NetlistNodeLayout {
                                footprint_id: inst.footprint_id.clone(),
                                x,
                                y,
                                width: w,
                                height: 112.0,
                                port_rotation_deg: 0,
                            });
                    }
                }

                // Compute screen-space block rects and fixed always-visible predefined terminal
                // pin anchor positions for every instrument, interface, and interconnect block.
                let mut block_rects: BTreeMap<FootprintId, Rect> = BTreeMap::new();
                let mut terminal_pos: BTreeMap<(FootprintId, String), Pos2> = BTreeMap::new();
                let mut terminal_side: BTreeMap<(FootprintId, String), PinSide> = BTreeMap::new();

                for inst in &all_blocks {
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
                    let fam = fp.map(|f| f.family);
                    let terms = predefined_terminals_for_footprint(
                        &app.block_diagram.active_netlist,
                        &inst.footprint_id,
                        &app.block_diagram.inventory,
                        &app.driver_registry,
                    );
                    let is_interconnect = fam == Some(InstrumentFamily::Interconnect);
                    let is_interface = fam == Some(InstrumentFamily::Interface);
                    // Classify base pin side strictly by InstrumentFamily so switching
                    // InstrumentType (Standard / DUT / Reference / Auxiliary) never jumps terminals.
                    let is_source_side = matches!(
                        fam,
                        Some(
                            InstrumentFamily::Calibrator
                                | InstrumentFamily::Source
                                | InstrumentFamily::Smu
                                | InstrumentFamily::FixedPointStandard
                        )
                    );
                    let has_rear_ports = terms
                        .iter()
                        .any(|t| t.to_ascii_uppercase().starts_with("REAR_"));
                    let rot_deg = node.port_rotation_deg;

                    let mut left_terms: Vec<&String> = Vec::new();
                    let mut top_terms: Vec<&String> = Vec::new();
                    let mut right_terms: Vec<&String> = Vec::new();
                    let mut bottom_terms: Vec<&String> = Vec::new();

                    for t in &terms {
                        let base_side = if is_interconnect {
                            if t.starts_with("A_") || t.as_str() == "END_A" {
                                PinSide::Left
                            } else {
                                PinSide::Right
                            }
                        } else {
                            classify_pin_side(t, is_source_side, is_interface, has_rear_ports)
                        };
                        match base_side.rotate_cw(rot_deg) {
                            PinSide::Left => left_terms.push(t),
                            PinSide::Top => top_terms.push(t),
                            PinSide::Right => right_terms.push(t),
                            PinSide::Bottom => bottom_terms.push(t),
                        }
                    }

                    let side_rows = left_terms.len().max(right_terms.len()).max(1);
                    let top_pad_h = if top_terms.is_empty() { 0.0 } else { 28.0 };
                    let bottom_pad_h = if bottom_terms.is_empty() { 14.0 } else { 36.0 };
                    let param_lines_cnt = app
                        .block_diagram
                        .inventory
                        .get(&inst.footprint_id)
                        .map(|f| format_ial_block_param_lines(f).len())
                        .unwrap_or(0);
                    let ial_param_h = (param_lines_cnt as f64) * 13.0;
                    let min_h = (62.0
                        + top_pad_h
                        + ial_param_h
                        + (side_rows as f64) * 19.5
                        + bottom_pad_h)
                        .max(node.height);
                    let horiz_max = top_terms.len().max(bottom_terms.len());
                    let min_w = if has_rear_ports || horiz_max >= 4 {
                        node.width.max(276.0)
                    } else if horiz_max >= 3 || param_lines_cnt > 0 {
                        node.width.max(230.0)
                    } else {
                        node.width
                    };
                    let r = Rect::from_min_size(
                        origin + Vec2::new(node.x as f32 * zoom, node.y as f32 * zoom),
                        Vec2::new(min_w as f32 * zoom, min_h as f32 * zoom),
                    );
                    block_rects.insert(inst.footprint_id.clone(), r);

                    let top_pad = (58.0 + top_pad_h as f32 + ial_param_h as f32) * zoom;
                    let bot_reserve = if bottom_terms.is_empty() {
                        12.0 * zoom
                    } else {
                        34.0 * zoom
                    };
                    let usable_h = (r.height() - top_pad - bot_reserve).max(16.0 * zoom);

                    if !top_terms.is_empty() {
                        let n_t = top_terms.len() as f32;
                        let usable_w = (r.width() - 24.0 * zoom).max(24.0 * zoom);
                        let sp_t = usable_w / n_t;
                        for (t_idx, term) in top_terms.iter().enumerate() {
                            let px = r.left() + 12.0 * zoom + (t_idx as f32 + 0.5) * sp_t;
                            terminal_pos.insert(
                                (inst.footprint_id.clone(), (*term).clone()),
                                Pos2::new(px, r.top()),
                            );
                            terminal_side.insert(
                                (inst.footprint_id.clone(), (*term).clone()),
                                PinSide::Top,
                            );
                        }
                    }
                    if !left_terms.is_empty() {
                        let sp_l = (usable_h / (left_terms.len() as f32))
                            .clamp(14.0 * zoom, 24.0 * zoom);
                        for (t_idx, term) in left_terms.iter().enumerate() {
                            let py = r.top() + top_pad + (t_idx as f32 + 0.5) * sp_l;
                            terminal_pos.insert(
                                (inst.footprint_id.clone(), (*term).clone()),
                                Pos2::new(r.left(), py),
                            );
                            terminal_side.insert(
                                (inst.footprint_id.clone(), (*term).clone()),
                                PinSide::Left,
                            );
                        }
                    }
                    if !right_terms.is_empty() {
                        let sp_r = (usable_h / (right_terms.len() as f32))
                            .clamp(14.0 * zoom, 24.0 * zoom);
                        for (t_idx, term) in right_terms.iter().enumerate() {
                            let py = r.top() + top_pad + (t_idx as f32 + 0.5) * sp_r;
                            terminal_pos.insert(
                                (inst.footprint_id.clone(), (*term).clone()),
                                Pos2::new(r.right(), py),
                            );
                            terminal_side.insert(
                                (inst.footprint_id.clone(), (*term).clone()),
                                PinSide::Right,
                            );
                        }
                    }
                    if !bottom_terms.is_empty() {
                        let n_b = bottom_terms.len() as f32;
                        let usable_w = (r.width() - 24.0 * zoom).max(24.0 * zoom);
                        let sp_b = usable_w / n_b;
                        for (t_idx, term) in bottom_terms.iter().enumerate() {
                            let px = r.left() + 12.0 * zoom + (t_idx as f32 + 0.5) * sp_b;
                            terminal_pos.insert(
                                (inst.footprint_id.clone(), (*term).clone()),
                                Pos2::new(px, r.bottom()),
                            );
                            terminal_side.insert(
                                (inst.footprint_id.clone(), (*term).clone()),
                                PinSide::Bottom,
                            );
                        }
                    }
                }

                let find_pin_near = |pos: Pos2, radius: f32| -> Option<(FootprintId, String, Pos2)> {
                    terminal_pos
                        .iter()
                        .filter_map(|((fp, term), &p)| {
                            let d = p.distance(pos);
                            (d <= radius).then_some((d, fp.clone(), term.clone(), p))
                        })
                        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
                        .map(|(_, fp, term, p)| (fp, term, p))
                };

                let find_block_at = |pos: Pos2| -> Option<FootprintId> {
                    for (fp_id, &r) in block_rects.iter().rev() {
                        if r.contains(pos) {
                            return Some(fp_id.clone());
                        }
                    }
                    None
                };

                // Helper to compute effective rendered waypoints for an edge in screen space,
                // using shared obstacle-avoiding orthogonal routing identical to `.drawio` export.
                let compute_edge_screen_wps = |edge: &NetlistEdge, p1: Pos2, p2: Pos2| -> Vec<Pos2> {
                    if !edge.waypoints.is_empty() {
                        return edge
                            .waypoints
                            .iter()
                            .map(|[wx, wy]| {
                                origin + Vec2::new(*wx as f32 * zoom, *wy as f32 * zoom)
                            })
                            .collect();
                    }
                    let s1 = terminal_side
                        .get(&(edge.from.footprint_id.clone(), edge.from.terminal.clone()))
                        .copied()
                        .unwrap_or(PinSide::Right);
                    let s2 = terminal_side
                        .get(&(edge.to.footprint_id.clone(), edge.to.terminal.clone()))
                        .copied()
                        .unwrap_or(PinSide::Left);
                    let p1_unscaled = [
                        ((p1.x - origin.x) / zoom) as f64,
                        ((p1.y - origin.y) / zoom) as f64,
                    ];
                    let p2_unscaled = [
                        ((p2.x - origin.x) / zoom) as f64,
                        ((p2.y - origin.y) / zoom) as f64,
                    ];
                    let obstacles: Vec<[f64; 4]> = block_rects
                        .iter()
                        .filter(|(fp, _)| {
                            **fp != edge.from.footprint_id && **fp != edge.to.footprint_id
                        })
                        .map(|(_, r)| {
                            [
                                ((r.left() - origin.x) / zoom) as f64 - 14.0,
                                ((r.top() - origin.y) / zoom) as f64 - 14.0,
                                ((r.right() - origin.x) / zoom) as f64 + 14.0,
                                ((r.bottom() - origin.y) / zoom) as f64 + 14.0,
                            ]
                        })
                        .collect();
                    compute_orthogonal_wire_waypoints(
                        p1_unscaled,
                        s1,
                        p2_unscaled,
                        s2,
                        edge.from.footprint_id == edge.to.footprint_id,
                        &obstacles,
                        20.0,
                    )
                    .into_iter()
                    .map(|[wx, wy]| origin + Vec2::new(wx as f32 * zoom, wy as f32 * zoom))
                    .collect()
                };

                // Helper to compute a wire's label text, screen position, and hit-test rect.
                let compute_wire_label_layout =
                    |edge: &NetlistEdge, p1: Pos2, p2: Pos2, wps: &[Pos2], is_new_connect: bool| {
                        let is_guard = edge.signal_role == SignalRole::Guard;
                        let lbl = edge.label.clone().unwrap_or_else(|| {
                            if is_guard {
                                "GUARD (1-end float)".to_string()
                            } else {
                                edge.signal_role.pps_code().to_string()
                            }
                        });
                        let tag = if is_new_connect {
                            format!("+ {lbl}")
                        } else {
                            lbl
                        };
                        let base_pos = if wps.len() >= 2 {
                            let mid = wps.len() / 2;
                            let a = wps[mid - 1];
                            let b = wps[mid];
                            Pos2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5 - 8.0 * zoom)
                        } else if let Some(&mid_wp) = wps.first() {
                            Pos2::new(mid_wp.x, mid_wp.y - 10.0 * zoom)
                        } else {
                            Pos2::new((p1.x + p2.x) * 0.5, (p1.y + p2.y) * 0.5 - 8.0 * zoom)
                        };
                        let off = edge.label_offset.unwrap_or([0, 0]);
                        let label_pos =
                            base_pos + Vec2::new(off[0] as f32 * zoom, off[1] as f32 * zoom);
                        let font_sz = (10.0 * zoom).clamp(8.0, 13.0);
                        let est_w = (tag.chars().count() as f32 * font_sz * 0.62)
                            .max(36.0 * zoom)
                            + 10.0 * zoom;
                        let est_h = (font_sz + 6.0 * zoom).max(16.0);
                        let rect = Rect::from_center_size(label_pos, Vec2::new(est_w, est_h));
                        (tag, label_pos, rect, font_sz)
                    };

                let connect_ids: Vec<&str> = active_diff
                    .map(|d| d.edges_to_connect.iter().map(|e| e.id.as_str()).collect())
                    .unwrap_or_default();

                let find_wire_label_at = |edges: &[NetlistEdge], pos: Pos2| -> Option<String> {
                    for edge in edges.iter().rev() {
                        let (Some(&p1), Some(&p2)) = (
                            terminal_pos
                                .get(&(edge.from.footprint_id.clone(), edge.from.terminal.clone())),
                            terminal_pos
                                .get(&(edge.to.footprint_id.clone(), edge.to.terminal.clone())),
                        ) else {
                            continue;
                        };
                        let wps = compute_edge_screen_wps(edge, p1, p2);
                        let is_new = connect_ids.contains(&edge.id.as_str());
                        let (_, _, rect, _) = compute_wire_label_layout(edge, p1, p2, &wps, is_new);
                        if rect.expand(3.0).contains(pos) {
                            return Some(edge.id.clone());
                        }
                    }
                    None
                };

                // Helper to locate a wire edge near `pos` (either an existing pivot or the nearest
                // polyline segment index `0..=waypoints.len()`, so dragging any segment to the left,
                // right, or between existing pivots inserts the new pivot in place like draw.io).
                #[derive(Clone, Copy)]
                enum WireHit {
                    ExistingPivot(usize),
                    SegmentInsertAt(usize),
                }
                let find_wire_near =
                    |edges: &[NetlistEdge], pos: Pos2, radius: f32| -> Option<(String, WireHit)> {
                        let mut best_seg: Option<(String, usize, f32)> = None;
                        for edge in edges {
                            let (Some(&p1), Some(&p2)) = (
                                terminal_pos.get(&(
                                    edge.from.footprint_id.clone(),
                                    edge.from.terminal.clone(),
                                )),
                                terminal_pos
                                    .get(&(edge.to.footprint_id.clone(), edge.to.terminal.clone())),
                            ) else {
                                continue;
                            };
                            let wps = compute_edge_screen_wps(edge, p1, p2);
                            if !edge.waypoints.is_empty() {
                                for (wi, &wp) in wps.iter().enumerate() {
                                    if wp.distance(pos) <= radius * 1.15 {
                                        return Some((edge.id.clone(), WireHit::ExistingPivot(wi)));
                                    }
                                }
                            }
                            if let Some((seg_idx, dist)) =
                                find_nearest_segment_index(p1, &wps, p2, pos, radius)
                            {
                                let insert_idx = if edge.waypoints.is_empty() {
                                    0
                                } else {
                                    seg_idx
                                };
                                if best_seg.as_ref().map_or(true, |(_, _, bd)| dist < *bd) {
                                    best_seg = Some((edge.id.clone(), insert_idx, dist));
                                }
                            }
                        }
                        best_seg.map(|(eid, seg_idx, _)| (eid, WireHit::SegmentInsertAt(seg_idx)))
                    };

                let mut netlist_or_bench_changed = false;

                // Show grab cursor when hovering or dragging a movable wire text label.
                if app.block_diagram.dragging_wire_label.is_some() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                } else if let Some(hpos) = response.hover_pos() {
                    if find_wire_label_at(&app.block_diagram.active_netlist.edges, hpos).is_some() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                    }
                }

                // Handle pointer drag: pin drag => manual wiring; wire label drag => move wire label;
                // block drag => move block; wire segment drag => create/move rounded-corner pivot!
                const GRID_SNAP: f64 = 20.0;
                if response.drag_started_by(egui::PointerButton::Primary) {
                    let start_pos = ui
                        .input(|i| i.pointer.press_origin())
                        .or_else(|| response.interact_pointer_pos());
                    if let Some(pos) = start_pos {
                        app.block_diagram.dragging_footprint = None;
                        app.block_diagram.dragging_wire_pivot = None;
                        app.block_diagram.dragging_wire_label = None;
                        app.block_diagram.dragging_wire_label_start_pos = None;
                        app.block_diagram.wiring_from = None;
                        if let Some((pin_fp, pin_term, _)) = find_pin_near(pos, 18.0 * zoom) {
                            app.block_diagram.wiring_from = Some((pin_fp.clone(), pin_term));
                            app.block_diagram.selected_footprint = Some(pin_fp);
                            app.block_diagram.selected_edge_id = None;
                        } else if let Some(edge_id) =
                            find_wire_label_at(&app.block_diagram.active_netlist.edges, pos)
                        {
                            let init_off = app
                                .block_diagram
                                .active_netlist
                                .edges
                                .iter()
                                .find(|e| e.id == edge_id)
                                .and_then(|e| e.label_offset)
                                .unwrap_or([0, 0]);
                            app.block_diagram.dragging_wire_label = Some(edge_id.clone());
                            app.block_diagram.dragging_wire_label_start_pos = Some(pos);
                            app.block_diagram.dragging_wire_label_start_offset = init_off;
                            app.block_diagram.selected_edge_id = Some(edge_id);
                            app.block_diagram.selected_footprint = None;
                        } else if let Some(fp_id) = find_block_at(pos) {
                            app.block_diagram.dragging_footprint = Some(fp_id.clone());
                            app.block_diagram.selected_footprint = Some(fp_id);
                            app.block_diagram.selected_edge_id = None;
                        } else if let Some((edge_id, wire_hit)) = find_wire_near(
                            &app.block_diagram.active_netlist.edges,
                            pos,
                            14.0 * zoom,
                        ) {
                            let gx = (((pos.x - origin.x) / zoom) as f64 / GRID_SNAP).round()
                                * GRID_SNAP;
                            let gy = (((pos.y - origin.y) / zoom) as f64 / GRID_SNAP).round()
                                * GRID_SNAP;
                            let canvas_pt = [gx as i32, gy as i32];
                            if let Some(edge) = app
                                .block_diagram
                                .active_netlist
                                .edges
                                .iter_mut()
                                .find(|e| e.id == edge_id)
                            {
                                let wp_idx = match wire_hit {
                                    WireHit::ExistingPivot(i) => i,
                                    WireHit::SegmentInsertAt(seg_idx) => {
                                        let insert_at = seg_idx.min(edge.waypoints.len());
                                        edge.waypoints.insert(insert_at, canvas_pt);
                                        insert_at
                                    }
                                };
                                app.block_diagram.dragging_wire_pivot =
                                    Some((edge_id.clone(), wp_idx));
                                app.block_diagram.selected_edge_id = Some(edge_id);
                                app.block_diagram.selected_footprint = None;
                                app.block_diagram.user_customized = true;
                            }
                        }
                    }
                }
                if response.dragged_by(egui::PointerButton::Primary)
                    && app.block_diagram.wiring_from.is_none()
                {
                    if let (Some(ref edge_id), Some(start_pos), Some(pos)) = (
                        app.block_diagram.dragging_wire_label.clone(),
                        app.block_diagram.dragging_wire_label_start_pos,
                        response.interact_pointer_pos(),
                    ) {
                        let [sx, sy] = app.block_diagram.dragging_wire_label_start_offset;
                        let dx = sx + ((pos.x - start_pos.x) / zoom).round() as i32;
                        let dy = sy + ((pos.y - start_pos.y) / zoom).round() as i32;
                        if let Some(edge) = app
                            .block_diagram
                            .active_netlist
                            .edges
                            .iter_mut()
                            .find(|e| &e.id == edge_id)
                        {
                            edge.label_offset = Some([dx, dy]);
                            app.block_diagram.user_customized = true;
                        }
                    } else if let Some((ref edge_id, wp_idx)) =
                        app.block_diagram.dragging_wire_pivot
                    {
                        if let Some(pos) = response.interact_pointer_pos() {
                            if let Some(edge) = app
                                .block_diagram
                                .active_netlist
                                .edges
                                .iter_mut()
                                .find(|e| &e.id == edge_id)
                            {
                                if let Some(wp) = edge.waypoints.get_mut(wp_idx) {
                                    let gx =
                                        (((pos.x - origin.x) / zoom) as f64 / GRID_SNAP).round()
                                            * GRID_SNAP;
                                    let gy =
                                        (((pos.y - origin.y) / zoom) as f64 / GRID_SNAP).round()
                                            * GRID_SNAP;
                                    wp[0] = gx as i32;
                                    wp[1] = gy as i32;
                                    app.block_diagram.user_customized = true;
                                }
                            }
                        }
                    } else if let Some(ref drag_fp) = app.block_diagram.dragging_footprint {
                        let delta = response.drag_delta() / zoom;
                        if let Some(node) = app
                            .block_diagram
                            .active_netlist
                            .nodes
                            .iter_mut()
                            .find(|n| &n.footprint_id == drag_fp)
                        {
                            node.x = (node.x + delta.x as f64).max(20.0);
                            node.y = (node.y + delta.y as f64).max(20.0);
                            app.block_diagram.user_customized = true;
                        }
                    }
                }
                if response.drag_stopped_by(egui::PointerButton::Primary) {
                    if let Some(ref drag_fp) = app.block_diagram.dragging_footprint {
                        if let Some(node) = app
                            .block_diagram
                            .active_netlist
                            .nodes
                            .iter_mut()
                            .find(|n| &n.footprint_id == drag_fp)
                        {
                            node.x = ((node.x / GRID_SNAP).round() * GRID_SNAP).max(20.0);
                            node.y = ((node.y / GRID_SNAP).round() * GRID_SNAP).max(20.0);
                        }
                    }
                    if let Some((from_fp, from_term)) = app.block_diagram.wiring_from.take() {
                        if let Some(pos) = response
                            .interact_pointer_pos()
                            .or_else(|| ui.ctx().pointer_latest_pos())
                        {
                            if let Some((to_fp, to_term, _)) = find_pin_near(pos, 20.0 * zoom) {
                                match app
                                    .block_diagram
                                    .connect_ports(from_fp, from_term, to_fp, to_term)
                                {
                                    Ok(msg) => {
                                        app.block_diagram.status_banner = Some((false, msg));
                                        netlist_or_bench_changed = true;
                                    }
                                    Err(err) => {
                                        app.block_diagram.status_banner = Some((true, err));
                                    }
                                }
                            }
                        }
                    }
                    app.block_diagram.dragging_footprint = None;
                    app.block_diagram.dragging_wire_pivot = None;
                    app.block_diagram.dragging_wire_label = None;
                    app.block_diagram.dragging_wire_label_start_pos = None;
                }
                if response.clicked() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        app.block_diagram.selected_footprints.clear();
                        if let Some(eid) =
                            find_wire_label_at(&app.block_diagram.active_netlist.edges, pos)
                        {
                            app.block_diagram.selected_edge_id = Some(eid);
                            app.block_diagram.selected_footprint = None;
                        } else if let Some(hit) = find_block_at(pos) {
                            app.block_diagram.selected_footprint = Some(hit);
                            app.block_diagram.selected_edge_id = None;
                        } else if let Some((eid, _)) = find_wire_near(
                            &app.block_diagram.active_netlist.edges,
                            pos,
                            12.0 * zoom,
                        ) {
                            app.block_diagram.selected_edge_id = Some(eid);
                            app.block_diagram.selected_footprint = None;
                        } else {
                            app.block_diagram.selected_footprint = None;
                            app.block_diagram.selected_edge_id = None;
                        }
                    }
                }
                // Right-click drag marquee selection box (like draw.io)
                if response.drag_started_by(egui::PointerButton::Secondary) {
                    if let Some(pos) = response.interact_pointer_pos() {
                        app.block_diagram.marquee_select_origin = Some(pos);
                        app.block_diagram.selected_footprints.clear();
                    }
                }
                if response.dragged_by(egui::PointerButton::Secondary) {
                    if let (Some(start), Some(cur)) = (
                        app.block_diagram.marquee_select_origin,
                        response.interact_pointer_pos(),
                    ) {
                        let sel_rect = Rect::from_two_pos(start, cur);
                        app.block_diagram.selected_footprints = block_rects
                            .iter()
                            .filter_map(|(fp_id, &br)| {
                                sel_rect.intersects(br).then_some(fp_id.clone())
                            })
                            .collect();
                        if let Some(first) = app.block_diagram.selected_footprints.first() {
                            app.block_diagram.selected_footprint = Some(first.clone());
                            app.block_diagram.selected_edge_id = None;
                        }
                    }
                }
                if response.drag_stopped_by(egui::PointerButton::Secondary) {
                    app.block_diagram.marquee_select_origin = None;
                }
                // Keyboard Delete removes currently selected wire or instrument block(s)
                if !ui.ctx().wants_keyboard_input()
                    && ui.input(|i| i.key_pressed(egui::Key::Delete))
                {
                    if let Some(eid) = app.block_diagram.selected_edge_id.take() {
                        app.block_diagram
                            .active_netlist
                            .edges
                            .retain(|e| e.id != eid);
                        app.block_diagram.user_customized = true;
                        app.block_diagram.status_banner =
                            Some((false, format!("Deleted wire {eid}.")));
                        netlist_or_bench_changed = true;
                    } else if !app.block_diagram.selected_footprints.is_empty() {
                        let to_del =
                            std::mem::take(&mut app.block_diagram.selected_footprints);
                        let count = to_del.len();
                        for fp_id in to_del {
                            app.block_diagram.remove_footprint(&fp_id);
                        }
                        app.block_diagram.status_banner = Some((
                            false,
                            format!("Deleted {count} selected element(s) from Block Diagram."),
                        ));
                        netlist_or_bench_changed = true;
                    } else if let Some(fp_id) = app.block_diagram.selected_footprint.take() {
                        app.block_diagram.remove_footprint(&fp_id);
                        app.block_diagram.status_banner = Some((
                            false,
                            format!(
                                "Deleted {} from Block Diagram.",
                                display_footprint_id(fp_id.as_str())
                            ),
                        ));
                        netlist_or_bench_changed = true;
                    }
                }
                if response.secondary_clicked() {
                    if let Some(pos) = response.interact_pointer_pos() {
                        if let Some(eid) =
                            find_wire_label_at(&app.block_diagram.active_netlist.edges, pos)
                        {
                            app.block_diagram.selected_edge_id = Some(eid.clone());
                            app.block_diagram.selected_footprint = None;
                            app.block_diagram.context_menu_target =
                                Some(BlockDiagramContextTarget::Wire(eid));
                        } else if let Some(fp_id) = find_block_at(pos) {
                            app.block_diagram.selected_footprint = Some(fp_id.clone());
                            app.block_diagram.selected_edge_id = None;
                            app.block_diagram.context_menu_target =
                                Some(BlockDiagramContextTarget::Instrument(fp_id));
                        } else if let Some((eid, _)) = find_wire_near(
                            &app.block_diagram.active_netlist.edges,
                            pos,
                            16.0 * zoom,
                        ) {
                            app.block_diagram.selected_edge_id = Some(eid.clone());
                            app.block_diagram.context_menu_target =
                                Some(BlockDiagramContextTarget::Wire(eid));
                        } else {
                            app.block_diagram.context_menu_target =
                                Some(BlockDiagramContextTarget::Canvas);
                        }
                    }
                }

                // Draw active point-to-point netlist wires (shared obstacle-avoiding orthogonal
                // routing by default, or user-dragged rounded-corner pivoted polylines).
                // Disconnected wires are intentionally omitted (no ghost dashed disconnect lines).
                for edge in &app.block_diagram.active_netlist.edges {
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
                    let is_bus = edge.signal_role == SignalRole::InterfaceBus;
                    let (base_col, sec_col) = effective_wire_colors(edge, pal.is_dark);
                    let stroke_w = if is_bus {
                        if is_selected { 2.4 } else { 1.4 }
                    } else if is_selected {
                        4.0
                    } else if is_new_connect {
                        3.4
                    } else {
                        2.5
                    };

                    let wps = compute_edge_screen_wps(edge, p1, p2);

                    let is_guard = edge.signal_role == SignalRole::Guard;
                    // For guarded shields, terminate the shield cleanly short of the destination
                    // pin with a floating-end bar to show single-ended guarding (no ground loop).
                    let draw_p2 = if is_guard {
                        let last_anchor = wps.last().copied().unwrap_or(p1);
                        let dir = p2 - last_anchor;
                        let len = dir.length();
                        if len > 18.0 * zoom {
                            p2 - dir.normalized() * (14.0 * zoom)
                        } else {
                            p2
                        }
                    } else {
                        p2
                    };

                    draw_direct_or_pivoted_wire(
                        &painter,
                        p1,
                        draw_p2,
                        &wps,
                        base_col,
                        sec_col,
                        stroke_w,
                        is_guard,
                        pal.is_dark,
                    );

                    if is_guard {
                        // Draw perpendicular open-shield termination bar on the floating end
                        // + dashed guard ring around the guarded HI/LO signal pair midpoint.
                        let last_anchor = wps.last().copied().unwrap_or(p1);
                        let dir = (draw_p2 - last_anchor).normalized();
                        let perp = Vec2::new(-dir.y, dir.x);
                        let bar_half = 5.5 * zoom;
                        painter.line_segment(
                            [draw_p2 - perp * bar_half, draw_p2 + perp * bar_half],
                            Stroke::new(stroke_w.max(2.0), base_col),
                        );
                        painter.circle_stroke(
                            draw_p2 + dir * (4.0 * zoom),
                            2.5 * zoom,
                            Stroke::new(1.5_f32, base_col),
                        );
                        // Draw a guard ring around the midpoint of matching HI/LO leads between
                        // the same pair of instruments so guarded test connections are unmistakable.
                        let mut hi_lo_mids: Vec<Pos2> = Vec::new();
                        for sig in &app.block_diagram.active_netlist.edges {
                            if matches!(
                                sig.signal_role,
                                SignalRole::ForceHi
                                    | SignalRole::ForceLo
                                    | SignalRole::SenseHi
                                    | SignalRole::SenseLo
                            ) && ((sig.from.footprint_id == edge.from.footprint_id
                                && sig.to.footprint_id == edge.to.footprint_id)
                                || (sig.from.footprint_id == edge.to.footprint_id
                                    && sig.to.footprint_id == edge.from.footprint_id))
                            {
                                if let (Some(&sp1), Some(&sp2)) = (
                                    terminal_pos
                                        .get(&(sig.from.footprint_id.clone(), sig.from.terminal.clone())),
                                    terminal_pos
                                        .get(&(sig.to.footprint_id.clone(), sig.to.terminal.clone())),
                                ) {
                                    hi_lo_mids.push(Pos2::new(
                                        (sp1.x + sp2.x) * 0.5,
                                        (sp1.y + sp2.y) * 0.5,
                                    ));
                                }
                            }
                        }
                        if !hi_lo_mids.is_empty() {
                            let min_y = hi_lo_mids
                                .iter()
                                .map(|p| p.y)
                                .fold(f32::INFINITY, f32::min);
                            let max_y = hi_lo_mids
                                .iter()
                                .map(|p| p.y)
                                .fold(f32::NEG_INFINITY, f32::max);
                            let cx = hi_lo_mids.iter().map(|p| p.x).sum::<f32>()
                                / hi_lo_mids.len() as f32;
                            let cy = (min_y + max_y) * 0.5;
                            let rx = 10.0 * zoom;
                            let ry = ((max_y - min_y) * 0.5 + 10.0 * zoom).max(14.0 * zoom);
                            let ring_segs = 24usize;
                            for k in 0..ring_segs {
                                if k % 2 == 1 {
                                    continue;
                                }
                                let a0 = (k as f32 / ring_segs as f32) * std::f32::consts::TAU;
                                let a1 =
                                    ((k + 1) as f32 / ring_segs as f32) * std::f32::consts::TAU;
                                painter.line_segment(
                                    [
                                        Pos2::new(cx + rx * a0.cos(), cy + ry * a0.sin()),
                                        Pos2::new(cx + rx * a1.cos(), cy + ry * a1.sin()),
                                    ],
                                    Stroke::new(1.8_f32, base_col),
                                );
                            }
                        }
                    }

                    let (tag, label_pos, label_rect, font_sz) =
                        compute_wire_label_layout(edge, p1, p2, &wps, is_new_connect);
                    let is_dragging_lbl =
                        app.block_diagram.dragging_wire_label.as_deref() == Some(edge.id.as_str());
                    let is_hovered_lbl = response
                        .hover_pos()
                        .is_some_and(|hp| label_rect.expand(3.0).contains(hp));
                    let lbl_bg = if pal.is_dark {
                        Color32::from_rgba_unmultiplied(15, 23, 42, 205)
                    } else {
                        Color32::from_rgba_unmultiplied(248, 250, 252, 220)
                    };
                    painter.rect_filled(label_rect, CornerRadius::same(4), lbl_bg);
                    if is_dragging_lbl || is_selected || is_hovered_lbl {
                        painter.rect_stroke(
                            label_rect,
                            CornerRadius::same(4),
                            Stroke::new(
                                if is_dragging_lbl || is_selected {
                                    1.4_f32
                                } else {
                                    1.0_f32
                                },
                                if is_dragging_lbl || is_selected {
                                    base_col
                                } else {
                                    pal.border
                                },
                            ),
                            StrokeKind::Inside,
                        );
                    }
                    painter.text(
                        label_pos,
                        Align2::CENTER_CENTER,
                        tag,
                        FontId::monospace(font_sz),
                        if is_new_connect {
                            pal.good
                        } else if is_bus || edge.custom_color.is_some() {
                            base_col
                        } else {
                            pal.text_primary
                        },
                    );
                }

                // Draw all instrument, interface, and interconnect blocks + fixed predefined pins.
                for inst in &all_blocks {
                    let Some(&r) = block_rects.get(&inst.footprint_id) else {
                        continue;
                    };
                    let fp = app.block_diagram.inventory.get(&inst.footprint_id);
                    let fam = fp.map(|f| f.family);
                    let (mut fill, mut stroke_col, mut badge_col) = match (fam, pal.is_dark) {
                        (Some(InstrumentFamily::Interface), true) => (
                            Color32::from_rgb(46, 38, 18),
                            Color32::from_rgb(245, 197, 66),
                            Color32::from_rgb(180, 128, 10),
                        ),
                        (Some(InstrumentFamily::Interface), false) => (
                            Color32::from_rgb(254, 249, 195),
                            Color32::from_rgb(180, 128, 10),
                            Color32::from_rgb(161, 98, 7),
                        ),
                        (Some(InstrumentFamily::Interconnect), true) => (
                            Color32::from_rgb(22, 42, 52),
                            Color32::from_rgb(56, 189, 248),
                            Color32::from_rgb(14, 116, 144),
                        ),
                        (Some(InstrumentFamily::Interconnect), false) => (
                            Color32::from_rgb(224, 242, 254),
                            Color32::from_rgb(14, 116, 144),
                            Color32::from_rgb(14, 116, 144),
                        ),
                        _ => instrument_type_colors(inst.instrument_type, pal.is_dark),
                    };
                    if !inst.enabled {
                        fill = fill.gamma_multiply(0.45);
                        stroke_col = Color32::from_rgb(100, 116, 139);
                        badge_col = Color32::from_rgb(71, 85, 105);
                    }
                    let is_selected = app.block_diagram.selected_footprint.as_ref()
                        == Some(&inst.footprint_id)
                        || app
                            .block_diagram
                            .selected_footprints
                            .contains(&inst.footprint_id);

                    painter.rect_filled(r, CornerRadius::same(8), fill);
                    painter.rect_stroke(
                        r,
                        CornerRadius::same(8),
                        Stroke::new(if is_selected { 2.8_f32 } else { 1.6_f32 }, stroke_col),
                        StrokeKind::Inside,
                    );

                    // Reserve dedicated top clearance when ports are rotated to the top side so
                    // top pins and labels never overlap the role header or instrument title.
                    let has_top_pins = terminal_side
                        .iter()
                        .any(|((fp_k, _), &s)| fp_k == &inst.footprint_id && s == PinSide::Top);
                    let hdr_y_off = if has_top_pins { 26.0 * zoom } else { 0.0 };

                    // Top role header bar
                    let hdr_rect = Rect::from_min_size(
                        Pos2::new(r.left(), r.top() + hdr_y_off),
                        Vec2::new(r.width(), 24.0 * zoom),
                    );
                    painter.rect_filled(hdr_rect, CornerRadius::same(6), badge_col);
                    let role_txt = if inst.enabled {
                        format!(
                            "{} • {}",
                            inst.instrument_type.label(),
                            fp.map(|f| f.family.label()).unwrap_or("Instrument")
                        )
                    } else {
                        format!(
                            "DISABLED • {} • {}",
                            inst.instrument_type.label(),
                            fp.map(|f| f.family.label()).unwrap_or("Instrument")
                        )
                    };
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
                        Pos2::new(r.left() + 10.0 * zoom, r.top() + hdr_y_off + 34.0 * zoom),
                        Align2::LEFT_CENTER,
                        title,
                        FontId::proportional((13.0 * zoom).clamp(10.0, 16.0)),
                        pal.text_primary,
                    );

                    let meta_line = fp
                        .map(|f| {
                            let clean_id = display_footprint_id(f.footprint_id.as_str());
                            if f.serial_number.trim().is_empty() {
                                clean_id.to_string()
                            } else {
                                format!("{clean_id} • S/N {}", f.serial_number)
                            }
                        })
                        .unwrap_or_else(|| {
                            display_footprint_id(inst.footprint_id.as_str()).to_string()
                        });
                    painter.text(
                        Pos2::new(r.left() + 10.0 * zoom, r.top() + hdr_y_off + 47.0 * zoom),
                        Align2::LEFT_CENTER,
                        meta_line,
                        FontId::monospace((9.5 * zoom).clamp(8.0, 12.0)),
                        pal.text_secondary,
                    );

                    // Compact IAL parameter lines (e.g. Fixed Point Standard nominal/calibrated/uncertainty/TC,
                    // Interconnect wire/length/resistance, or user notes)
                    if let Some(f) = fp {
                        for (line_idx, p_line) in
                            format_ial_block_param_lines(f).into_iter().enumerate()
                        {
                            let y_pos = r.top()
                                + hdr_y_off
                                + (60.0 + (line_idx as f32) * 13.0) * zoom;
                            painter.text(
                                Pos2::new(r.left() + 10.0 * zoom, y_pos),
                                Align2::LEFT_CENTER,
                                p_line,
                                FontId::monospace((9.0 * zoom).clamp(7.5, 11.5)),
                                pal.accent_fg(),
                            );
                        }
                    }

                    // Fixed always-visible predefined terminal binding posts
                    let terms = predefined_terminals_for_footprint(
                        &app.block_diagram.active_netlist,
                        &inst.footprint_id,
                        &app.block_diagram.inventory,
                        &app.driver_registry,
                    );
                    for term in &terms {
                        if let Some(&pin_pos) =
                            terminal_pos.get(&(inst.footprint_id.clone(), term.clone()))
                        {
                            let pin_side = terminal_side
                                .get(&(inst.footprint_id.clone(), term.clone()))
                                .copied()
                                .unwrap_or(PinSide::Left);
                            let connected = app.block_diagram.active_netlist.edges.iter().any(|e| {
                                (e.from.footprint_id == inst.footprint_id
                                    && &e.from.terminal == term)
                                    || (e.to.footprint_id == inst.footprint_id
                                        && &e.to.terminal == term)
                            });
                            let hovered_pin = ui
                                .ctx()
                                .pointer_latest_pos()
                                .is_some_and(|p| p.distance(pin_pos) <= 13.0 * zoom);
                            let is_wire_origin = app
                                .block_diagram
                                .wiring_from
                                .as_ref()
                                .is_some_and(|(fp, t)| fp == &inst.footprint_id && t == term);
                            let pin_radius = if hovered_pin || is_wire_origin {
                                7.0 * zoom
                            } else {
                                5.0 * zoom
                            };
                            let pin_col = if is_wire_origin || (hovered_pin && app.block_diagram.wiring_from.is_some()) {
                                pal.good
                            } else if hovered_pin {
                                pal.accent
                            } else if connected {
                                stroke_col
                            } else {
                                Color32::from_rgb(100, 116, 139)
                            };
                            painter.circle_filled(pin_pos, pin_radius, pin_col);
                            painter.circle_stroke(
                                pin_pos,
                                pin_radius,
                                Stroke::new(1.2_f32, Color32::from_rgb(15, 23, 42)),
                            );
                            let (lbl_pos, lbl_align) = match pin_side {
                                PinSide::Right => (
                                    Pos2::new(pin_pos.x - 9.0 * zoom, pin_pos.y),
                                    Align2::RIGHT_CENTER,
                                ),
                                PinSide::Left => (
                                    Pos2::new(pin_pos.x + 9.0 * zoom, pin_pos.y),
                                    Align2::LEFT_CENTER,
                                ),
                                PinSide::Top => (
                                    Pos2::new(pin_pos.x, pin_pos.y + 9.0 * zoom),
                                    Align2::CENTER_TOP,
                                ),
                                PinSide::Bottom => (
                                    Pos2::new(pin_pos.x, pin_pos.y - 9.0 * zoom),
                                    Align2::CENTER_BOTTOM,
                                ),
                            };
                            painter.text(
                                lbl_pos,
                                lbl_align,
                                term,
                                FontId::monospace((9.5 * zoom).clamp(7.5, 12.5)),
                                if connected {
                                    pal.text_primary
                                } else {
                                    pal.text_secondary
                                },
                            );
                        }
                    }
                }

                // Draw live rubber-band wire preview while dragging from a terminal pin.
                if let Some((ref from_fp, ref from_term)) = app.block_diagram.wiring_from {
                    if let (Some(&p1), Some(cursor)) = (
                        terminal_pos.get(&(from_fp.clone(), from_term.clone())),
                        ui.ctx().pointer_latest_pos(),
                    ) {
                        let snapped = find_pin_near(cursor, 16.0 * zoom);
                        let p2 = snapped.as_ref().map(|(_, _, p)| *p).unwrap_or(cursor);
                        let mid_x = (p1.x + p2.x) * 0.5;
                        let wire_col = if snapped.is_some() {
                            pal.good
                        } else {
                            pal.accent
                        };
                        draw_routed_wire(&painter, p1, p2, mid_x, wire_col, 3.0, false);
                        if let Some((ref to_fp, ref to_term, _)) = snapped {
                            painter.text(
                                Pos2::new(mid_x, (p1.y + p2.y) * 0.5 - 10.0 * zoom),
                                Align2::CENTER_CENTER,
                                format!(
                                    "Connect {from_term} -> {}:{to_term}",
                                    display_footprint_id(to_fp.as_str())
                                ),
                                FontId::monospace(11.0 * zoom),
                                pal.good,
                            );
                        }
                    }
                }

                // Draw right-click drag marquee selection box (draw.io style)
                if let (Some(start), Some(cur)) = (
                    app.block_diagram.marquee_select_origin,
                    ui.ctx().pointer_latest_pos(),
                ) {
                    let sel_rect = Rect::from_two_pos(start, cur);
                    painter.rect_filled(
                        sel_rect,
                        CornerRadius::same(2),
                        pal.accent.gamma_multiply(0.14),
                    );
                    painter.rect_stroke(
                        sel_rect,
                        CornerRadius::same(2),
                        Stroke::new(1.4_f32, pal.accent),
                        StrokeKind::Inside,
                    );
                }

                // Subtle interaction hint along the bottom edge of the canvas
                painter.text(
                    Pos2::new(rect.center().x, rect.bottom() - 16.0),
                    Align2::CENTER_CENTER,
                    "Drag pin-to-pin to wire • Drag wire to bend • Right-drag to box-select • Delete key removes selection • Right-click to edit",
                    FontId::proportional(11.5),
                    pal.text_secondary,
                );

                // Right-click context menu on Instrument / Wire / Canvas
                let ctx_target = app
                    .block_diagram
                    .context_menu_target
                    .clone()
                    .unwrap_or(BlockDiagramContextTarget::Canvas);
                response.context_menu(|ui| match ctx_target {
                    BlockDiagramContextTarget::Instrument(ref fp_id) => {
                        let fp_tag = app
                            .block_diagram
                            .inventory
                            .get(fp_id)
                            .map(|f| f.display_tag.clone())
                            .unwrap_or_else(|| fp_id.as_str().to_string());
                        let fp_sn = app
                            .block_diagram
                            .inventory
                            .get(fp_id)
                            .map(|f| f.serial_number.clone())
                            .unwrap_or_default();
                        let (is_enabled, cur_role) = app
                            .block_diagram
                            .bench_setup
                            .instances
                            .iter()
                            .find(|i| &i.footprint_id == fp_id)
                            .map(|i| (i.enabled, i.instrument_type))
                            .unwrap_or((true, InstrumentType::Auxiliary));

                        ui.label(
                            RichText::new(format!(
                                "{fp_tag} ({})",
                                display_footprint_id(fp_id.as_str())
                            ))
                            .strong(),
                        );
                        ui.separator();

                        if ui.button("Rotate Ports (90°)").clicked() {
                            if let Some(node) = app
                                .block_diagram
                                .active_netlist
                                .nodes
                                .iter_mut()
                                .find(|n| &n.footprint_id == fp_id)
                            {
                                node.port_rotation_deg = (node.port_rotation_deg + 90) % 360;
                                app.block_diagram.user_customized = true;
                            }
                            ui.close_menu();
                        }
                        if ui.button("Rename Footprint…").clicked() {
                            app.block_diagram.edit_modal = Some(FootprintEditModal::Rename {
                                footprint_id: fp_id.clone(),
                                buffer: fp_tag,
                            });
                            ui.close_menu();
                        }
                        if ui.button("Assign Serial Number…").clicked() {
                            app.block_diagram.edit_modal = Some(FootprintEditModal::Serial {
                                footprint_id: fp_id.clone(),
                                buffer: fp_sn,
                            });
                            ui.close_menu();
                        }
                        let toggle_lbl = if is_enabled {
                            "Disable Instrument"
                        } else {
                            "Enable Instrument"
                        };
                        if ui.button(toggle_lbl).clicked() {
                            app.block_diagram.set_footprint_enabled(fp_id, !is_enabled);
                            netlist_or_bench_changed = true;
                            ui.close_menu();
                        }
                        ui.menu_button(
                            format!("Instrument Type ({})", cur_role.label()),
                            |ui| {
                                for role in [
                                    InstrumentType::Dut,
                                    InstrumentType::MeasurementReference,
                                    InstrumentType::Standard,
                                    InstrumentType::Auxiliary,
                                ] {
                                    if ui
                                        .selectable_label(cur_role == role, role.label())
                                        .clicked()
                                    {
                                        app.block_diagram.set_footprint_type(fp_id, role);
                                        netlist_or_bench_changed = true;
                                        ui.close_menu();
                                    }
                                }
                            },
                        );
                        ui.separator();
                        if ui.button("Disconnect All Wires on This Instrument").clicked() {
                            let before = app.block_diagram.active_netlist.edges.len();
                            app.block_diagram.active_netlist.edges.retain(|e| {
                                &e.from.footprint_id != fp_id && &e.to.footprint_id != fp_id
                            });
                            if app.block_diagram.active_netlist.edges.len() != before {
                                app.block_diagram.user_customized = true;
                                netlist_or_bench_changed = true;
                            }
                            ui.close_menu();
                        }
                        if ui.button("Remove Block from Diagram").clicked() {
                            app.block_diagram.remove_footprint(fp_id);
                            netlist_or_bench_changed = true;
                            ui.close_menu();
                        }
                    }
                    BlockDiagramContextTarget::Wire(ref edge_id) => {
                        ui.label(RichText::new(format!("Wire {edge_id}")).strong());
                        ui.separator();
                        let mut has_label_offset = false;
                        if let Some(e) = app
                            .block_diagram
                            .active_netlist
                            .edges
                            .iter_mut()
                            .find(|e| &e.id == edge_id)
                        {
                            show_wire_color_picker_ui(
                                ui,
                                e,
                                pal.is_dark,
                                &mut app.block_diagram.user_customized,
                            );
                            has_label_offset = e.label_offset.is_some();
                        }
                        ui.separator();
                        if has_label_offset && ui.button("Reset Label Position").clicked() {
                            if let Some(e) = app
                                .block_diagram
                                .active_netlist
                                .edges
                                .iter_mut()
                                .find(|e| &e.id == edge_id)
                            {
                                e.label_offset = None;
                                app.block_diagram.user_customized = true;
                            }
                            ui.close_menu();
                        }
                        if ui.button("Reset to Auto Orthogonal Route").clicked() {
                            if let Some(e) = app
                                .block_diagram
                                .active_netlist
                                .edges
                                .iter_mut()
                                .find(|e| &e.id == edge_id)
                            {
                                e.waypoints.clear();
                                app.block_diagram.user_customized = true;
                            }
                            ui.close_menu();
                        }
                        if ui.button("Delete Wire").clicked() {
                            app.block_diagram
                                .active_netlist
                                .edges
                                .retain(|e| &e.id != edge_id);
                            app.block_diagram.selected_edge_id = None;
                            app.block_diagram.user_customized = true;
                            netlist_or_bench_changed = true;
                            ui.close_menu();
                        }
                    }
                    BlockDiagramContextTarget::Canvas => {
                        ui.label(RichText::new("Block Diagram").strong());
                        ui.separator();
                        if ui.button("Add Interconnect / Cable Footprint…").clicked() {
                            app.block_diagram.add_interconnect_popup = true;
                            ui.close_menu();
                        }
                        if ui.button("Auto-Arrange Blocks").clicked() {
                            app.block_diagram.auto_arrange();
                            ui.close_menu();
                        }
                        if ui.button("Reset Zoom (100%)").clicked() {
                            app.block_diagram.zoom = 1.0;
                            ui.close_menu();
                        }
                        if ui.button("Clear All Wires").clicked() {
                            app.block_diagram.active_netlist.edges.clear();
                            app.block_diagram.selected_edge_id = None;
                            app.block_diagram.user_customized = true;
                            netlist_or_bench_changed = true;
                            ui.close_menu();
                        }
                        ui.separator();
                        let insp_lbl = if app.block_diagram.show_inspector {
                            "Hide Inspector Panel"
                        } else {
                            "Show Inspector Panel"
                        };
                        if ui.button(insp_lbl).clicked() {
                            app.block_diagram.show_inspector = !app.block_diagram.show_inspector;
                            ui.close_menu();
                        }
                        if ui.button("Export / Import .drawio XML…").clicked() {
                            app.block_diagram.show_path_bar = true;
                            ui.close_menu();
                        }
                    }
                });

                // Render small inline edit modals opened from right-click menu.
                let mut modal_done = false;
                if let Some(ref mut modal) = app.block_diagram.edit_modal.clone() {
                    let title = match modal {
                        FootprintEditModal::Rename { .. } => "Rename Footprint",
                        FootprintEditModal::Serial { .. } => "Assign Serial Number",
                    };
                    let mut open = true;
                    egui::Window::new(title)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                        .open(&mut open)
                        .show(ui.ctx(), |ui| match modal {
                            FootprintEditModal::Rename {
                                footprint_id,
                                buffer,
                            } => {
                                ui.label(format!("Display tag for {footprint_id}:"));
                                let resp = ui.text_edit_singleline(buffer);
                                let enter = resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                ui.horizontal(|ui| {
                                    if ui.button("Save").clicked() || enter {
                                        app.block_diagram
                                            .rename_footprint(footprint_id, buffer.clone());
                                        netlist_or_bench_changed = true;
                                        modal_done = true;
                                    }
                                    if ui.button("Cancel").clicked() {
                                        modal_done = true;
                                    }
                                });
                            }
                            FootprintEditModal::Serial {
                                footprint_id,
                                buffer,
                            } => {
                                ui.label(format!("Serial number for {footprint_id}:"));
                                let resp = ui.text_edit_singleline(buffer);
                                let enter = resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                ui.horizontal(|ui| {
                                    if ui.button("Save").clicked() || enter {
                                        app.block_diagram
                                            .set_footprint_serial(footprint_id, buffer.clone());
                                        netlist_or_bench_changed = true;
                                        modal_done = true;
                                    }
                                    if ui.button("Cancel").clicked() {
                                        modal_done = true;
                                    }
                                });
                            }
                        });
                    if !open || modal_done {
                        app.block_diagram.edit_modal = None;
                    } else {
                        app.block_diagram.edit_modal = Some(modal.clone());
                    }
                }

                if app.block_diagram.add_interconnect_popup {
                    let mut open = true;
                    egui::Window::new("Add Interconnect / Cable Footprint")
                        .collapsible(false)
                        .resizable(false)
                        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                        .open(&mut open)
                        .show(ui.ctx(), |ui| {
                            ui.label("Footprint ID:");
                            ui.text_edit_singleline(&mut app.block_diagram.new_ic_id);
                            ui.label("Display Tag:");
                            ui.text_edit_singleline(&mut app.block_diagram.new_ic_tag);
                            ui.label("Wire / Cable Type:");
                            ui.text_edit_singleline(&mut app.block_diagram.new_ic_wire_type);
                            ui.label("Length [m]:");
                            ui.text_edit_singleline(&mut app.block_diagram.new_ic_length);
                            ui.horizontal(|ui| {
                                if ui.button("Add Interconnect").clicked() {
                                    if let Ok(fp_id) =
                                        FootprintId::new(&app.block_diagram.new_ic_id)
                                    {
                                        let len_m = app
                                            .block_diagram
                                            .new_ic_length
                                            .trim()
                                            .parse::<f64>()
                                            .ok();
                                        app.block_diagram.inventory.upsert(InstrumentFootprint {
                                            footprint_id: fp_id.clone(),
                                            display_tag: app.block_diagram.new_ic_tag.clone(),
                                            serial_number: app
                                                .block_diagram
                                                .new_ic_serial
                                                .clone(),
                                            manufacturer: "Bench".to_string(),
                                            model: "Interconnect".to_string(),
                                            family: InstrumentFamily::Interconnect,
                                            driver_id: "generic_interconnect".to_string(),
                                            user_notes: app.block_diagram.new_ic_notes.clone(),
                                            pdf_report_path: None,
                                            pdf_report_sha256: None,
                                            cal_report_id: None,
                                            interconnect: Some(InterconnectMetadata {
                                                wire_type: app
                                                    .block_diagram
                                                    .new_ic_wire_type
                                                    .clone(),
                                                length_m: len_m,
                                                connector_type: String::new(),
                                                thermal_emf_uv: None,
                                                lead_resistance_ohm: None,
                                            }),
                                            fixed_point_standard: None,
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
                                            "Added interconnect footprint.".to_string(),
                                        ));
                                        app.block_diagram.add_interconnect_popup = false;
                                    }
                                }
                                if ui.button("Cancel").clicked() {
                                    app.block_diagram.add_interconnect_popup = false;
                                }
                            });
                        });
                    if !open {
                        app.block_diagram.add_interconnect_popup = false;
                    }
                }

                if netlist_or_bench_changed {
                    app.propagate_diagram_to_bench_and_params();
                }
            });
    }

    /// Shared IAL instrument parameter editor used across both `1. Bench Connection` and
    /// `Block Diagram` Inspector so every IAL-defined field (display tag, manufacturer, model,
    /// serial number, role, notes, Fixed Point Standard calibration parameters, and Interconnect
    /// electrical/physical properties) stays editable and synchronized everywhere.
    pub fn show_ial_footprint_editor(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        fp_id: &FootprintId,
        id_salt_prefix: &str,
    ) -> bool {
        let Some(fp_snapshot) = app.block_diagram.inventory.get(fp_id).cloned() else {
            return false;
        };
        let mut changed = false;
        let clean_id = display_footprint_id(fp_id.as_str());

        ui.label(
            RichText::new(format!("{}  [{clean_id}]", fp_snapshot.display_tag))
                .strong()
                .size(12.5),
        );
        ui.label(
            RichText::new(format!(
                "Family: {}  •  Driver: {}",
                fp_snapshot.family.label(),
                fp_snapshot.driver_id
            ))
            .size(11.3)
            .color(pal.text_secondary),
        );
        ui.add_space(4.0);

        // Role & Enabled state from bench_setup.instances
        if let Some(inst) = app
            .block_diagram
            .bench_setup
            .instances
            .iter_mut()
            .find(|i| &i.footprint_id == fp_id)
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Role:").size(11.8).strong());
                egui::ComboBox::from_id_salt((id_salt_prefix, "ial_role", fp_id.as_str()))
                    .selected_text(inst.instrument_type.label())
                    .width(155.0)
                    .show_ui(ui, |ui| {
                        for role in [
                            InstrumentType::Dut,
                            InstrumentType::MeasurementReference,
                            InstrumentType::Standard,
                            InstrumentType::Auxiliary,
                        ] {
                            if ui
                                .selectable_value(&mut inst.instrument_type, role, role.label())
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
                if ui.checkbox(&mut inst.enabled, "Enabled").changed() {
                    changed = true;
                }
            });
            ui.add_space(4.0);
        }

        // Interconnect driver picker (when family == Interconnect)
        if fp_snapshot.family == InstrumentFamily::Interconnect {
            let mut chosen_drv = fp_snapshot.driver_id.clone();
            let ic_drivers: Vec<(String, String)> = app
                .driver_registry
                .by_family(InstrumentFamily::Interconnect)
                .into_iter()
                .map(|d| (d.metadata().driver_id.clone(), d.metadata().model.clone()))
                .collect();
            let cur_lbl = ic_drivers
                .iter()
                .find(|(id, _)| id == &chosen_drv)
                .map(|(_, m)| m.as_str())
                .unwrap_or(&fp_snapshot.model);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Cable Driver:").size(11.8).strong());
                egui::ComboBox::from_id_salt((id_salt_prefix, "ic_drv", fp_id.as_str()))
                    .selected_text(cur_lbl)
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for (id, model) in &ic_drivers {
                            ui.selectable_value(&mut chosen_drv, id.clone(), model);
                        }
                    });
            });
            if chosen_drv != fp_snapshot.driver_id {
                app.block_diagram
                    .set_interconnect_driver(fp_id, &chosen_drv, &app.driver_registry);
                app.propagate_diagram_to_bench_and_params();
                changed = true;
            }
            ui.add_space(4.0);
        }

        // Footprint metadata fields
        if let Some(fp) = app.block_diagram.inventory.footprints.get_mut(fp_id) {
            egui::Grid::new((id_salt_prefix, "ial_fp_grid", fp_id.as_str()))
                .num_columns(2)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.label("Display Tag:");
                    if ui
                        .add(egui::TextEdit::singleline(&mut fp.display_tag).desired_width(170.0))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Manufacturer:");
                    if ui
                        .add(egui::TextEdit::singleline(&mut fp.manufacturer).desired_width(170.0))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Model:");
                    if ui
                        .add(egui::TextEdit::singleline(&mut fp.model).desired_width(170.0))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Serial Number:");
                    if ui
                        .add(egui::TextEdit::singleline(&mut fp.serial_number).desired_width(170.0))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("User Notes:");
                    if ui
                        .add(egui::TextEdit::singleline(&mut fp.user_notes).desired_width(170.0))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.end_row();

                    // Family-specific Fixed Point Standard fields (e.g. Fluke 742A, 732B, SR104)
                    if fp.family == InstrumentFamily::FixedPointStandard {
                        let meta = fp.fixed_point_standard.get_or_insert_with(
                            pandora_instruments::ial::FixedPointStandardMetadata::default,
                        );
                        ui.label("Function:");
                        egui::ComboBox::from_id_salt((id_salt_prefix, "fs_fn", fp_id.as_str()))
                            .selected_text(&meta.function)
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for f_code in ["OHM", "OHM2W", "DCV", "ACV", "DCI", "ACI"] {
                                    if ui
                                        .selectable_value(
                                            &mut meta.function,
                                            f_code.to_string(),
                                            f_code,
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                        ui.end_row();

                        let unit_sym = match meta.function.trim().to_ascii_uppercase().as_str() {
                            "DCV" | "ACV" => "V",
                            "DCI" | "ACI" => "A",
                            _ => "Ω",
                        };

                        ui.label(format!("Source Point [{unit_sym}]:"));
                        if ui
                            .add(
                                egui::DragValue::new(&mut meta.nominal_value_si)
                                    .speed(1.0)
                                    .max_decimals(6),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label(format!("Calibrated Val [{unit_sym}]:"));
                        if ui
                            .add(
                                egui::DragValue::new(&mut meta.calibrated_value_si)
                                    .speed(0.001)
                                    .max_decimals(9),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Uncertainty (k=2) [ppm]:");
                        if ui
                            .add(
                                egui::DragValue::new(&mut meta.uncertainty_ppm)
                                    .speed(0.05)
                                    .range(0.0..=1e5),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("TC α [ppm/°C]:");
                        if ui
                            .add(egui::DragValue::new(&mut meta.tc_alpha_ppm_per_c).speed(0.01))
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("TC β [ppm/°C²]:");
                        if ui
                            .add(egui::DragValue::new(&mut meta.tc_beta_ppm_per_c2).speed(0.001))
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Ref Temp [°C]:");
                        if ui
                            .add(
                                egui::DragValue::new(&mut meta.ref_temp_c)
                                    .speed(0.1)
                                    .range(0.0..=60.0),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Calibration Date:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut meta.calibration_date)
                                    .hint_text("YYYY-MM-DD")
                                    .desired_width(140.0),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Max Power [W]:");
                        let mut p_w = meta.max_power_w.unwrap_or(0.0);
                        if ui
                            .add(
                                egui::DragValue::new(&mut p_w)
                                    .speed(0.01)
                                    .range(0.0..=100.0),
                            )
                            .changed()
                        {
                            meta.max_power_w = (p_w > 0.0).then_some(p_w);
                            changed = true;
                        }
                        ui.end_row();
                    }

                    // Family-specific Interconnect metadata
                    if fp.family == InstrumentFamily::Interconnect {
                        let ic = fp.interconnect.get_or_insert_with(
                            pandora_instruments::ial::InterconnectMetadata::default,
                        );
                        ui.label("Wire Type:");
                        if ui
                            .add(egui::TextEdit::singleline(&mut ic.wire_type).desired_width(170.0))
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Length [m]:");
                        let mut len_m = ic.length_m.unwrap_or(0.0);
                        if ui
                            .add(
                                egui::DragValue::new(&mut len_m)
                                    .speed(0.1)
                                    .range(0.0..=100.0),
                            )
                            .changed()
                        {
                            ic.length_m = (len_m > 0.0).then_some(len_m);
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Connector:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut ic.connector_type)
                                    .desired_width(170.0),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Thermal EMF [µV]:");
                        let mut emf = ic.thermal_emf_uv.unwrap_or(0.0);
                        if ui
                            .add(
                                egui::DragValue::new(&mut emf)
                                    .speed(0.05)
                                    .range(0.0..=1000.0),
                            )
                            .changed()
                        {
                            ic.thermal_emf_uv = (emf > 0.0).then_some(emf);
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Lead Resistance [Ω]:");
                        let mut lr = ic.lead_resistance_ohm.unwrap_or(0.0);
                        if ui
                            .add(
                                egui::DragValue::new(&mut lr)
                                    .speed(0.01)
                                    .range(0.0..=1000.0),
                            )
                            .changed()
                        {
                            ic.lead_resistance_ohm = (lr > 0.0).then_some(lr);
                            changed = true;
                        }
                        ui.end_row();
                    }
                });
        }

        if changed {
            app.sync_ial_context_to_config();
        }
        changed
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
                        // A. Selected Instrument Details (Shared IAL Parameter Editor)
                        ui.label(RichText::new("Instrument Inspector").strong().size(13.5));
                        ui.add_space(4.0);
                        if let Some(sel_fp) = app.block_diagram.selected_footprint.clone() {
                            if app.block_diagram.inventory.get(&sel_fp).is_some() {
                                Self::show_ial_footprint_editor(
                                    app,
                                    ui,
                                    pal,
                                    &sel_fp,
                                    "bd_insp",
                                );
                                ui.add_space(4.0);
                                if ui.button("Remove Block").clicked() {
                                    app.block_diagram.remove_footprint(&sel_fp);
                                    app.propagate_diagram_to_bench_and_params();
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
                                        if ui.button("✕").clicked() {
                                            remove_idx = Some(idx);
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(idx) = remove_idx {
                            app.block_diagram.active_netlist.edges.remove(idx);
                            app.block_diagram.user_customized = true;
                            app.propagate_diagram_to_bench_and_params();
                        }

                        if let Some(sel_eid) = app.block_diagram.selected_edge_id.clone() {
                            if let Some(edge) = app
                                .block_diagram
                                .active_netlist
                                .edges
                                .iter_mut()
                                .find(|e| e.id == sel_eid)
                            {
                                ui.add_space(6.0);
                                Frame::NONE
                                    .fill(pal.card_bg)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!("Selected Wire: {}", edge.id))
                                                .strong()
                                                .size(12.0),
                                        );
                                        show_wire_color_picker_ui(
                                            ui,
                                            edge,
                                            pal.is_dark,
                                            &mut app.block_diagram.user_customized,
                                        );
                                        ui.horizontal(|ui| {
                                            if edge.label_offset.is_some()
                                                && ui.small_button("Reset Label Pos").clicked()
                                            {
                                                edge.label_offset = None;
                                                app.block_diagram.user_customized = true;
                                            }
                                            if !edge.waypoints.is_empty()
                                                && ui.small_button("Reset Route").clicked()
                                            {
                                                edge.waypoints.clear();
                                                app.block_diagram.user_customized = true;
                                            }
                                        });
                                    });
                            }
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
                                                waypoints: Vec::new(),
                                                custom_color: None,
                                                label_offset: None,
                                            });
                                            app.block_diagram.user_customized = true;
                                            app.propagate_diagram_to_bench_and_params();
                                        }
                                    }
                                }
                            });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // C. Manual Fixed Point Resistance Standards
                        let fixed_std_ids: Vec<FootprintId> = app
                            .block_diagram
                            .inventory
                            .footprints
                            .values()
                            .filter(|f| f.family == InstrumentFamily::FixedPointStandard)
                            .map(|f| f.footprint_id.clone())
                            .collect();
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Fixed Point Standards ({})",
                                    fixed_std_ids.len()
                                ))
                                .strong()
                                .size(13.5),
                            );
                            if ui.small_button("+ Add Resistor Std").clicked() {
                                let n = fixed_std_ids.len() + 1;
                                if let Ok(fp_id) =
                                    FootprintId::new(format!("FP_STD_RES_{n}"))
                                {
                                    app.block_diagram.inventory.upsert(InstrumentFootprint {
                                        footprint_id: fp_id.clone(),
                                        display_tag: format!("10 kΩ Standard #{n}"),
                                        serial_number: String::new(),
                                        manufacturer: "Fluke".to_string(),
                                        model: "742A-10k".to_string(),
                                        family: InstrumentFamily::FixedPointStandard,
                                        driver_id: "manual_fixed_resistor".to_string(),
                                        user_notes: String::new(),
                                        pdf_report_path: None,
                                        pdf_report_sha256: None,
                                        cal_report_id: None,
                                        interconnect: None,
                                        fixed_point_standard: Some(
                                            pandora_instruments::ial::FixedPointStandardMetadata::default(),
                                        ),
                                    });
                                    app.block_diagram.bench_setup.instances.push(
                                        InstrumentInstance {
                                            footprint_id: fp_id.clone(),
                                            instrument_type: InstrumentType::Standard,
                                            enabled: true,
                                            selected_spec_interval: None,
                                            pre_commands: None,
                                            endpoint_override: None,
                                        },
                                    );
                                    app.block_diagram.selected_footprint = Some(fp_id);
                                    app.sync_ial_context_to_config();
                                }
                            }
                        });
                        for fs_id in &fixed_std_ids {
                            let hdr = app
                                .block_diagram
                                .inventory
                                .get(fs_id)
                                .map(|f| {
                                    format!(
                                        "{} {} ({})",
                                        f.manufacturer,
                                        f.model,
                                        display_footprint_id(f.footprint_id.as_str())
                                    )
                                })
                                .unwrap_or_else(|| fs_id.as_str().to_string());
                            egui::CollapsingHeader::new(hdr)
                                .id_salt(("fixed_std_ed", fs_id.as_str()))
                                .show(ui, |ui| {
                                    if let Some(fp) =
                                        app.block_diagram.inventory.footprints.get_mut(fs_id)
                                    {
                                        let meta = fp.fixed_point_standard.get_or_insert_with(
                                            pandora_instruments::ial::FixedPointStandardMetadata::default,
                                        );
                                        egui::Grid::new(("fixed_std_grid", fs_id.as_str()))
                                            .num_columns(2)
                                            .spacing([6.0, 4.0])
                                            .show(ui, |ui| {
                                                ui.label("Manufacturer:");
                                                ui.text_edit_singleline(&mut fp.manufacturer);
                                                ui.end_row();
                                                ui.label("Model:");
                                                ui.text_edit_singleline(&mut fp.model);
                                                ui.end_row();
                                                ui.label("Serial Number:");
                                                ui.text_edit_singleline(&mut fp.serial_number);
                                                ui.end_row();
                                                ui.label("Source Point [Ω]:");
                                                ui.add(
                                                    egui::DragValue::new(&mut meta.nominal_value_si)
                                                        .speed(1.0)
                                                        .max_decimals(6),
                                                );
                                                ui.end_row();
                                                ui.label("Calibrated Val [Ω]:");
                                                ui.add(
                                                    egui::DragValue::new(
                                                        &mut meta.calibrated_value_si,
                                                    )
                                                    .speed(0.001)
                                                    .max_decimals(9),
                                                );
                                                ui.end_row();
                                                ui.label("Uncertainty (k=2) [ppm]:");
                                                ui.add(
                                                    egui::DragValue::new(&mut meta.uncertainty_ppm)
                                                        .speed(0.05)
                                                        .range(0.0..=1e5),
                                                );
                                                ui.end_row();
                                                ui.label("TC alpha [ppm/°C]:");
                                                ui.add(
                                                    egui::DragValue::new(
                                                        &mut meta.tc_alpha_ppm_per_c,
                                                    )
                                                    .speed(0.01),
                                                );
                                                ui.end_row();
                                                ui.label("TC beta [ppm/°C²]:");
                                                ui.add(
                                                    egui::DragValue::new(
                                                        &mut meta.tc_beta_ppm_per_c2,
                                                    )
                                                    .speed(0.001),
                                                );
                                                ui.end_row();
                                                ui.label("Calibration Date:");
                                                ui.text_edit_singleline(&mut meta.calibration_date);
                                                ui.end_row();
                                                ui.label("Max Power [W]:");
                                                let mut p_w = meta.max_power_w.unwrap_or(0.1);
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(&mut p_w)
                                                            .speed(0.01)
                                                            .range(0.0..=100.0),
                                                    )
                                                    .changed()
                                                {
                                                    meta.max_power_w = (p_w > 0.0).then_some(p_w);
                                                }
                                                ui.end_row();
                                            });
                                        fp.display_tag =
                                            format!("{} {}", fp.manufacturer, fp.model)
                                                .trim()
                                                .to_string();
                                    }
                                    app.sync_ial_context_to_config();
                                });
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // D. Interconnect Footprints (cables, harnesses, low-thermal leads)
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
                                ui.label("Length [m]:");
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
                                            driver_id: "generic_interconnect".to_string(),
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
                                            fixed_point_standard: None,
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
        app.config.set_reference_dmm_enabled(true);
        app.config.set_ac_transfer_standard_enabled(false, None);
        app.sync_block_diagram(true);

        let xml = app
            .block_diagram
            .export_drawio_string_with_registry(&app.driver_registry);
        assert!(xml.contains("FP_CAL_4808_A"));
        assert!(xml.contains("FP_DMM_1281_A"));
        assert!(
            !xml.contains("3458A") && !xml.contains("5720A"),
            "Datron 4808 + 1281 Block Diagram must have zero 3458A/5720A bleed"
        );

        let edited = xml.replace("x=\"720.0\"", "x=\"615.0\"");
        let warnings = app
            .block_diagram
            .import_drawio_str(&edited)
            .expect("re-import edited draw.io XML");
        assert!(warnings.is_empty());
        let signal_edges = app
            .block_diagram
            .active_netlist
            .edges
            .iter()
            .filter(|e| e.signal_role != SignalRole::InterfaceBus)
            .count();
        let bus_edges = app
            .block_diagram
            .active_netlist
            .edges
            .iter()
            .filter(|e| e.signal_role == SignalRole::InterfaceBus)
            .count();
        assert_eq!(signal_edges, 4);
        assert_eq!(bus_edges, 2);
        let dmm_node = app
            .block_diagram
            .active_netlist
            .nodes
            .iter()
            .find(|n| n.footprint_id.as_str() == "FP_DMM_1281_A")
            .expect("Datron 1281 node");
        assert_eq!(dmm_node.x, 940.0);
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
        assert_eq!(app.block_diagram.active_netlist.edges.len(), 8);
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

    #[test]
    fn manual_wiring_and_footprint_overrides_sync_and_derive_tests() {
        let mut state = BlockDiagramState::default();
        let cfg = pandora_core::RunConfiguration {
            calibrator_family: CalibratorFamily::Datron4808,
            primary_dmm: PrimaryReferenceDmm::Datron1281,
            ..Default::default()
        };

        state.sync_from_config(&cfg, Some("4808-SIM"), false, None, false, true);
        let cal_fp = FootprintId::new("FP_CAL_4808_A").unwrap();
        let dmm_fp = FootprintId::new("FP_DMM_1281_A").unwrap();

        // Rename, assign serial, change role, and verify overrides survive automatic resync.
        state.rename_footprint(&dmm_fp, "Lab 1281 Primary".to_string());
        state.set_footprint_serial(&dmm_fp, "00001281".to_string());
        state.set_footprint_type(&dmm_fp, InstrumentType::Standard);
        state.sync_from_config(&cfg, Some("4808-SIM"), false, None, false, true);

        let fp = state.inventory.get(&dmm_fp).unwrap();
        assert_eq!(fp.display_tag, "Lab 1281 Primary");
        assert_eq!(fp.serial_number, "00001281");
        let inst = state
            .bench_setup
            .instances
            .iter()
            .find(|i| i.footprint_id == dmm_fp)
            .unwrap();
        assert_eq!(inst.instrument_type, InstrumentType::Standard);

        // Clear wires -> no cross-instrument tests enabled; wire HI/LO -> DCV/ACV/OHM 2W enabled;
        // wire SENSE_HI/SENSE_LO -> OHM 4W enabled; wire AUX_CURRENT -> DCI/ACI enabled.
        state.active_netlist.edges.clear();
        let t0 = state.derive_enabled_tests(CalibratorFamily::Fluke5720A);
        assert!(!t0.dcv && !t0.ohm_4w && !t0.dci);

        state
            .connect_ports(
                cal_fp.clone(),
                "HI".into(),
                dmm_fp.clone(),
                "INPUT_HI".into(),
            )
            .unwrap();
        state
            .connect_ports(
                cal_fp.clone(),
                "LO".into(),
                dmm_fp.clone(),
                "INPUT_LO".into(),
            )
            .unwrap();
        let t1 = state.derive_enabled_tests(CalibratorFamily::Fluke5720A);
        let t1_5440 = state.derive_enabled_tests(CalibratorFamily::Fluke5440B);
        assert!(t1_5440.dcv);
        assert!(!t1_5440.acv && !t1_5440.dci && !t1_5440.aci && !t1_5440.ohm_4w && !t1_5440.ohm_2w);
        assert!(t1.dcv && t1.acv && t1.ohm_2w && !t1.ohm_4w && !t1.dci);

        // Duplicate wire must be rejected cleanly
        assert!(state
            .connect_ports(
                cal_fp.clone(),
                "HI".into(),
                dmm_fp.clone(),
                "INPUT_HI".into()
            )
            .is_err());

        state
            .connect_ports(
                cal_fp.clone(),
                "SENSE_HI".into(),
                dmm_fp.clone(),
                "SENSE_HI".into(),
            )
            .unwrap();
        state
            .connect_ports(
                cal_fp.clone(),
                "SENSE_LO".into(),
                dmm_fp.clone(),
                "SENSE_LO".into(),
            )
            .unwrap();
        state
            .connect_ports(
                cal_fp.clone(),
                "AUX_CURRENT".into(),
                dmm_fp.clone(),
                "I_IN".into(),
            )
            .unwrap();
        let t2 = state.derive_enabled_tests(CalibratorFamily::Fluke5720A);
        assert!(t2.ohm_4w && t2.dci && t2.aci);

        // Disabling DMM prevents wiring and disables cross-instrument tests
        state.set_footprint_enabled(&dmm_fp, false);
        assert!(!state.derive_enabled_tests(CalibratorFamily::Fluke5720A).dcv);
    }

    #[test]
    fn stage2_signal_colors_library_interconnect_switching_and_predefined_ports() {
        // Theme-contrasted signal colors: Earth has Orange+Green dual stripe, Force LO flips Black/White.
        let (lo_dark, _) = signal_role_theme_colors(&SignalRole::ForceLo, true);
        let (lo_light, _) = signal_role_theme_colors(&SignalRole::ForceLo, false);
        assert!(lo_dark.r() > 200 && lo_light.r() < 50);
        let (_, earth_sec) = signal_role_theme_colors(&SignalRole::Ground, true);
        assert!(earth_sec.is_some());
        let (_, bus_sec) = signal_role_theme_colors(&SignalRole::InterfaceBus, false);
        assert!(bus_sec.is_some());

        // Library add, interconnect type switching among 12 types, predefined ports, and removal.
        let reg = DriverRegistry::with_builtin_drivers();
        assert!(!reg.by_family(InstrumentFamily::Interface).is_empty());
        assert!(reg.by_family(InstrumentFamily::Interconnect).len() >= 12);

        let mut state = BlockDiagramState::default();
        let meta_3458 = reg.get("hp_3458a").unwrap().metadata();
        let fp_3458 = state.add_driver_instance(meta_3458);
        let terms_3458 = predefined_terminals_for_footprint(
            &state.active_netlist,
            &fp_3458,
            &state.inventory,
            &reg,
        );
        assert!(terms_3458.contains(&"HI".to_string()));
        assert!(terms_3458.contains(&"LO".to_string()));
        assert!(terms_3458.contains(&"SENSE_HI".to_string()));
        assert!(terms_3458.contains(&"SENSE_LO".to_string()));
        assert!(terms_3458.contains(&"GUARD".to_string()));
        assert!(terms_3458.contains(&"AMPS_I".to_string()));
        assert!(terms_3458.contains(&"IEEE-488".to_string()));
        assert!(terms_3458.contains(&"EARTH".to_string()));

        let meta_ic = reg.get("interconnect_dcv_2w").unwrap().metadata();
        let fp_ic = state.add_driver_instance(meta_ic);
        let terms_2w = predefined_terminals_for_footprint(
            &state.active_netlist,
            &fp_ic,
            &state.inventory,
            &reg,
        );
        assert_eq!(terms_2w.len(), 4); // 2 conductors * 2 ends

        state.set_interconnect_driver(&fp_ic, "interconnect_ptfe_penta_5w", &reg);
        let terms_5w = predefined_terminals_for_footprint(
            &state.active_netlist,
            &fp_ic,
            &state.inventory,
            &reg,
        );
        assert_eq!(terms_5w.len(), 10); // 5 conductors * 2 ends

        state.remove_footprint(&fp_ic);
        assert!(state.inventory.get(&fp_ic).is_none());
    }

    #[test]
    fn find_nearest_segment_index_inserts_left_middle_and_right_of_existing_pivots() {
        let p1 = Pos2::new(0.0, 0.0);
        let wp0 = Pos2::new(100.0, 0.0);
        let wp1 = Pos2::new(200.0, 100.0);
        let p2 = Pos2::new(300.0, 100.0);
        let wps = [wp0, wp1];

        // Segment 0 (left of wp0): insert at index 0
        let (idx_left, _) =
            find_nearest_segment_index(p1, &wps, p2, Pos2::new(40.0, 3.0), 12.0).unwrap();
        assert_eq!(idx_left, 0);

        // Segment 1 (between wp0 and wp1): insert at index 1
        let (idx_mid, _) =
            find_nearest_segment_index(p1, &wps, p2, Pos2::new(150.0, 50.0), 12.0).unwrap();
        assert_eq!(idx_mid, 1);

        // Segment 2 (right of wp1): insert at index 2
        let (idx_right, _) =
            find_nearest_segment_index(p1, &wps, p2, Pos2::new(260.0, 98.0), 12.0).unwrap();
        assert_eq!(idx_right, 2);
    }

    #[test]
    fn shared_vxi11_gateway_connects_all_instruments_including_5790a_and_6010b_tree() {
        let cfg = pandora_core::RunConfiguration {
            calibrator_endpoint: pandora_transport::EndpointConfig::Vxi11Lan {
                host: "192.0.2.10".to_string(),
                interface: "gpib0".to_string(),
                pad: 1,
                sad: None,
            },
            meter_endpoint: pandora_transport::EndpointConfig::Vxi11Lan {
                host: "192.0.2.10".to_string(),
                interface: "gpib0".to_string(),
                pad: 22,
                sad: None,
            },
            meter_5790a_endpoint: Some(pandora_transport::EndpointConfig::Vxi11Lan {
                host: "192.0.2.10".to_string(),
                interface: "gpib0".to_string(),
                pad: 6,
                sad: None,
            }),
            mil6010b_endpoint: Some(pandora_transport::EndpointConfig::Vxi11Lan {
                host: "192.0.2.10".to_string(),
                interface: "gpib0".to_string(),
                pad: 15,
                sad: None,
            }),
            ..Default::default()
        };

        let mut state = BlockDiagramState::default();
        state.sync_from_config(&cfg, Some("0000100"), true, Some("0000101"), true, true);

        let bus_edges: Vec<&NetlistEdge> = state
            .active_netlist
            .edges
            .iter()
            .filter(|e| e.signal_role == SignalRole::InterfaceBus)
            .collect();
        assert_eq!(
            bus_edges.len(),
            4,
            "All 4 instruments sharing VXI-11 192.0.2.10 must have IEEE-488 InterfaceBus edges: {bus_edges:?}"
        );
        let iface_ids: std::collections::BTreeSet<&str> = bus_edges
            .iter()
            .map(|e| e.from.footprint_id.as_str())
            .collect();
        assert_eq!(
            iface_ids.len(),
            1,
            "Shared VXI-11 host must deduplicate to a single interface tree root"
        );
        let target_ids: std::collections::BTreeSet<&str> = bus_edges
            .iter()
            .map(|e| e.to.footprint_id.as_str())
            .collect();
        assert!(target_ids.contains("FP_AC_5790A_A"));
        assert!(target_ids.contains("FP_DCC_6010B_A"));
        for e in &bus_edges {
            assert!(
                state.inventory.get(&e.to.footprint_id).is_some(),
                "InterfaceBus target {} must exist in inventory",
                e.to.footprint_id
            );
            assert!(
                e.label.as_deref().unwrap_or("").starts_with("GPIB PAD "),
                "InterfaceBus edge label should include PAD: {:?}",
                e.label
            );
        }
    }

    #[test]
    fn ial_block_param_lines_format_fixed_standard_and_interconnect() {
        let fs_fp = InstrumentFootprint {
            footprint_id: FootprintId::new("FP_STD_742A_10K").unwrap(),
            display_tag: "Fluke 742A-10k".into(),
            serial_number: "000123".into(),
            manufacturer: "Fluke".into(),
            model: "742A-10k".into(),
            family: InstrumentFamily::FixedPointStandard,
            driver_id: "manual_fixed_resistor".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: Some(pandora_instruments::ial::FixedPointStandardMetadata {
                function: "OHM".into(),
                nominal_value_si: 10_000.0,
                calibrated_value_si: 10_000.012,
                uncertainty_ppm: 0.85,
                tc_alpha_ppm_per_c: 0.05,
                tc_beta_ppm_per_c2: 0.0,
                ref_temp_c: 23.0,
                calibration_date: "2026-06-15".into(),
                max_power_w: Some(0.1),
            }),
        };
        let lines = format_ial_block_param_lines(&fs_fp);
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].contains("OHM") && lines[0].contains("Ω") && lines[0].contains("0.85 ppm")
        );
        assert!(lines[1].contains("Tref=23.0°C") && lines[1].contains("2026-06-15"));

        let ic_fp = InstrumentFootprint {
            footprint_id: FootprintId::new("FP_IC_PTFE").unwrap(),
            display_tag: "PTFE 5W".into(),
            serial_number: String::new(),
            manufacturer: String::new(),
            model: "PTFE 5W".into(),
            family: InstrumentFamily::Interconnect,
            driver_id: "ptfe_combined_5w".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: Some(pandora_instruments::ial::InterconnectMetadata {
                wire_type: "PTFE".into(),
                length_m: Some(1.2),
                connector_type: "Tellurium Cu".into(),
                thermal_emf_uv: Some(0.2),
                lead_resistance_ohm: Some(0.15),
            }),
            fixed_point_standard: None,
        };
        let ic_lines = format_ial_block_param_lines(&ic_fp);
        assert_eq!(ic_lines.len(), 1);
        assert!(ic_lines[0].contains("PTFE") && ic_lines[0].contains("1.20 m"));
    }
}
