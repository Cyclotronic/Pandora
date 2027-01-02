//! Vector PDF report generator for thermal temperature-coefficient sweeps.

use pandora_core::thermal_sweep::*;
use printpdf::path::{PaintMode, WindingOrder};
use printpdf::*;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

const DEJAVU_SANS_TTF: &[u8] = include_bytes!("../assets/DejaVuSans.ttf");
const DEJAVU_SANS_BOLD_TTF: &[u8] = include_bytes!("../assets/DejaVuSans-Bold.ttf");
const DEJAVU_SANS_MONO_TTF: &[u8] = include_bytes!("../assets/JetBrainsMono-Regular.ttf");

fn draw_rect(
    layer: &PdfLayerReference,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill: Option<(f32, f32, f32)>,
    stroke: Option<((f32, f32, f32), f32)>,
) {
    let pts = vec![
        (Point::new(Mm(x), Mm(y)), false),
        (Point::new(Mm(x + w), Mm(y)), false),
        (Point::new(Mm(x + w), Mm(y + h)), false),
        (Point::new(Mm(x), Mm(y + h)), false),
    ];
    let mode = match (fill, stroke) {
        (Some(_), Some(_)) => PaintMode::FillStroke,
        (Some(_), None) => PaintMode::Fill,
        (None, Some(_)) => PaintMode::Stroke,
        (None, None) => return,
    };
    if let Some((r, g, b)) = fill {
        layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
    }
    if let Some(((r, g, b), width_pt)) = stroke {
        layer.set_outline_color(Color::Rgb(Rgb::new(r, g, b, None)));
        layer.set_outline_thickness(width_pt);
    }
    layer.add_polygon(Polygon {
        rings: vec![pts],
        mode,
        winding_order: WindingOrder::NonZero,
    });
}

fn draw_polyline(
    layer: &PdfLayerReference,
    pts: &[(f32, f32)],
    rgb: (f32, f32, f32),
    thickness_pt: f32,
) {
    if pts.len() < 2 {
        return;
    }
    layer.set_outline_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
    layer.set_outline_thickness(thickness_pt);
    layer.add_line(Line {
        points: pts
            .iter()
            .map(|&(x, y)| (Point::new(Mm(x), Mm(y)), false))
            .collect(),
        is_closed: false,
    });
}

