//! Point-to-point Connection Netlist and draw.io XML (`.drawio` / `mxfile`) codec for Pandora 0.8.x.
//!
//! Replaces the closed 20-variant `WiringGroup` enum with a general 1-to-8+ instrument
//! point-to-point connection graph that supports:
//! - Netlist diffing (`current_netlist.diff(&required_netlist)`) to trigger Block Diagram
//!   connection gates only when physical leads actually need to change.
//! - Lossless export to uncompressed draw.io XML (`<mxfile>`) with explicit `pandora_*`
//!   object attributes so users can open, rearrange, annotate, and save block diagrams in draw.io.
//! - Pure-Rust import from draw.io XML back into a [`ConnectionNetlist`] with validated linkages
//!   to Pandora instrument and interconnect [`FootprintId`]s.

use pandora_instruments::{
    BenchSetup, FootprintId, FootprintInventory, InstrumentDriver, InstrumentFamily, InstrumentType,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};

/// Reference to a specific physical terminal on an instrument Footprint (`FP_ID:TERMINAL`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TerminalRef {
    pub footprint_id: FootprintId,
    pub terminal: String,
}

impl TerminalRef {
    pub fn new(footprint_id: FootprintId, terminal: impl Into<String>) -> Result<Self, String> {
        let term = terminal.into().trim().to_string();
        if term.is_empty() {
            return Err("Terminal name cannot be empty".to_string());
        }
        Ok(Self {
            footprint_id,
            terminal: term,
        })
    }

    /// Parses `"FP_CAL_4808_A:HI"` into a [`TerminalRef`].
    pub fn parse(raw: &str) -> Result<Self, String> {
        let (fp, term) = raw
            .trim()
            .split_once(':')
            .ok_or_else(|| format!("Expected `FOOTPRINT_ID:TERMINAL`, got `{raw}`"))?;
        Self::new(FootprintId::new(fp)?, term)
    }
}

impl fmt::Display for TerminalRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.footprint_id, self.terminal)
    }
}

/// Electrical role of a point-to-point wire/lead edge on the Block Diagram.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalRole {
    ForceHi,
    ForceLo,
    SenseHi,
    SenseLo,
    Guard,
    CurrentHi,
    CurrentLo,
    Coax,
    Aux,
    Short,
    Ground,
    InterfaceBus,
    Custom(String),
}

impl SignalRole {
    pub fn pps_code(&self) -> &str {
        match self {
            Self::ForceHi => "force_hi",
            Self::ForceLo => "force_lo",
            Self::SenseHi => "sense_hi",
            Self::SenseLo => "sense_lo",
            Self::Guard => "guard",
            Self::CurrentHi => "current_hi",
            Self::CurrentLo => "current_lo",
            Self::Coax => "coax",
            Self::Aux => "aux",
            Self::Short => "short",
            Self::Ground => "ground",
            Self::InterfaceBus => "interface_bus",
            Self::Custom(s) => s.as_str(),
        }
    }

    pub fn from_pps_code(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "force_hi" | "hi" => Self::ForceHi,
            "force_lo" | "lo" => Self::ForceLo,
            "sense_hi" => Self::SenseHi,
            "sense_lo" => Self::SenseLo,
            "guard" | "gnd_guard" => Self::Guard,
            "current_hi" | "i_hi" => Self::CurrentHi,
            "current_lo" | "i_lo" => Self::CurrentLo,
            "coax" | "rf" => Self::Coax,
            "aux" => Self::Aux,
            "short" => Self::Short,
            "ground" | "gnd" | "earth" => Self::Ground,
            "interface_bus" | "bus" | "comm" => Self::InterfaceBus,
            other => Self::Custom(other.to_string()),
        }
    }

    pub fn stroke_color(&self) -> &'static str {
        match self {
            Self::ForceHi | Self::CurrentHi => "#d32f2f",
            Self::ForceLo | Self::CurrentLo => "#212121",
            Self::SenseHi => "#d4a017",
            Self::SenseLo => "#2e7d32",
            Self::Guard => "#1976d2",
            Self::Ground => "#e67e22",
            Self::InterfaceBus => "#d4a017",
            Self::Coax => "#6a1b9a",
            Self::Short => "#00838f",
            Self::Aux | Self::Custom(_) => "#546e7a",
        }
    }
}

/// Optional visual geometry of an instrument block on the Block Diagram / draw.io canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetlistNodeLayout {
    pub footprint_id: FootprintId,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Clockwise port rotation in degrees (`0`, `90`, `180`, or `270`).
    #[serde(default)]
    pub port_rotation_deg: u16,
}

/// Normalizes legacy terminal ID aliases (e.g. `INPUT_HI` -> `HI`, `INPUT_LO` -> `LO`,
/// `AUX` -> `AUX_I`) to canonical IAL terminal IDs so blocks never show duplicate pins.
pub fn canonicalize_terminal_id(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "INPUT_HI" | "OUTPUT_HI" => "HI".to_string(),
        "INPUT_LO" | "OUTPUT_LO" => "LO".to_string(),
        "AUX" => "AUX_I".to_string(),
        _ => raw.trim().to_string(),
    }
}

/// Single point-to-point electrical connection between two instrument terminals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetlistEdge {
    pub id: String,
    pub from: TerminalRef,
    pub to: TerminalRef,
    #[serde(default)]
    pub via_interconnect: Option<FootprintId>,
    pub signal_role: SignalRole,
    #[serde(default)]
    pub label: Option<String>,
    /// Optional user-dragged intermediate pivot waypoints in unscaled canvas coordinates (`[x, y]`).
    /// Empty => direct straight line connection; non-empty => polyline with rounded corners.
    #[serde(default)]
    pub waypoints: Vec<[i32; 2]>,
}

impl NetlistEdge {
    /// Canonical undirected key for diffing connections regardless of wire direction or edge ID.
    fn canonical_key(&self) -> (TerminalRef, TerminalRef, Option<FootprintId>, SignalRole) {
        if self.from <= self.to {
            (
                self.from.clone(),
                self.to.clone(),
                self.via_interconnect.clone(),
                self.signal_role.clone(),
            )
        } else {
            (
                self.to.clone(),
                self.from.clone(),
                self.via_interconnect.clone(),
                self.signal_role.clone(),
            )
        }
    }
}

/// Complete point-to-point wiring state for a Pandora 0.8.x Block Diagram.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectionNetlist {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub nodes: Vec<NetlistNodeLayout>,
    #[serde(default)]
    pub edges: Vec<NetlistEdge>,
}

/// Difference between the bench's current physical netlist and a step's required netlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetlistDiff {
    pub edges_to_connect: Vec<NetlistEdge>,
    pub edges_to_disconnect: Vec<NetlistEdge>,
}

impl NetlistDiff {
    /// Returns `true` when the operator must physically change at least one lead/connection.
    pub fn requires_operator_gate(&self) -> bool {
        !self.edges_to_connect.is_empty() || !self.edges_to_disconnect.is_empty()
    }
}

impl ConnectionNetlist {
    /// Computes the set of leads to disconnect and connect to transition from `self` to `required`.
    pub fn diff(&self, required: &Self) -> NetlistDiff {
        let cur_keys: BTreeSet<_> = self.edges.iter().map(NetlistEdge::canonical_key).collect();
        let req_keys: BTreeSet<_> = required
            .edges
            .iter()
            .map(NetlistEdge::canonical_key)
            .collect();

        let edges_to_disconnect = self
            .edges
            .iter()
            .filter(|e| !req_keys.contains(&e.canonical_key()))
            .cloned()
            .collect();
        let edges_to_connect = required
            .edges
            .iter()
            .filter(|e| !cur_keys.contains(&e.canonical_key()))
            .cloned()
            .collect();

        NetlistDiff {
            edges_to_connect,
            edges_to_disconnect,
        }
    }
}

