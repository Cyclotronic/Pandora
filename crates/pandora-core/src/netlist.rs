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

/// Parses a `#RRGGBB` (or `RRGGBB`) hex color string into `[r, g, b]`.
pub fn parse_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

/// Formats `[r, g, b]` as a lowercase `#rrggbb` hex color string.
pub fn format_hex_rgb(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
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
    /// Empty => automatic orthogonal routing; non-empty => polyline with rounded corners.
    #[serde(default)]
    pub waypoints: Vec<[i32; 2]>,
    /// Optional user-selected custom hex stroke color (`#rrggbb`) overriding `signal_role.stroke_color()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_color: Option<String>,
    /// Optional user-dragged wire label offset `[dx, dy]` in unscaled canvas coordinates
    /// relative to the wire's automatic midpoint anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_offset: Option<[i32; 2]>,
}

impl NetlistEdge {
    /// Returns the effective `#rrggbb` stroke color for this wire (custom color when valid,
    /// otherwise the default color for `signal_role`).
    pub fn effective_stroke_color(&self) -> &str {
        if let Some(ref c) = self.custom_color {
            if parse_hex_rgb(c).is_some() {
                return c.as_str();
            }
        }
        self.signal_role.stroke_color()
    }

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
                        custom_color: None,
                        label_offset: None,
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
                        custom_color: None,
                        label_offset: None,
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
                custom_color: None,
                label_offset: None,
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

/// Side of a Block Diagram node where a physical terminal port sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PinSide {
    Left,
    Top,
    Right,
    Bottom,
}

impl PinSide {
    /// Rotates this side clockwise in 90° increments (`0`, `90`, `180`, `270`).
    pub fn rotate_cw(self, deg: u16) -> Self {
        let steps = (deg / 90) % 4;
        let mut s = self;
        for _ in 0..steps {
            s = match s {
                Self::Left => Self::Top,
                Self::Top => Self::Right,
                Self::Right => Self::Bottom,
                Self::Bottom => Self::Left,
            };
        }
        s
    }

    /// Unit outward normal vector `[dx, dy]` pointing away from the block edge.
    pub fn outward_normal(self) -> [f64; 2] {
        match self {
            Self::Left => [-1.0, 0.0],
            Self::Top => [0.0, -1.0],
            Self::Right => [1.0, 0.0],
            Self::Bottom => [0.0, 1.0],
        }
    }

    pub fn is_horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// Classifies the base (unrotated) block edge for a terminal name, strictly by instrument family
/// and terminal function so changing Standard/DUT roles never jumps pins unexpectedly.
pub fn classify_pin_side(
    term: &str,
    is_source_side: bool,
    is_interface: bool,
    has_rear_ports: bool,
) -> PinSide {
    let up = term.to_ascii_uppercase();
    if up.starts_with("REAR_") {
        return PinSide::Right;
    }
    if up == "IEEE-488"
        || up == "RS232"
        || up == "LAN"
        || up == "USB"
        || up == "EARTH"
        || up == "GND"
        || up == "GUARD"
    {
        return PinSide::Bottom;
    }
    if is_interface || has_rear_ports {
        return PinSide::Left;
    }
    if is_source_side {
        PinSide::Right
    } else {
        PinSide::Left
    }
}

/// Computed anchor position of a single terminal pin on a rendered Block Diagram node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockTerminalAnchor {
    pub abs_x: f64,
    pub abs_y: f64,
    /// Normalized `[0.0..=1.0]` X coordinate along the block width (for draw.io `exitX`/`entryX`).
    pub norm_x: f64,
    /// Normalized `[0.0..=1.0]` Y coordinate along the block height (for draw.io `exitY`/`entryY`).
    pub norm_y: f64,
    pub side: PinSide,
}

/// Effective unscaled geometry and terminal pin anchors of one instrument block.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub terminals: BTreeMap<String, BlockTerminalAnchor>,
}