/// Generates a `tckit`-style Landscape A4 vector PDF report containing TC summary metrics,
/// time-series temperature + DUT plot, and TC hysteresis + quadratic fit curve with Box-Method overlay.
pub fn write_thermal_tc_pdf_report(
    samples: &[ThermalSweepSample],
    analysis: &ThermalTcAnalysis,
    cfg: &ThermalSweepConfig,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let (doc, page1, layer1) = PdfDocument::new(
        "Pandora-PPA Thermal Sweep & TC Characterization Report",
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font_reg = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_TTF))
        .map_err(|e| format!("PDF font error: {e}"))?;
    let font_bold = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_BOLD_TTF))
        .map_err(|e| format!("PDF bold font error: {e}"))?;
    let font_mono = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| format!("PDF mono font error: {e}"))?;

    let layer = doc.get_page(page1).get_layer(layer1);

    // Header banner
    draw_rect(
        &layer,
        12.0,
        186.0,
        273.0,
        14.0,
        Some((0.07, 0.13, 0.22)),
        None,
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
    layer.use_text(
        "PANDORA-PPA — THERMAL SWEEP & TEMPERATURE COEFFICIENT (TC) REPORT",
        12.0,
        Mm(16.0),
        Mm(194.2),
        &font_bold,
    );
    layer.use_text(
        format!(
            "DUT: {} ({:.6} {})  |  Controller: {}  |  Ref Sensor: {}  |  Samples: {}",
            cfg.dut_name,
            cfg.dut_nominal,
            cfg.dut_unit,
            cfg.controller.short_label(),
            analysis.reference_sensor.label(),
            analysis.sample_count
        ),
        8.2,
        Mm(16.0),
        Mm(188.6),
        &font_reg,
    );

    // Summary metrics box
    draw_rect(
        &layer,
        12.0,
        152.0,
        273.0,
        30.0,
        Some((0.96, 0.97, 0.99)),
        Some(((0.75, 0.80, 0.86), 0.6)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.14, 0.20, None)));
    layer.use_text(
        format!(
            "Box-Method TC: {:+.4} ppm/°C   |   Temp Span: {:.3} .. {:.3} °C (ΔT = {:.3} °C)   |   Peak-to-Peak: {:.4} ppm",
            analysis.box_tc_ppm_per_c,
            analysis.t_min_c,
            analysis.t_max_c,
            analysis.t_span_c,
            analysis.ppm_span
        ),
        9.0,
        Mm(16.0),
        Mm(174.5),
        &font_bold,
    );
    layer.use_text(
        format!(
            "Linear Fit (T_ref={:.1} °C): α₁ = {:+.4} ppm/°C  (R² = {:.5})   |   Detrended: {} (Δdrift = {:+.4} ppm)",
            analysis.t_ref_c,
            analysis.linear_alpha_ppm_per_c,
            analysis.linear_r2,
            if analysis.detrended { "YES" } else { "NO" },
            analysis.drift_ppm_total
        ),
        8.3,
        Mm(16.0),
        Mm(166.0),
        &font_mono,
    );
    let t0_str = analysis
        .turnover_temp_c
        .map(|t0| format!("{t0:.2} °C"))
        .unwrap_or_else(|| "N/A".into());
    let hyst_str = analysis
        .hysteresis_mid_ppm
        .map(|h| format!("{h:+.4} ppm"))
        .unwrap_or_else(|| "N/A".into());
    layer.use_text(
        format!(
            "Quadratic Fit: α = {:+.4} ppm/°C, β = {:+.5} ppm/°C²  (R² = {:.5})  |  Turnover T₀: {}  |  Mid Hysteresis: {}",
            analysis.quad_alpha_ppm_per_c,
            analysis.quad_beta_ppm_per_c2,
            analysis.quad_r2,
            t0_str,
            hyst_str
        ),
        8.3,
        Mm(16.0),
        Mm(157.5),
        &font_mono,
    );

    // Left Plot: Time Series (Temperature + DUT ppm vs Elapsed Hours)
    let lx = 18.0f32;
    let ly = 26.0f32;
    let lw = 122.0f32;
    let lh = 114.0f32;
    draw_rect(
        &layer,
        lx,
        ly,
        lw,
        lh,
        Some((1.0, 1.0, 1.0)),
        Some(((0.35, 0.40, 0.48), 0.7)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.14, 0.20, None)));
    layer.use_text(
        "Time Series: Software SV & Ref Temp (blue/orange) vs DUT ppm (teal)",
        8.0,
        Mm(lx),
        Mm(ly + lh + 3.0),
        &font_bold,
    );
    let max_h = samples
        .last()
        .map(|s| (s.elapsed_s / 3600.0).max(1e-4))
        .unwrap_or(1.0);
    let t_pad = (analysis.t_span_c * 0.1).max(0.5);
    let t_lo = analysis.t_min_c - t_pad;
    let t_hi = analysis.t_max_c + t_pad;
    let y_pad = (analysis.ppm_span * 0.12).max(0.2);
    let y_lo = analysis.ppm_min - y_pad;
    let y_hi = analysis.ppm_max + y_pad;

    let sv_pts: Vec<(f32, f32)> = samples
        .iter()
        .map(|s| {
            let x = lx + ((s.elapsed_s / 3600.0) / max_h) as f32 * lw;
            let y = ly + ((s.sv_temp_c - t_lo) / (t_hi - t_lo)) as f32 * lh;
            (x, y.clamp(ly, ly + lh))
        })
        .collect();
    let ref_pts: Vec<(f32, f32)> = samples
        .iter()
        .map(|s| {
            let x = lx + ((s.elapsed_s / 3600.0) / max_h) as f32 * lw;
            let rt = s.temperature_for(analysis.reference_sensor);
            let y = ly + ((rt - t_lo) / (t_hi - t_lo)) as f32 * lh;
            (x, y.clamp(ly, ly + lh))
        })
        .collect();
    let dut_pts: Vec<(f32, f32)> = samples
        .iter()
        .map(|s| {
            let x = lx + ((s.elapsed_s / 3600.0) / max_h) as f32 * lw;
            let y = ly + ((s.dut_ppm - y_lo) / (y_hi - y_lo)) as f32 * lh;
            (x, y.clamp(ly, ly + lh))
        })
        .collect();
    draw_polyline(&layer, &sv_pts, (0.20, 0.45, 0.85), 0.9);
    draw_polyline(&layer, &ref_pts, (0.90, 0.45, 0.10), 1.1);
    draw_polyline(&layer, &dut_pts, (0.05, 0.58, 0.50), 1.1);

    // Right Plot: tckit-style DUT ppm vs Reference Temperature + Quadratic Fit + Box Method
    let rx = 158.0f32;
    let ry = 26.0f32;
    let rw = 122.0f32;
    let rh = 114.0f32;
    draw_rect(
        &layer,
        rx,
        ry,
        rw,
        rh,
        Some((1.0, 1.0, 1.0)),
        Some(((0.35, 0.40, 0.48), 0.7)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.14, 0.20, None)));
    layer.use_text(
        "TC Curve (tckit style): DUT ppm vs Reference Temp (Quadratic Fit & Box)",
        8.0,
        Mm(rx),
        Mm(ry + rh + 3.0),
        &font_bold,
    );
    let map_tc = |t: f64, y: f64| -> (f32, f32) {
        let px = rx + ((t - t_lo) / (t_hi - t_lo)) as f32 * rw;
        let py = ry + ((y - y_lo) / (y_hi - y_lo)) as f32 * rh;
        (px.clamp(rx, rx + rw), py.clamp(ry, ry + rh))
    };

    // Box-method bounding rectangle
    let (bx0, by0) = map_tc(analysis.t_min_c, analysis.ppm_min);
    let (bx1, by1) = map_tc(analysis.t_max_c, analysis.ppm_max);
    draw_rect(
        &layer,
        bx0,
        by0,
        (bx1 - bx0).max(0.5),
        (by1 - by0).max(0.5),
        None,
        Some(((0.75, 0.20, 0.20), 0.8)),
    );

    // Measured hysteresis loop
    let trace_pts: Vec<(f32, f32)> = analysis
        .points
        .iter()
        .map(|&(t, y, _)| map_tc(t, y))
        .collect();
    draw_polyline(&layer, &trace_pts, (0.15, 0.48, 0.78), 0.9);

    // Quadratic regression fit overlay
    let fit_pts: Vec<(f32, f32)> = analysis
        .quad_curve
        .iter()
        .map(|&(t, y)| map_tc(t, y))
        .collect();
    draw_polyline(&layer, &fit_pts, (0.85, 0.12, 0.12), 1.4);

    // Axis captions
    layer.set_fill_color(Color::Rgb(Rgb::new(0.25, 0.30, 0.36, None)));
    layer.use_text(
        format!("Elapsed Time: 0.0 .. {:.2} h", max_h),
        7.5,
        Mm(lx),
        Mm(ly - 5.5),
        &font_reg,
    );
    layer.use_text(
        format!(
            "Reference Temp ({}): {:.2} .. {:.2} °C   |   DUT: {:+.3} .. {:+.3} ppm",
            analysis.reference_sensor.short_label(),
            analysis.t_min_c,
            analysis.t_max_c,
            analysis.ppm_min,
            analysis.ppm_max
        ),
        7.5,
        Mm(rx),
        Mm(ry - 5.5),
        &font_reg,
    );

    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer).map_err(|e| e.to_string())
}