/// Computes a clean grid layout for all active instruments (including default Interconnects
/// placed in the middle column between Source and Multimeter) in `bench`.
///
/// Places DUT/Source/Calibrator blocks in the left column, Measurement References in the right
/// column, and Standards/Auxiliaries/Interconnects in middle/lower slots so 1-instrument through
/// 8+ instrument setups remain legible without overlapping blocks.
pub fn default_layout_for_bench(
    bench: &BenchSetup,
    inventory: &FootprintInventory,
) -> Vec<NetlistNodeLayout> {
    let active: Vec<_> = bench.active_instances();

    if active.len() == 1 {
        return vec![NetlistNodeLayout {
            footprint_id: active[0].footprint_id.clone(),
            x: 280.0,
            y: 120.0,
            width: 260.0,
            height: 112.0,
            port_rotation_deg: 0,
        }];
    }

    let mut left_col = Vec::new();
    let mut mid_col = Vec::new();
    let mut right_col = Vec::new();

    for inst in active {
        let is_interface = inventory
            .get(&inst.footprint_id)
            .is_some_and(|f| f.family == InstrumentFamily::Interface);
        if is_interface {
            mid_col.push(inst.footprint_id.clone());
            continue;
        }
        match inst.instrument_type {
            InstrumentType::Dut => left_col.push(inst.footprint_id.clone()),
            InstrumentType::MeasurementReference => right_col.push(inst.footprint_id.clone()),
            InstrumentType::Standard | InstrumentType::Auxiliary => {
                mid_col.push(inst.footprint_id.clone())
            }
        }
    }

    let has_mid = !mid_col.is_empty();
    let left_x = 60.0;
    let mid_x = 500.0;
    let right_x = if has_mid { 940.0 } else { 620.0 };

    let mut nodes = Vec::new();
    for (row, fp) in left_col.into_iter().enumerate() {
        nodes.push(NetlistNodeLayout {
            footprint_id: fp,
            x: left_x,
            y: 70.0 + (row as f64) * 240.0,
            width: 240.0,
            height: 112.0,
            port_rotation_deg: 0,
        });
    }
    for (row, fp) in mid_col.into_iter().enumerate() {
        nodes.push(NetlistNodeLayout {
            footprint_id: fp,
            x: mid_x,
            y: 70.0 + (row as f64) * 240.0,
            width: 230.0,
            height: 104.0,
            port_rotation_deg: 0,
        });
    }
    for (row, fp) in right_col.into_iter().enumerate() {
        nodes.push(NetlistNodeLayout {
            footprint_id: fp,
            x: right_x,
            y: 70.0 + (row as f64) * 240.0,
            width: 240.0,
            height: 112.0,
            port_rotation_deg: 0,
        });
    }
    nodes
}

/// Returns the fixed, always-visible predefined physical terminal names for an instrument
/// footprint from the IAL [`pandora_instruments::DriverRegistry`], followed by any legacy edge
/// terminal names that might still be referenced in `netlist.edges`.
pub fn predefined_terminals_for_footprint(
    netlist: &ConnectionNetlist,
    footprint_id: &FootprintId,
    inventory: &FootprintInventory,
    registry: &pandora_instruments::DriverRegistry,
) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, t: &str| {
        if !list.iter().any(|existing| existing == t) {
            list.push(t.to_string());
        }
    };
    if let Some(fp) = inventory.get(footprint_id) {
        if let Some(drv) = registry.get(&fp.driver_id) {
            for t in &drv.metadata().terminals {
                push_unique(&mut terms, &t.id);
            }
        }
    }
    for edge in &netlist.edges {
        if &edge.from.footprint_id == footprint_id {
            push_unique(&mut terms, &edge.from.terminal);
        }
        if &edge.to.footprint_id == footprint_id {
            push_unique(&mut terms, &edge.to.terminal);
        }
    }
    if terms.is_empty() {
        return terminals_for_footprint(
            netlist,
            footprint_id,
            inventory.get(footprint_id).map(|f| f.family),
        );
    }
    terms
}

/// Returns the ordered list of physical terminal names to render on an instrument block:
/// all terminals referenced by `netlist.edges` for `footprint_id`, plus sensible default posts
/// when the instrument currently has no attached wires (e.g. open-terminals standalone self-test).
pub fn terminals_for_footprint(
    netlist: &ConnectionNetlist,
    footprint_id: &FootprintId,
    family: Option<InstrumentFamily>,
) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, t: &str| {
        if !list.iter().any(|existing| existing == t) {
            list.push(t.to_string());
        }
    };
    for edge in &netlist.edges {
        if &edge.from.footprint_id == footprint_id {
            push_unique(&mut terms, &edge.from.terminal);
        }
        if &edge.to.footprint_id == footprint_id {
            push_unique(&mut terms, &edge.to.terminal);
        }
    }
    if terms.is_empty() {
        match family {
            Some(
                InstrumentFamily::Calibrator | InstrumentFamily::Source | InstrumentFamily::Smu,
            ) => {
                for t in ["HI", "LO", "SENSE_HI", "SENSE_LO", "GUARD"] {
                    push_unique(&mut terms, t);
                }
            }
            Some(
                InstrumentFamily::Multimeter
                | InstrumentFamily::Voltmeter
                | InstrumentFamily::Electrometer,
            ) => {
                for t in ["INPUT_HI", "INPUT_LO", "SENSE_HI", "SENSE_LO", "GUARD"] {
                    push_unique(&mut terms, t);
                }
            }
            Some(InstrumentFamily::FixedPointStandard | InstrumentFamily::ManualDevice) => {
                for t in ["HI", "LO", "GUARD"] {
                    push_unique(&mut terms, t);
                }
            }
            _ => {
                for t in ["HI", "LO"] {
                    push_unique(&mut terms, t);
                }
            }
        }
    }
    terms
}

