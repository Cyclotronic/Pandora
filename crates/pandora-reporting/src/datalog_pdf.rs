//! Vector PDF report generators for the 3458A continuous datalogger.

use chrono::Utc;
use pandora_core::datalogger::*;
use printpdf::path::{PaintMode, WindingOrder};
use printpdf::*;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

const DEJAVU_SANS_MONO_TTF: &[u8] = include_bytes!("../assets/JetBrainsMono-Regular.ttf");

fn draw_pdf_rect(
    layer: &PdfLayerReference,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    fill_rgb: Option<(f32, f32, f32)>,
    stroke_rgb: Option<(f32, f32, f32)>,
) {
    let pts = vec![
        (Point::new(Mm(x_mm), Mm(y_mm)), false),
        (Point::new(Mm(x_mm + w_mm), Mm(y_mm)), false),
        (Point::new(Mm(x_mm + w_mm), Mm(y_mm + h_mm)), false),
        (Point::new(Mm(x_mm), Mm(y_mm + h_mm)), false),
    ];
    let mode = match (fill_rgb, stroke_rgb) {
        (Some(_), Some(_)) => PaintMode::FillStroke,
        (Some(_), None) => PaintMode::Fill,
        (None, Some(_)) => PaintMode::Stroke,
        (None, None) => return,
    };
    if let Some((r, g, b)) = fill_rgb {
        layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
    }
    if let Some((r, g, b)) = stroke_rgb {
        layer.set_outline_color(Color::Rgb(Rgb::new(r, g, b, None)));
        layer.set_outline_thickness(0.5);
    }
    layer.add_polygon(Polygon {
        rings: vec![pts],
        mode,
        winding_order: WindingOrder::NonZero,
    });
}

fn draw_pdf_polyline(
    layer: &PdfLayerReference,
    pts_mm: &[(f32, f32)],
    rgb: (f32, f32, f32),
    thickness: f32,
) {
    if pts_mm.len() < 2 {
        return;
    }
    layer.set_outline_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
    layer.set_outline_thickness(thickness);
    let points = pts_mm
        .iter()
        .map(|&(x, y)| (Point::new(Mm(x), Mm(y)), false))
        .collect();
    layer.add_line(Line {
        points,
        is_closed: false,
    });
}

const PDF_INK_DARK: (f32, f32, f32) = (0.05, 0.08, 0.14);
const PDF_INK_MUTED: (f32, f32, f32) = (0.20, 0.25, 0.32);

const PDF_METER_PALETTE: [(f32, f32, f32); 8] = [
    (0.06, 0.36, 0.78), // Deep Blue
    (0.80, 0.16, 0.18), // Crimson
    (0.10, 0.56, 0.30), // Emerald
    (0.76, 0.42, 0.04), // Amber
    (0.48, 0.18, 0.72), // Violet
    (0.06, 0.52, 0.58), // Teal
    (0.68, 0.16, 0.48), // Magenta
    (0.28, 0.34, 0.42), // Slate
];