/// Computes the effective block dimensions and exact terminal pin coordinates (both absolute
/// canvas coordinates and `[0..1]` normalized draw.io port coordinates) for `footprint_id`,
/// matching Pandora's Block Diagram canvas layout 1-to-1.
pub fn compute_block_geometry(
    netlist: &ConnectionNetlist,
    footprint_id: &FootprintId,
    node: &NetlistNodeLayout,
    inventory: &FootprintInventory,
    registry: &pandora_instruments::DriverRegistry,
    extra_param_lines: usize,
) -> BlockGeometry {
    let fp = inventory.get(footprint_id);
    let fam = fp.map(|f| f.family);
    let terms = predefined_terminals_for_footprint(netlist, footprint_id, inventory, registry);
    let is_interconnect = fam == Some(InstrumentFamily::Interconnect);
    let is_interface = fam == Some(InstrumentFamily::Interface);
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
    let ial_param_h = (extra_param_lines as f64) * 13.0;
    let width = if has_rear_ports || top_terms.len().max(bottom_terms.len()) >= 4 {
        node.width.max(276.0)
    } else if top_terms.len().max(bottom_terms.len()) >= 3 || extra_param_lines > 0 {
        node.width.max(230.0)
    } else {
        node.width
    };
    let height = (62.0 + top_pad_h + ial_param_h + (side_rows as f64) * 19.5 + bottom_pad_h)
        .max(node.height);

    let top_pad = 58.0 + top_pad_h + ial_param_h;
    let bot_reserve = if bottom_terms.is_empty() { 12.0 } else { 34.0 };
    let usable_h = (height - top_pad - bot_reserve).max(16.0);
    let usable_w = (width - 24.0).max(24.0);

    let mut terminals = BTreeMap::new();
    let mut insert_pin = |term: &str, abs_x: f64, abs_y: f64, side: PinSide| {
        let norm_x = ((abs_x - node.x) / width.max(1.0)).clamp(0.0, 1.0);
        let norm_y = ((abs_y - node.y) / height.max(1.0)).clamp(0.0, 1.0);
        terminals.insert(
            term.to_string(),
            BlockTerminalAnchor {
                abs_x,
                abs_y,
                norm_x,
                norm_y,
                side,
            },
        );
    };

    if !top_terms.is_empty() {
        let sp = usable_w / (top_terms.len() as f64);
        for (i, term) in top_terms.iter().enumerate() {
            let px = node.x + 12.0 + (i as f64 + 0.5) * sp;
            insert_pin(term, px, node.y, PinSide::Top);
        }
    }
    if !left_terms.is_empty() {
        let sp = (usable_h / (left_terms.len() as f64)).clamp(14.0, 24.0);
        for (i, term) in left_terms.iter().enumerate() {
            let py = node.y + top_pad + (i as f64 + 0.5) * sp;
            insert_pin(term, node.x, py, PinSide::Left);
        }
    }
    if !right_terms.is_empty() {
        let sp = (usable_h / (right_terms.len() as f64)).clamp(14.0, 24.0);
        for (i, term) in right_terms.iter().enumerate() {
            let py = node.y + top_pad + (i as f64 + 0.5) * sp;
            insert_pin(term, node.x + width, py, PinSide::Right);
        }
    }
    if !bottom_terms.is_empty() {
        let sp = usable_w / (bottom_terms.len() as f64);
        for (i, term) in bottom_terms.iter().enumerate() {
            let px = node.x + 12.0 + (i as f64 + 0.5) * sp;
            insert_pin(term, px, node.y + height, PinSide::Bottom);
        }
    }

    BlockGeometry {
        x: node.x,
        y: node.y,
        width,
        height,
        terminals,
    }
}