/// Synthesizes a zero-bleed point-to-point [`ConnectionNetlist`] for a [`crate::WiringGroup`]
/// using only the active footprints present in `bench` and `inventory`.
///
/// Works transparently for 1-instrument standalone setups (open terminals / zero short) through
/// 8+ instrument multi-standard setups without hardcoding any model names or instrument strings.
pub fn synthesize_netlist_for_wiring_group(
    group: crate::WiringGroup,
    bench: &BenchSetup,
    inventory: &FootprintInventory,
    harness_mode: crate::CableHarnessMode,
) -> ConnectionNetlist {
    use crate::WiringGroup;

    let eff_group = if group.is_selectable_dmm_harness_group() {
        group.for_harness_mode(harness_mode)
    } else {
        group
    };

    let nodes = default_layout_for_bench(bench, inventory);
    let active = bench.active_instances();

    // Locate primary source/DUT, primary measurement reference, secondary standard, and default interconnect.
    let find_by_type_and_family =
        |inst_type: InstrumentType, families: &[InstrumentFamily]| -> Option<FootprintId> {
            active.iter().find_map(|inst| {
                if inst.instrument_type != inst_type {
                    return None;
                }
                let fam = inventory.get(&inst.footprint_id).map(|f| f.family);
                if fam.is_some_and(|f| families.contains(&f)) {
                    Some(inst.footprint_id.clone())
                } else {
                    None
                }
            })
        };

    let source_fp = find_by_type_and_family(
        InstrumentType::Dut,
        &[InstrumentFamily::Calibrator, InstrumentFamily::Source],
    )
    .or_else(|| {
        active
            .iter()
            .find(|i| i.instrument_type == InstrumentType::Dut)
            .map(|i| i.footprint_id.clone())
    });

    let ref_fp = find_by_type_and_family(
        InstrumentType::MeasurementReference,
        &[InstrumentFamily::Multimeter, InstrumentFamily::Voltmeter],
    )
    .or_else(|| {
        active
            .iter()
            .find(|i| i.instrument_type == InstrumentType::MeasurementReference)
            .map(|i| i.footprint_id.clone())
    });

    let std_fp = active
        .iter()
        .find(|i| i.instrument_type == InstrumentType::Standard)
        .map(|i| i.footprint_id.clone());

    let default_interconnect = active.iter().find_map(|inst| {
        inventory
            .get(&inst.footprint_id)
            .filter(|f| f.family == InstrumentFamily::Interconnect)
            .map(|f| f.footprint_id.clone())
    });

    let mut edges: Vec<NetlistEdge> = Vec::new();
    let mut next_edge = 1usize;
    let mut add_edge = |from_fp: &FootprintId,
                        from_term: &str,
                        to_fp: &FootprintId,
                        to_term: &str,
                        role: SignalRole,
                        label: Option<&str>| {
        let ic_pair = match to_term {
            "HI" => Some(("A_HI", "B_HI")),
            "LO" => Some(("A_LO", "B_LO")),
            "SENSE_HI" => Some(("A_SENSE_HI", "B_SENSE_HI")),
            "SENSE_LO" => Some(("A_SENSE_LO", "B_SENSE_LO")),
            _ => None,
        };
        if let (Some(ic_fp), Some((a_term, b_term))) = (&default_interconnect, ic_pair) {
            if from_fp != ic_fp && to_fp != ic_fp {
                if let (Ok(f1), Ok(t1), Ok(f2), Ok(t2)) = (
                    TerminalRef::new(from_fp.clone(), from_term),
                    TerminalRef::new(ic_fp.clone(), a_term),
                    TerminalRef::new(ic_fp.clone(), b_term),
                    TerminalRef::new(to_fp.clone(), to_term),
                ) {
                    edges.push(NetlistEdge {
                        id: format!("W{next_edge}"),
                        from: f1,
                        to: t1,
                        via_interconnect: Some(ic_fp.clone()),
                        signal_role: role.clone(),
                        label: label.map(str::to_string),
                        waypoints: Vec::new(),
                    });
                    next_edge += 1;
                    edges.push(NetlistEdge {
                        id: format!("W{next_edge}"),
                        from: f2,
                        to: t2,
                        via_interconnect: Some(ic_fp.clone()),
                        signal_role: role,
                        label: label.map(str::to_string),
                        waypoints: Vec::new(),
                    });
                    next_edge += 1;
                    return;
                }
            }
        }
        if let (Ok(from), Ok(to)) = (
            TerminalRef::new(from_fp.clone(), from_term),
            TerminalRef::new(to_fp.clone(), to_term),
        ) {
            edges.push(NetlistEdge {
                id: format!("W{next_edge}"),
                from,
                to,
                via_interconnect: default_interconnect.clone(),
                signal_role: role,
                label: label.map(str::to_string),
                waypoints: Vec::new(),
            });
            next_edge += 1;
        }
    };

    let (name, description) = match eff_group {
        WiringGroup::OpenTerminals => (
            "Open Terminals (Disconnected)".to_string(),
            "All front/rear measurement leads disconnected for standalone self-test or internal zero.".to_string(),
        ),
        WiringGroup::DmmVoltageLeads => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(src, "HI", dst, "HI", SignalRole::ForceHi, None);
                add_edge(src, "LO", dst, "LO", SignalRole::ForceLo, None);
            }
            (
                "2-Wire Voltage Leads (<= 200 V)".to_string(),
                "Source HI/LO connected to Reference HI/LO.".to_string(),
            )
        }
        WiringGroup::Fluke5440DividerLeads => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(
                    src,
                    "DIV_HI",
                    dst,
                    "HI",
                    SignalRole::ForceHi,
                    Some("DIVIDED HI (<= 2.2 V)"),
                );
                add_edge(
                    src,
                    "DIV_LO",
                    dst,
                    "LO",
                    SignalRole::ForceLo,
                    Some("DIVIDED LO"),
                );
            }
            (
                "Fluke 5440A/B Divided Output Leads (<= 2.2 V)".to_string(),
                "Fluke 5440A/B DIVIDED OUTPUT (DIV_HI / DIV_LO) connected to Reference DMM HI/LO."
                    .to_string(),
            )
        }
        WiringGroup::DmmHighVoltage2WireLeads => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(
                    src,
                    "HI",
                    dst,
                    "HI",
                    SignalRole::ForceHi,
                    Some("1000V HV HI"),
                );
                add_edge(
                    src,
                    "LO",
                    dst,
                    "LO",
                    SignalRole::ForceLo,
                    Some("1000V HV LO"),
                );
            }
            (
                "High-Voltage 2-Wire Leads (> 200 V)".to_string(),
                "1000 V-rated 2-wire leads only; SENSE and AUX/CURRENT terminals must remain open.".to_string(),
            )
        }
        WiringGroup::DmmResistance4WLeads => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(src, "HI", dst, "HI", SignalRole::ForceHi, None);
                add_edge(src, "LO", dst, "LO", SignalRole::ForceLo, None);
                add_edge(src, "SENSE_HI", dst, "SENSE_HI", SignalRole::SenseHi, None);
                add_edge(src, "SENSE_LO", dst, "SENSE_LO", SignalRole::SenseLo, None);
            }
            (
                "4-Wire Kelvin Resistance Leads".to_string(),
                "Force HI/LO plus Sense HI/LO connected for 4-wire resistance verification.".to_string(),
            )
        }
        WiringGroup::DmmHighResistance2WGuarded => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(src, "HI", dst, "HI", SignalRole::ForceHi, None);
                add_edge(src, "LO", dst, "LO", SignalRole::ForceLo, None);
                add_edge(src, "GUARD", dst, "GUARD", SignalRole::Guard, Some("Guard Shield"));
            }
            (
                "2-Wire Guarded High-Resistance Leads".to_string(),
                "Force HI/LO + Guard shield connected; Sense and Current leads disconnected.".to_string(),
            )
        }
        WiringGroup::DmmCurrentLeads { external_shunt_ohms } => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                let is_datron_src = src.as_str().to_ascii_uppercase().contains("4708")
                    || src.as_str().to_ascii_uppercase().contains("4808");
                let src_i_hi = if is_datron_src { "I_PLUS" } else { "AUX_I" };
                let src_i_lo = if is_datron_src { "I_MINUS" } else { "LO" };
                if let Some(shunt_r) = external_shunt_ohms {
                    let lbl = format!("Via {shunt_r} Ohm Shunt");
                    add_edge(src, src_i_hi, dst, "HI", SignalRole::CurrentHi, Some(&lbl));
                    add_edge(src, src_i_lo, dst, "LO", SignalRole::CurrentLo, Some("Shunt Sense LO"));
                } else {
                    add_edge(src, src_i_hi, dst, "AMPS_I", SignalRole::CurrentHi, Some("Current HI (I+)"));
                    add_edge(src, src_i_lo, dst, "LO", SignalRole::CurrentLo, Some("Current LO (I-)"));
                }
            }
            let title = match external_shunt_ohms {
                Some(r) => format!("Current Leads via {r} Ohm Shunt"),
                None => "Direct Current Leads (<= 1 A)".to_string(),
            };
            (
                title,
                "Current output routed to reference current terminal or external precision shunt.".to_string(),
            )
        }
        WiringGroup::DmmPentahose5Wire => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(src, "HI", dst, "HI", SignalRole::ForceHi, None);
                add_edge(src, "LO", dst, "LO", SignalRole::ForceLo, None);
                add_edge(src, "SENSE_HI", dst, "SENSE_HI", SignalRole::SenseHi, None);
                add_edge(src, "SENSE_LO", dst, "SENSE_LO", SignalRole::SenseLo, None);
                add_edge(src, "AUX_I", dst, "AMPS_I", SignalRole::CurrentHi, None);
            }
            (
                "5-Wire Combined Harness (Pentahose)".to_string(),
                "Combined Force HI/LO, Sense HI/LO, and Current harness for hands-free <= 200 V / <= 1 A runs.".to_string(),
            )
        }
        WiringGroup::DmmHexahose6Wire => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(src, "HI", dst, "HI", SignalRole::ForceHi, None);
                add_edge(src, "LO", dst, "LO", SignalRole::ForceLo, None);
                add_edge(src, "SENSE_HI", dst, "SENSE_HI", SignalRole::SenseHi, None);
                add_edge(src, "SENSE_LO", dst, "SENSE_LO", SignalRole::SenseLo, None);
                add_edge(src, "AUX_I", dst, "AMPS_I", SignalRole::CurrentHi, None);
                add_edge(src, "GUARD", dst, "GUARD", SignalRole::Guard, None);
            }
            (
                "6-Wire Guarded Harness (Hexahose)".to_string(),
                "5-wire combined harness plus Guard/Shield conductor.".to_string(),
            )
        }
        WiringGroup::Extended5790AAcv { high_voltage_input } => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                let term = if high_voltage_input { "HV_INPUT" } else { "INPUT_1" };
                add_edge(
                    src,
                    "HI",
                    dst,
                    term,
                    SignalRole::Coax,
                    Some(if high_voltage_input { "HV AC Input" } else { "AC Transfer Input" }),
                );
                add_edge(src, "LO", dst, "LO_SHIELD", SignalRole::ForceLo, None);
            }
            (
                if high_voltage_input {
                    "AC Transfer Standard — High-Voltage Input".to_string()
                } else {
                    "AC Transfer Standard — Standard Input".to_string()
                },
                "Low-inductance coaxial / guarded connection to AC measurement standard.".to_string(),
            )
        }
        WiringGroup::Extended752ADivider { ratio_100_to_1 } => {
            let ratio_lbl = if ratio_100_to_1 { "100:1" } else { "10:1" };
            if let (Some(src), Some(mid), Some(dst)) = (&source_fp, &std_fp, &ref_fp) {
                add_edge(src, "HI", mid, "IN_HI", SignalRole::ForceHi, Some(ratio_lbl));
                add_edge(src, "LO", mid, "IN_LO", SignalRole::ForceLo, None);
                add_edge(mid, "OUT_HI", dst, "INPUT_HI", SignalRole::ForceHi, Some("Null/Divided HI"));
                add_edge(mid, "OUT_LO", dst, "INPUT_LO", SignalRole::ForceLo, None);
            } else if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(src, "HI", dst, "INPUT_HI", SignalRole::ForceHi, Some(ratio_lbl));
                add_edge(src, "LO", dst, "INPUT_LO", SignalRole::ForceLo, None);
            }
            (
                format!("Reference Divider ({ratio_lbl})"),
                "External precision divider connected between source and null/reference detector.".to_string(),
            )
        }
        WiringGroup::Artifact10V { reversed_polarity } => {
            if let (Some(std), Some(dst)) = (std_fp.as_ref().or(ref_fp.as_ref()), &source_fp) {
                if reversed_polarity {
                    add_edge(std, "HI", dst, "LO", SignalRole::ForceHi, Some("Reversed (-)"));
                    add_edge(std, "LO", dst, "HI", SignalRole::ForceLo, Some("Reversed (+)"));
                } else {
                    add_edge(std, "HI", dst, "HI", SignalRole::ForceHi, Some("Normal (+)"));
                    add_edge(std, "LO", dst, "LO", SignalRole::ForceLo, Some("Normal (-)"));
                }
            }
            (
                if reversed_polarity {
                    "10 V DC Artifact (Reversed Polarity)".to_string()
                } else {
                    "10 V DC Artifact (Normal Polarity)".to_string()
                },
                "Low-thermal 10 V DC primary artifact connected to instrument input/output posts.".to_string(),
            )
        }
        WiringGroup::ArtifactResistance4W { nominal_ohms } => {
            if let (Some(std), Some(dst)) = (std_fp.as_ref().or(ref_fp.as_ref()), &source_fp) {
                add_edge(std, "HI", dst, "HI", SignalRole::ForceHi, None);
                add_edge(std, "LO", dst, "LO", SignalRole::ForceLo, None);
                add_edge(std, "SENSE_HI", dst, "SENSE_HI", SignalRole::SenseHi, None);
                add_edge(std, "SENSE_LO", dst, "SENSE_LO", SignalRole::SenseLo, None);
            }
            (
                format!("{nominal_ohms} Ohm 4-Wire Resistance Artifact"),
                "4-wire Kelvin connection to external primary resistance standard.".to_string(),
            )
        }
        WiringGroup::Meter3458AZeroShort { rear_terminals } => {
            if let Some(target) = ref_fp.as_ref().or(source_fp.as_ref()) {
                let prefix = if rear_terminals { "REAR" } else { "FRONT" };
                add_edge(
                    target,
                    &format!("{prefix}_HI"),
                    target,
                    &format!("{prefix}_LO"),
                    SignalRole::Short,
                    Some("4W Low-Thermal Short"),
                );
            }
            (
                format!(
                    "4-Terminal Zero Short ({})",
                    if rear_terminals { "Rear" } else { "Front" }
                ),
                "Low-thermal 4-wire shorting block installed across HI, LO, SENSE HI, SENSE LO.".to_string(),
            )
        }
        WiringGroup::MeterDatron1281ZeroShort { channel } => {
            if let Some(target) = ref_fp.as_ref().or(source_fp.as_ref()) {
                let ch = match channel {
                    1 => "REAR_A",
                    2 => "REAR_B",
                    _ => "FRONT",
                };
                add_edge(
                    target,
                    &format!("{ch}_HI"),
                    target,
                    &format!("{ch}_LO"),
                    SignalRole::Short,
                    Some("4W Zero Short"),
                );
            }
            (
                format!("4-Terminal Zero Short (Channel {channel})"),
                "Low-thermal 4-wire zero short installed on selected input channel.".to_string(),
            )
        }
        WiringGroup::Meter3458AArtifact10V | WiringGroup::MeterDatron1281Artifact10V => {
            if let (Some(std), Some(dst)) = (std_fp.as_ref().or(source_fp.as_ref()), &ref_fp) {
                add_edge(std, "HI", dst, "INPUT_HI", SignalRole::ForceHi, Some("10 V Ref HI"));
                add_edge(std, "LO", dst, "INPUT_LO", SignalRole::ForceLo, Some("10 V Ref LO"));
            }
            (
                "External 10 V DC Standard -> Reference Meter".to_string(),
                "10 V DC standard connected to meter INPUT HI/LO.".to_string(),
            )
        }
        WiringGroup::Meter3458AArtifact10k | WiringGroup::MeterDatron1281ArtifactOhms => {
            if let (Some(std), Some(dst)) = (std_fp.as_ref().or(source_fp.as_ref()), &ref_fp) {
                add_edge(std, "HI", dst, "INPUT_HI", SignalRole::ForceHi, None);
                add_edge(std, "LO", dst, "INPUT_LO", SignalRole::ForceLo, None);
                add_edge(std, "SENSE_HI", dst, "SENSE_HI", SignalRole::SenseHi, None);
                add_edge(std, "SENSE_LO", dst, "SENSE_LO", SignalRole::SenseLo, None);
            }
            (
                "External 4-Wire Resistance Standard -> Reference Meter".to_string(),
                "4-wire resistance standard connected to meter INPUT + SENSE terminals.".to_string(),
            )
        }
        WiringGroup::Meter3458AAcScal | WiringGroup::MeterDatron1281ExternalSource => {
            if let (Some(src), Some(dst)) = (&source_fp, &ref_fp) {
                add_edge(src, "HI", dst, "INPUT_HI", SignalRole::Coax, Some("External Source HI"));
                add_edge(src, "LO", dst, "INPUT_LO", SignalRole::ForceLo, Some("External Source LO"));
            }
            (
                "External Calibration Source -> Reference Meter".to_string(),
                "External calibrated source connected to reference meter input.".to_string(),
            )
        }
    };

    ConnectionNetlist {
        name,
        description,
        nodes,
        edges,
    }
}

