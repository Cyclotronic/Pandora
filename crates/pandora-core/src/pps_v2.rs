//! Pandora Protocol Script v2.0 (`.pps`) parser and exporter for Pandora 0.8.x.
//!
//! Generalizes PPS to be 100% instrument-agnostic via five structured sections:
//! - `@footprint` — persistent physical asset definitions ([`InstrumentFootprint`])
//! - `@cal_report` — machine-readable calibration certificates ([`DigitalCalReport`])
//! - `@bench` — per-setup instrument role bindings ([`BenchSetup`])
//! - `@netlist` — point-to-point Block Diagram wiring ([`ConnectionNetlist`])
//! - `@spell` (`version = 2.0`) — generalized multi-instrument test steps ([`PpsV2Step`])

use crate::cal_report::{
    CalReportFormat, CalReportPoint, DigitalCalReport, MeasureFunction, UncDistribution,
};
use crate::netlist::{ConnectionNetlist, NetlistEdge, SignalRole, TerminalRef};
use pandora_instruments::{
    BenchSetup, FootprintId, FootprintInventory, InstrumentFamily, InstrumentFootprint,
    InstrumentInstance, InstrumentType, InterconnectMetadata,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Single generalized test step in a PPS v2.0 `@spell` section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PpsV2Step {
    pub function: MeasureFunction,
    #[serde(default)]
    pub source_fp: Option<FootprintId>,
    #[serde(default)]
    pub measure_fp: Option<FootprintId>,
    #[serde(default)]
    pub aux_fps: Vec<FootprintId>,
    #[serde(default)]
    pub range_label: Option<String>,
    pub value: f64,
    pub unit: String,
    #[serde(default)]
    pub freq_hz: f64,
    #[serde(default = "default_samples")]
    pub samples: usize,
    #[serde(default)]
    pub reject: usize,
    #[serde(default)]
    pub soak_s: f64,
    #[serde(default)]
    pub note: Option<String>,
}

fn default_samples() -> usize {
    10
}

/// Complete parsed PPS v2.0 document combining inventory, reports, bench, netlist, and spell steps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PpsV2Document {
    pub version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub inventory: FootprintInventory,
    #[serde(default)]
    pub cal_reports: Vec<DigitalCalReport>,
    #[serde(default)]
    pub bench: BenchSetup,
    #[serde(default)]
    pub netlist: ConnectionNetlist,
    #[serde(default)]
    pub steps: Vec<PpsV2Step>,
}

fn quote_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_atom(s: &str) -> String {
    if s.is_empty()
        || s.chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '#' | '=' | ',' | ';'))
    {
        quote_str(s)
    } else {
        s.to_string()
    }
}

fn unquote(raw: &str) -> String {
    let s = raw.trim();
    if let Some(inner) = s.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => break,
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else if let Some(inner) = s.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        inner.to_string()
    } else {
        s.to_string()
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_dq = false;
    let mut in_sq = false;
    let mut esc = false;
    for (idx, ch) in line.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        if ch == '\\' && in_dq {
            esc = true;
            continue;
        }
        if ch == '"' && !in_sq {
            in_dq = !in_dq;
        } else if ch == '\'' && !in_dq {
            in_sq = !in_sq;
        } else if ch == '#' && !in_dq && !in_sq {
            return &line[..idx];
        }
    }
    line
}