fn set_pdf_ink(layer: &PdfLayerReference, rgb: (f32, f32, f32)) {
    layer.set_fill_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_time_ticks(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    plot_x: f32,
    plot_y: f32,
    plot_w: f32,
    plot_h: f32,
    t_min: f64,
    t_max: f64,
    mode: pandora_core::GraphTimeAxisMode,
) {
    let t_span = (t_max - t_min).max(1e-6);
    let mut last_label_right = f32::NEG_INFINITY;

    match mode {
        pandora_core::GraphTimeAxisMode::Timestamp => {
            let max_ticks = ((plot_w / 32.0).floor() as usize).clamp(3, 6);
            let (ticks, _) = pandora_core::choose_utc_timestamp_ticks(t_min, t_max, max_ticks);
            for t in ticks {
                let fx = ((t - t_min) / t_span).clamp(0.0, 1.0) as f32;
                let gx = plot_x + fx * plot_w;
                draw_pdf_polyline(
                    layer,
                    &[(gx, plot_y), (gx, plot_y + plot_h)],
                    (0.90, 0.92, 0.94),
                    0.25,
                );
                draw_pdf_polyline(
                    layer,
                    &[(gx, plot_y), (gx, plot_y - 1.4)],
                    (0.35, 0.40, 0.48),
                    0.45,
                );
                let lbl = pandora_core::format_utc_timestamp_tick(t, t_span);
                let est_w = (lbl.len() as f32) * 1.15;
                let lx = (gx - est_w * 0.5).clamp(plot_x, (plot_x + plot_w - est_w).max(plot_x));
                if lx >= last_label_right + 2.5 {
                    set_pdf_ink(layer, PDF_INK_DARK);
                    layer.use_text(lbl, 5.4, Mm(lx), Mm(plot_y - 3.9), font);
                    last_label_right = lx + est_w;
                }
            }
            set_pdf_ink(layer, PDF_INK_MUTED);
            layer.use_text(
                "UTC",
                5.2,
                Mm((plot_x + plot_w - 6.0).max(plot_x)),
                Mm(plot_y - 6.4),
                font,
            );
        }
        pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch => {
            let max_ticks = ((plot_w / 24.0).floor() as usize).clamp(3, 8);
            let (ticks, unit, div, step_u) = choose_datalog_time_ticks(t_min, t_max, max_ticks);
            for t in ticks {
                let fx = ((t - t_min) / t_span).clamp(0.0, 1.0) as f32;
                let gx = plot_x + fx * plot_w;
                // Subtle vertical gridline
                draw_pdf_polyline(
                    layer,
                    &[(gx, plot_y), (gx, plot_y + plot_h)],
                    (0.90, 0.92, 0.94),
                    0.25,
                );
                // Bottom tick mark
                draw_pdf_polyline(
                    layer,
                    &[(gx, plot_y), (gx, plot_y - 1.4)],
                    (0.35, 0.40, 0.48),
                    0.45,
                );
                let lbl = format_datalog_time_tick(t, unit, div, step_u);
                let est_w = (lbl.len() as f32) * 1.15;
                let lx = (gx - est_w * 0.5).clamp(plot_x, (plot_x + plot_w - est_w).max(plot_x));
                if lx >= last_label_right + 2.5 {
                    set_pdf_ink(layer, PDF_INK_DARK);
                    layer.use_text(lbl, 5.6, Mm(lx), Mm(plot_y - 3.9), font);
                    last_label_right = lx + est_w;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_timeseries_chart(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    title: &str,
    samples: &[DatalogSample],
    stats: &DatalogMeterStats,
    unit: &str,
    full_scale_range: Option<f64>,
    mode: pandora_core::GraphTimeAxisMode,
) {
    draw_pdf_rect(
        layer,
        x_mm,
        y_mm,
        w_mm,
        h_mm,
        Some((0.99, 0.992, 0.996)),
        Some((0.68, 0.72, 0.78)),
    );
    set_pdf_ink(layer, PDF_INK_DARK);
    layer.use_text(title, 7.6, Mm(x_mm + 2.5), Mm(y_mm + h_mm - 4.0), font);

    if samples.is_empty() {
        layer.use_text(
            "No samples recorded",
            7.5,
            Mm(x_mm + 10.0),
            Mm(y_mm + h_mm * 0.5),
            font,
        );
        return;
    }

    let has_ppm = signal_supports_relative_ppm(stats.baseline_median_first4, full_scale_range);
    let right_margin = if has_ppm { 22.0 } else { 4.0 };
    let plot_x = x_mm + 22.0;
    let plot_y = y_mm + 10.0;
    let plot_w = (w_mm - 22.0 - right_margin).max(16.0);
    let plot_h = (h_mm - 16.5).max(10.0);

    let t_min = samples
        .first()
        .map(|s| datalog_sample_x(s, mode))
        .unwrap_or(0.0);
    let t_max = samples
        .last()
        .map(|s| datalog_sample_x(s, mode))
        .unwrap_or(1.0)
        .max(t_min + 1e-6);
    let y_pad = (stats.pk_pk * 0.18).max(stats.std_dev * 1.5).max(1e-12);
    let y_lo = stats.min - y_pad;
    let y_hi = stats.max + y_pad;
    let y_span = (y_hi - y_lo).max(1e-12);
    let ppm_span = datalog_relative_ppm(y_span, stats.baseline_median_first4).unwrap_or(10.0);

    // Time ticks + vertical grid
    draw_pdf_time_ticks(
        layer, font, plot_x, plot_y, plot_w, plot_h, t_min, t_max, mode,
    );

    if has_ppm {
        set_pdf_ink(layer, PDF_INK_MUTED);
        layer.use_text(
            "dppm(med4)",
            5.4,
            Mm(plot_x + plot_w + 1.2),
            Mm(plot_y + plot_h + 1.3),
            font,
        );
    }

    // Horizontal grid + Left Y ticks (SI) + Right Y ticks (ppm vs median of first 4)
    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let gy = plot_y + frac * plot_h;
        draw_pdf_polyline(
            layer,
            &[(plot_x, gy), (plot_x + plot_w, gy)],
            (0.86, 0.88, 0.92),
            0.3,
        );
        let yv = y_lo + (frac as f64) * y_span;
        set_pdf_ink(layer, PDF_INK_DARK);
        layer.use_text(format!("{yv:.6}"), 5.6, Mm(x_mm + 1.0), Mm(gy - 1.0), font);
        if has_ppm {
            if let Some(ppm) = datalog_ppm_deviation(yv, stats.baseline_median_first4) {
                let ppm_lbl = if ppm_span < 5.0 {
                    format!("{ppm:+.3} ppm")
                } else if ppm_span < 100.0 {
                    format!("{ppm:+.2} ppm")
                } else {
                    format!("{ppm:+.1} ppm")
                };
                layer.use_text(ppm_lbl, 5.4, Mm(plot_x + plot_w + 1.2), Mm(gy - 1.0), font);
            }
        }
    }

    // +/- 1 sigma shaded band
    if stats.std_dev > 0.0 {
        let b_lo = (((stats.mean - stats.std_dev) - y_lo) / y_span).clamp(0.0, 1.0) as f32;
        let b_hi = (((stats.mean + stats.std_dev) - y_lo) / y_span).clamp(0.0, 1.0) as f32;
        if b_hi > b_lo {
            draw_pdf_rect(
                layer,
                plot_x,
                plot_y + b_lo * plot_h,
                plot_w,
                (b_hi - b_lo) * plot_h,
                Some((0.86, 0.93, 0.99)),
                None,
            );
        }
    }

    // Mean line
    let mean_y = plot_y + (((stats.mean - y_lo) / y_span).clamp(0.0, 1.0) as f32) * plot_h;
    draw_pdf_polyline(
        layer,
        &[(plot_x, mean_y), (plot_x + plot_w, mean_y)],
        (0.12, 0.56, 0.30),
        0.65,
    );

    // Data trace (split at gaps, decimated to <= 350 vertices per segment)
    for seg in datalog_line_segments(samples) {
        let slice = &samples[seg];
        let stride = (slice.len() / 350).max(1);
        let pts: Vec<(f32, f32)> = slice
            .iter()
            .step_by(stride)
            .map(|s| {
                let fx =
                    ((datalog_sample_x(s, mode) - t_min) / (t_max - t_min)).clamp(0.0, 1.0) as f32;
                let fy = ((s.value - y_lo) / y_span).clamp(0.0, 1.0) as f32;
                (plot_x + fx * plot_w, plot_y + fy * plot_h)
            })
            .collect();
        draw_pdf_polyline(layer, &pts, (0.06, 0.36, 0.78), 0.95);
    }

    // Plot border
    draw_pdf_rect(
        layer,
        plot_x,
        plot_y,
        plot_w,
        plot_h,
        None,
        Some((0.45, 0.50, 0.58)),
    );

    set_pdf_ink(layer, PDF_INK_DARK);
    layer.use_text(
        format!(
            "Mean: {:.7} {} {}  |  s: {:.3e} {} {}  |  U(k=2): {:.3e} {} {}",
            stats.mean,
            unit,
            fmt_signed_ppm_bracket(stats.mean_dev_ppm),
            stats.std_dev,
            unit,
            fmt_ppm_bracket(stats.std_dev_ppm),
            stats.expanded_u_k2,
            unit,
            fmt_ppm_bracket(stats.expanded_u_k2_ppm),
        ),
        5.6,
        Mm(plot_x),
        Mm(y_mm + 1.8),
        font,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_combined_overlay_chart(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
    bounds: Option<DatalogSummaryChartBounds>,
) {
    draw_pdf_rect(
        layer,
        x_mm,
        y_mm,
        w_mm,
        h_mm,
        Some((0.99, 0.992, 0.996)),
        Some((0.68, 0.72, 0.78)),
    );
    set_pdf_ink(layer, PDF_INK_DARK);
    layer.use_text(
        format!(
            "Combined All-Meters Summary Chart ({} Active Meters — Global Min/Max Scale)",
            meters.len()
        ),
        7.8,
        Mm(x_mm + 2.5),
        Mm(y_mm + h_mm - 4.0),
        font,
    );

    let b = bounds.unwrap_or_default();
    let mode = b.time_axis_mode;
    let mut auto_t_min = f64::INFINITY;
    let mut auto_t_max = f64::NEG_INFINITY;
    let mut auto_y_min = f64::INFINITY;
    let mut auto_y_max = f64::NEG_INFINITY;
    let mut first_four_global = Vec::new();
    for (_, samples) in meters {
        for s in samples {
            let sx = datalog_sample_x(s, mode);
            if sx.is_finite() && s.value.is_finite() {
                auto_t_min = auto_t_min.min(sx);
                auto_t_max = auto_t_max.max(sx);
                auto_y_min = auto_y_min.min(s.value);
                auto_y_max = auto_y_max.max(s.value);
            }
        }
        if first_four_global.is_empty() {
            first_four_global.extend(
                samples
                    .iter()
                    .map(|s| s.value)
                    .filter(|v| v.is_finite())
                    .take(4),
            );
        }
    }
    if !auto_t_min.is_finite() || !auto_y_min.is_finite() {
        layer.use_text(
            "No samples recorded",
            7.5,
            Mm(x_mm + 10.0),
            Mm(y_mm + h_mm * 0.5),
            font,
        );
        return;
    }

    let t_min = b.x_min.unwrap_or(auto_t_min);
    let t_max = b.x_max.unwrap_or(auto_t_max).max(t_min + 1e-6);
    let auto_span = (auto_y_max - auto_y_min).max(1e-12);
    let y_pad = auto_span * 0.08;
    let y_lo = b.y_min.unwrap_or(auto_y_min - y_pad);
    let y_hi = b.y_max.unwrap_or(auto_y_max + y_pad).max(y_lo + 1e-12);
    let y_span = (y_hi - y_lo).max(1e-12);

    let baseline = median_first_four(&first_four_global);
    let summary_range = meters
        .iter()
        .filter_map(|(cfg, samples)| {
            let max_abs = samples
                .iter()
                .map(|s| s.value.abs())
                .filter(|v| v.is_finite())
                .fold(0.0_f64, f64::max);
            effective_datalog_range(cfg.function, cfg.range, max_abs)
        })
        .reduce(f64::max);
    let has_ppm = signal_supports_relative_ppm(baseline, summary_range);
    let right_margin = if has_ppm { 22.0 } else { 4.0 };
    let plot_x = x_mm + 22.0;
    let plot_y = y_mm + 10.5;
    let plot_w = (w_mm - 22.0 - right_margin).max(16.0);
    let plot_h = (h_mm - 21.0).max(12.0);
    let ppm_span = datalog_relative_ppm(y_span, baseline).unwrap_or(10.0);

    // Compact color legend row under title
    let mut leg_x = x_mm + 2.5;
    let leg_y = y_mm + h_mm - 8.2;
    for (idx, (cfg, _)) in meters.iter().enumerate() {
        let rgb = PDF_METER_PALETTE[idx % PDF_METER_PALETTE.len()];
        draw_pdf_polyline(
            layer,
            &[(leg_x, leg_y + 1.0), (leg_x + 4.5, leg_y + 1.0)],
            rgb,
            1.3,
        );
        set_pdf_ink(layer, PDF_INK_DARK);
        let lbl: String = cfg.label.chars().take(16).collect();
        layer.use_text(&lbl, 5.5, Mm(leg_x + 5.5), Mm(leg_y), font);
        leg_x += 7.5 + (lbl.len() as f32) * 1.15 + 3.0;
        if leg_x > x_mm + w_mm - 24.0 {
            break;
        }
    }

    draw_pdf_time_ticks(
        layer, font, plot_x, plot_y, plot_w, plot_h, t_min, t_max, mode,
    );

    if has_ppm {
        set_pdf_ink(layer, PDF_INK_MUTED);
        layer.use_text(
            "dppm(med4)",
            5.3,
            Mm(plot_x + plot_w + 1.2),
            Mm(plot_y + plot_h + 1.0),
            font,
        );
    }

    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let gy = plot_y + frac * plot_h;
        draw_pdf_polyline(
            layer,
            &[(plot_x, gy), (plot_x + plot_w, gy)],
            (0.86, 0.88, 0.92),
            0.3,
        );
        let yv = y_lo + (frac as f64) * y_span;
        set_pdf_ink(layer, PDF_INK_DARK);
        layer.use_text(format!("{yv:.6}"), 5.6, Mm(x_mm + 1.0), Mm(gy - 1.0), font);
        if has_ppm {
            if let Some(ppm) = datalog_ppm_deviation(yv, baseline) {
                let ppm_lbl = if ppm_span < 5.0 {
                    format!("{ppm:+.3} ppm")
                } else if ppm_span < 100.0 {
                    format!("{ppm:+.2} ppm")
                } else {
                    format!("{ppm:+.1} ppm")
                };
                layer.use_text(ppm_lbl, 5.3, Mm(plot_x + plot_w + 1.2), Mm(gy - 1.0), font);
            }
        }
    }

    for (idx, (_, samples)) in meters.iter().enumerate() {
        let rgb = PDF_METER_PALETTE[idx % PDF_METER_PALETTE.len()];
        for seg in datalog_line_segments(samples) {
            let slice = &samples[seg];
            let stride = (slice.len() / 350).max(1);
            let pts: Vec<(f32, f32)> = slice
                .iter()
                .step_by(stride)
                .filter(|s| {
                    let sx = datalog_sample_x(s, mode);
                    sx >= t_min && sx <= t_max
                })
                .map(|s| {
                    let fx = ((datalog_sample_x(s, mode) - t_min) / (t_max - t_min)).clamp(0.0, 1.0)
                        as f32;
                    let fy = ((s.value - y_lo) / y_span).clamp(0.0, 1.0) as f32;
                    (plot_x + fx * plot_w, plot_y + fy * plot_h)
                })
                .collect();
            draw_pdf_polyline(layer, &pts, rgb, 0.95);
        }
    }

    draw_pdf_rect(
        layer,
        plot_x,
        plot_y,
        plot_w,
        plot_h,
        None,
        Some((0.45, 0.50, 0.58)),
    );

    set_pdf_ink(layer, PDF_INK_DARK);
    layer.use_text(
        format!(
            "Global Min: {:.7}   |   Global Max: {:.7}   |   Total Span: {:.3e} {}",
            auto_y_min,
            auto_y_max,
            auto_y_max - auto_y_min,
            fmt_ppm_bracket(datalog_relative_ppm(auto_y_max - auto_y_min, baseline))
        ),
        5.8,
        Mm(plot_x),
        Mm(y_mm + 2.0),
        font,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_env_chart(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    samples: &[DatalogSample],
    mode: pandora_core::GraphTimeAxisMode,
) {
    draw_pdf_rect(
        layer,
        x_mm,
        y_mm,
        w_mm,
        h_mm,
        Some((0.99, 0.992, 0.996)),
        Some((0.68, 0.72, 0.78)),
    );
    set_pdf_ink(layer, PDF_INK_DARK);
    layer.use_text(
        "Time-Aligned Lab Environment (THP Sensor: Temperature C / Humidity %RH)",
        7.6,
        Mm(x_mm + 2.5),
        Mm(y_mm + h_mm - 4.0),
        font,
    );

    let temp_pts: Vec<(f64, f64)> = samples
        .iter()
        .filter_map(|s| {
            s.env_temp_c
                .filter(|v| v.is_finite())
                .map(|v| (datalog_sample_x(s, mode), v))
        })
        .collect();
    let rh_pts: Vec<(f64, f64)> = samples
        .iter()
        .filter_map(|s| {
            s.env_rh_pct
                .filter(|v| v.is_finite())
                .map(|v| (datalog_sample_x(s, mode), v))
        })
        .collect();
    let p_vals: Vec<f64> = samples
        .iter()
        .filter_map(|s| s.env_pressure_hpa.filter(|v| v.is_finite()))
        .collect();

    if temp_pts.is_empty() && rh_pts.is_empty() {
        layer.use_text(
            "No THP environmental sensor data recorded",
            7.2,
            Mm(x_mm + 10.0),
            Mm(y_mm + h_mm * 0.5),
            font,
        );
        return;
    }

    let plot_x = x_mm + 18.0;
    let plot_y = y_mm + 10.0;
    let plot_w = (w_mm - 38.0).max(16.0);
    let plot_h = (h_mm - 16.5).max(10.0);

    let t_min = samples
        .first()
        .map(|s| datalog_sample_x(s, mode))
        .unwrap_or(0.0);
    let t_max = samples
        .last()
        .map(|s| datalog_sample_x(s, mode))
        .unwrap_or(1.0)
        .max(t_min + 1e-6);
    draw_pdf_time_ticks(
        layer, font, plot_x, plot_y, plot_w, plot_h, t_min, t_max, mode,
    );

    let (t_lo, t_hi) = if !temp_pts.is_empty() {
        let mn = temp_pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let mx = temp_pts
            .iter()
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max);
        let pad = ((mx - mn) * 0.15).max(0.1);
        (mn - pad, mx + pad)
    } else {
        (20.0, 26.0)
    };
    let t_span = (t_hi - t_lo).max(1e-6);

    let (rh_lo, rh_hi) = if !rh_pts.is_empty() {
        let mn = rh_pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let mx = rh_pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        let pad = ((mx - mn) * 0.15).max(0.5);
        (mn - pad, mx + pad)
    } else {
        (30.0, 60.0)
    };
    let rh_span = (rh_hi - rh_lo).max(1e-6);

    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let gy = plot_y + frac * plot_h;
        draw_pdf_polyline(
            layer,
            &[(plot_x, gy), (plot_x + plot_w, gy)],
            (0.87, 0.89, 0.92),
            0.3,
        );
        let tv = t_lo + (frac as f64) * t_span;
        set_pdf_ink(layer, (0.76, 0.18, 0.16));
        layer.use_text(
            format!("{tv:.2} C"),
            5.5,
            Mm(x_mm + 1.0),
            Mm(gy - 1.0),
            font,
        );
        if !rh_pts.is_empty() {
            let rv = rh_lo + (frac as f64) * rh_span;
            set_pdf_ink(layer, (0.08, 0.44, 0.68));
            layer.use_text(
                format!("{rv:.1} %RH"),
                5.4,
                Mm(plot_x + plot_w + 1.2),
                Mm(gy - 1.0),
                font,
            );
        }
    }

    if temp_pts.len() >= 2 {
        let stride = (temp_pts.len() / 300).max(1);
        let pts: Vec<(f32, f32)> = temp_pts
            .iter()
            .step_by(stride)
            .map(|&(ts, v)| {
                let fx = ((ts - t_min) / (t_max - t_min)).clamp(0.0, 1.0) as f32;
                let fy = ((v - t_lo) / t_span).clamp(0.0, 1.0) as f32;
                (plot_x + fx * plot_w, plot_y + fy * plot_h)
            })
            .collect();
        draw_pdf_polyline(layer, &pts, (0.80, 0.18, 0.16), 1.0);
    }

    if rh_pts.len() >= 2 {
        let stride = (rh_pts.len() / 300).max(1);
        let pts: Vec<(f32, f32)> = rh_pts
            .iter()
            .step_by(stride)
            .map(|&(ts, v)| {
                let fx = ((ts - t_min) / (t_max - t_min)).clamp(0.0, 1.0) as f32;
                let fy = ((v - rh_lo) / rh_span).clamp(0.0, 1.0) as f32;
                (plot_x + fx * plot_w, plot_y + fy * plot_h)
            })
            .collect();
        draw_pdf_polyline(layer, &pts, (0.08, 0.46, 0.72), 0.85);
    }

    draw_pdf_rect(
        layer,
        plot_x,
        plot_y,
        plot_w,
        plot_h,
        None,
        Some((0.45, 0.50, 0.58)),
    );

    let p_summary = if !p_vals.is_empty() {
        let pm = p_vals.iter().sum::<f64>() / p_vals.len() as f64;
        format!("  |  Pressure mean: {pm:.2} hPa")
    } else {
        String::new()
    };
    set_pdf_ink(layer, PDF_INK_DARK);
    layer.use_text(
        format!("Red: Temperature (C)   |   Blue: Relative Humidity (%RH){p_summary}"),
        5.6,
        Mm(plot_x),
        Mm(y_mm + 1.8),
        font,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_tempco_chart(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    title: &str,
    samples: &[DatalogSample],
    unit: &str,
    full_scale_range: Option<f64>,
) {
    draw_pdf_rect(
        layer,
        x_mm,
        y_mm,
        w_mm,
        h_mm,
        Some((0.99, 0.992, 0.996)),
        Some((0.68, 0.72, 0.78)),
    );
    set_pdf_ink(layer, PDF_INK_DARK);
    layer.use_text(title, 7.6, Mm(x_mm + 2.5), Mm(y_mm + h_mm - 4.0), font);

    let Some(tc) = compute_datalog_tempco(samples) else {
        layer.use_text(
            "Need >= 2 THP temperature-varying samples for tempco trendline",
            7.0,
            Mm(x_mm + 6.0),
            Mm(y_mm + h_mm * 0.5),
            font,
        );
        return;
    };

    let use_ppm = signal_supports_relative_ppm(tc.baseline_median_first4, full_scale_range);
    let pairs: Vec<(f64, f64)> = samples
        .iter()
        .filter_map(|s| {
            let t = s.env_temp_c?;
            let y = if use_ppm {
                datalog_ppm_deviation(s.value, tc.baseline_median_first4)?
            } else {
                s.value - tc.baseline_median_first4
            };
            (t.is_finite() && y.is_finite()).then_some((t, y))
        })
        .collect();
    if pairs.len() < 2 {
        return;
    }

    let plot_x = x_mm + 19.0;
    let plot_y = y_mm + 10.0;
    let plot_w = (w_mm - 23.0).max(16.0);
    let plot_h = (h_mm - 16.5).max(10.0);

    let t_pad = ((tc.temp_max_c - tc.temp_min_c) * 0.08).max(0.05);
    let x_lo = tc.temp_min_c - t_pad;
    let x_hi = tc.temp_max_c + t_pad;
    let x_span = (x_hi - x_lo).max(1e-6);

    let y_min = pairs.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let y_max = pairs.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let y_pad = ((y_max - y_min) * 0.15).max(0.05);
    let y_lo = y_min - y_pad;
    let y_hi = y_max + y_pad;
    let y_span = (y_hi - y_lo).max(1e-6);

    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let gy = plot_y + frac * plot_h;
        draw_pdf_polyline(
            layer,
            &[(plot_x, gy), (plot_x + plot_w, gy)],
            (0.87, 0.89, 0.92),
            0.3,
        );
        let yv = y_lo + (frac as f64) * y_span;
        set_pdf_ink(layer, PDF_INK_DARK);
        let y_lbl = if use_ppm {
            format!("{yv:+.2} ppm")
        } else {
            format!("{yv:+.2e} {unit}")
        };
        layer.use_text(y_lbl, 5.4, Mm(x_mm + 1.0), Mm(gy - 1.0), font);

        let gx = plot_x + frac * plot_w;
        draw_pdf_polyline(
            layer,
            &[(gx, plot_y), (gx, plot_y + plot_h)],
            (0.90, 0.92, 0.94),
            0.25,
        );
        let xv = x_lo + (frac as f64) * x_span;
        layer.use_text(
            format!("{xv:.2}C"),
            5.4,
            Mm(gx - 3.5),
            Mm(plot_y - 3.8),
            font,
        );
    }

    // Scatter points (tiny filled squares for crisp PDF vector output)
    let stride = (pairs.len() / 250).max(1);
    for &(t, ppm) in pairs.iter().step_by(stride) {
        let fx = ((t - x_lo) / x_span).clamp(0.0, 1.0) as f32;
        let fy = ((ppm - y_lo) / y_span).clamp(0.0, 1.0) as f32;
        let px = plot_x + fx * plot_w;
        let py = plot_y + fy * plot_h;
        draw_pdf_rect(
            layer,
            px - 0.55,
            py - 0.55,
            1.1,
            1.1,
            Some((0.06, 0.36, 0.78)),
            None,
        );
    }

    // OLS linear trendline
    let y0_si = tc.intercept_si + tc.slope_si_per_c * tc.temp_min_c;
    let y1_si = tc.intercept_si + tc.slope_si_per_c * tc.temp_max_c;
    let trend_pair = if use_ppm {
        datalog_ppm_deviation(y0_si, tc.baseline_median_first4)
            .zip(datalog_ppm_deviation(y1_si, tc.baseline_median_first4))
    } else {
        Some((
            y0_si - tc.baseline_median_first4,
            y1_si - tc.baseline_median_first4,
        ))
    };
    if let Some((p0, p1)) = trend_pair {
        let fx0 = ((tc.temp_min_c - x_lo) / x_span).clamp(0.0, 1.0) as f32;
        let fy0 = ((p0 - y_lo) / y_span).clamp(0.0, 1.0) as f32;
        let fx1 = ((tc.temp_max_c - x_lo) / x_span).clamp(0.0, 1.0) as f32;
        let fy1 = ((p1 - y_lo) / y_span).clamp(0.0, 1.0) as f32;
        draw_pdf_polyline(
            layer,
            &[
                (plot_x + fx0 * plot_w, plot_y + fy0 * plot_h),
                (plot_x + fx1 * plot_w, plot_y + fy1 * plot_h),
            ],
            (0.82, 0.16, 0.18),
            1.15,
        );
    }

    draw_pdf_rect(
        layer,
        plot_x,
        plot_y,
        plot_w,
        plot_h,
        None,
        Some((0.45, 0.50, 0.58)),
    );

    set_pdf_ink(layer, PDF_INK_DARK);
    let tc_ppm_str = tc
        .slope_ppm_per_c
        .map(|p| format!("{p:+.4} ppm/C"))
        .unwrap_or_else(|| "N/A".to_string());
    layer.use_text(
        format!(
            "Tempco: {tc_ppm_str} ({:+.3e} {unit}/C)  |  R^2 = {:.4}  |  N = {}",
            tc.slope_si_per_c, tc.r_squared, tc.n_pairs
        ),
        5.5,
        Mm(plot_x),
        Mm(y_mm + 1.8),
        font,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_gum_chart(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    title: &str,
    stats: &DatalogMeterStats,
    unit: &str,
) {
    draw_pdf_rect(
        layer,
        x_mm,
        y_mm,
        w_mm,
        h_mm,
        Some((0.985, 0.99, 0.995)),
        Some((0.75, 0.78, 0.82)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.12, 0.16, 0.22, None)));
    layer.use_text(title, 8.0, Mm(x_mm + 2.5), Mm(y_mm + h_mm - 4.2), font);

    if stats.count < 2 || stats.bin_centers.is_empty() {
        layer.use_text(
            "Need >= 2 samples for GUM distribution histogram",
            7.2,
            Mm(x_mm + 6.0),
            Mm(y_mm + h_mm * 0.5),
            font,
        );
        return;
    }

    let plot_x = x_mm + 8.0;
    let plot_y = y_mm + 7.5;
    let plot_w = (w_mm - 12.0).max(10.0);
    let plot_h = (h_mm - 14.5).max(10.0);

    let x_lo = stats.bin_centers.first().copied().unwrap_or(0.0) - stats.bin_width * 0.5;
    let x_hi = stats.bin_centers.last().copied().unwrap_or(1.0) + stats.bin_width * 0.5;
    let x_span = (x_hi - x_lo).max(1e-12);
    let max_d = stats
        .bin_densities
        .iter()
        .copied()
        .chain(stats.gum_curve_points.iter().map(|p| p[1]))
        .fold(1e-12_f64, f64::max);

    // Histogram bars
    for (&cx, &d) in stats.bin_centers.iter().zip(stats.bin_densities.iter()) {
        let bx0 = plot_x
            + (((cx - stats.bin_width * 0.45 - x_lo) / x_span).clamp(0.0, 1.0) as f32) * plot_w;
        let bx1 = plot_x
            + (((cx + stats.bin_width * 0.45 - x_lo) / x_span).clamp(0.0, 1.0) as f32) * plot_w;
        let bh = ((d / max_d).clamp(0.0, 1.0) as f32) * plot_h;
        if bx1 > bx0 && bh > 0.1 {
            draw_pdf_rect(
                layer,
                bx0,
                plot_y,
                bx1 - bx0,
                bh,
                Some((0.72, 0.84, 0.96)),
                Some((0.40, 0.60, 0.84)),
            );
        }
    }

    // GUM PDF curve
    let curve_pts: Vec<(f32, f32)> = stats
        .gum_curve_points
        .iter()
        .map(|&[xv, yv]| {
            let fx = ((xv - x_lo) / x_span).clamp(0.0, 1.0) as f32;
            let fy = (yv / max_d).clamp(0.0, 1.0) as f32;
            (plot_x + fx * plot_w, plot_y + fy * plot_h)
        })
        .collect();
    draw_pdf_polyline(layer, &curve_pts, (0.82, 0.18, 0.22), 1.0);

    set_pdf_ink(layer, PDF_INK_DARK);
    layer.use_text(
        format!(
            "u_A: {:.2e} {} {} | U(k=2): {:.2e} {} {} | U_95: {:.2e} {}",
            stats.std_uncert_type_a,
            unit,
            fmt_ppm_bracket(stats.std_uncert_type_a_ppm),
            stats.expanded_u_k2,
            unit,
            fmt_ppm_bracket(stats.expanded_u_k2_ppm),
            stats.expanded_u_95,
            unit
        ),
        5.3,
        Mm(plot_x),
        Mm(y_mm + 2.2),
        font,
    );
}

fn write_single_meter_pdf(
    path: &Path,
    cfg: &DatalogMeterConfig,
    samples: &[DatalogSample],
    mode: pandora_core::GraphTimeAxisMode,
) -> Result<(), String> {
    let stats = compute_datalog_stats(samples);
    let unit = cfg.function.ascii_unit();
    let (doc, page1, layer1) = PdfDocument::new(
        format!("Pandora-3458A Datalogger Report - {}", cfg.label),
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| format!("PDF font error: {e}"))?;
    let layer = doc.get_page(page1).get_layer(layer1);

    // Header banner
    draw_pdf_rect(
        &layer,
        10.0,
        192.0,
        277.0,
        11.0,
        Some((0.10, 0.18, 0.30)),
        None,
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
    layer.use_text(
        format!(
            "PANDORA-3458A DATALOGGER REPORT — {} ({})",
            cfg.label,
            cfg.function.label()
        ),
        10.0,
        Mm(13.0),
        Mm(196.2),
        &font,
    );

    layer.set_fill_color(Color::Rgb(Rgb::new(0.12, 0.16, 0.22, None)));
    let ts_now = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    layer.use_text(
        format!(
            "Generated: {ts_now}   |   Endpoint: {}   |   Samples: {}",
            cfg.endpoint.bus_summary(),
            stats.count
        ),
        7.5,
        Mm(12.0),
        Mm(186.5),
        &font,
    );
    layer.use_text(
        format!("Meter Config: {}", cfg.summary_line()),
        7.5,
        Mm(12.0),
        Mm(181.5),
        &font,
    );

    // Statistical & GUM Summary Box
    draw_pdf_rect(
        &layer,
        10.0,
        151.0,
        277.0,
        27.0,
        Some((0.97, 0.98, 0.99)),
        Some((0.68, 0.72, 0.78)),
    );
    set_pdf_ink(&layer, PDF_INK_DARK);
    layer.use_text(
        format!(
            "Mean      : {:.9} {} {}  |  Med(first 4): {:.9} {}  |  Min/Max: {:.7} .. {:.7} {}",
            stats.mean,
            unit,
            fmt_signed_ppm_bracket(stats.mean_dev_ppm),
            stats.baseline_median_first4,
            unit,
            stats.min,
            stats.max,
            unit
        ),
        6.8,
        Mm(13.0),
        Mm(172.0),
        &font,
    );
    layer.use_text(
        format!(
            "Std Dev s : {:.4e} {} {}  |  Pk-Pk: {:.4e} {} {}  |  Spread: {}",
            stats.std_dev,
            unit,
            fmt_ppm_bracket(stats.std_dev_ppm),
            stats.pk_pk,
            unit,
            fmt_ppm_bracket(stats.pk_pk_ppm),
            fmt_ppm_bracket(stats.spread_ppm),
        ),
        6.8,
        Mm(13.0),
        Mm(165.5),
        &font,
    );
    layer.use_text(
        format!(
            "GUM u_A   : {:.4e} {} {}  |  U(k=2): {:.4e} {} {}  |  U_95(k={:.2}): {:.4e} {} {}",
            stats.std_uncert_type_a,
            unit,
            fmt_ppm_bracket(stats.std_uncert_type_a_ppm),
            stats.expanded_u_k2,
            unit,
            fmt_ppm_bracket(stats.expanded_u_k2_ppm),
            stats.coverage_k_95,
            stats.expanded_u_95,
            unit,
            fmt_ppm_bracket(stats.expanded_u_95_ppm),
        ),
        6.8,
        Mm(13.0),
        Mm(159.0),
        &font,
    );
    let env_line = match (
        stats.env_temp_mean,
        stats.env_rh_mean,
        stats.env_pressure_mean,
    ) {
        (Some(t), Some(rh), Some(p)) => {
            format!("Lab Environment (mean): T = {t:.2} C  |  RH = {rh:.1} %  |  P = {p:.1} hPa")
        }
        (Some(t), Some(rh), None) => {
            format!("Lab Environment (mean): T = {t:.2} C  |  RH = {rh:.1} %")
        }
        _ => "Lab Environment: THP sensor not active during capture".to_string(),
    };
    layer.use_text(env_line, 6.8, Mm(13.0), Mm(153.2), &font);

    let max_abs_sample = samples
        .iter()
        .map(|s| s.value.abs())
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);
    let eff_range = effective_datalog_range(cfg.function, cfg.range, max_abs_sample);

    // Charts side-by-side: Time Series (left 170 mm) + GUM Distribution (right 103 mm)
    draw_pdf_timeseries_chart(
        &layer,
        &font,
        10.0,
        20.0,
        170.0,
        126.0,
        &format!(
            "Time Series — {} ({})",
            cfg.label,
            cfg.function.short_label()
        ),
        samples,
        &stats,
        unit,
        eff_range,
        mode,
    );
    draw_pdf_gum_chart(
        &layer,
        &font,
        184.0,
        20.0,
        103.0,
        126.0,
        "GUM Type A Distribution & PDF",
        &stats,
        unit,
    );

    set_pdf_ink(&layer, PDF_INK_MUTED);
    layer.use_text(
        "Pandora-3458A Parallel Datalogger — Vector Metrology Report",
        6.5,
        Mm(10.0),
        Mm(10.0),
        &font,
    );

    // Optional Page 2: Time-aligned THP Environment & Tempco Analysis when THP data is present
    let has_thp = samples
        .iter()
        .any(|s| s.env_temp_c.is_some() || s.env_rh_pct.is_some() || s.env_pressure_hpa.is_some());
    if has_thp {
        let (p2, l2) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let layer2 = doc.get_page(p2).get_layer(l2);
        draw_pdf_rect(
            &layer2,
            10.0,
            192.0,
            277.0,
            11.0,
            Some((0.10, 0.18, 0.30)),
            None,
        );
        layer2.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
        layer2.use_text(
            format!(
                "PANDORA-3458A ENVIRONMENT & TEMPCO ANALYSIS — {} ({})",
                cfg.label,
                cfg.function.short_label()
            ),
            10.0,
            Mm(13.0),
            Mm(196.2),
            &font,
        );
        draw_pdf_env_chart(&layer2, &font, 10.0, 106.0, 277.0, 80.0, samples, mode);
        draw_pdf_tempco_chart(
            &layer2,
            &font,
            10.0,
            20.0,
            277.0,
            80.0,
            &format!("Tempco Regression — {} vs Ambient Temperature", cfg.label),
            samples,
            unit,
            eff_range,
        );
        set_pdf_ink(&layer2, PDF_INK_MUTED);
        layer2.use_text(
            "Pandora-3458A Parallel Datalogger — Environmental & Tempco Report (Page 2)",
            6.5,
            Mm(10.0),
            Mm(10.0),
            &font,
        );
    }

    let file = File::create(path).map_err(|e| format!("Create PDF {}: {e}", path.display()))?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| format!("Save PDF {}: {e}", path.display()))?;
    Ok(())
}

fn write_combined_summary_pdf(
    path: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
    bounds: Option<DatalogSummaryChartBounds>,
) -> Result<(), String> {
    let (doc, page1, layer1) = PdfDocument::new(
        "Pandora-3458A Datalogger Combined Summary Report",
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| format!("PDF font error: {e}"))?;
    let layer = doc.get_page(page1).get_layer(layer1);

    draw_pdf_rect(
        &layer,
        10.0,
        192.0,
        277.0,
        11.0,
        Some((0.10, 0.18, 0.30)),
        None,
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
    layer.use_text(
        format!(
            "PANDORA-3458A DATALOGGER COMBINED SUMMARY ({} ACTIVE METERS)",
            meters.len()
        ),
        10.0,
        Mm(13.0),
        Mm(196.2),
        &font,
    );

    let ts_now = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    set_pdf_ink(&layer, PDF_INK_DARK);
    layer.use_text(
        format!(
            "Generated: {ts_now}   |   Right-axis ppm baseline: median of first 4 captured samples"
        ),
        7.2,
        Mm(12.0),
        Mm(186.5),
        &font,
    );

    // Summary Table (ALL active meters, crisp high-contrast dark ink on white/light-tinted rows)
    let mut row_y = 179.0_f32;
    draw_pdf_rect(
        &layer,
        10.0,
        row_y - 2.0,
        277.0,
        6.2,
        Some((0.88, 0.91, 0.96)),
        Some((0.60, 0.65, 0.72)),
    );
    set_pdf_ink(&layer, PDF_INK_DARK);
    layer.use_text(
        "Meter             Func/Range      N     Mean (SI)            Std Dev s [ppm]            U(k=2) [ppm]",
        6.5,
        Mm(12.0),
        Mm(row_y),
        &font,
    );
    row_y -= 6.2;

    for (idx, (cfg, samples)) in meters.iter().enumerate() {
        let st = compute_datalog_stats(samples);
        let unit = cfg.function.ascii_unit();
        if idx % 2 == 1 {
            draw_pdf_rect(
                &layer,
                10.0,
                row_y - 1.6,
                277.0,
                5.4,
                Some((0.96, 0.97, 0.985)),
                None,
            );
        }
        set_pdf_ink(&layer, PDF_INK_DARK);
        let lbl_col: String = cfg.label.chars().take(17).collect();
        let fn_col: String = format!(
            "{} {}",
            cfg.function.short_label(),
            cfg.function.format_range(cfg.range)
        )
        .chars()
        .take(15)
        .collect();
        let mean_col = format!("{:.7} {}", st.mean, unit);
        let s_col = format!("{:.2e} {}", st.std_dev, fmt_ppm_bracket(st.std_dev_ppm));
        let u_col = format!(
            "{:.2e} {}",
            st.expanded_u_k2,
            fmt_ppm_bracket(st.expanded_u_k2_ppm)
        );
        let line = format!(
            "{lbl_col:<17} {fn_col:<15} {:<5} {mean_col:<20} {s_col:<26} {u_col}",
            st.count
        );
        layer.use_text(line, 6.2, Mm(12.0), Mm(row_y), &font);
        row_y -= 5.4;
    }

    // Combined All-Meters Overlay Summary Chart on Page 1
    let overlay_top = (row_y - 3.5).min(138.0);
    let overlay_h = (overlay_top - 16.0).max(52.0);
    draw_pdf_combined_overlay_chart(&layer, &font, 10.0, 16.0, 277.0, overlay_h, meters, bounds);

    set_pdf_ink(&layer, PDF_INK_MUTED);
    layer.use_text(
        "Pandora-3458A Parallel Datalogger — Combined Multi-Meter Summary Report (Page 1)",
        6.5,
        Mm(10.0),
        Mm(8.5),
        &font,
    );

    // Continuation pages: show ALL active meter time-series panes (3 panes per page)
    let panes_per_page = 3usize;
    let total_meter_pages = meters.len().div_ceil(panes_per_page);
    for (p_idx, chunk) in meters.chunks(panes_per_page).enumerate() {
        let (pg, lyr) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let page_layer = doc.get_page(pg).get_layer(lyr);

        draw_pdf_rect(
            &page_layer,
            10.0,
            192.0,
            277.0,
            11.0,
            Some((0.10, 0.18, 0.30)),
            None,
        );
        page_layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
        page_layer.use_text(
            format!(
                "PANDORA-3458A PER-METER TIME-SERIES PANES ({}/{total_meter_pages} — {} Active Meters)",
                p_idx + 1,
                meters.len()
            ),
            9.5,
            Mm(13.0),
            Mm(196.2),
            &font,
        );

        let plot_top = 187.0_f32;
        let gap = 4.0_f32;
        let avail_h = plot_top - 16.0;
        let n_chunk = chunk.len().max(1);
        let each_h = ((avail_h - gap * ((n_chunk - 1) as f32)) / (n_chunk as f32)).min(56.0);
        for (idx, (cfg, samples)) in chunk.iter().enumerate() {
            let st = compute_datalog_stats(samples);
            let y_bot = plot_top - ((idx + 1) as f32) * each_h - (idx as f32) * gap;
            let max_abs_s = samples
                .iter()
                .map(|s| s.value.abs())
                .filter(|v| v.is_finite())
                .fold(0.0_f64, f64::max);
            let eff_r = effective_datalog_range(cfg.function, cfg.range, max_abs_s);
            draw_pdf_timeseries_chart(
                &page_layer,
                &font,
                10.0,
                y_bot,
                277.0,
                each_h,
                &format!("{} — {}", cfg.label, cfg.summary_line()),
                samples,
                &st,
                cfg.function.ascii_unit(),
                eff_r,
                bounds.unwrap_or_default().time_axis_mode,
            );
        }

        set_pdf_ink(&page_layer, PDF_INK_MUTED);
        page_layer.use_text(
            format!(
                "Pandora-3458A Parallel Datalogger — Per-Meter Panes (Page {})",
                p_idx + 2
            ),
            6.5,
            Mm(10.0),
            Mm(8.5),
            &font,
        );
    }

    // Optional final page: Time-aligned THP Environment & Tempco Analysis when THP data exists
    if let Some((ref_cfg, ref_samples)) = meters.iter().find(|(_, samples)| {
        samples.iter().any(|s| {
            s.env_temp_c.is_some() || s.env_rh_pct.is_some() || s.env_pressure_hpa.is_some()
        })
    }) {
        let (pg, lyr) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let env_layer = doc.get_page(pg).get_layer(lyr);
        draw_pdf_rect(
            &env_layer,
            10.0,
            192.0,
            277.0,
            11.0,
            Some((0.10, 0.18, 0.30)),
            None,
        );
        env_layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
        env_layer.use_text(
            "PANDORA-3458A LAB ENVIRONMENT (THP) & TEMPCO SUMMARY",
            9.5,
            Mm(13.0),
            Mm(196.2),
            &font,
        );

        draw_pdf_env_chart(
            &env_layer,
            &font,
            10.0,
            110.0,
            277.0,
            76.0,
            ref_samples,
            bounds.unwrap_or_default().time_axis_mode,
        );
        let ref_max_abs = ref_samples
            .iter()
            .map(|s| s.value.abs())
            .filter(|v| v.is_finite())
            .fold(0.0_f64, f64::max);
        let ref_eff_r = effective_datalog_range(ref_cfg.function, ref_cfg.range, ref_max_abs);
        draw_pdf_tempco_chart(
            &env_layer,
            &font,
            10.0,
            20.0,
            175.0,
            84.0,
            &format!("Tempco Regression — {}", ref_cfg.label),
            ref_samples,
            ref_cfg.function.ascii_unit(),
            ref_eff_r,
        );

        // Per-meter tempco summary box on the right
        draw_pdf_rect(
            &env_layer,
            189.0,
            20.0,
            98.0,
            84.0,
            Some((0.97, 0.98, 0.99)),
            Some((0.68, 0.72, 0.78)),
        );
        set_pdf_ink(&env_layer, PDF_INK_DARK);
        env_layer.use_text("Per-Meter Tempco Summary", 7.4, Mm(192.0), Mm(99.5), &font);
        let mut ty = 93.0_f32;
        for (cfg, samples) in meters {
            if ty < 24.0 {
                break;
            }
            let tc_line = match compute_datalog_tempco(samples) {
                Some(tc) => {
                    let ppm_s = tc
                        .slope_ppm_per_c
                        .map(|p| format!("{p:+.3} ppm/C"))
                        .unwrap_or_else(|| "N/A".to_string());
                    format!(
                        "{:<12} {:<13} R2={:.3}",
                        cfg.label.chars().take(12).collect::<String>(),
                        ppm_s,
                        tc.r_squared
                    )
                }
                None => format!(
                    "{:<12} (need dT > 0)",
                    cfg.label.chars().take(12).collect::<String>()
                ),
            };
            env_layer.use_text(tc_line, 5.8, Mm(192.0), Mm(ty), &font);
            ty -= 5.8;
        }

        set_pdf_ink(&env_layer, PDF_INK_MUTED);
        env_layer.use_text(
            "Pandora-3458A Parallel Datalogger — Lab Environment & Tempco Analysis",
            6.5,
            Mm(10.0),
            Mm(8.5),
            &font,
        );
    }

    let file = File::create(path).map_err(|e| format!("Create PDF {}: {e}", path.display()))?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| format!("Save PDF {}: {e}", path.display()))?;
    Ok(())
}

/// Exports individual per-meter PDF reports AND a combined multi-meter summary PDF.
pub fn export_datalog_pdf_reports(
    dir: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
) -> Result<DatalogPdfExportBundle, String> {
    export_datalog_pdf_reports_with_bounds(dir, meters, None)
}

/// Exports individual per-meter PDF reports AND a combined multi-meter summary PDF,
/// optionally applying manual X/Y axis bounds to the combined summary overlay chart.
pub fn export_datalog_pdf_reports_with_bounds(
    dir: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
    summary_bounds: Option<DatalogSummaryChartBounds>,
) -> Result<DatalogPdfExportBundle, String> {
    if meters.is_empty() {
        return Err("No active meters with datalogger data to export.".to_string());
    }
    let resolved = pandora_transport::resolve_app_path(dir);
    std::fs::create_dir_all(&resolved)
        .map_err(|e| format!("Create directory {}: {e}", resolved.display()))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();

    let mode = summary_bounds.unwrap_or_default().time_axis_mode;
    let mut individual_pdfs = Vec::with_capacity(meters.len());
    for (cfg, samples) in meters {
        let fname = format!("datalog_{}_{ts}.pdf", sanitize_filename_part(&cfg.slot_id));
        let path = resolved.join(fname);
        write_single_meter_pdf(&path, cfg, samples, mode)?;
        individual_pdfs.push((cfg.label.clone(), path));
    }

    let combined_pdf = resolved.join(format!("datalog_combined_summary_{ts}.pdf"));
    write_combined_summary_pdf(&combined_pdf, meters, summary_bounds)?;

    Ok(DatalogPdfExportBundle {
        individual_pdfs,
        combined_pdf,
    })
}
