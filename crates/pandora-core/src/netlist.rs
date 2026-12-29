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
    BenchSetup, FootprintId, FootprintInventory, InstrumentFamily, InstrumentType,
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
            "ground" | "gnd" => Self::Ground,
            other => Self::Custom(other.to_string()),
        }
    }

    pub fn stroke_color(&self) -> &'static str {
        match self {
            Self::ForceHi | Self::CurrentHi => "#d32f2f",
            Self::ForceLo | Self::CurrentLo => "#212121",
            Self::SenseHi => "#f57c00",
            Self::SenseLo => "#1976d2",
            Self::Guard | Self::Ground => "#2e7d32",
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

    // Emit one draw.io <object> block per active non-interconnect instrument instance.
    let mut cell_id_by_fp: BTreeMap<FootprintId, String> = BTreeMap::new();
    let mut next_id = 2usize;

    for (idx, inst) in bench.active_instances().iter().enumerate() {
        let fp = inventory.get(&inst.footprint_id);
        if fp.is_some_and(|f| f.family == InstrumentFamily::Interconnect) {
            continue;
        }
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

        let (x, y, w, h) = if let Some(lay) = layout_map.get(&inst.footprint_id) {
            (lay.x, lay.y, lay.width, lay.height)
        } else {
            let col = (idx % 3) as f64;
            let row = (idx / 3) as f64;
            (80.0 + col * 320.0, 80.0 + row * 180.0, 220.0, 96.0)
        };

        let _ = writeln!(
            out,
            "        <object id=\"{cell_id}\" label=\"{}\" pandora_kind=\"instrument\" pandora_footprint_id=\"{}\" pandora_driver_id=\"{}\" pandora_type=\"{}\" pandora_family=\"{}\">",
            xml_escape(&label),
            xml_escape(inst.footprint_id.as_str()),
            xml_escape(driver_id),
            xml_escape(inst.instrument_type.pps_code()),
            xml_escape(family_code),
        );
        let _ = writeln!(
            out,
            "          <mxCell style=\"{}\" vertex=\"1\" parent=\"1\">",
            block_style_for_type(inst.instrument_type)
        );
        let _ = writeln!(
            out,
            "            <mxGeometry x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" as=\"geometry\" />"
        );
        let _ = writeln!(out, "          </mxCell>");
        let _ = writeln!(out, "        </object>");
    }

    // Emit one draw.io <object> edge per point-to-point netlist wire.
    for edge in &netlist.edges {
        let Some(src_cell) = cell_id_by_fp.get(&edge.from.footprint_id) else {
            continue;
        };
        let Some(dst_cell) = cell_id_by_fp.get(&edge.to.footprint_id) else {
            continue;
        };
        let edge_cell_id = format!("wire_{next_id}");
        next_id += 1;

        let default_label = match &edge.via_interconnect {
            Some(via) => format!("{} -> {} ({via})", edge.from.terminal, edge.to.terminal),
            None => format!("{} -> {}", edge.from.terminal, edge.to.terminal),
        };
        let label = edge.label.as_deref().unwrap_or(&default_label);
        let via_str = edge
            .via_interconnect
            .as_ref()
            .map(FootprintId::as_str)
            .unwrap_or("");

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
            "          <mxCell style=\"edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;strokeWidth=2;strokeColor={};\" edge=\"1\" parent=\"1\" source=\"{src_cell}\" target=\"{dst_cell}\">",
            edge.signal_role.stroke_color()
        );
        let _ = writeln!(
            out,
            "            <mxGeometry relative=\"1\" as=\"geometry\" />"
        );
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
                let layout = NetlistNodeLayout {
                    footprint_id: fp_id.clone(),
                    x,
                    y,
                    width,
                    height,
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

        let from_term = obj_attrs
            .get("pandora_from_terminal")
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| "HI".to_string());
        let to_term = obj_attrs
            .get("pandora_to_terminal")
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| "HI".to_string());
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
                },
                NetlistNodeLayout {
                    footprint_id: fp_dmm.clone(),
                    x: 520.0,
                    y: 120.0,
                    width: 220.0,
                    height: 96.0,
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
                },
                NetlistEdge {
                    id: "W2".into(),
                    from: TerminalRef::new(fp_cal, "LO").unwrap(),
                    to: TerminalRef::new(fp_dmm, "LO").unwrap(),
                    via_interconnect: Some(fp_lead),
                    signal_role: SignalRole::ForceLo,
                    label: None,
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
        assert_eq!(imported.nodes.len(), 2);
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
}