/// Computes obstacle-avoiding orthogonal intermediate waypoints in unscaled canvas coordinates
/// for a wire between `p1` (exiting `s1`) and `p2` (entering `s2`).
///
/// Each entry in `obstacles` is `[left, top, right, bottom]` (already expanded by desired clearance).
/// Used identically by both the interactive Block Diagram canvas and `.drawio` XML export.
pub fn compute_orthogonal_wire_waypoints(
    p1: [f64; 2],
    s1: PinSide,
    p2: [f64; 2],
    s2: PinSide,
    is_self_loop: bool,
    obstacles: &[[f64; 4]],
    grid_snap: f64,
) -> Vec<[f64; 2]> {
    let snap = |v: f64| -> f64 {
        if grid_snap > 1.0 {
            (v / grid_snap).round() * grid_snap
        } else {
            v
        }
    };
    let v_blocked = |x: f64, y0: f64, y1: f64| -> bool {
        let lo = y0.min(y1);
        let hi = y0.max(y1);
        obstacles
            .iter()
            .any(|r| x >= r[0] && x <= r[2] && hi >= r[1] && lo <= r[3])
    };
    let h_blocked = |y: f64, x0: f64, x1: f64| -> bool {
        let lo = x0.min(x1);
        let hi = x0.max(x1);
        obstacles
            .iter()
            .any(|r| y >= r[1] && y <= r[3] && hi >= r[0] && lo <= r[2])
    };

    let d1 = s1.outward_normal();
    let d2 = s2.outward_normal();

    if is_self_loop {
        if s1 == s2 && s1.is_horizontal() {
            let out_x = p1[0] + d1[0] * 36.0;
            return vec![[out_x, p1[1]], [out_x, p2[1]]];
        } else if s1 == s2 {
            let out_y = p1[1] + d1[1] * 36.0;
            return vec![[p1[0], out_y], [p2[0], out_y]];
        }
        let q1 = [p1[0] + d1[0] * 28.0, p1[1] + d1[1] * 28.0];
        let q2 = [p2[0] + d2[0] * 28.0, p2[1] + d2[1] * 28.0];
        return vec![q1, [q1[0], q2[1]], q2];
    }

    // Horizontal-to-horizontal facing each other (most common: Calibrator Right -> DMM Left).
    let facing_horiz = (s1 == PinSide::Right && s2 == PinSide::Left && p2[0] > p1[0] + 8.0)
        || (s1 == PinSide::Left && s2 == PinSide::Right && p1[0] > p2[0] + 8.0);
    if facing_horiz {
        if (p1[1] - p2[1]).abs() <= 4.0 && !h_blocked(p1[1], p1[0], p2[0]) {
            return Vec::new();
        }
        let raw_mid = (p1[0] + p2[0]) * 0.5;
        let snapped_mid = snap(raw_mid);
        let lo_x = p1[0].min(p2[0]) + 8.0;
        let hi_x = p1[0].max(p2[0]) - 8.0;
        let mid_x = if snapped_mid >= lo_x && snapped_mid <= hi_x {
            snapped_mid
        } else {
            raw_mid
        };
        if !v_blocked(mid_x, p1[1], p2[1])
            && !h_blocked(p1[1], p1[0], mid_x)
            && !h_blocked(p2[1], mid_x, p2[0])
        {
            return vec![[mid_x, p1[1]], [mid_x, p2[1]]];
        }
        // Route cleanly around obstructing blocks via nearest clear horizontal lane.
        let y_lo = p1[1].min(p2[1]);
        let y_hi = p1[1].max(p2[1]);
        let top_clear = snap(obstacles.iter().map(|r| r[1]).fold(y_lo, f64::min) - 16.0);
        let bot_clear = snap(obstacles.iter().map(|r| r[3]).fold(y_hi, f64::max) + 16.0);
        let lane_y = if (p1[1] - top_clear).abs() <= (p1[1] - bot_clear).abs() {
            top_clear
        } else {
            bot_clear
        };
        let p1_s = p1[0] + d1[0] * 20.0;
        let p2_s = p2[0] + d2[0] * 20.0;
        return vec![[p1_s, p1[1]], [p1_s, lane_y], [p2_s, lane_y], [p2_s, p2[1]]];
    }

    // Both ports on Top or Bottom (e.g. IEEE-488, GUARD, EARTH, or 90°/270° rotated blocks).
    if !s1.is_horizontal() && !s2.is_horizontal() {
        let facing_vert = (s1 == PinSide::Bottom && s2 == PinSide::Top && p2[1] > p1[1] + 8.0)
            || (s1 == PinSide::Top && s2 == PinSide::Bottom && p1[1] > p2[1] + 8.0);
        if facing_vert {
            if (p1[0] - p2[0]).abs() <= 4.0 && !v_blocked(p1[0], p1[1], p2[1]) {
                return Vec::new();
            }
            let mid_y = snap((p1[1] + p2[1]) * 0.5);
            if !h_blocked(mid_y, p1[0], p2[0])
                && !v_blocked(p1[0], p1[1], mid_y)
                && !v_blocked(p2[0], mid_y, p2[1])
            {
                return vec![[p1[0], mid_y], [p2[0], mid_y]];
            }
        }
        // Same-side vertical (e.g. Bottom -> Bottom) or obstructed vertical pair.
        let mut lane_y = if s1 == PinSide::Bottom && s2 == PinSide::Bottom {
            snap(p1[1].max(p2[1]) + 24.0)
        } else if s1 == PinSide::Top && s2 == PinSide::Top {
            snap(p1[1].min(p2[1]) - 24.0)
        } else {
            snap((p1[1] + p2[1]) * 0.5)
        };
        if h_blocked(lane_y, p1[0], p2[0]) {
            let bot_clear = snap(
                obstacles
                    .iter()
                    .map(|r| r[3])
                    .fold(p1[1].max(p2[1]), f64::max)
                    + 16.0,
            );
            let top_clear = snap(
                obstacles
                    .iter()
                    .map(|r| r[1])
                    .fold(p1[1].min(p2[1]), f64::min)
                    - 16.0,
            );
            lane_y = if s1 == PinSide::Top && s2 == PinSide::Top {
                top_clear
            } else if s1 == PinSide::Bottom && s2 == PinSide::Bottom {
                bot_clear
            } else if (lane_y - top_clear).abs() <= (lane_y - bot_clear).abs() {
                top_clear
            } else {
                bot_clear
            };
        }
        return vec![[p1[0], lane_y], [p2[0], lane_y]];
    }

    // Same-side horizontal or back-facing horizontal (e.g. Right -> Right or reversed Left/Right).
    if s1.is_horizontal() && s2.is_horizontal() {
        let p1_s = p1[0] + d1[0] * 24.0;
        let p2_s = p2[0] + d2[0] * 24.0;
        if s1 == s2 {
            let lane_x = if s1 == PinSide::Right {
                snap(p1_s.max(p2_s))
            } else {
                snap(p1_s.min(p2_s))
            };
            return vec![[lane_x, p1[1]], [lane_x, p2[1]]];
        }
        let y_lo = p1[1].min(p2[1]);
        let y_hi = p1[1].max(p2[1]);
        let top_clear = snap(obstacles.iter().map(|r| r[1]).fold(y_lo, f64::min) - 16.0);
        let bot_clear = snap(obstacles.iter().map(|r| r[3]).fold(y_hi, f64::max) + 16.0);
        let lane_y = if (p1[1] - top_clear).abs() <= (p1[1] - bot_clear).abs() {
            top_clear
        } else {
            bot_clear
        };
        return vec![[p1_s, p1[1]], [p1_s, lane_y], [p2_s, lane_y], [p2_s, p2[1]]];
    }

    // Mixed horizontal <-> vertical ports: step cleanly outward from each edge, then orthogonal bend.
    let q1 = [p1[0] + d1[0] * 24.0, p1[1] + d1[1] * 24.0];
    let q2 = [p2[0] + d2[0] * 24.0, p2[1] + d2[1] * 24.0];
    if s1.is_horizontal() {
        // Exit horizontally to q1.x (or q2.x if in front of p1), then vertically to q2.y.
        let corner_a = [q2[0], p1[1]];
        let going_outward =
            (corner_a[0] - p1[0]) * d1[0] >= 8.0 && (corner_a[1] - p2[1]) * d2[1] >= 8.0;
        if going_outward
            && !h_blocked(p1[1], p1[0], corner_a[0])
            && !v_blocked(corner_a[0], p1[1], p2[1])
        {
            return vec![corner_a];
        }
        vec![q1, [q1[0], q2[1]], q2]
    } else {
        let corner_b = [p1[0], q2[1]];
        let going_outward =
            (corner_b[1] - p1[1]) * d1[1] >= 8.0 && (corner_b[0] - p2[0]) * d2[0] >= 8.0;
        if going_outward
            && !v_blocked(p1[0], p1[1], corner_b[1])
            && !h_blocked(corner_b[1], p1[0], p2[0])
        {
            return vec![corner_b];
        }
        vec![q1, [q2[0], q1[1]], q2]
    }
}

