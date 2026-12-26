//! PDF (`printpdf`) and Excel (`.xlsx` OOXML) exporters for Pandora Parametric Analyzer (PPA).
//!
//! - `export_family_pdf`: Landscape A4 vector PDF report with metadata header, extracted
//!   semiconductor/component KPIs, vector I-V curve plot, and paginated measurement table.
//! - `export_family_xlsx`: Standards-compliant OOXML `.xlsx` workbook (pure-Rust ZIP STORE + CRC32,
//!   zero extra crate dependencies) with `Summary` and `Measurements` worksheets and true numeric cells.

use crate::vi_tracer::{ViCurveFamily, ViTracerConfig};
use printpdf::path::{PaintMode, WindingOrder};
use printpdf::*;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

const DEJAVU_SANS_TTF: &[u8] = include_bytes!("../assets/DejaVuSans.ttf");
const DEJAVU_SANS_BOLD_TTF: &[u8] = include_bytes!("../assets/DejaVuSans-Bold.ttf");
const DEJAVU_SANS_MONO_TTF: &[u8] = include_bytes!("../assets/DejaVuSansMono.ttf");

/// Exports a captured `ViCurveFamily` to a Landscape A4 vector PDF report.
pub fn export_family_pdf(
    family: &ViCurveFamily,
    cfg: &ViTracerConfig,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }

    let page_w = Mm(297.0);
    let page_h = Mm(210.0);
    let (doc, page1, layer1) = PdfDocument::new(
        "Pandora Parametric Analyzer (PPA) — Characterization Report",
        page_w,
        page_h,
        "Layer 1",
    );

    let font_reg = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_TTF))
        .map_err(|e| format!("PDF font load error: {e}"))?;
    let font_bold = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_BOLD_TTF))
        .map_err(|e| format!("PDF bold font load error: {e}"))?;
    let font_mono = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| format!("PDF mono font load error: {e}"))?;

    let layer = doc.get_page(page1).get_layer(layer1);

    // Header banner
    draw_filled_rect(&layer, 12.0, 186.0, 273.0, 14.0, (0.07, 0.13, 0.22));
    crate::report::draw_pandora_pdf_mark(&layer, 14.5, 188.2, 9.6);
    layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
    layer.use_text(
        "PANDORA PARAMETRIC ANALYZER (PPA) — CHARACTERIZATION REPORT",
        13.0,
        Mm(26.5),
        Mm(194.5),
        &font_bold,
    );
    layer.use_text(
        format!(
            "Run #{}  |  {}  |  {}  |  {}",
            family.run_id,
            cfg.active_instrument_summary(),
            family.topology.label(),
            family.started_at.format("%Y-%m-%d %H:%M:%S UTC")
        ),
        8.5,
        Mm(26.5),
        Mm(188.8),
        &font_reg,
    );

    // Metadata & KPI strip
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.12, 0.16, None)));
    let mode_tag = if family.simulated {
        "Simulated Bench"
    } else {
        "Hardware Measurement"
    };
    let lab_suffix = cfg
        .lab_config
        .identity
        .format_report_line()
        .map(|s| format!("   •   {s}"))
        .unwrap_or_default();
    layer.use_text(
        format!(
            "Mode: {mode_tag}   •   Link: {}   •   Primary CH{}   •   Traces: {}   •   Total Points: {}{lab_suffix}",
            cfg.endpoint.bus_summary(),
            cfg.primary.channel_id,
            family.traces.len(),
            family.extracted.total_points
        ),
        8.5,
        Mm(14.0),
        Mm(179.0),
        &font_reg,
    );

    let mut kpi_x = 14.0_f32;
    for (k, v) in family.extracted.summary_items.iter().take(5) {
        draw_stroked_rect(&layer, kpi_x, 165.0, 52.0, 11.0, (0.78, 0.82, 0.88));
        layer.set_fill_color(Color::Rgb(Rgb::new(0.35, 0.40, 0.48, None)));
        layer.use_text(
            truncate_str(k, 24),
            7.0,
            Mm(kpi_x + 2.0),
            Mm(172.5),
            &font_reg,
        );
        layer.set_fill_color(Color::Rgb(Rgb::new(0.05, 0.25, 0.45, None)));
        layer.use_text(
            truncate_str(v, 22),
            8.5,
            Mm(kpi_x + 2.0),
            Mm(167.2),
            &font_mono,
        );
        kpi_x += 54.5;
    }

    // Vector I-V Curve Plot box (x: 18..282, y: 80..158)
    draw_vector_iv_plot(
        &layer, family, &font_bold, &font_mono, 24.0, 80.0, 256.0, 76.0,
    );

    // Compact preview table on page 1 (first 18 rows) + additional pages if more rows exist
    let all_rows = collect_table_rows(family);
    let mut row_cursor = 0usize;
    let first_page_cap = 15usize;
    draw_table_section(
        &layer,
        &all_rows,
        &mut row_cursor,
        first_page_cap,
        70.0,
        &font_bold,
        &font_mono,
    );

    while row_cursor < all_rows.len() {
        let (p_idx, l_idx) = doc.add_page(page_w, page_h, "Data Table");
        let next_layer = doc.get_page(p_idx).get_layer(l_idx);
        next_layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.14, 0.22, None)));
        next_layer.use_text(
            format!(
                "Pandora Parametric Analyzer (PPA) — Run #{} Measurement Data (continued)",
                family.run_id
            ),
            10.0,
            Mm(14.0),
            Mm(198.0),
            &font_bold,
        );
        draw_table_section(
            &next_layer,
            &all_rows,
            &mut row_cursor,
            40,
            190.0,
            &font_bold,
            &font_mono,
        );
    }

    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| format!("PDF write error: {e}"))?;
    Ok(())
}