/// Metadata reconstructed when importing a draw.io XML block diagram back into Pandora.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedDrawioNode {
    pub footprint_id: FootprintId,
    pub driver_id: Option<String>,
    pub instrument_type: Option<InstrumentType>,
    pub family: Option<InstrumentFamily>,
    pub label: String,
    pub layout: NetlistNodeLayout,
}

/// Result of importing a draw.io XML (`.drawio` / `<mxfile>`) diagram into Pandora.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedDrawioDiagram {
    pub netlist: ConnectionNetlist,
    pub nodes: Vec<ImportedDrawioNode>,
    pub warnings: Vec<String>,
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn block_style_for_type(inst_type: InstrumentType) -> &'static str {
    match inst_type {
        InstrumentType::Dut => {
            "rounded=1;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;fontStyle=1;"
        }
        InstrumentType::MeasurementReference => {
            "rounded=1;whiteSpace=wrap;html=1;fillColor=#d5e8d4;strokeColor=#82b366;fontStyle=1;"
        }
        InstrumentType::Standard => {
            "rounded=1;whiteSpace=wrap;html=1;fillColor=#fff2cc;strokeColor=#d6b656;fontStyle=1;"
        }
        InstrumentType::Auxiliary => {
            "rounded=1;whiteSpace=wrap;html=1;fillColor=#f5f5f5;strokeColor=#666666;fontStyle=1;"
        }
    }
}