/// Exports a Pandora [`ConnectionNetlist`] + [`BenchSetup`] + [`FootprintInventory`] to
/// uncompressed draw.io XML (`<mxfile>`) using the built-in IAL [`pandora_instruments::DriverRegistry`].
pub fn export_drawio_xml(
    netlist: &ConnectionNetlist,
    bench: &BenchSetup,
    inventory: &FootprintInventory,
) -> String {
    let registry = pandora_instruments::DriverRegistry::with_builtin_drivers();
    export_drawio_xml_with_registry(netlist, bench, inventory, &registry)
}

/// Exports a Pandora [`ConnectionNetlist`] + [`BenchSetup`] + [`FootprintInventory`] to
/// uncompressed draw.io XML (`<mxfile>`) with full visual layout parity (effective block dimensions,
/// rotated terminal anchor coordinates, obstacle-avoiding orthogonal wire waypoints, custom per-wire
/// colors, and dragged wire label offsets).
pub fn export_drawio_xml_with_registry(
    netlist: &ConnectionNetlist,
    bench: &BenchSetup,
    inventory: &FootprintInventory,
    registry: &pandora_instruments::DriverRegistry,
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
        "    <mxGraphModel dx=\"1200\" dy=\"800\" grid=\"1\" gridSize=\"20\" guides=\"1\" tooltips=\"1\" connect=\"1\" arrows=\"1\" fold=\"1\" page=\"1\" pageScale=\"1\" pageWidth=\"1169\" pageHeight=\"827\">"
    );
    let _ = writeln!(out, "      <root>");
    let _ = writeln!(out, "        <mxCell id=\"0\" />");
    let _ = writeln!(out, "        <mxCell id=\"1\" parent=\"0\" />");

    // Emit one draw.io <object> block per active instrument, interconnect, or interface instance.
    let mut cell_id_by_fp: BTreeMap<FootprintId, String> = BTreeMap::new();
    let mut geom_by_fp: BTreeMap<FootprintId, BlockGeometry> = BTreeMap::new();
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

        let fallback_node = if let Some(&lay) = layout_map.get(&inst.footprint_id) {
            lay.clone()
        } else {
            let col = (idx % 3) as f64;
            let row = (idx / 3) as f64;
            NetlistNodeLayout {
                footprint_id: inst.footprint_id.clone(),
                x: 80.0 + col * 320.0,
                y: 80.0 + row * 180.0,
                width: 240.0,
                height: 112.0,
                port_rotation_deg: 0,
            }
        };
        let rot = fallback_node.port_rotation_deg;
        let geom = compute_block_geometry(
            netlist,
            &inst.footprint_id,
            &fallback_node,
            inventory,
            registry,
            0,
        );
        let (x, y, w, h) = (geom.x, geom.y, geom.width, geom.height);
        geom_by_fp.insert(inst.footprint_id.clone(), geom);

        let cell_style = if matches!(inst.instrument_type, InstrumentType::Auxiliary)
            || family_code == "interconnect"
        {
            "rounded=1;whiteSpace=wrap;html=1;fillColor=#e2e8f0;strokeColor=#64748b;fontColor=#1e293b;fontStyle=1;"
        } else if family_code == "interface" {
            "rounded=1;whiteSpace=wrap;html=1;fillColor=#fef9c3;strokeColor=#b4820a;fontColor=#1e293b;fontStyle=1;"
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

    // Emit one draw.io <object> edge per point-to-point netlist wire with exact terminal anchors,
    // obstacle-avoiding orthogonal waypoints, custom stroke color, and label offset.
    for edge in &netlist.edges {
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

        let fallback_anchor = |fp_id: &FootprintId, default_side: PinSide| -> BlockTerminalAnchor {
            if let Some(g) = geom_by_fp.get(fp_id) {
                let (nx, ny) = match default_side {
                    PinSide::Left => (0.0, 0.5),
                    PinSide::Right => (1.0, 0.5),
                    PinSide::Top => (0.5, 0.0),
                    PinSide::Bottom => (0.5, 1.0),
                };
                BlockTerminalAnchor {
                    abs_x: g.x + g.width * nx,
                    abs_y: g.y + g.height * ny,
                    norm_x: nx,
                    norm_y: ny,
                    side: default_side,
                }
            } else {
                BlockTerminalAnchor {
                    abs_x: 0.0,
                    abs_y: 0.0,
                    norm_x: 0.5,
                    norm_y: 0.5,
                    side: default_side,
                }
            }
        };

        let src_anchor = geom_by_fp
            .get(&edge.from.footprint_id)
            .and_then(|g| g.terminals.get(&edge.from.terminal).copied())
            .unwrap_or_else(|| fallback_anchor(&edge.from.footprint_id, PinSide::Right));
        let dst_anchor = geom_by_fp
            .get(&edge.to.footprint_id)
            .and_then(|g| g.terminals.get(&edge.to.terminal).copied())
            .unwrap_or_else(|| fallback_anchor(&edge.to.footprint_id, PinSide::Left));

        let custom_color_attr = edge
            .custom_color
            .as_deref()
            .filter(|c| parse_hex_rgb(c).is_some())
            .map(|c| format!(" pandora_custom_color=\"{}\"", xml_escape(c)))
            .unwrap_or_default();
        let label_offset_attr = edge
            .label_offset
            .map(|[dx, dy]| format!(" pandora_label_offset=\"{dx},{dy}\""))
            .unwrap_or_default();
        let custom_wps_flag = if edge.waypoints.is_empty() { "0" } else { "1" };

        let _ = writeln!(
            out,
            "        <object id=\"{edge_cell_id}\" label=\"{}\" pandora_kind=\"wire\" pandora_edge_id=\"{}\" pandora_from_fp=\"{}\" pandora_from_terminal=\"{}\" pandora_to_fp=\"{}\" pandora_to_terminal=\"{}\" pandora_via_interconnect=\"{}\" pandora_signal_role=\"{}\" pandora_custom_waypoints=\"{custom_wps_flag}\"{custom_color_attr}{label_offset_attr}>",
            xml_escape(label),
            xml_escape(&edge.id),
            xml_escape(edge.from.footprint_id.as_str()),
            xml_escape(&edge.from.terminal),
            xml_escape(edge.to.footprint_id.as_str()),
            xml_escape(&edge.to.terminal),
            xml_escape(via_str),
            xml_escape(edge.signal_role.pps_code()),
        );
        let dashed_style = if edge.signal_role == SignalRole::Guard {
            "dashed=1;dashPattern=8 6;"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "          <mxCell style=\"edgeStyle=orthogonalEdgeStyle;jettySize=auto;orthogonalLoop=1;rounded=1;html=1;exitX={:.3};exitY={:.3};exitDx=0;exitDy=0;entryX={:.3};entryY={:.3};entryDx=0;entryDy=0;{dashed_style}strokeWidth={};strokeColor={};\" edge=\"1\" parent=\"1\" source=\"{src_cell}\" target=\"{dst_cell}\">",
            src_anchor.norm_x,
            src_anchor.norm_y,
            dst_anchor.norm_x,
            dst_anchor.norm_y,
            if edge.signal_role == SignalRole::InterfaceBus { 1 } else { 2 },
            edge.effective_stroke_color()
        );
        let obstacles: Vec<[f64; 4]> = geom_by_fp
            .iter()
            .filter(|(fp, _)| **fp != edge.from.footprint_id && **fp != edge.to.footprint_id)
            .map(|(_, g)| {
                [
                    g.x - 14.0,
                    g.y - 14.0,
                    g.x + g.width + 14.0,
                    g.y + g.height + 14.0,
                ]
            })
            .collect();
        let routed_waypoints: Vec<[f64; 2]> = if edge.waypoints.is_empty() {
            compute_orthogonal_wire_waypoints(
                [src_anchor.abs_x, src_anchor.abs_y],
                src_anchor.side,
                [dst_anchor.abs_x, dst_anchor.abs_y],
                dst_anchor.side,
                edge.from.footprint_id == edge.to.footprint_id,
                &obstacles,
                20.0,
            )
        } else {
            edge.waypoints
                .iter()
                .map(|&[x, y]| [x as f64, y as f64])
                .collect()
        };
        if routed_waypoints.is_empty() && edge.label_offset.is_none() {
            let _ = writeln!(
                out,
                "            <mxGeometry relative=\"1\" as=\"geometry\" />"
            );
        } else {
            let _ = writeln!(
                out,
                "            <mxGeometry relative=\"1\" as=\"geometry\">"
            );
            if !routed_waypoints.is_empty() {
                let _ = writeln!(out, "              <Array as=\"points\">");
                for [wx, wy] in &routed_waypoints {
                    let _ = writeln!(
                        out,
                        "                <mxPoint x=\"{wx:.1}\" y=\"{wy:.1}\" />"
                    );
                }
                let _ = writeln!(out, "              </Array>");
            }
            if let Some([dx, dy]) = edge.label_offset {
                let _ = writeln!(
                    out,
                    "              <mxPoint x=\"{dx}\" y=\"{dy}\" as=\"offset\" />"
                );
            }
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
    struct PendingDrawioWire {
        obj_attrs: BTreeMap<String, String>,
        cell_attrs: BTreeMap<String, String>,
        waypoints: Vec<[i32; 2]>,
        label_offset: Option<[i32; 2]>,
    }
    let mut cursor = 0usize;
    let mut pending_wires: Vec<PendingDrawioWire> = Vec::new();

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
                // Parse optional <Array as="points"><mxPoint ... /></Array> waypoints and
                // <mxPoint x="dx" y="dy" as="offset" /> label offset inside the wire <object> body.
                let mut parsed_wps: Vec<[i32; 2]> = Vec::new();
                if let Some(arr_s) = body.find("<Array") {
                    if let Some(arr_e) = body[arr_s..].find("</Array>") {
                        let arr_slice = &body[arr_s..arr_s + arr_e];
                        let mut p_cur = 0usize;
                        while let Some(pt_rel) = arr_slice[p_cur..].find("<mxPoint") {
                            let pt_s = p_cur + pt_rel;
                            let Some(pt_e_rel) = arr_slice[pt_s..].find('>') else {
                                break;
                            };
                            let pt_attrs = parse_xml_attrs(&arr_slice[pt_s + 1..pt_s + pt_e_rel]);
                            if let (Some(x), Some(y)) = (
                                pt_attrs.get("x").and_then(|v| v.parse::<f64>().ok()),
                                pt_attrs.get("y").and_then(|v| v.parse::<f64>().ok()),
                            ) {
                                parsed_wps.push([x.round() as i32, y.round() as i32]);
                            }
                            p_cur = pt_s + pt_e_rel + 1;
                        }
                    }
                }
                let mut parsed_label_offset: Option<[i32; 2]> = None;
                let mut p_cur = 0usize;
                while let Some(pt_rel) = body[p_cur..].find("<mxPoint") {
                    let pt_s = p_cur + pt_rel;
                    let Some(pt_e_rel) = body[pt_s..].find('>') else {
                        break;
                    };
                    let pt_attrs = parse_xml_attrs(&body[pt_s + 1..pt_s + pt_e_rel]);
                    if pt_attrs.get("as").map(String::as_str) == Some("offset") {
                        if let (Some(x), Some(y)) = (
                            pt_attrs.get("x").and_then(|v| v.parse::<f64>().ok()),
                            pt_attrs.get("y").and_then(|v| v.parse::<f64>().ok()),
                        ) {
                            parsed_label_offset = Some([x.round() as i32, y.round() as i32]);
                        }
                    }
                    p_cur = pt_s + pt_e_rel + 1;
                }
                pending_wires.push(PendingDrawioWire {
                    obj_attrs,
                    cell_attrs,
                    waypoints: parsed_wps,
                    label_offset: parsed_label_offset,
                });
            }
            _ => {}
        }
    }

    // Second pass: resolve wire endpoints from explicit pandora_* attrs or draw.io source/target cells.
    for (
        idx,
        PendingDrawioWire {
            obj_attrs,
            cell_attrs,
            waypoints: parsed_wps,
            label_offset: parsed_label_offset,
        },
    ) in pending_wires.into_iter().enumerate()
    {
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

        let custom_color = obj_attrs
            .get("pandora_custom_color")
            .and_then(|c| parse_hex_rgb(c).map(format_hex_rgb))
            .or_else(|| {
                cell_attrs.get("style").and_then(|st| {
                    st.split(';').find_map(|part| {
                        let (k, v) = part.split_once('=')?;
                        if k.trim() == "strokeColor" {
                            let norm = parse_hex_rgb(v).map(format_hex_rgb)?;
                            if !norm.eq_ignore_ascii_case(signal_role.stroke_color()) {
                                Some(norm)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    })
                })
            });

        let label_offset = obj_attrs
            .get("pandora_label_offset")
            .and_then(|s| {
                let (xs, ys) = s.split_once(',')?;
                Some([
                    xs.trim().parse::<i32>().ok()?,
                    ys.trim().parse::<i32>().ok()?,
                ])
            })
            .or(parsed_label_offset);

        let preserve_wps = obj_attrs
            .get("pandora_custom_waypoints")
            .map(String::as_str)
            != Some("0");
        let waypoints = if preserve_wps { parsed_wps } else { Vec::new() };

        edges.push(NetlistEdge {
            id,
            from: TerminalRef::new(from_fp, from_term)?,
            to: TerminalRef::new(to_fp, to_term)?,
            via_interconnect,
            signal_role,
            label: obj_attrs.get("label").filter(|s| !s.is_empty()).cloned(),
            waypoints,
            custom_color,
            label_offset,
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
                    custom_color: None,
                    label_offset: None,
                },
                NetlistEdge {
                    id: "W2".into(),
                    from: TerminalRef::new(fp_cal, "LO").unwrap(),
                    to: TerminalRef::new(fp_dmm, "LO").unwrap(),
                    via_interconnect: Some(fp_lead),
                    signal_role: SignalRole::ForceLo,
                    label: None,
                    waypoints: Vec::new(),
                    custom_color: None,
                    label_offset: None,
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
            custom_color: None,
            label_offset: None,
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

    #[test]
    fn drawio_xml_round_trip_preserves_custom_wire_color_label_offset_and_waypoints() {
        let (bench, inv, mut netlist) = sample_bench_and_netlist();
        netlist.nodes[0].port_rotation_deg = 90;
        netlist.edges[0].custom_color = Some("#ff5722".to_string());
        netlist.edges[0].label_offset = Some([32, -18]);
        netlist.edges[0].waypoints = vec![[360, 140], [420, 180]];

        let xml = export_drawio_xml(&netlist, &bench, &inv);
        assert!(xml.contains("gridSize=\"20\""));
        assert!(xml.contains("pandora_port_rotation=\"90\""));
        assert!(xml.contains("pandora_custom_color=\"#ff5722\""));
        assert!(xml.contains("strokeColor=#ff5722;"));
        assert!(xml.contains("pandora_label_offset=\"32,-18\""));
        assert!(xml.contains("<mxPoint x=\"32\" y=\"-18\" as=\"offset\" />"));
        assert!(xml.contains("pandora_custom_waypoints=\"1\""));
        // With 90 deg CW rotation on calibrator, Right-edge HI rotates to Bottom edge (exitY=1.000).
        assert!(xml.contains("exitY=1.000;"));

        let imported = import_drawio_xml(&xml).expect("import draw.io XML");
        assert!(imported.warnings.is_empty());
        assert_eq!(imported.netlist.nodes[0].port_rotation_deg, 90);
        assert_eq!(
            imported.netlist.edges[0].custom_color.as_deref(),
            Some("#ff5722")
        );
        assert_eq!(imported.netlist.edges[0].label_offset, Some([32, -18]));
        assert_eq!(
            imported.netlist.edges[0].waypoints,
            vec![[360, 140], [420, 180]]
        );
        // Uncustomized wire W2 keeps empty waypoints on re-import so auto-routing stays live.
        assert!(imported.netlist.edges[1].waypoints.is_empty());
        assert_eq!(imported.netlist.edges[1].custom_color, None);
        assert_eq!(imported.netlist.edges[1].label_offset, None);
    }

    #[test]
    fn orthogonal_wire_routing_avoids_obstructing_blocks_and_respects_pin_sides() {
        // Horizontal wire from x=300 to x=900 at y=200..260 with an obstacle block at x=480..720, y=140..320.
        let obs = [[466.0, 126.0, 734.0, 334.0]];
        let wps = compute_orthogonal_wire_waypoints(
            [300.0, 200.0],
            PinSide::Right,
            [900.0, 260.0],
            PinSide::Left,
            false,
            &obs,
            20.0,
        );
        assert_eq!(wps.len(), 4);
        // The horizontal bypass lane must sit strictly above (<= 126) or below (>= 334) the obstacle.
        let lane_y = wps[1][1];
        assert!(lane_y <= 126.0 || lane_y >= 334.0);
        assert!((wps[2][1] - lane_y).abs() < 1e-6);

        // Two Bottom-side ports (e.g. IEEE-488 or GUARD) exit downward into a clean shared lane.
        let bus_wps = compute_orthogonal_wire_waypoints(
            [200.0, 300.0],
            PinSide::Bottom,
            [600.0, 300.0],
            PinSide::Bottom,
            false,
            &[],
            20.0,
        );
        assert_eq!(bus_wps.len(), 2);
        assert!(bus_wps[0][1] > 300.0);
        assert!((bus_wps[0][1] - bus_wps[1][1]).abs() < 1e-6);
    }
}