struct TableRow {
    trace: String,
    pt: usize,
    v_forced: f64,
    v_meas: f64,
    i_meas: f64,
    p_mw: f64,
    status: &'static str,
    note: String,
}

fn collect_table_rows(family: &ViCurveFamily) -> Vec<TableRow> {
    let mut rows = Vec::new();
    for tr in &family.traces {
        for p in &tr.points {
            rows.push(TableRow {
                trace: tr.label.clone(),
                pt: p.point_idx + 1,
                v_forced: p.v_forced,
                v_meas: p.v_measured,
                i_meas: p.i_measured,
                p_mw: p.power_w * 1e3,
                status: if p.compliance_hit { "LIMIT" } else { "OK" },
                note: p.annotation.clone().unwrap_or_default(),
            });
        }
    }
    rows
}

fn draw_table_section(
    layer: &PdfLayerReference,
    rows: &[TableRow],
    cursor: &mut usize,
    max_rows: usize,
    top_y_mm: f32,
    font_bold: &IndirectFontRef,
    font_mono: &IndirectFontRef,
) {
    let mut y = top_y_mm;
    draw_filled_rect(layer, 14.0, y - 4.0, 269.0, 5.5, (0.90, 0.93, 0.97));
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.14, 0.22, None)));
    let headers = [
        (16.0, "Trace"),
        (58.0, "Pt"),
        (70.0, "V Forced (V)"),
        (106.0, "V Meas (V)"),
        (142.0, "I Meas (A)"),
        (182.0, "Power (mW)"),
        (214.0, "Status"),
        (232.0, "Annotation"),
    ];
    for (x, h) in headers {
        layer.use_text(h, 7.5, Mm(x), Mm(y - 2.5), font_bold);
    }
    y -= 6.5;

    let end = (*cursor + max_rows).min(rows.len());
    for row in &rows[*cursor..end] {
        layer.set_fill_color(Color::Rgb(Rgb::new(0.12, 0.14, 0.18, None)));
        layer.use_text(
            truncate_str(&row.trace, 22),
            7.0,
            Mm(16.0),
            Mm(y),
            font_mono,
        );
        layer.use_text(format!("{}", row.pt), 7.0, Mm(58.0), Mm(y), font_mono);
        layer.use_text(
            format!("{:+.5}", row.v_forced),
            7.0,
            Mm(70.0),
            Mm(y),
            font_mono,
        );
        layer.use_text(
            format!("{:+.5}", row.v_meas),
            7.0,
            Mm(106.0),
            Mm(y),
            font_mono,
        );
        layer.use_text(
            format!("{:+.5E}", row.i_meas),
            7.0,
            Mm(142.0),
            Mm(y),
            font_mono,
        );
        layer.use_text(format!("{:.4}", row.p_mw), 7.0, Mm(182.0), Mm(y), font_mono);
        if row.status == "LIMIT" {
            layer.set_fill_color(Color::Rgb(Rgb::new(0.75, 0.12, 0.12, None)));
        } else {
            layer.set_fill_color(Color::Rgb(Rgb::new(0.08, 0.45, 0.24, None)));
        }
        layer.use_text(row.status, 7.0, Mm(214.0), Mm(y), font_bold);
        layer.set_fill_color(Color::Rgb(Rgb::new(0.25, 0.28, 0.34, None)));
        layer.use_text(
            truncate_str(&row.note, 26),
            7.0,
            Mm(232.0),
            Mm(y),
            font_mono,
        );
        y -= 4.1;
    }
    *cursor = end;
}

