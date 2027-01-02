//! Vector PDF report generator for Deep CalCheck / CalReport historical trend analysis.

use pandora_analysis::cal_deep_analyzer::*;
use printpdf::{BuiltinFont, Mm, PdfDocument};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

/// Generates a full multi-page A4 landscape vector PDF report summarizing the Deep CalCheck /
/// CalReport historical trend analysis (with vector charts and all constants paginated) and
/// optional A/B comparison results (with delta bar chart and all rows paginated).
pub fn write_deep_cal_pdf_report(
    report: &DeepCalAnalysisReport,
    ab_opt: Option<&AbComparisonReport>,
    path: &Path,
) -> Result<(), String> {
    use printpdf::{Color, Line, Point, Rgb};

    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let title = format!(
        "Pandora Deep Cal Analyzer - {} S/N {}",
        report.model, report.serial
    );
    let (doc, page1, layer1) = PdfDocument::new(&title, Mm(297.0), Mm(210.0), "Charts");
    let font = doc
        .add_builtin_font(BuiltinFont::Helvetica)
        .map_err(|e| e.to_string())?;
    let font_bold = doc
        .add_builtin_font(BuiltinFont::HelveticaBold)
        .map_err(|e| e.to_string())?;

    let rgb = |r: f32, g: f32, b: f32| Color::Rgb(Rgb::new(r, g, b, None));
    let draw_seg = |layer: &printpdf::PdfLayerReference,
                    x1: f32,
                    y1: f32,
                    x2: f32,
                    y2: f32,
                    col: Color,
                    thick: f32| {
        layer.set_outline_color(col);
        layer.set_outline_thickness(thick);
        layer.add_line(Line {
            points: vec![
                (Point::new(Mm(x1), Mm(y1)), false),
                (Point::new(Mm(x2), Mm(y2)), false),
            ],
            is_closed: false,
        });
    };
    let draw_rect =
        |layer: &printpdf::PdfLayerReference, x: f32, y: f32, w: f32, h: f32, fill: Color| {
            layer.set_fill_color(fill);
            layer.set_outline_thickness(0.0);
            layer.add_polygon(printpdf::Polygon {
                rings: vec![vec![
                    (Point::new(Mm(x), Mm(y)), false),
                    (Point::new(Mm(x + w), Mm(y)), false),
                    (Point::new(Mm(x + w), Mm(y + h)), false),
                    (Point::new(Mm(x), Mm(y + h)), false),
                ]],
                mode: printpdf::path::PaintMode::Fill,
                winding_order: printpdf::path::WindingOrder::NonZero,
            });
        };

    let palette: [(f32, f32, f32); 10] = [
        (0.12, 0.47, 0.71),
        (0.95, 0.50, 0.05),
        (0.17, 0.63, 0.17),
        (0.84, 0.15, 0.16),
        (0.58, 0.40, 0.74),
        (0.55, 0.34, 0.29),
        (0.89, 0.47, 0.76),
        (0.09, 0.75, 0.81),
        (0.74, 0.74, 0.13),
        (0.35, 0.45, 0.60),
    ];

    let subtitle = format!(
        "Dataset: {} | Snapshots: {} | Constants: {} | Step-Jumps: {} | Generated: {}",
        report.dataset_label,
        report.snapshot_timestamps.len(),
        report.series.len(),
        report.total_step_jumps,
        report.generated_at_utc
    );

    // --- Page 1: Executive Summary & Vector Graphs ---
    let layer = doc.get_page(page1).get_layer(layer1);
    layer.set_fill_color(rgb(0.08, 0.10, 0.14));
    layer.use_text(&title, 14.0, Mm(14.0), Mm(196.0), &font_bold);
    layer.set_fill_color(rgb(0.30, 0.34, 0.40));
    layer.use_text(&subtitle, 8.8, Mm(14.0), Mm(189.0), &font);

    // Chart Box: (x: 24..282 mm, y: 74..176 mm)
    let cx0 = 24.0_f32;
    let cx1 = 282.0_f32;
    let cy0 = 74.0_f32;
    let cy1 = 176.0_f32;
    draw_rect(&layer, cx0, cy0, cx1 - cx0, cy1 - cy0, rgb(0.98, 0.99, 1.0));
    draw_seg(&layer, cx0, cy0, cx1, cy0, rgb(0.55, 0.60, 0.66), 0.7);
    draw_seg(&layer, cx0, cy0, cx0, cy1, rgb(0.55, 0.60, 0.66), 0.7);
    draw_seg(&layer, cx1, cy0, cx1, cy1, rgb(0.82, 0.85, 0.88), 0.4);
    draw_seg(&layer, cx0, cy1, cx1, cy1, rgb(0.82, 0.85, 0.88), 0.4);

    let multi_snap = report.series.iter().any(|s| s.points.len() >= 2);
    if multi_snap {
        layer.set_fill_color(rgb(0.10, 0.14, 0.20));
        layer.use_text(
            "Historical Constant Shift Trends (Top 10 by Peak-to-Peak / |Shift|, ppm vs Elapsed Days)",
            10.0,
            Mm(cx0),
            Mm(cy1 + 3.5),
            &font_bold,
        );
        let mut ranked: Vec<&ConstantSeriesAnalysis> = report.series.iter().collect();
        ranked.sort_by(|a, b| {
            let sa = a.peak_to_peak_ppm.max(a.latest_shift_ppm.abs());
            let sb = b.peak_to_peak_ppm.max(b.latest_shift_ppm.abs());
            sb.total_cmp(&sa)
        });
        let top: Vec<&ConstantSeriesAnalysis> = ranked.into_iter().take(10).collect();

        let mut x_max = 1.0_f64;
        let mut peak_abs = 0.0_f64;
        for s in &top {
            for p in &s.points {
                if p.elapsed_days.is_finite() {
                    x_max = x_max.max(p.elapsed_days);
                }
                if p.shift_ppm.is_finite() {
                    peak_abs = peak_abs.max(p.shift_ppm.abs());
                }
            }
        }
        let y_bound =
            pandora_core::RangePointResult::nice_standard_symmetric_bound(peak_abs.max(0.5));
        let y_min = -y_bound;
        let y_max = y_bound;
        let map_x = |d: f64| cx0 + ((d / x_max.max(1e-6)) as f32).clamp(0.0, 1.0) * (cx1 - cx0);
        let map_y = |v: f64| {
            cy0 + (((v - y_min) / (y_max - y_min).max(1e-9)) as f32).clamp(0.0, 1.0) * (cy1 - cy0)
        };

        let y_tick_step = (y_max - y_min).abs() / 4.0;
        let mut y_dec = if y_tick_step.is_finite() && y_tick_step > 0.0 {
            (-y_tick_step.log10().floor()).clamp(0.0, 5.0) as usize
        } else {
            2
        };
        let y_scale = 10.0_f64.powi(y_dec as i32);
        if ((y_tick_step * y_scale) - (y_tick_step * y_scale).round()).abs() > 0.05 && y_dec < 5 {
            y_dec += 1;
        }
        for tick in 0..=4 {
            let frac = tick as f32 / 4.0;
            let ty = cy0 + frac * (cy1 - cy0);
            let val = y_min + f64::from(frac) * (y_max - y_min);
            draw_seg(&layer, cx0, ty, cx1, ty, rgb(0.88, 0.90, 0.93), 0.35);
            layer.set_fill_color(rgb(0.30, 0.34, 0.40));
            layer.use_text(format!("{val:+.y_dec$}"), 7.0, Mm(6.0), Mm(ty - 1.0), &font);
        }
        if y_min < 0.0 && y_max > 0.0 {
            let y0 = map_y(0.0);
            draw_seg(&layer, cx0, y0, cx1, y0, rgb(0.45, 0.48, 0.52), 0.65);
        }
        for tick in 0..=4 {
            let frac = tick as f32 / 4.0;
            let tx = cx0 + frac * (cx1 - cx0);
            let dval = f64::from(frac) * x_max;
            layer.set_fill_color(rgb(0.30, 0.34, 0.40));
            layer.use_text(
                format!("{dval:.1}d"),
                7.0,
                Mm(tx - 3.0),
                Mm(cy0 - 4.5),
                &font,
            );
        }

        for (idx, s) in top.iter().enumerate() {
            let (cr, cg, cb) = palette[idx % palette.len()];
            let col = rgb(cr, cg, cb);
            for w in s.points.windows(2) {
                let x1 = map_x(w[0].elapsed_days);
                let y1 = map_y(w[0].shift_ppm);
                let x2 = map_x(w[1].elapsed_days);
                let y2 = map_y(w[1].shift_ppm);
                draw_seg(&layer, x1, y1, x2, y2, col.clone(), 1.1);
            }
            for p in &s.points {
                let px = map_x(p.elapsed_days);
                let py = map_y(p.shift_ppm);
                draw_rect(&layer, px - 0.7, py - 0.7, 1.4, 1.4, col.clone());
            }
        }

        // Legend under chart (2 rows x 5 columns)
        layer.set_fill_color(rgb(0.15, 0.18, 0.24));
        layer.use_text("Legend:", 8.0, Mm(14.0), Mm(62.0), &font_bold);
        for (idx, s) in top.iter().enumerate() {
            let (cr, cg, cb) = palette[idx % palette.len()];
            let lx = 28.0 + (idx % 5) as f32 * 52.0;
            let ly = 62.0 - (idx / 5) as f32 * 6.0;
            draw_rect(&layer, lx, ly + 0.5, 4.0, 2.0, rgb(cr, cg, cb));
            let lbl: String = s.constant_name.chars().take(20).collect();
            layer.set_fill_color(rgb(0.12, 0.14, 0.18));
            layer.use_text(&lbl, 7.2, Mm(lx + 5.2), Mm(ly), &font);
        }
    } else {
        // Single-snapshot visual bar chart: Top 20 constants by |Latest Shift| (or first 20 if all 0)
        layer.set_fill_color(rgb(0.10, 0.14, 0.20));
        layer.use_text(
            "Latest Snapshot Shift Overview (Top 20 Constants by |Shift| ppm — Full Table Follows)",
            10.0,
            Mm(cx0),
            Mm(cy1 + 3.5),
            &font_bold,
        );
        let mut ranked: Vec<&ConstantSeriesAnalysis> = report.series.iter().collect();
        ranked.sort_by(|a, b| {
            b.latest_shift_ppm
                .abs()
                .total_cmp(&a.latest_shift_ppm.abs())
                .then_with(|| a.constant_name.cmp(&b.constant_name))
        });
        let top: Vec<&ConstantSeriesAnalysis> = ranked.into_iter().take(20).collect();
        let max_abs = top
            .iter()
            .map(|s| s.latest_shift_ppm.abs())
            .fold(1.0_f64, f64::max)
            * 1.15;
        let map_y =
            |v: f64| cy0 + (((v + max_abs) / (2.0 * max_abs)) as f32).clamp(0.0, 1.0) * (cy1 - cy0);
        let y0 = map_y(0.0);
        let y_tick_step = (2.0 * max_abs).abs() / 4.0;
        let mut y_dec = if y_tick_step.is_finite() && y_tick_step > 0.0 {
            (-y_tick_step.log10().floor()).clamp(0.0, 5.0) as usize
        } else {
            2
        };
        let y_scale = 10.0_f64.powi(y_dec as i32);
        if ((y_tick_step * y_scale) - (y_tick_step * y_scale).round()).abs() > 0.05 && y_dec < 5 {
            y_dec += 1;
        }
        for tick in 0..=4 {
            let frac = tick as f32 / 4.0;
            let ty = cy0 + frac * (cy1 - cy0);
            let val = -max_abs + f64::from(frac) * (2.0 * max_abs);
            draw_seg(&layer, cx0, ty, cx1, ty, rgb(0.88, 0.90, 0.93), 0.35);
            layer.set_fill_color(rgb(0.30, 0.34, 0.40));
            layer.use_text(format!("{val:+.y_dec$}"), 7.0, Mm(6.0), Mm(ty - 1.0), &font);
        }
        draw_seg(&layer, cx0, y0, cx1, y0, rgb(0.40, 0.44, 0.50), 0.7);
        let n = top.len().max(1) as f32;
        let slot_w = (cx1 - cx0) / n;
        let bar_w = (slot_w * 0.62).max(2.0);
        for (i, s) in top.iter().enumerate() {
            let bx = cx0 + i as f32 * slot_w + (slot_w - bar_w) * 0.5;
            let by = map_y(s.latest_shift_ppm);
            let (y_lo, bh) = if by >= y0 {
                (y0, (by - y0).max(0.6))
            } else {
                (by, (y0 - by).max(0.6))
            };
            let col = if s.latest_shift_ppm.abs() > 10.0 {
                rgb(0.84, 0.15, 0.16)
            } else {
                rgb(0.12, 0.47, 0.71)
            };
            draw_rect(&layer, bx, y_lo, bar_w, bh, col);
            let short: String = s.constant_name.chars().take(8).collect();
            layer.set_fill_color(rgb(0.20, 0.24, 0.30));
            layer.use_text(&short, 5.8, Mm(bx), Mm(cy0 - 4.2), &font);
        }
        // Function group summary strip under chart
        let mut group_counts: BTreeMap<&str, usize> = BTreeMap::new();
        for s in &report.series {
            *group_counts.entry(s.function_group.as_str()).or_insert(0) += 1;
        }
        let summary_line: String = group_counts
            .iter()
            .map(|(g, c)| format!("{g}: {c}"))
            .collect::<Vec<_>>()
            .join("   |   ");
        layer.set_fill_color(rgb(0.15, 0.18, 0.24));
        layer.use_text(
            format!(
                "Included Function Groups ({} total): {summary_line}",
                report.series.len()
            ),
            8.0,
            Mm(14.0),
            Mm(60.0),
            &font_bold,
        );
    }

    // --- Paginated Full Constant Table (ALL points, zero truncation) ---
    let fmt_opt = |v: Option<f64>| {
        v.map(|x| format!("{x:+.3}"))
            .unwrap_or_else(|| "   -  ".to_string())
    };
    let rows_per_page = 34usize;
    let total_table_pages = report.series.len().max(1).div_ceil(rows_per_page);
    for p_idx in 0..total_table_pages {
        let (p, l) = doc.add_page(
            Mm(297.0),
            Mm(210.0),
            format!("Constants Page {}", p_idx + 1),
        );
        let t_layer = doc.get_page(p).get_layer(l);
        t_layer.set_fill_color(rgb(0.08, 0.10, 0.14));
        t_layer.use_text(
            format!(
                "{title} — All Constants ({}/{})",
                p_idx + 1,
                total_table_pages
            ),
            11.5,
            Mm(14.0),
            Mm(196.0),
            &font_bold,
        );
        t_layer.set_fill_color(rgb(0.30, 0.34, 0.40));
        t_layer.use_text(&subtitle, 8.2, Mm(14.0), Mm(190.0), &font);

        draw_rect(&t_layer, 12.0, 180.5, 273.0, 5.5, rgb(0.16, 0.21, 0.28));
        t_layer.set_fill_color(rgb(1.0, 1.0, 1.0));
        t_layer.use_text(
            "Constant                     Grp     N    Latest(ppm)   Pk-Pk    Theil-Sen(/d)     30d       90d      365d    Jumps",
            8.0,
            Mm(14.0),
            Mm(182.0),
            &font_bold,
        );

        let start = p_idx * rows_per_page;
        let end = (start + rows_per_page).min(report.series.len());
        let mut y = 175.0_f32;
        for (offset, s) in report.series[start..end].iter().enumerate() {
            if offset % 2 == 1 {
                draw_rect(&t_layer, 12.0, y - 1.2, 273.0, 4.8, rgb(0.95, 0.96, 0.98));
            }
            let name_trunc: String = s.constant_name.chars().take(26).collect();
            let line = format!(
                "{:<27} {:<5} {:>4} {:>+11.3} {:>8.3} {:>13} {:>9} {:>9} {:>9} {:>5}",
                name_trunc,
                s.function_group,
                s.sample_count,
                s.latest_shift_ppm,
                s.peak_to_peak_ppm,
                fmt_opt(s.theil_sen_slope_ppm_per_day),
                fmt_opt(s.forecast_30d_ppm),
                fmt_opt(s.forecast_90d_ppm),
                fmt_opt(s.forecast_365d_ppm),
                s.step_jumps.len(),
            );
            t_layer.set_fill_color(rgb(0.10, 0.12, 0.16));
            t_layer.use_text(&line, 7.6, Mm(14.0), Mm(y), &font);
            y -= 4.9;
        }
    }

    // --- Optional A/B Comparison Studio (Delta Bar Chart + Paginated ALL Rows) ---
    if let Some(ab) = ab_opt {
        let ab_rows_per_page = 34usize;
        let total_ab_pages = ab.rows.len().max(1).div_ceil(ab_rows_per_page);

        // Chart page for A/B Deltas
        let (pc, lc) = doc.add_page(Mm(297.0), Mm(210.0), "AB Delta Chart");
        let cl = doc.get_page(pc).get_layer(lc);
        cl.set_fill_color(rgb(0.08, 0.10, 0.14));
        cl.use_text(
            format!(
                "A/B Comparison Studio ({}) — A: {}  vs  B: {}",
                ab.mode.label(),
                ab.label_a,
                ab.label_b
            ),
            11.5,
            Mm(14.0),
            Mm(196.0),
            &font_bold,
        );
        let mut ab_ranked: Vec<&AbConstantDeltaRow> = ab
            .rows
            .iter()
            .filter(|r| r.delta_b_minus_a_ppm.is_some())
            .collect();
        ab_ranked.sort_by(|a, b| {
            b.delta_b_minus_a_ppm
                .unwrap_or(0.0)
                .abs()
                .total_cmp(&a.delta_b_minus_a_ppm.unwrap_or(0.0).abs())
        });
        let ab_top: Vec<&AbConstantDeltaRow> = ab_ranked.into_iter().take(20).collect();
        draw_rect(&cl, cx0, cy0, cx1 - cx0, cy1 - cy0, rgb(0.98, 0.99, 1.0));
        draw_seg(&cl, cx0, cy0, cx1, cy0, rgb(0.55, 0.60, 0.66), 0.7);
        draw_seg(&cl, cx0, cy0, cx0, cy1, rgb(0.55, 0.60, 0.66), 0.7);
        let max_d = ab_top
            .iter()
            .filter_map(|r| r.delta_b_minus_a_ppm.map(f64::abs))
            .fold(1.0_f64, f64::max)
            * 1.15;
        let map_y =
            |v: f64| cy0 + (((v + max_d) / (2.0 * max_d)) as f32).clamp(0.0, 1.0) * (cy1 - cy0);
        let y0 = map_y(0.0);
        draw_seg(&cl, cx0, y0, cx1, y0, rgb(0.40, 0.44, 0.50), 0.7);
        let slot_w = (cx1 - cx0) / (ab_top.len().max(1) as f32);
        let bar_w = (slot_w * 0.62).max(2.0);
        for (i, r) in ab_top.iter().enumerate() {
            let d = r.delta_b_minus_a_ppm.unwrap_or(0.0);
            let bx = cx0 + i as f32 * slot_w + (slot_w - bar_w) * 0.5;
            let by = map_y(d);
            let (y_lo, bh) = if by >= y0 {
                (y0, (by - y0).max(0.6))
            } else {
                (by, (y0 - by).max(0.6))
            };
            let col = match r.status {
                AbDeltaStatus::StepAlert => rgb(0.84, 0.15, 0.16),
                AbDeltaStatus::Improved => rgb(0.17, 0.63, 0.17),
                AbDeltaStatus::Degraded => rgb(0.85, 0.47, 0.02),
                _ => rgb(0.12, 0.47, 0.71),
            };
            draw_rect(&cl, bx, y_lo, bar_w, bh, col);
            let short: String = r.constant_name.chars().take(8).collect();
            cl.set_fill_color(rgb(0.20, 0.24, 0.30));
            cl.use_text(&short, 5.8, Mm(bx), Mm(cy0 - 4.2), &font);
        }

        // Paginated A/B Table
        for p_idx in 0..total_ab_pages {
            let (p2, l2) =
                doc.add_page(Mm(297.0), Mm(210.0), format!("AB Comparison {}", p_idx + 1));
            let layer2 = doc.get_page(p2).get_layer(l2);
            layer2.set_fill_color(rgb(0.08, 0.10, 0.14));
            layer2.use_text(
                format!(
                    "A/B Comparison ({}/{}) — A: {}  vs  B: {}",
                    p_idx + 1,
                    total_ab_pages,
                    ab.label_a,
                    ab.label_b
                ),
                11.0,
                Mm(14.0),
                Mm(196.0),
                &font_bold,
            );
            draw_rect(&layer2, 12.0, 184.5, 273.0, 5.5, rgb(0.16, 0.21, 0.28));
            layer2.set_fill_color(rgb(1.0, 1.0, 1.0));
            layer2.use_text(
                "Constant                     Grp       A (ppm)      B (ppm)    Delta(B-A)    Rate(/d)    Status",
                8.0,
                Mm(14.0),
                Mm(186.0),
                &font_bold,
            );
            let start = p_idx * ab_rows_per_page;
            let end = (start + ab_rows_per_page).min(ab.rows.len());
            let mut y2 = 179.0_f32;
            for (offset, r) in ab.rows[start..end].iter().enumerate() {
                if offset % 2 == 1 {
                    draw_rect(&layer2, 12.0, y2 - 1.2, 273.0, 4.8, rgb(0.95, 0.96, 0.98));
                }
                let name_trunc: String = r.constant_name.chars().take(26).collect();
                let line = format!(
                    "{:<27} {:<5} {:>11} {:>11} {:>12} {:>11}    {}",
                    name_trunc,
                    r.function_group,
                    fmt_opt(r.value_a_ppm),
                    fmt_opt(r.value_b_ppm),
                    fmt_opt(r.delta_b_minus_a_ppm),
                    fmt_opt(r.implied_rate_ppm_per_day),
                    r.status.label(),
                );
                layer2.set_fill_color(rgb(0.10, 0.12, 0.16));
                layer2.use_text(&line, 7.6, Mm(14.0), Mm(y2), &font);
                y2 -= 4.9;
            }
        }
    }

    let file =
        File::create(path).map_err(|e| format!("Failed creating {}: {e}", path.display()))?;
    doc.save(&mut BufWriter::new(file))
        .map_err(|e| format!("PDF save failed: {e}"))
}