/// Splits a statement line into `key=value` pairs while preserving quoted strings.
fn parse_kv_tokens(rest: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    let chars: Vec<char> = rest.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let k_start = i;
        while i < chars.len() && chars[i] != '=' && !chars[i].is_whitespace() {
            i += 1;
        }
        let key: String = chars[k_start..i].iter().collect();
        if i >= chars.len() || chars[i] != '=' {
            return Err(format!("Expected `key=value` token near `{key}`"));
        }
        i += 1; // skip '='
        let v_start = i;
        if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
            let quote = chars[i];
            i += 1;
            let mut esc = false;
            while i < chars.len() {
                if esc {
                    esc = false;
                    i += 1;
                    continue;
                }
                if chars[i] == '\\' && quote == '"' {
                    esc = true;
                    i += 1;
                    continue;
                }
                if chars[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
        } else {
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
        }
        let val_raw: String = chars[v_start..i].iter().collect();
        map.insert(key.to_ascii_lowercase(), unquote(&val_raw));
    }
    Ok(map)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SectionKind {
    None,
    Footprint,
    CalReport,
    Bench,
    Netlist,
    Spell,
}

fn finish_footprint(
    fields: &mut BTreeMap<String, String>,
    inv: &mut FootprintInventory,
) -> Result<(), String> {
    if fields.is_empty() {
        return Ok(());
    }
    let id_raw = fields
        .get("id")
        .ok_or_else(|| "@footprint section missing required `id`".to_string())?;
    let fp_id = FootprintId::new(id_raw)?;
    let family = fields
        .get("family")
        .map(|s| InstrumentFamily::from_pps_code(s))
        .transpose()?
        .unwrap_or(InstrumentFamily::ManualDevice);
    let interconnect = if family == InstrumentFamily::Interconnect
        || fields.contains_key("wire_type")
        || fields.contains_key("length_m")
    {
        Some(InterconnectMetadata {
            wire_type: fields.get("wire_type").cloned().unwrap_or_default(),
            length_m: fields.get("length_m").and_then(|v| v.parse::<f64>().ok()),
            connector_type: fields.get("connector_type").cloned().unwrap_or_default(),
            thermal_emf_uv: fields
                .get("thermal_emf_uv")
                .and_then(|v| v.parse::<f64>().ok()),
            lead_resistance_ohm: fields
                .get("lead_resistance_ohm")
                .and_then(|v| v.parse::<f64>().ok()),
        })
    } else {
        None
    };

    inv.upsert(InstrumentFootprint {
        footprint_id: fp_id.clone(),
        display_tag: fields
            .get("tag")
            .cloned()
            .unwrap_or_else(|| fp_id.as_str().to_string()),
        serial_number: fields.get("serial").cloned().unwrap_or_default(),
        manufacturer: fields.get("manufacturer").cloned().unwrap_or_default(),
        model: fields.get("model").cloned().unwrap_or_default(),
        family,
        driver_id: fields
            .get("driver")
            .cloned()
            .unwrap_or_else(|| "generic_interconnect".to_string()),
        user_notes: fields.get("notes").cloned().unwrap_or_default(),
        pdf_report_path: fields.get("pdf").cloned(),
        pdf_report_sha256: fields.get("pdf_sha256").cloned(),
        cal_report_id: fields.get("cal_report_id").cloned(),
        interconnect,
        fixed_point_standard: None,
    });
    fields.clear();
    Ok(())
}

fn finish_cal_report(
    fields: &mut BTreeMap<String, String>,
    points: &mut Vec<CalReportPoint>,
    reports: &mut Vec<DigitalCalReport>,
) -> Result<(), String> {
    if fields.is_empty() && points.is_empty() {
        return Ok(());
    }
    let cert_id = fields
        .get("cert_id")
        .cloned()
        .unwrap_or_else(|| "CAL-UNSPECIFIED".to_string());
    let report = DigitalCalReport {
        cert_id,
        footprint_id: fields.get("footprint_id").cloned(),
        issuer: fields.get("issuer").cloned().unwrap_or_default(),
        cal_date: fields.get("cal_date").cloned().unwrap_or_default(),
        due_date: fields.get("due_date").cloned(),
        pdf_path: fields.get("pdf_file").cloned(),
        pdf_sha256: fields.get("pdf_sha256").cloned(),
        ambient_temp_c: fields.get("temp_c").and_then(|v| v.parse::<f64>().ok()),
        ambient_temp_tol_c: fields.get("temp_tol_c").and_then(|v| v.parse::<f64>().ok()),
        ambient_rh_pct: fields.get("rh_pct").and_then(|v| v.parse::<f64>().ok()),
        ambient_rh_tol_pct: fields.get("rh_tol_pct").and_then(|v| v.parse::<f64>().ok()),
        source_format: CalReportFormat::NativePps,
        points: std::mem::take(points),
    };
    reports.push(report);
    fields.clear();
    Ok(())
}

/// Parses a PPS v2.0 text script (or JSON object) into a [`PpsV2Document`].
pub fn parse_pps_v2(raw: &str) -> Result<PpsV2Document, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') {
        return serde_json::from_str(trimmed)
            .map_err(|e| format!("Invalid PPS v2.0 JSON document: {e}"));
    }

    let mut doc = PpsV2Document {
        version: "2.0".to_string(),
        ..Default::default()
    };
    let mut section = SectionKind::None;
    let mut fp_fields: BTreeMap<String, String> = BTreeMap::new();
    let mut cr_fields: BTreeMap<String, String> = BTreeMap::new();
    let mut cr_points: Vec<CalReportPoint> = Vec::new();
    let mut wire_counter = 0usize;

    for (line_idx, raw_line) in raw.lines().enumerate() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let lineno = line_idx + 1;

        if line.starts_with('@') {
            match section {
                SectionKind::Footprint => finish_footprint(&mut fp_fields, &mut doc.inventory)?,
                SectionKind::CalReport => {
                    finish_cal_report(&mut cr_fields, &mut cr_points, &mut doc.cal_reports)?;
                }
                _ => {}
            }
            section = match line.to_ascii_lowercase().as_str() {
                "@footprint" => SectionKind::Footprint,
                "@cal_report" => SectionKind::CalReport,
                "@bench" => SectionKind::Bench,
                "@netlist" => SectionKind::Netlist,
                "@spell" => SectionKind::Spell,
                other => return Err(format!("Line {lineno}: unknown PPS v2.0 section `{other}`")),
            };
            continue;
        }

        match section {
            SectionKind::Footprint => {
                if let Some((k, v)) = line.split_once('=') {
                    fp_fields.insert(k.trim().to_ascii_lowercase(), unquote(v));
                } else {
                    return Err(format!(
                        "Line {lineno}: expected `key = value` in @footprint"
                    ));
                }
            }
            SectionKind::CalReport => {
                if let Some(rest) = line.strip_prefix("CAL_POINT") {
                    let kv = parse_kv_tokens(rest)
                        .map_err(|e| format!("Line {lineno}: CAL_POINT {e}"))?;
                    let function = MeasureFunction::from_pps_code(
                        kv.get("func").ok_or("CAL_POINT missing `func`")?,
                    )?;
                    let nominal_si = kv
                        .get("nominal")
                        .ok_or("CAL_POINT missing `nominal`")?
                        .parse::<f64>()
                        .map_err(|_| format!("Line {lineno}: invalid CAL_POINT `nominal`"))?;
                    let measured_si = kv
                        .get("measured")
                        .ok_or("CAL_POINT missing `measured`")?
                        .parse::<f64>()
                        .map_err(|_| format!("Line {lineno}: invalid CAL_POINT `measured`"))?;
                    let expanded_unc_si = kv
                        .get("u_exp")
                        .ok_or("CAL_POINT missing `u_exp`")?
                        .parse::<f64>()
                        .map_err(|_| format!("Line {lineno}: invalid CAL_POINT `u_exp`"))?;
                    let freq_hz = kv
                        .get("freq_hz")
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(0.0);
                    let coverage_factor_k = kv
                        .get("k")
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(2.0);
                    let coverage_prob = kv
                        .get("p")
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(0.9545);
                    let distribution = kv
                        .get("dist")
                        .map(|s| UncDistribution::from_pps_code(s))
                        .transpose()?
                        .unwrap_or(UncDistribution::Normal);
                    let dof = kv.get("dof").and_then(|v| {
                        if v.eq_ignore_ascii_case("inf") {
                            None
                        } else {
                            v.parse::<f64>().ok()
                        }
                    });
                    cr_points.push(CalReportPoint {
                        function,
                        range_label: kv.get("range").cloned(),
                        nominal_si,
                        freq_hz,
                        measured_si,
                        expanded_unc_si,
                        coverage_factor_k,
                        coverage_prob,
                        distribution,
                        dof,
                        reference_id: kv.get("ref_id").cloned(),
                    });
                } else if let Some((k, v)) = line.split_once('=') {
                    cr_fields.insert(k.trim().to_ascii_lowercase(), unquote(v));
                } else {
                    return Err(format!("Line {lineno}: unexpected syntax in @cal_report"));
                }
            }
            SectionKind::Bench => {
                if let Some(rest) = line.strip_prefix("INSTRUMENT") {
                    let kv = parse_kv_tokens(rest)
                        .map_err(|e| format!("Line {lineno}: INSTRUMENT {e}"))?;
                    let fp_id = FootprintId::new(kv.get("fp").ok_or("INSTRUMENT missing `fp`")?)?;
                    let instrument_type = InstrumentType::from_pps_code(
                        kv.get("type").ok_or("INSTRUMENT missing `type`")?,
                    )?;
                    let enabled = kv
                        .get("enabled")
                        .map(|v| !v.eq_ignore_ascii_case("false") && v != "0")
                        .unwrap_or(true);
                    doc.bench.instances.push(InstrumentInstance {
                        footprint_id: fp_id,
                        instrument_type,
                        enabled,
                        selected_spec_interval: kv.get("spec").cloned(),
                        pre_commands: kv.get("pre").cloned(),
                        endpoint_override: kv.get("endpoint").cloned(),
                    });
                } else if let Some((k, v)) = line.split_once('=') {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "name" => doc.bench.name = unquote(v),
                        "description" => doc.bench.description = unquote(v),
                        _ => {}
                    }
                }
            }
            SectionKind::Netlist => {
                if let Some(rest) = line.strip_prefix("WIRE") {
                    let kv =
                        parse_kv_tokens(rest).map_err(|e| format!("Line {lineno}: WIRE {e}"))?;
                    let from = TerminalRef::parse(kv.get("from").ok_or("WIRE missing `from`")?)?;
                    let to = TerminalRef::parse(kv.get("to").ok_or("WIRE missing `to`")?)?;
                    let via_interconnect = kv
                        .get("via")
                        .filter(|s| !s.is_empty())
                        .map(FootprintId::new)
                        .transpose()?;
                    let signal_role = kv
                        .get("role")
                        .map(|s| SignalRole::from_pps_code(s))
                        .unwrap_or(SignalRole::ForceHi);
                    wire_counter += 1;
                    let id = kv
                        .get("id")
                        .cloned()
                        .unwrap_or_else(|| format!("W{wire_counter}"));
                    doc.netlist.edges.push(NetlistEdge {
                        id,
                        from,
                        to,
                        via_interconnect,
                        signal_role,
                        label: kv.get("label").cloned(),
                        waypoints: Vec::new(),
                        custom_color: None,
                        label_offset: None,
                    });
                } else if let Some((k, v)) = line.split_once('=') {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "name" => doc.netlist.name = unquote(v),
                        "description" => doc.netlist.description = unquote(v),
                        _ => {}
                    }
                }
            }
            SectionKind::Spell | SectionKind::None => {
                if let Some(rest) = line.strip_prefix("STEP") {
                    let kv =
                        parse_kv_tokens(rest).map_err(|e| format!("Line {lineno}: STEP {e}"))?;
                    let function = MeasureFunction::from_pps_code(
                        kv.get("func").ok_or("STEP missing `func`")?,
                    )?;
                    let source_fp = kv
                        .get("src")
                        .filter(|s| !s.is_empty())
                        .map(FootprintId::new)
                        .transpose()?;
                    let measure_fp = kv
                        .get("meas")
                        .filter(|s| !s.is_empty())
                        .map(FootprintId::new)
                        .transpose()?;
                    let aux_fps = kv
                        .get("aux")
                        .map(|raw_aux| {
                            raw_aux
                                .split(',')
                                .filter(|s| !s.trim().is_empty())
                                .map(FootprintId::new)
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .transpose()?
                        .unwrap_or_default();
                    let value = kv
                        .get("value")
                        .ok_or("STEP missing `value`")?
                        .parse::<f64>()
                        .map_err(|_| format!("Line {lineno}: invalid STEP `value`"))?;
                    let unit = kv.get("unit").cloned().unwrap_or_else(|| "V".to_string());
                    let freq_hz = kv
                        .get("freq_hz")
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(0.0);
                    let samples = kv
                        .get("samples")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(10);
                    let reject = kv
                        .get("reject")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    let soak_s = kv
                        .get("soak_s")
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(0.0);
                    doc.steps.push(PpsV2Step {
                        function,
                        source_fp,
                        measure_fp,
                        aux_fps,
                        range_label: kv.get("range").cloned(),
                        value,
                        unit,
                        freq_hz,
                        samples,
                        reject,
                        soak_s,
                        note: kv.get("note").cloned(),
                    });
                } else if let Some((k, v)) = line.split_once('=') {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "version" => doc.version = unquote(v),
                        "name" => doc.name = unquote(v),
                        "description" => doc.description = unquote(v),
                        _ => {}
                    }
                }
            }
        }
    }

    match section {
        SectionKind::Footprint => finish_footprint(&mut fp_fields, &mut doc.inventory)?,
        SectionKind::CalReport => {
            finish_cal_report(&mut cr_fields, &mut cr_points, &mut doc.cal_reports)?;
        }
        _ => {}
    }

    Ok(doc)
}