#[allow(clippy::too_many_arguments)]
fn draw_vector_iv_plot(
    layer: &PdfLayerReference,
    family: &ViCurveFamily,
    font_bold: &IndirectFontRef,
    font_mono: &IndirectFontRef,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
) {
    draw_stroked_rect(layer, x0, y0, w, h, (0.45, 0.50, 0.58));

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for tr in &family.traces {
        for p in &tr.points {
            min_x = min_x.min(p.v_measured);
            max_x = max_x.max(p.v_measured);
            min_y = min_y.min(p.i_measured);
            max_y = max_y.max(p.i_measured);
        }
    }
    if !min_x.is_finite() || !min_y.is_finite() {
        return;
    }
    if (max_x - min_x).abs() < 1e-12 {
        min_x -= 1.0;
        max_x += 1.0;
    }
    if (max_y - min_y).abs() < 1e-15 {
        min_y -= 1e-6;
        max_y += 1e-6;
    }

    // Light gridlines (4x4)
    layer.set_outline_color(Color::Rgb(Rgb::new(0.86, 0.89, 0.93, None)));
    layer.set_outline_thickness(0.4);
    for i in 1..4 {
        let fx = x0 + w * (i as f32 / 4.0);
        let fy = y0 + h * (i as f32 / 4.0);
        draw_line(layer, fx, y0, fx, y0 + h);
        draw_line(layer, x0, fy, x0 + w, fy);
    }

    let palette = [
        (0.08, 0.45, 0.78),
        (0.08, 0.58, 0.36),
        (0.82, 0.45, 0.06),
        (0.72, 0.16, 0.45),
        (0.42, 0.24, 0.76),
    ];
    layer.set_outline_thickness(1.1);
    for (idx, tr) in family.traces.iter().enumerate() {
        if tr.points.len() < 2 {
            continue;
        }
        let (r, g, b) = palette[idx % palette.len()];
        layer.set_outline_color(Color::Rgb(Rgb::new(r, g, b, None)));
        let pts: Vec<(Point, bool)> = tr
            .points
            .iter()
            .map(|p| {
                let px = x0 + (((p.v_measured - min_x) / (max_x - min_x)) as f32) * w;
                let py = y0 + (((p.i_measured - min_y) / (max_y - min_y)) as f32) * h;
                (Point::new(Mm(px), Mm(py)), false)
            })
            .collect();
        let line = Polygon {
            rings: vec![pts],
            mode: PaintMode::Stroke,
            winding_order: WindingOrder::NonZero,
        };
        layer.add_polygon(line);
    }

    layer.set_fill_color(Color::Rgb(Rgb::new(0.15, 0.18, 0.24, None)));
    layer.use_text(
        format!(
            "X: {} [{:.3} .. {:.3}]    Y: {} [{:.3E} .. {:.3E}]",
            family.topology.x_axis_label(),
            min_x,
            max_x,
            family.topology.y_axis_label(),
            min_y,
            max_y
        ),
        7.2,
        Mm(x0),
        Mm(y0 - 4.2),
        font_mono,
    );
    layer.use_text(
        "Captured I-V Characteristic Family",
        8.5,
        Mm(x0),
        Mm(y0 + h + 2.0),
        font_bold,
    );
}

fn draw_line(layer: &PdfLayerReference, x1: f32, y1: f32, x2: f32, y2: f32) {
    let poly = Polygon {
        rings: vec![vec![
            (Point::new(Mm(x1), Mm(y1)), false),
            (Point::new(Mm(x2), Mm(y2)), false),
        ]],
        mode: PaintMode::Stroke,
        winding_order: WindingOrder::NonZero,
    };
    layer.add_polygon(poly);
}