/// Exports a Pandora [`ConnectionNetlist`] + [`BenchSetup`] + [`FootprintInventory`] to
/// uncompressed draw.io XML (`<mxfile>`).
///
/// Every instrument block and wire edge is wrapped in an `<object>` element carrying explicit
/// `pandora_*` attributes (`pandora_kind`, `pandora_footprint_id`, `pandora_driver_id`,
/// `pandora_type`, `pandora_family`, `pandora_from_terminal`, `pandora_to_terminal`,
/// `pandora_via_interconnect`, `pandora_signal_role`) so users can edit layout/annotations in
/// draw.io and re-import back into Pandora with full instrument linkages intact.
pub fn export_drawio_xml(
    netlist: &ConnectionNetlist,
    bench: &BenchSetup,
    inventory: &FootprintInventory,
) -> String {
    let diagram_name = if netlist.name.trim().is_empty() {
        "Pandora Block Diagram"
    } else {
        netlist.name.trim()
    };

    let layout_map: BTreeMap<&FootprintId, &NetlistNodeLayout> =
        netlist.nodes.iter().map(|n| (&n.footprint_id, n)).collect();

    let mut out = String::new();
    let _ = writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        out,
        "<mxfile host=\"Pandora\" modified=\"2026-01-01T00:00:00Z\" agent=\"Pandora 0.8\" version=\"24.7.0\" compressed=\"false\">"
    );
    let _ = writeln!(
        out,
        "  <diagram id=\"pandora-block-diagram\" name=\"{}\">",
        xml_escape(diagram_name)
    );
    let _ = writeln!(
        out,
        "    <mxGraphModel dx=\"1200\" dy=\"800\" grid=\"1\" gridSize=\"10\" guides=\"1\" tooltips=\"1\" connect=\"1\" arrows=\"1\" fold=\"1\" page=\"1\" pageScale=\"1\" pageWidth=\"1169\" pageHeight=\"827\">"
    );
    let _ = writeln!(out, "      <root>");
    let _ = writeln!(out, "        <mxCell id=\"0\" />");
    let _ = writeln!(out, "        <mxCell id=\"1\" parent=\"0\" />");

    // Emit one draw.io <object> block per active instrument, interconnect, or interface instance.
    let mut cell_id_by_fp: BTreeMap<FootprintId, String> = BTreeMap::new();
    let mut rect_by_fp: BTreeMap<FootprintId, (f64, f64, f64, f64)> = BTreeMap::new();
    let mut next_id = 2usize;

    for (idx, inst) in bench.active_instances().iter().enumerate() {
        let fp = inventory.get(&inst.footprint_id);
        let cell_id = format!("inst_{next_id}");
        next_id += 1;
        cell_id_by_fp.insert(inst.footprint_id.clone(), cell_id.clone());

        let (label, driver_id, family_code) = if let Some(f) = fp {
            let title = if f.display_tag.trim().is_empty() {
                f.footprint_id.as_str()
            } else {
                f.display_tag.as_str()
            };
            let model_line = format!("{} {}", f.manufacturer, f.model).trim().to_string();
            let lbl = format!(
                "{title}\n{model_line}\n[{} | {}]",
                inst.instrument_type.label(),
                f.footprint_id
            );
            (lbl, f.driver_id.as_str(), f.family.pps_code())
        } else {
            (
                format!("{} [{}]", inst.footprint_id, inst.instrument_type.label()),
                "",
                "manual_device",
            )
        };

        let (x, y, w, h, rot) = if let Some(lay) = layout_map.get(&inst.footprint_id) {
            (lay.x, lay.y, lay.width, lay.height, lay.port_rotation_deg)
        } else {
            let col = (idx % 3) as f64;
            let row = (idx / 3) as f64;
            (80.0 + col * 320.0, 80.0 + row * 180.0, 220.0, 96.0, 0)
        };
        rect_by_fp.insert(inst.footprint_id.clone(), (x, y, w, h));

        let cell_style = if matches!(inst.instrument_type, InstrumentType::Auxiliary)
            || family_code == "interconnect"
        {
            "rounded=1;whiteSpace=wrap;html=1;fillColor=#e2e8f0;strokeColor=#64748b;fontColor=#1e293b;fontStyle=1;"
        } else {
            block_style_for_type(inst.instrument_type)
        };

        let _ = writeln!(
            out,
            "        <object id=\"{cell_id}\" label=\"{}\" pandora_kind=\"instrument\" pandora_footprint_id=\"{}\" pandora_driver_id=\"{}\" pandora_type=\"{}\" pandora_family=\"{}\" pandora_port_rotation=\"{rot}\">",
            xml_escape(&label),
            xml_escape(inst.footprint_id.as_str()),
            xml_escape(driver_id),
            xml_escape(inst.instrument_type.pps_code()),
            xml_escape(family_code),
        );
        let _ = writeln!(
            out,
            "          <mxCell style=\"{cell_style}\" vertex=\"1\" parent=\"1\">"
        );
        let _ = writeln!(
            out,
            "            <mxGeometry x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" as=\"geometry\" />"
        );
        let _ = writeln!(out, "          </mxCell>");
        let _ = writeln!(out, "        </object>");
    }

    // Collect ordered distinct terminal names per block so each wire exits/enters a
    // distinct normalized pin coordinate (matching Pandora's terminal post layout).
    let mut terms_by_fp: BTreeMap<FootprintId, Vec<String>> = BTreeMap::new();
    for edge in &netlist.edges {
        let from_list = terms_by_fp
            .entry(edge.from.footprint_id.clone())
            .or_default();
        if !from_list.iter().any(|t| t == &edge.from.terminal) {
            from_list.push(edge.from.terminal.clone());
        }
        let to_list = terms_by_fp.entry(edge.to.footprint_id.clone()).or_default();
        if !to_list.iter().any(|t| t == &edge.to.terminal) {
            to_list.push(edge.to.terminal.clone());
        }
    }
    let pin_y_frac = |fp: &FootprintId, term: &str| -> f64 {
        if let Some(list) = terms_by_fp.get(fp) {
            let n = list.len().max(1);
            let idx = list.iter().position(|t| t == term).unwrap_or(0);
            ((idx as f64) + 1.0) / ((n as f64) + 1.0)
        } else {
            0.5
        }
    };

    // Emit one draw.io <object> edge per point-to-point netlist wire.
    for (edge_idx, edge) in netlist.edges.iter().enumerate() {
        let Some(src_cell) = cell_id_by_fp.get(&edge.from.footprint_id) else {
            continue;
        };
        let Some(dst_cell) = cell_id_by_fp.get(&edge.to.footprint_id) else {
            continue;
        };
        let edge_cell_id = format!("wire_{next_id}");
        next_id += 1;

        let default_label = format!("{} -> {}", edge.from.terminal, edge.to.terminal);
        let label = edge.label.as_deref().unwrap_or(&default_label);
        let via_str = edge
            .via_interconnect
            .as_ref()
            .map(FootprintId::as_str)
            .unwrap_or("");

        let (sx, sy, sw, sh) = rect_by_fp
            .get(&edge.from.footprint_id)
            .copied()
            .unwrap_or((80.0, 80.0, 220.0, 96.0));
        let (dx, dy, dw, dh) = rect_by_fp
            .get(&edge.to.footprint_id)
            .copied()
            .unwrap_or((400.0, 80.0, 220.0, 96.0));
        let src_cx = sx + sw * 0.5;
        let dst_cx = dx + dw * 0.5;
        let (exit_x, entry_x) = if src_cx <= dst_cx {
            (1.0_f64, 0.0_f64)
        } else {
            (0.0_f64, 1.0_f64)
        };
        let exit_y = pin_y_frac(&edge.from.footprint_id, &edge.from.terminal);
        let entry_y = pin_y_frac(&edge.to.footprint_id, &edge.to.terminal);

        let _ = writeln!(
            out,
            "        <object id=\"{edge_cell_id}\" label=\"{}\" pandora_kind=\"wire\" pandora_edge_id=\"{}\" pandora_from_fp=\"{}\" pandora_from_terminal=\"{}\" pandora_to_fp=\"{}\" pandora_to_terminal=\"{}\" pandora_via_interconnect=\"{}\" pandora_signal_role=\"{}\">",
            xml_escape(label),
            xml_escape(&edge.id),
            xml_escape(edge.from.footprint_id.as_str()),
            xml_escape(&edge.from.terminal),
            xml_escape(edge.to.footprint_id.as_str()),
            xml_escape(&edge.to.terminal),
            xml_escape(via_str),
            xml_escape(edge.signal_role.pps_code()),
        );
        let _ = writeln!(
            out,
            "          <mxCell style=\"edgeStyle=orthogonalEdgeStyle;jettySize=auto;orthogonalLoop=1;rounded=1;html=1;exitX={exit_x:.3};exitY={exit_y:.3};exitDx=0;exitDy=0;entryX={entry_x:.3};entryY={entry_y:.3};entryDx=0;entryDy=0;strokeWidth={};strokeColor={};\" edge=\"1\" parent=\"1\" source=\"{src_cell}\" target=\"{dst_cell}\">",
            if edge.signal_role == SignalRole::InterfaceBus { 1 } else { 2 },
            edge.signal_role.stroke_color()
        );
        let auto_waypoints: Vec<[f64; 2]> = if edge.waypoints.is_empty() {
            let p0_x = sx + sw * exit_x;
            let p0_y = sy + sh * exit_y;
            let p1_x = dx + dw * entry_x;
            let p1_y = dy + dh * entry_y;
            let lane_offset = ((edge_idx % 5) as f64 - 2.0) * 14.0;
            let mid_x = (p0_x + p1_x) * 0.5 + lane_offset;
            if (p0_y - p1_y).abs() < 2.0 {
                Vec::new()
            } else {
                vec![[mid_x, p0_y], [mid_x, p1_y]]
            }
        } else {
            edge.waypoints
                .iter()
                .map(|&[x, y]| [x as f64, y as f64])
                .collect()
        };
        if auto_waypoints.is_empty() {
            let _ = writeln!(
                out,
                "            <mxGeometry relative=\"1\" as=\"geometry\" />"
            );
        } else {
            let _ = writeln!(
                out,
                "            <mxGeometry relative=\"1\" as=\"geometry\">"
            );
            let _ = writeln!(out, "              <Array as=\"points\">");
            for [wx, wy] in &auto_waypoints {
                let _ = writeln!(
                    out,
                    "                <mxPoint x=\"{wx:.1}\" y=\"{wy:.1}\" />"
                );
            }
            let _ = writeln!(out, "              </Array>");
            let _ = writeln!(out, "            </mxGeometry>");
        }
        let _ = writeln!(out, "          </mxCell>");
        let _ = writeln!(out, "        </object>");
    }

    let _ = writeln!(out, "      </root>");
    let _ = writeln!(out, "    </mxGraphModel>");
    let _ = writeln!(out, "  </diagram>");
    let _ = writeln!(out, "</mxfile>");
    out
}