/// Exports a [`PpsV2Document`] to canonical human-editable PPS v2.0 text format.
pub fn export_pps_v2(doc: &PpsV2Document) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Pandora Protocol Script (PPS v2.0)");

    for fp in doc.inventory.footprints.values() {
        let _ = writeln!(out, "\n@footprint");
        let _ = writeln!(out, "id = {}", quote_str(fp.footprint_id.as_str()));
        if !fp.display_tag.is_empty() {
            let _ = writeln!(out, "tag = {}", quote_str(&fp.display_tag));
        }
        if !fp.serial_number.is_empty() {
            let _ = writeln!(out, "serial = {}", quote_str(&fp.serial_number));
        }
        if !fp.manufacturer.is_empty() {
            let _ = writeln!(out, "manufacturer = {}", quote_str(&fp.manufacturer));
        }
        if !fp.model.is_empty() {
            let _ = writeln!(out, "model = {}", quote_str(&fp.model));
        }
        let _ = writeln!(out, "family = {}", fp.family.pps_code());
        let _ = writeln!(out, "driver = {}", quote_str(&fp.driver_id));
        if !fp.user_notes.is_empty() {
            let _ = writeln!(out, "notes = {}", quote_str(&fp.user_notes));
        }
        if let Some(pdf) = &fp.pdf_report_path {
            let _ = writeln!(out, "pdf = {}", quote_str(pdf));
        }
        if let Some(sha) = &fp.pdf_report_sha256 {
            let _ = writeln!(out, "pdf_sha256 = {}", quote_str(sha));
        }
        if let Some(ic) = &fp.interconnect {
            if !ic.wire_type.is_empty() {
                let _ = writeln!(out, "wire_type = {}", quote_str(&ic.wire_type));
            }
            if let Some(len) = ic.length_m {
                let _ = writeln!(out, "length_m = {len}");
            }
        }
    }

    for rep in &doc.cal_reports {
        let _ = writeln!(out, "\n@cal_report");
        let _ = writeln!(out, "cert_id = {}", quote_str(&rep.cert_id));
        if let Some(fp_id) = &rep.footprint_id {
            let _ = writeln!(out, "footprint_id = {}", quote_str(fp_id));
        }
        if !rep.issuer.is_empty() {
            let _ = writeln!(out, "issuer = {}", quote_str(&rep.issuer));
        }
        if !rep.cal_date.is_empty() {
            let _ = writeln!(out, "cal_date = {}", quote_str(&rep.cal_date));
        }
        if let Some(due) = &rep.due_date {
            let _ = writeln!(out, "due_date = {}", quote_str(due));
        }
        if let Some(pdf) = &rep.pdf_path {
            let _ = writeln!(out, "pdf_file = {}", quote_str(pdf));
        }
        if let Some(sha) = &rep.pdf_sha256 {
            let _ = writeln!(out, "pdf_sha256 = {}", quote_str(sha));
        }
        if let Some(t) = rep.ambient_temp_c {
            let _ = writeln!(out, "temp_c = {t}");
        }
        if let Some(rh) = rep.ambient_rh_pct {
            let _ = writeln!(out, "rh_pct = {rh}");
        }
        for pt in &rep.points {
            let _ = write!(out, "CAL_POINT func={}", pt.function.pps_code());
            if let Some(rng) = &pt.range_label {
                let _ = write!(out, " range={}", format_atom(rng));
            }
            let _ = write!(out, " nominal={}", pt.nominal_si);
            if pt.freq_hz != 0.0 {
                let _ = write!(out, " freq_hz={}", pt.freq_hz);
            }
            let _ = write!(
                out,
                " measured={} u_exp={} k={} dist={}",
                pt.measured_si,
                pt.expanded_unc_si,
                pt.coverage_factor_k,
                pt.distribution.pps_code()
            );
            match pt.dof {
                Some(d) => {
                    let _ = write!(out, " dof={d}");
                }
                None => {
                    let _ = write!(out, " dof=inf");
                }
            }
            if let Some(r) = &pt.reference_id {
                let _ = write!(out, " ref_id={}", quote_str(r));
            }
            let _ = writeln!(out);
        }
    }

    if !doc.bench.instances.is_empty() || !doc.bench.name.is_empty() {
        let _ = writeln!(out, "\n@bench");
        if !doc.bench.name.is_empty() {
            let _ = writeln!(out, "name = {}", quote_str(&doc.bench.name));
        }
        for inst in &doc.bench.instances {
            let _ = write!(
                out,
                "INSTRUMENT fp={} type={}",
                quote_str(inst.footprint_id.as_str()),
                inst.instrument_type.pps_code()
            );
            if let Some(spec) = &inst.selected_spec_interval {
                let _ = write!(out, " spec={}", format_atom(spec));
            }
            if let Some(pre) = &inst.pre_commands {
                let _ = write!(out, " pre={}", quote_str(pre));
            }
            if !inst.enabled {
                let _ = write!(out, " enabled=false");
            }
            let _ = writeln!(out);
        }
    }

    if !doc.netlist.edges.is_empty() || !doc.netlist.name.is_empty() {
        let _ = writeln!(out, "\n@netlist");
        if !doc.netlist.name.is_empty() {
            let _ = writeln!(out, "name = {}", quote_str(&doc.netlist.name));
        }
        for edge in &doc.netlist.edges {
            let _ = write!(
                out,
                "WIRE id={} from={} to={} role={}",
                format_atom(&edge.id),
                quote_str(&edge.from.to_string()),
                quote_str(&edge.to.to_string()),
                edge.signal_role.pps_code()
            );
            if let Some(via) = &edge.via_interconnect {
                let _ = write!(out, " via={}", quote_str(via.as_str()));
            }
            let _ = writeln!(out);
        }
    }

    if !doc.steps.is_empty() || !doc.name.is_empty() {
        let _ = writeln!(out, "\n@spell");
        let _ = writeln!(
            out,
            "version = {}",
            if doc.version.is_empty() {
                "2.0"
            } else {
                &doc.version
            }
        );
        if !doc.name.is_empty() {
            let _ = writeln!(out, "name = {}", quote_str(&doc.name));
        }
        for step in &doc.steps {
            let _ = write!(out, "STEP func={}", step.function.pps_code());
            if let Some(src) = &step.source_fp {
                let _ = write!(out, " src={}", quote_str(src.as_str()));
            }
            if let Some(meas) = &step.measure_fp {
                let _ = write!(out, " meas={}", quote_str(meas.as_str()));
            }
            if !step.aux_fps.is_empty() {
                let joined = step
                    .aux_fps
                    .iter()
                    .map(FootprintId::as_str)
                    .collect::<Vec<_>>()
                    .join(",");
                let _ = write!(out, " aux={}", quote_str(&joined));
            }
            if let Some(rng) = &step.range_label {
                let _ = write!(out, " range={}", format_atom(rng));
            }
            let _ = write!(
                out,
                " value={} unit={}",
                step.value,
                format_atom(&step.unit)
            );
            if step.freq_hz != 0.0 {
                let _ = write!(out, " freq_hz={}", step.freq_hz);
            }
            let _ = writeln!(
                out,
                " samples={} reject={} soak_s={}",
                step.samples, step.reject, step.soak_s
            );
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pps_v2_full_document_parse_and_round_trip() {
        let src = r#"
# Pandora Protocol Script v2.0 Example
@footprint
id = "FP_CAL_4808_A"
tag = "Datron 4808 Main"
serial = "SN-000101"
manufacturer = "Datron"
model = "4808"
family = calibrator
driver = "datron_4808"

@footprint
id = "FP_DMM_1281_A"
tag = "Datron 1281 Ref"
serial = "SN-000123"
manufacturer = "Datron"
model = "1281"
family = multimeter
driver = "datron_1281"

@footprint
id = "FP_LEAD_LO1"
tag = "Low-Thermal Pair"
family = interconnect
driver = "generic_interconnect"
wire_type = "PTFE OFHC"
length_m = 1.2

@cal_report
cert_id = "CAL-2026-0412"
footprint_id = "FP_DMM_1281_A"
issuer = "Example Metrology Lab"
cal_date = "2026-06-15"
due_date = "2027-06-15"
temp_c = 23.0
rh_pct = 45.0
CAL_POINT func=DCV range=10V nominal=10.0 measured=9.9999982 u_exp=1.8e-6 k=2.0 dist=normal dof=inf ref_id="FP_JVS_01"
CAL_POINT func=ACV range=10V nominal=10.0 freq_hz=1000 measured=9.99985 u_exp=0.00045 k=2.0 dist=normal dof=inf

@bench
name = "4808 Verification via 1281"
INSTRUMENT fp="FP_CAL_4808_A" type=dut spec=1y pre="O0"
INSTRUMENT fp="FP_DMM_1281_A" type=ref spec=90d pre="DCV 10,RESL8"

@netlist
name = "10V 2-Wire"
WIRE from="FP_CAL_4808_A:HI" to="FP_DMM_1281_A:HI" via="FP_LEAD_LO1" role=force_hi
WIRE from="FP_CAL_4808_A:LO" to="FP_DMM_1281_A:LO" via="FP_LEAD_LO1" role=force_lo

@spell
version = 2.0
name = "4808 10V DCV Verification via 1281"
STEP func=DCV src="FP_CAL_4808_A" meas="FP_DMM_1281_A" range=10V value=10.0 unit=V samples=16 reject=2 soak_s=8.0
"#;

        let parsed = parse_pps_v2(src).expect("parse PPS v2.0");
        assert_eq!(parsed.inventory.footprints.len(), 3);
        assert_eq!(parsed.cal_reports.len(), 1);
        assert_eq!(parsed.cal_reports[0].points.len(), 2);
        assert_eq!(parsed.bench.instances.len(), 2);
        assert_eq!(parsed.netlist.edges.len(), 2);
        assert_eq!(parsed.steps.len(), 1);
        assert_eq!(parsed.steps[0].samples, 16);

        let exported = export_pps_v2(&parsed);
        let reparsed = parse_pps_v2(&exported).expect("reparse exported PPS v2.0");
        assert_eq!(reparsed, parsed);

        // JSON round-trip
        let json = serde_json::to_string_pretty(&parsed).expect("json serialize");
        let from_json = parse_pps_v2(&json).expect("json deserialize");
        assert_eq!(from_json, parsed);
    }
}