fn draw_filled_rect(
    layer: &PdfLayerReference,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rgb: (f32, f32, f32),
) {
    layer.set_fill_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
    let poly = Polygon {
        rings: vec![vec![
            (Point::new(Mm(x), Mm(y)), false),
            (Point::new(Mm(x + w), Mm(y)), false),
            (Point::new(Mm(x + w), Mm(y + h)), false),
            (Point::new(Mm(x), Mm(y + h)), false),
        ]],
        mode: PaintMode::Fill,
        winding_order: WindingOrder::NonZero,
    };
    layer.add_polygon(poly);
}

fn draw_stroked_rect(
    layer: &PdfLayerReference,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rgb: (f32, f32, f32),
) {
    layer.set_outline_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
    layer.set_outline_thickness(0.6);
    let poly = Polygon {
        rings: vec![vec![
            (Point::new(Mm(x), Mm(y)), false),
            (Point::new(Mm(x + w), Mm(y)), false),
            (Point::new(Mm(x + w), Mm(y + h)), false),
            (Point::new(Mm(x), Mm(y + h)), false),
        ]],
        mode: PaintMode::Stroke,
        winding_order: WindingOrder::NonZero,
    };
    layer.add_polygon(poly);
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Exports a captured `ViCurveFamily` to a valid multi-sheet Excel `.xlsx` workbook
/// (`Summary` + `Measurements`) using pure-Rust OOXML + ZIP STORE (zero extra crate dependencies).
pub fn export_family_xlsx(
    family: &ViCurveFamily,
    cfg: &ViTracerConfig,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }

    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
</Types>"#;

    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

    let workbook_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Summary" sheetId="1" r:id="rId1"/>
    <sheet name="Measurements" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#;

    let workbook_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="2">
    <font><sz val="11"/><name val="Calibri"/></font>
    <font><b/><sz val="11"/><name val="Calibri"/></font>
  </fonts>
  <fills count="2">
    <fill><patternFill patternType="none"/></fill>
    <fill><patternFill patternType="gray125"/></fill>
  </fills>
  <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="2">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/>
  </cellXfs>
</styleSheet>"#;

    let sheet1_xml = build_summary_sheet_xml(family, cfg);
    let sheet2_xml = build_measurements_sheet_xml(family);

    let entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook_xml.as_bytes()),
        ("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes()),
        ("xl/styles.xml", styles_xml.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1_xml.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet2_xml.as_bytes()),
    ];

    let bytes = build_zip_store(&entries);
    std::fs::write(path, bytes).map_err(|e| e.to_string())?;
    Ok(())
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
            _ => out.push(ch),
        }
    }
    out
}

fn cell_str(col: &str, row: usize, val: &str, bold: bool) -> String {
    let style = if bold { " s=\"1\"" } else { "" };
    format!(
        "<c r=\"{col}{row}\" t=\"inlineStr\"{style}><is><t>{}</t></is></c>",
        xml_escape(val)
    )
}

fn cell_num(col: &str, row: usize, val: f64) -> String {
    if val.is_finite() {
        format!("<c r=\"{col}{row}\"><v>{val:.12E}</v></c>")
    } else {
        cell_str(col, row, "NaN", false)
    }
}