/// Extracts `key="value"` XML attributes from a single opening tag slice.
fn parse_xml_attrs(tag_body: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let bytes = tag_body.as_bytes();
    let mut i = 0usize;
    // Skip tag name
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' || bytes[i] == b'/' {
            break;
        }
        let k_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = &tag_body[k_start..i];
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'=') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            continue;
        }
        i += 1;
        let v_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let val = xml_unescape(&tag_body[v_start..i]);
        if !key.is_empty() {
            map.insert(key.to_string(), val);
        }
        if i < bytes.len() {
            i += 1;
        }
    }
    map
}

/// Imports an uncompressed draw.io XML (`.drawio` / `<mxfile>` / `<mxGraphModel>`) diagram back
/// into a Pandora [`ConnectionNetlist`] with validated linkages to Pandora instrument blocks.
pub fn import_drawio_xml(xml: &str) -> Result<ImportedDrawioDiagram, String> {
    if !xml.contains("<mxGraphModel") {
        return Err(
            "Input does not contain an uncompressed <mxGraphModel>. In draw.io, disable \"Compress XML\" when saving."
                .to_string(),
        );
    }

    let mut diagram_name = "Imported draw.io Diagram".to_string();
    if let Some(d_start) = xml.find("<diagram") {
        if let Some(d_end) = xml[d_start..].find('>') {
            let attrs = parse_xml_attrs(&xml[d_start + 1..d_start + d_end]);
            if let Some(n) = attrs.get("name").filter(|s| !s.trim().is_empty()) {
                diagram_name = n.clone();
            }
        }
    }

    let mut nodes: Vec<ImportedDrawioNode> = Vec::new();
    let mut node_layouts: Vec<NetlistNodeLayout> = Vec::new();
    let mut edges: Vec<NetlistEdge> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut cell_id_to_fp: BTreeMap<String, FootprintId> = BTreeMap::new();

    // First pass: parse all <object ...>...</object> elements.
    let mut cursor = 0usize;
    let mut pending_wires: Vec<(BTreeMap<String, String>, BTreeMap<String, String>)> = Vec::new();

    while let Some(rel_start) = xml[cursor..].find("<object") {
        let obj_start = cursor + rel_start;
        let Some(open_end_rel) = xml[obj_start..].find('>') else {
            return Err("Malformed <object> tag in draw.io XML".to_string());
        };
        let open_end = obj_start + open_end_rel;
        let obj_attrs = parse_xml_attrs(&xml[obj_start + 1..open_end]);

        let Some(close_rel) = xml[open_end..].find("</object>") else {
            return Err("Unterminated <object> element in draw.io XML".to_string());
        };
        let body = &xml[open_end + 1..open_end + close_rel];
        cursor = open_end + close_rel + "</object>".len();

        let cell_attrs = body
            .find("<mxCell")
            .and_then(|s| {
                body[s..]
                    .find('>')
                    .map(|e| parse_xml_attrs(&body[s + 1..s + e]))
            })
            .unwrap_or_default();
        let geom_attrs = body
            .find("<mxGeometry")
            .and_then(|s| {
                body[s..]
                    .find('>')
                    .map(|e| parse_xml_attrs(&body[s + 1..s + e]))
            })
            .unwrap_or_default();

        match obj_attrs.get("pandora_kind").map(String::as_str) {
            Some("instrument") => {
                let Some(fp_raw) = obj_attrs.get("pandora_footprint_id") else {
                    warnings.push("Skipped instrument block missing `pandora_footprint_id`".into());
                    continue;
                };
                let fp_id = FootprintId::new(fp_raw)?;
                if let Some(cid) = obj_attrs.get("id") {
                    cell_id_to_fp.insert(cid.clone(), fp_id.clone());
                }
                let x = geom_attrs
                    .get("x")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let y = geom_attrs
                    .get("y")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let width = geom_attrs
                    .get("width")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(220.0);
                let height = geom_attrs
                    .get("height")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(96.0);
                let port_rotation_deg = obj_attrs
                    .get("pandora_port_rotation")
                    .and_then(|v| v.parse::<u16>().ok())
                    .map(|deg| (deg / 90 * 90) % 360)
                    .unwrap_or(0);
                let layout = NetlistNodeLayout {
                    footprint_id: fp_id.clone(),
                    x,
                    y,
                    width,
                    height,
                    port_rotation_deg,
                };
                let instrument_type = obj_attrs
                    .get("pandora_type")
                    .and_then(|s| InstrumentType::from_pps_code(s).ok());
                let family = obj_attrs
                    .get("pandora_family")
                    .and_then(|s| InstrumentFamily::from_pps_code(s).ok());
                node_layouts.push(layout.clone());
                nodes.push(ImportedDrawioNode {
                    footprint_id: fp_id,
                    driver_id: obj_attrs
                        .get("pandora_driver_id")
                        .filter(|s| !s.is_empty())
                        .cloned(),
                    instrument_type,
                    family,
                    label: obj_attrs.get("label").cloned().unwrap_or_default(),
                    layout,
                });
            }
            Some("wire") => {
                pending_wires.push((obj_attrs, cell_attrs));
            }
            _ => {}
        }
    }

    // Second pass: resolve wire endpoints from explicit pandora_* attrs or draw.io source/target cells.
    for (idx, (obj_attrs, cell_attrs)) in pending_wires.into_iter().enumerate() {
        let from_fp = obj_attrs
            .get("pandora_from_fp")
            .filter(|s| !s.is_empty())
            .map(FootprintId::new)
            .transpose()?
            .or_else(|| {
                cell_attrs
                    .get("source")
                    .and_then(|cid| cell_id_to_fp.get(cid).cloned())
            });
        let to_fp = obj_attrs
            .get("pandora_to_fp")
            .filter(|s| !s.is_empty())
            .map(FootprintId::new)
            .transpose()?
            .or_else(|| {
                cell_attrs
                    .get("target")
                    .and_then(|cid| cell_id_to_fp.get(cid).cloned())
            });

        let (Some(from_fp), Some(to_fp)) = (from_fp, to_fp) else {
            warnings.push(format!(
                "Skipped wire #{} missing valid source/target instrument linkage",
                idx + 1
            ));
            continue;
        };

        let from_term = canonicalize_terminal_id(
            obj_attrs
                .get("pandora_from_terminal")
                .filter(|s| !s.is_empty())
                .map(String::as_str)
                .unwrap_or("HI"),
        );
        let to_term = canonicalize_terminal_id(
            obj_attrs
                .get("pandora_to_terminal")
                .filter(|s| !s.is_empty())
                .map(String::as_str)
                .unwrap_or("HI"),
        );
        let via_interconnect = obj_attrs
            .get("pandora_via_interconnect")
            .filter(|s| !s.is_empty())
            .map(FootprintId::new)
            .transpose()?;
        let signal_role = obj_attrs
            .get("pandora_signal_role")
            .map(|s| SignalRole::from_pps_code(s))
            .unwrap_or(SignalRole::ForceHi);
        let id = obj_attrs
            .get("pandora_edge_id")
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("W{}", idx + 1));

        edges.push(NetlistEdge {
            id,
            from: TerminalRef::new(from_fp, from_term)?,
            to: TerminalRef::new(to_fp, to_term)?,
            via_interconnect,
            signal_role,
            label: obj_attrs.get("label").filter(|s| !s.is_empty()).cloned(),
            waypoints: Vec::new(),
        });
    }

    Ok(ImportedDrawioDiagram {
        netlist: ConnectionNetlist {
            name: diagram_name,
            description: String::new(),
            nodes: node_layouts,
            edges,
        },
        nodes,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_instruments::{InstrumentFootprint, InstrumentInstance};

    fn sample_bench_and_netlist() -> (BenchSetup, FootprintInventory, ConnectionNetlist) {
        let mut inv = FootprintInventory::default();
        let fp_cal = FootprintId::new("FP_CAL_4808_A").unwrap();
        let fp_dmm = FootprintId::new("FP_DMM_1281_A").unwrap();
        let fp_lead = FootprintId::new("FP_LEAD_LO1").unwrap();

        inv.upsert(InstrumentFootprint {
            footprint_id: fp_cal.clone(),
            display_tag: "Datron 4808".into(),
            serial_number: "SN-4808".into(),
            manufacturer: "Datron".into(),
            model: "4808".into(),
            family: InstrumentFamily::Calibrator,
            driver_id: "datron_4808".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        });
        inv.upsert(InstrumentFootprint {
            footprint_id: fp_dmm.clone(),
            display_tag: "Datron 1281".into(),
            serial_number: "SN-1281".into(),
            manufacturer: "Datron".into(),
            model: "1281".into(),
            family: InstrumentFamily::Multimeter,
            driver_id: "datron_1281".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        });
        inv.upsert(InstrumentFootprint {
            footprint_id: fp_lead.clone(),
            display_tag: "Low-Thermal Pair".into(),
            serial_number: "LT-01".into(),
            manufacturer: "Custom".into(),
            model: "PTFE".into(),
            family: InstrumentFamily::Interconnect,
            driver_id: "generic_interconnect".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        });

        let bench = BenchSetup {
            name: "4808 vs 1281 DCV".into(),
            description: String::new(),
            instances: vec![
                InstrumentInstance {
                    footprint_id: fp_cal.clone(),
                    instrument_type: InstrumentType::Dut,
                    enabled: true,
                    selected_spec_interval: Some("1y".into()),
                    pre_commands: None,
                    endpoint_override: None,
                },
                InstrumentInstance {
                    footprint_id: fp_dmm.clone(),
                    instrument_type: InstrumentType::MeasurementReference,
                    enabled: true,
                    selected_spec_interval: Some("90d".into()),
                    pre_commands: None,
                    endpoint_override: None,
                },
                InstrumentInstance {
                    footprint_id: fp_lead.clone(),
                    instrument_type: InstrumentType::Auxiliary,
                    enabled: true,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: None,
                },
            ],
        };

        let netlist = ConnectionNetlist {
            name: "10V DCV 2-Wire".into(),
            description: String::new(),
            nodes: vec![
                NetlistNodeLayout {
                    footprint_id: fp_cal.clone(),
                    x: 100.0,
                    y: 120.0,
                    width: 220.0,
                    height: 96.0,
                    port_rotation_deg: 0,
                },
                NetlistNodeLayout {
                    footprint_id: fp_dmm.clone(),
                    x: 520.0,
                    y: 120.0,
                    width: 220.0,
                    height: 96.0,
                    port_rotation_deg: 0,
                },
            ],
            edges: vec![
                NetlistEdge {
                    id: "W1".into(),
                    from: TerminalRef::new(fp_cal.clone(), "HI").unwrap(),
                    to: TerminalRef::new(fp_dmm.clone(), "HI").unwrap(),
                    via_interconnect: Some(fp_lead.clone()),
                    signal_role: SignalRole::ForceHi,
                    label: None,
                    waypoints: Vec::new(),
                },
                NetlistEdge {
                    id: "W2".into(),
                    from: TerminalRef::new(fp_cal, "LO").unwrap(),
                    to: TerminalRef::new(fp_dmm, "LO").unwrap(),
                    via_interconnect: Some(fp_lead),
                    signal_role: SignalRole::ForceLo,
                    label: None,
                    waypoints: Vec::new(),
                },
            ],
        };

        (bench, inv, netlist)
    }

    #[test]
    fn netlist_diff_detects_no_change_and_added_sense_wires() {
        let (_bench, _inv, net_2w) = sample_bench_and_netlist();
        assert!(!net_2w.diff(&net_2w).requires_operator_gate());

        let mut net_4w = net_2w.clone();
        net_4w.edges.push(NetlistEdge {
            id: "W3".into(),
            from: TerminalRef::parse("FP_CAL_4808_A:SENSE_HI").unwrap(),
            to: TerminalRef::parse("FP_DMM_1281_A:SENSE_HI").unwrap(),
            via_interconnect: None,
            signal_role: SignalRole::SenseHi,
            label: None,
            waypoints: Vec::new(),
        });

        let diff = net_2w.diff(&net_4w);
        assert!(diff.requires_operator_gate());
        assert_eq!(diff.edges_to_connect.len(), 1);
        assert!(diff.edges_to_disconnect.is_empty());
    }

    #[test]
    fn drawio_xml_export_and_import_round_trip_preserves_pandora_linkages() {
        let (bench, inv, netlist) = sample_bench_and_netlist();
        let xml = export_drawio_xml(&netlist, &bench, &inv);
        assert!(xml.contains("<mxfile"));
        assert!(xml.contains("pandora_footprint_id=\"FP_CAL_4808_A\""));
        assert!(xml.contains("pandora_via_interconnect=\"FP_LEAD_LO1\""));

        // Simulate user moving a block in draw.io before saving & re-importing
        let edited_xml = xml.replace("x=\"520.0\"", "x=\"640.0\"");
        let imported = import_drawio_xml(&edited_xml).expect("import draw.io XML");
        assert!(imported.warnings.is_empty());
        assert_eq!(imported.nodes.len(), 3);
        assert_eq!(imported.netlist.edges.len(), 2);
        assert_eq!(imported.netlist.nodes[1].x, 640.0);
        assert_eq!(
            imported.netlist.edges[0]
                .via_interconnect
                .as_ref()
                .map(FootprintId::as_str),
            Some("FP_LEAD_LO1")
        );
        assert!(!netlist.diff(&imported.netlist).requires_operator_gate());
    }

    #[test]
    fn synthesize_netlist_single_instrument_open_terminals_has_zero_wires() {
        let fp_cal = FootprintId::new("FP_CAL_4808_SOLO").unwrap();
        let mut inv = FootprintInventory::default();
        inv.upsert(InstrumentFootprint {
            footprint_id: fp_cal.clone(),
            display_tag: "Datron 4808 Solo".into(),
            serial_number: "000001".into(),
            manufacturer: "Datron".into(),
            model: "4808".into(),
            family: InstrumentFamily::Calibrator,
            driver_id: "datron_4808".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        });
        let bench = BenchSetup {
            name: "Standalone Self-Test".into(),
            description: String::new(),
            instances: vec![InstrumentInstance {
                footprint_id: fp_cal.clone(),
                instrument_type: InstrumentType::Dut,
                enabled: true,
                selected_spec_interval: None,
                pre_commands: None,
                endpoint_override: None,
            }],
        };
        let net = synthesize_netlist_for_wiring_group(
            crate::WiringGroup::OpenTerminals,
            &bench,
            &inv,
            crate::CableHarnessMode::IndividualLeads,
        );
        assert_eq!(net.nodes.len(), 1);
        assert!(net.edges.is_empty());
        let terms = terminals_for_footprint(&net, &fp_cal, Some(InstrumentFamily::Calibrator));
        assert!(terms.contains(&"HI".to_string()));
        assert!(terms.contains(&"LO".to_string()));
    }

    #[test]
    fn synthesize_netlist_datron_pair_zero_bleed_and_harness_modes() {
        let (bench, inv, _) = sample_bench_and_netlist();
        let net_2w = synthesize_netlist_for_wiring_group(
            crate::WiringGroup::DmmVoltageLeads,
            &bench,
            &inv,
            crate::CableHarnessMode::IndividualLeads,
        );
        assert_eq!(net_2w.edges.len(), 4);
        let xml = export_drawio_xml(&net_2w, &bench, &inv);
        assert!(!xml.contains("3458A"));
        assert!(!xml.contains("5720A"));

        let net_5w = synthesize_netlist_for_wiring_group(
            crate::WiringGroup::DmmVoltageLeads,
            &bench,
            &inv,
            crate::CableHarnessMode::Pentahose5Wire,
        );
        assert_eq!(net_5w.edges.len(), 9);
        let diff = net_2w.diff(&net_5w);
        assert!(diff.requires_operator_gate());
        assert_eq!(diff.edges_to_connect.len(), 5);
        assert!(diff.edges_to_disconnect.is_empty());

        let net_6w = synthesize_netlist_for_wiring_group(
            crate::WiringGroup::DmmVoltageLeads,
            &bench,
            &inv,
            crate::CableHarnessMode::Hexahose6WireGuard,
        );
        assert_eq!(net_6w.edges.len(), 10);
    }

    #[test]
    fn operator_gate_separates_connection_gates_from_critical_safety_modals() {
        use crate::protocol::OperatorGate;
        assert!(OperatorGate::WiringChange {
            group: crate::WiringGroup::DmmVoltageLeads,
            title: "Connect".into(),
            instructions: "Connect leads".into(),
        }
        .is_connection_gate());
        assert!(OperatorGate::ProtocolStepGate {
            point_label: "10V".into(),
            message: "Check leads".into(),
            wiring_group: Some(crate::WiringGroup::DmmResistance4WLeads),
        }
        .is_connection_gate());
        assert!(!OperatorGate::ProtocolStepGate {
            point_label: "Note".into(),
            message: "Pause".into(),
            wiring_group: None,
        }
        .is_connection_gate());
        assert!(!OperatorGate::ConfirmHighVoltage {
            max_voltage_v: 1000.0,
            function: "DCV".into(),
        }
        .is_connection_gate());
        assert!(!OperatorGate::ConfirmCalStore {
            shift_report: "OK".into(),
        }
        .is_connection_gate());
        assert!(!OperatorGate::DiagnosticFaultHalt {
            substate: "DIAG".into(),
            faults: vec![],
        }
        .is_connection_gate());
        assert!(!OperatorGate::AcalRecommended {
            current_temp_c: 38.0,
            last_acal_temp_c: Some(36.0),
        }
        .is_connection_gate());
    }

    #[test]
    fn fluke_5440_divider_wiring_group_routes_div_hi_and_div_lo() {
        let (bench, inv, _) = sample_bench_and_netlist();
        let net = synthesize_netlist_for_wiring_group(
            crate::WiringGroup::Fluke5440DividerLeads,
            &bench,
            &inv,
            crate::CableHarnessMode::IndividualLeads,
        );
        assert!(net
            .edges
            .iter()
            .any(|e| e.from.terminal == "DIV_HI" && e.to.terminal == "A_HI"));
        assert!(net
            .edges
            .iter()
            .any(|e| e.from.terminal == "DIV_LO" && e.to.terminal == "A_LO"));
    }
}