fn build_summary_sheet_xml(family: &ViCurveFamily, cfg: &ViTracerConfig) -> String {
    let mut rows = String::new();
    let pairs: Vec<(String, String)> = vec![
        (
            "Application".to_string(),
            "Pandora Parametric Analyzer (PPA)".to_string(),
        ),
        ("Run ID".to_string(), family.run_id.to_string()),
        (
            "Timestamp (UTC)".to_string(),
            family.started_at.to_rfc3339(),
        ),
        ("Instrument".to_string(), cfg.active_instrument_summary()),
        ("Topology".to_string(), family.topology.label().to_string()),
        ("Endpoint".to_string(), cfg.endpoint.bus_summary()),
        (
            "Mode".to_string(),
            if family.simulated {
                "Simulated".to_string()
            } else {
                "Hardware".to_string()
            },
        ),
        (
            "Primary Channel".to_string(),
            format!("CH{}", cfg.primary.channel_id),
        ),
        (
            "Total Points".to_string(),
            family.extracted.total_points.to_string(),
        ),
    ];

    rows.push_str(&format!(
        "<row r=\"1\">{}{}</row>",
        cell_str("A", 1, "Parameter", true),
        cell_str("B", 1, "Value", true)
    ));
    let mut r = 2usize;
    for (k, v) in pairs {
        rows.push_str(&format!(
            "<row r=\"{r}\">{}{}</row>",
            cell_str("A", r, &k, false),
            cell_str("B", r, &v, false)
        ));
        r += 1;
    }
    r += 1;
    rows.push_str(&format!(
        "<row r=\"{r}\">{}{}</row>",
        cell_str("A", r, "Extracted Metric", true),
        cell_str("B", r, "Result", true)
    ));
    r += 1;
    for (k, v) in &family.extracted.summary_items {
        rows.push_str(&format!(
            "<row r=\"{r}\">{}{}</row>",
            cell_str("A", r, k, false),
            cell_str("B", r, v, false)
        ));
        r += 1;
    }

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
         <sheetData>{rows}</sheetData></worksheet>"
    )
}

fn build_measurements_sheet_xml(family: &ViCurveFamily) -> String {
    let mut rows = String::new();
    let headers = [
        ("A", "run_id"),
        ("B", "trace_idx"),
        ("C", "point_idx"),
        ("D", "timestamp_utc"),
        ("E", "step_label"),
        ("F", "step_value"),
        ("G", "v_forced_v"),
        ("H", "v_measured_v"),
        ("I", "i_measured_a"),
        ("J", "power_w"),
        ("K", "compliance_hit"),
        ("L", "annotation"),
    ];
    rows.push_str("<row r=\"1\">");
    for (c, h) in headers {
        rows.push_str(&cell_str(c, 1, h, true));
    }
    rows.push_str("</row>");

    let mut r = 2usize;
    for tr in &family.traces {
        for p in &tr.points {
            rows.push_str(&format!(
                "<row r=\"{r}\">{}{}{}{}{}{}{}{}{}{}{}{}</row>",
                cell_num("A", r, p.run_id as f64),
                cell_num("B", r, p.trace_idx as f64),
                cell_num("C", r, p.point_idx as f64),
                cell_str("D", r, &p.timestamp.to_rfc3339(), false),
                cell_str("E", r, &tr.label, false),
                cell_num("F", r, p.step_value),
                cell_num("G", r, p.v_forced),
                cell_num("H", r, p.v_measured),
                cell_num("I", r, p.i_measured),
                cell_num("J", r, p.power_w),
                cell_str(
                    "K",
                    r,
                    if p.compliance_hit { "TRUE" } else { "FALSE" },
                    false
                ),
                cell_str("L", r, p.annotation.as_deref().unwrap_or(""), false),
            ));
            r += 1;
        }
    }

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
         <sheetData>{rows}</sheetData></worksheet>"
    )
}

/// Minimal standard IEEE 802.3 CRC-32 for ZIP archive entries.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Packs `(path, bytes)` entries into an uncompressed (STORE, method 0) ZIP archive.
fn build_zip_store(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let len = data.len() as u32;
        let offset = out.len() as u32;

        // Local file header
        out.write_all(&0x0403_4B50u32.to_le_bytes()).unwrap();
        out.write_all(&20u16.to_le_bytes()).unwrap(); // version needed
        out.write_all(&0u16.to_le_bytes()).unwrap(); // flags
        out.write_all(&0u16.to_le_bytes()).unwrap(); // method = STORE
        out.write_all(&0u16.to_le_bytes()).unwrap(); // mod time
        out.write_all(&0u16.to_le_bytes()).unwrap(); // mod date
        out.write_all(&crc.to_le_bytes()).unwrap();
        out.write_all(&len.to_le_bytes()).unwrap();
        out.write_all(&len.to_le_bytes()).unwrap();
        out.write_all(&(name_bytes.len() as u16).to_le_bytes())
            .unwrap();
        out.write_all(&0u16.to_le_bytes()).unwrap(); // extra len
        out.write_all(name_bytes).unwrap();
        out.write_all(data).unwrap();

        // Central directory header
        central.write_all(&0x0201_4B50u32.to_le_bytes()).unwrap();
        central.write_all(&20u16.to_le_bytes()).unwrap(); // version made by
        central.write_all(&20u16.to_le_bytes()).unwrap(); // version needed
        central.write_all(&0u16.to_le_bytes()).unwrap(); // flags
        central.write_all(&0u16.to_le_bytes()).unwrap(); // method = STORE
        central.write_all(&0u16.to_le_bytes()).unwrap(); // mod time
        central.write_all(&0u16.to_le_bytes()).unwrap(); // mod date
        central.write_all(&crc.to_le_bytes()).unwrap();
        central.write_all(&len.to_le_bytes()).unwrap();
        central.write_all(&len.to_le_bytes()).unwrap();
        central
            .write_all(&(name_bytes.len() as u16).to_le_bytes())
            .unwrap();
        central.write_all(&0u16.to_le_bytes()).unwrap(); // extra len
        central.write_all(&0u16.to_le_bytes()).unwrap(); // comment len
        central.write_all(&0u16.to_le_bytes()).unwrap(); // disk start
        central.write_all(&0u16.to_le_bytes()).unwrap(); // internal attrs
        central.write_all(&0u32.to_le_bytes()).unwrap(); // external attrs
        central.write_all(&offset.to_le_bytes()).unwrap();
        central.write_all(name_bytes).unwrap();
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

    // End of central directory record
    out.write_all(&0x0605_4B50u32.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();
    out.write_all(&(entries.len() as u16).to_le_bytes())
        .unwrap();
    out.write_all(&(entries.len() as u16).to_le_bytes())
        .unwrap();
    out.write_all(&cd_size.to_le_bytes()).unwrap();
    out.write_all(&cd_offset.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap();

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vi_tracer::{
        extract_vi_parameters, ViCurveTrace, ViSamplePoint, ViTestTopology, ViTracerConfig,
    };
    use chrono::Utc;
    use pandora_instruments::smu::SmuFamily;

    #[test]
    fn exports_valid_pdf_and_xlsx_files() {
        let cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2600Series,
            ViTestTopology::TwoTerminalResistor,
        );
        let pts: Vec<ViSamplePoint> = (0..10)
            .map(|i| {
                let v = i as f64;
                let curr = v / 1000.0;
                ViSamplePoint {
                    run_id: 42,
                    trace_idx: 0,
                    point_idx: i,
                    timestamp: Utc::now(),
                    step_value: 0.0,
                    v_forced: v,
                    v_measured: v,
                    i_measured: curr,
                    power_w: v * curr,
                    compliance_hit: false,
                    annotation: if i == 5 {
                        Some("Midpoint".to_string())
                    } else {
                        None
                    },
                }
            })
            .collect();
        let traces = vec![ViCurveTrace {
            trace_idx: 0,
            step_value: 0.0,
            label: "Primary Sweep".to_string(),
            points: pts,
        }];
        let extracted = extract_vi_parameters(cfg.topology, &traces);
        let fam = ViCurveFamily {
            run_id: 42,
            started_at: Utc::now(),
            completed_at: Some(Utc::now()),
            family: cfg.family,
            topology: cfg.topology,
            simulated: true,
            traces,
            extracted,
        };

        let dir = std::env::temp_dir().join("pandora_ppa_export_test");
        let _ = std::fs::create_dir_all(&dir);
        let pdf_path = dir.join("test_ppa.pdf");
        let xlsx_path = dir.join("test_ppa.xlsx");

        export_family_pdf(&fam, &cfg, &pdf_path).expect("PDF export must succeed");
        export_family_xlsx(&fam, &cfg, &xlsx_path).expect("XLSX export must succeed");

        let pdf_bytes = std::fs::read(&pdf_path).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"), "Missing PDF header");
        assert!(pdf_bytes.len() > 2000, "PDF unexpectedly small");

        let xlsx_bytes = std::fs::read(&xlsx_path).unwrap();
        assert!(xlsx_bytes.starts_with(b"PK\x03\x04"), "Missing ZIP header");
        let as_lossy = String::from_utf8_lossy(&xlsx_bytes);
        assert!(as_lossy.contains("xl/worksheets/sheet1.xml"));
        assert!(as_lossy.contains("xl/worksheets/sheet2.xml"));
        assert!(as_lossy.contains("Midpoint"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
