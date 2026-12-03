//! Landscape A4 Vector PDF Certificate (`printpdf`) + CSV/JSON Exporter.

use crate::protocol::{RangePointResult, RunConfiguration};
use crate::SpecGrade;
use chrono::Utc;
use printpdf::path::{PaintMode, WindingOrder};
use printpdf::*;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ReportError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("PDF generation error: {0}")]
    Pdf(String),
}

#[derive(Serialize, Deserialize)]
struct JsonBundle {
    generated_at_utc: chrono::DateTime<chrono::Utc>,
    config: RunConfiguration,
    total_points: usize,
    results: Vec<RangePointResult>,
}

pub fn export_results_json(
    results: &[RangePointResult],
    config: &RunConfiguration,
    json_path: &Path,
) -> Result<(), ReportError> {
    if let Some(p) = json_path.parent() {
        if !p.as_os_str().is_empty() && !p.exists() {
            std::fs::create_dir_all(p)?;
        }
    }
    let bundle = JsonBundle {
        generated_at_utc: Utc::now(),
        config: config.clone(),
        total_points: results.len(),
        results: results.to_vec(),
    };
    let file = File::create(json_path)?;
    let writer = BufWriter::new(file);
    serde_json::to_writer_pretty(writer, &bundle)?;
    Ok(())
}

fn esc_csv(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn export_results_csv(
    results: &[RangePointResult],
    csv_path: &Path,
) -> Result<(), ReportError> {
    if let Some(p) = csv_path.parent() {
        if !p.as_os_str().is_empty() && !p.exists() {
            std::fs::create_dir_all(p)?;
        }
    }
    let mut w = BufWriter::new(File::create(csv_path)?);
    writeln!(
        w,
        "index,completed_at_utc,phase,function,range_token,point_label,nominal,unit,freq_hz,spec_ppm,ref_uncert_ppm,tur,pre_mean,pre_mean_ppm,pre_stdev_ppm,pre_slope_ppm_per_read,pre_trending,pre_outliers,pre_pct_of_spec,pre_grade,applied_adjustment,post_mean,post_mean_ppm,post_stdev_ppm,post_slope_ppm_per_read,post_trending,post_outliers,post_pct_of_spec,post_grade,notes"
    )?;

    for r in results {
        let pre = &r.pre_stats;
        let pre_outliers = if pre.outlier_indices.is_empty() {
            String::new()
        } else {
            format!("{:?}", pre.outlier_indices)
        };
        let post_mean = r
            .post_stats
            .as_ref()
            .map(|s| s.mean.to_string())
            .unwrap_or_default();
        let post_mean_ppm = r
            .post_stats
            .as_ref()
            .map(|s| s.mean_ppm.to_string())
            .unwrap_or_default();
        let post_stdev_ppm = r
            .post_stats
            .as_ref()
            .map(|s| s.stdev_ppm.to_string())
            .unwrap_or_default();
        let post_slope = r
            .post_stats
            .as_ref()
            .map(|s| s.slope_ppm_per_read.to_string())
            .unwrap_or_default();
        let post_trending = r
            .post_stats
            .as_ref()
            .map(|s| s.is_trending.to_string())
            .unwrap_or_default();
        let post_outliers = r
            .post_stats
            .as_ref()
            .map(|s| {
                if s.outlier_indices.is_empty() {
                    String::new()
                } else {
                    format!("{:?}", s.outlier_indices)
                }
            })
            .unwrap_or_default();
        let post_pct = r
            .pct_of_spec_post
            .map(|v| v.to_string())
            .unwrap_or_default();
        let post_grade = r.post_grade.map(|g| format!("{g:?}")).unwrap_or_default();
        let applied_adj = r
            .applied_adjustment
            .map(|v| v.to_string())
            .unwrap_or_default();
        let ref_uncert = r.ref_uncert_ppm.map(|v| v.to_string()).unwrap_or_default();
        let tur = r.tur.map(|v| v.to_string()).unwrap_or_default();

        writeln!(
            w,
            "{},{},{:?},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{:?},{},{},{},{},{},{},{},{},{},{}",
            r.index,
            r.completed_at.to_rfc3339(),
            r.phase,
            esc_csv(&r.function),
            esc_csv(&r.range_token),
            esc_csv(&r.point_label),
            r.nominal,
            esc_csv(&r.unit),
            r.freq_hz,
            r.spec_ppm,
            ref_uncert,
            tur,
            pre.mean,
            pre.mean_ppm,
            pre.stdev_ppm,
            pre.slope_ppm_per_read,
            pre.is_trending,
            esc_csv(&pre_outliers),
            r.pct_of_spec_pre,
            r.pre_grade,
            applied_adj,
            post_mean,
            post_mean_ppm,
            post_stdev_ppm,
            post_slope,
            post_trending,
            esc_csv(&post_outliers),
            post_pct,
            post_grade,
            esc_csv(&r.notes)
        )?;
    }
    w.flush()?;
    Ok(())
}

fn rgb(r: f32, g: f32, b: f32) -> Color {
    Color::Rgb(Rgb::new(r, g, b, None))
}

fn grade_color(g: SpecGrade) -> Color {
    match g {
        SpecGrade::Good => rgb(0.13, 0.72, 0.36),
        SpecGrade::Pass => rgb(0.18, 0.62, 0.88),
        SpecGrade::Weak => rgb(0.92, 0.62, 0.05),
        SpecGrade::Fail => rgb(0.95, 0.42, 0.12),
        SpecGrade::Bad => rgb(0.86, 0.18, 0.18),
    }
}

fn grade_str(g: SpecGrade) -> &'static str {
    match g {
        SpecGrade::Good => "GOOD",
        SpecGrade::Pass => "PASS",
        SpecGrade::Weak => "WEAK",
        SpecGrade::Fail => "FAIL",
        SpecGrade::Bad => "BAD",
    }
}

fn draw_filled_rect(layer: &PdfLayerReference, x0: f32, y0: f32, w: f32, h: f32, color: Color) {
    layer.set_fill_color(color);
    let poly = Polygon {
        rings: vec![vec![
            (Point::new(Mm(x0), Mm(y0)), false),
            (Point::new(Mm(x0 + w), Mm(y0)), false),
            (Point::new(Mm(x0 + w), Mm(y0 + h)), false),
            (Point::new(Mm(x0), Mm(y0 + h)), false),
        ]],
        mode: PaintMode::Fill,
        winding_order: WindingOrder::NonZero,
    };
    layer.add_polygon(poly);
}

fn draw_stroked_rect(
    layer: &PdfLayerReference,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    color: Color,
    thickness_pt: f32,
) {
    layer.set_outline_color(color);
    layer.set_outline_thickness(thickness_pt);
    let line = Line {
        points: vec![
            (Point::new(Mm(x0), Mm(y0)), false),
            (Point::new(Mm(x0 + w), Mm(y0)), false),
            (Point::new(Mm(x0 + w), Mm(y0 + h)), false),
            (Point::new(Mm(x0), Mm(y0 + h)), false),
        ],
        is_closed: true,
    };
    layer.add_line(line);
}

fn draw_line_seg(
    layer: &PdfLayerReference,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: Color,
    thickness_pt: f32,
) {
    layer.set_outline_color(color);
    layer.set_outline_thickness(thickness_pt);
    let line = Line {
        points: vec![
            (Point::new(Mm(x0), Mm(y0)), false),
            (Point::new(Mm(x1), Mm(y1)), false),
        ],
        is_closed: false,
    };
    layer.add_line(line);
}

#[allow(clippy::too_many_arguments)]
fn draw_dashed_hline(
    layer: &PdfLayerReference,
    x0: f32,
    x1: f32,
    y: f32,
    dash_mm: f32,
    gap_mm: f32,
    color: Color,
    thickness_pt: f32,
) {
    let mut x = x0;
    while x < x1 {
        let end = (x + dash_mm).min(x1);
        draw_line_seg(layer, x, y, end, y, color.clone(), thickness_pt);
        x += dash_mm + gap_mm;
    }
}

fn draw_diamond(layer: &PdfLayerReference, cx: f32, cy: f32, r: f32, color: Color) {
    layer.set_fill_color(color);
    let poly = Polygon {
        rings: vec![vec![
            (Point::new(Mm(cx), Mm(cy + r)), false),
            (Point::new(Mm(cx + r), Mm(cy)), false),
            (Point::new(Mm(cx), Mm(cy - r)), false),
            (Point::new(Mm(cx - r), Mm(cy)), false),
        ]],
        mode: PaintMode::Fill,
        winding_order: WindingOrder::NonZero,
    };
    layer.add_polygon(poly);
}

pub fn generate_pdf_report(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    output_path: &Path,
) -> Result<(), ReportError> {
    if let Some(p) = output_path.parent() {
        if !p.as_os_str().is_empty() && !p.exists() {
            std::fs::create_dir_all(p)?;
        }
    }

    let generated_ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let rows_per_table_page = 22usize;
    let table_pages = if results.is_empty() {
        1
    } else {
        results.len().div_ceil(rows_per_table_page)
    };
    let chart_pages = if results.is_empty() { 0 } else { 1 };
    let detail_pages = if results.is_empty() {
        0
    } else {
        results.len().div_ceil(4)
    };
    let total_pages = table_pages + chart_pages + detail_pages;

    let (doc, page1, layer1) = PdfDocument::new(
        "Cal5700 Metrology Calibration & Verification Certificate",
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font = doc
        .add_builtin_font(BuiltinFont::Helvetica)
        .map_err(|e| ReportError::Pdf(e.to_string()))?;
    let font_bold = doc
        .add_builtin_font(BuiltinFont::HelveticaBold)
        .map_err(|e| ReportError::Pdf(e.to_string()))?;
    let font_mono = doc
        .add_builtin_font(BuiltinFont::Courier)
        .map_err(|e| ReportError::Pdf(e.to_string()))?;

    let mut cnt_good = 0usize;
    let mut cnt_pass = 0usize;
    let mut cnt_weak = 0usize;
    let mut cnt_fail = 0usize;
    let mut cnt_bad = 0usize;
    for r in results {
        match r.effective_grade() {
            SpecGrade::Good => cnt_good += 1,
            SpecGrade::Pass => cnt_pass += 1,
            SpecGrade::Weak => cnt_weak += 1,
            SpecGrade::Fail => cnt_fail += 1,
            SpecGrade::Bad => cnt_bad += 1,
        }
    }
    let overall_ok = cnt_fail == 0 && cnt_bad == 0;

    let draw_footer = |layer: &PdfLayerReference, p_num: usize| {
        draw_line_seg(layer, 10.0, 12.0, 287.0, 12.0, rgb(0.75, 0.78, 0.82), 0.5);
        layer.set_fill_color(rgb(0.35, 0.38, 0.42));
        layer.use_text(
            format!(
                "Generated by cal5700 | Fluke 5700/5720/5730A + HP 3458A Metrology Suite | {generated_ts} | Page {p_num} of {total_pages}"
            ),
            7.5,
            Mm(10.0),
            Mm(7.5),
            &font,
        );
    };

    // ------------------------------------------------------------------------
    // 1. Summary Table Pages
    // ------------------------------------------------------------------------
    let mut current_page = page1;
    let mut current_layer = layer1;

    for t_page in 0..table_pages {
        if t_page > 0 {
            let (np, nl) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
            current_page = np;
            current_layer = nl;
        }
        let page_num = t_page + 1;
        let l = doc.get_page(current_page).get_layer(current_layer);

        // Dark Navy Banner
        draw_filled_rect(&l, 10.0, 188.0, 277.0, 14.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        l.use_text(
            "CAL5700 — FLUKE 5700/5720/5730A CALIBRATION & VERIFICATION CERTIFICATE",
            12.5,
            Mm(14.0),
            Mm(193.5),
            &font_bold,
        );

        let badge_col = if overall_ok {
            rgb(0.13, 0.72, 0.36)
        } else {
            rgb(0.86, 0.18, 0.18)
        };
        draw_filled_rect(&l, 245.0, 190.5, 38.0, 9.0, badge_col);
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        l.use_text(
            if overall_ok {
                "OVERALL: PASS"
            } else {
                "OVERALL: FAIL"
            },
            8.5,
            Mm(248.5),
            Mm(193.8),
            &font_bold,
        );

        // Metadata Box
        draw_filled_rect(&l, 10.0, 170.0, 277.0, 16.5, rgb(0.95, 0.96, 0.98));
        draw_stroked_rect(&l, 10.0, 170.0, 277.0, 16.5, rgb(0.78, 0.81, 0.86), 0.5);
        l.set_fill_color(rgb(0.10, 0.12, 0.16));
        let mode_str = if config.perform_adjustment {
            "CLOSED-LOOP ADJUSTMENT (TW1..TW60)"
        } else {
            "AS-FOUND / PERFORMANCE VERIFICATION"
        };
        l.use_text(
            format!("UUT Calibrator: {calibrator_id}    |    Reference DMM: {meter_id} (Opt002: {}, TUR Spec: {})",
                if config.meter_has_opt002 { "Yes" } else { "No" },
                config.ref_spec_interval.as_str()
            ),
            8.5,
            Mm(13.0),
            Mm(181.5),
            &font_bold,
        );
        l.use_text(
            format!(
                "Mode: {mode_str}  |  Ambient: {:.2} C  |  NPLC: {}  |  Reads/Pt: {}  |  Artifacts: +10V={:.7}V, 10k={:.4}Ohm, 1={:.6}Ohm",
                config.ambient_temp_c,
                config.nplc,
                config.readings_per_point,
                config.artifact_10v_pos,
                config.artifact_10k_ohm,
                config.artifact_1_ohm
            ),
            7.8,
            Mm(13.0),
            Mm(176.8),
            &font,
        );
        l.use_text(
            format!(
                "Points: {}   Good (<=30%): {cnt_good}   Pass (<=60%): {cnt_pass}   Weak (<=100%): {cnt_weak}   Fail (<=300%): {cnt_fail}   Bad (>300%): {cnt_bad}",
                results.len()
            ),
            7.8,
            Mm(13.0),
            Mm(172.2),
            &font_bold,
        );

        // Table Header Bar
        draw_filled_rect(&l, 10.0, 162.0, 277.0, 6.2, rgb(0.16, 0.21, 0.28));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        l.use_text(
            "#    Func   Range      Setpoint / Freq       Pre(ppm)    Post(ppm)   Sigma(ppm)  Spec(ppm)   %Spec     TUR    Grade   Flags",
            7.8,
            Mm(12.0),
            Mm(164.0),
            &font_mono,
        );

        if results.is_empty() {
            l.set_fill_color(rgb(0.35, 0.38, 0.42));
            l.use_text(
                "No measurement points recorded in this session.",
                10.0,
                Mm(14.0),
                Mm(150.0),
                &font,
            );
        } else {
            let start = t_page * rows_per_table_page;
            let end = (start + rows_per_table_page).min(results.len());
            for (r_offset, r) in results[start..end].iter().enumerate() {
                let row_y = 155.8 - (r_offset as f32 * 6.4);
                if r_offset % 2 == 1 {
                    draw_filled_rect(&l, 10.0, row_y - 1.4, 277.0, 6.2, rgb(0.96, 0.97, 0.99));
                }
                draw_line_seg(
                    &l,
                    10.0,
                    row_y - 1.4,
                    287.0,
                    row_y - 1.4,
                    rgb(0.88, 0.90, 0.93),
                    0.3,
                );

                let active_stats = r.post_stats.as_ref().unwrap_or(&r.pre_stats);
                let pre_ppm = format!("{:+.2}", r.pre_stats.mean_ppm);
                let post_ppm = r
                    .post_stats
                    .as_ref()
                    .map(|s| format!("{:+.2}", s.mean_ppm))
                    .unwrap_or_else(|| "   -   ".to_string());
                let sigma = format!("{:.2}", active_stats.stdev_ppm);
                let spec = format!("{:.2}", r.spec_ppm);
                let pct = format!("{:+.1}%", r.effective_pct_of_spec());
                let tur = r
                    .tur
                    .map(|v| format!("{:.2}", v))
                    .unwrap_or_else(|| " - ".to_string());

                let mut flags = String::new();
                if active_stats.is_trending {
                    flags.push_str("DRIFT ");
                }
                if !active_stats.outlier_indices.is_empty() {
                    flags.push_str(&format!("OUT({})", active_stats.outlier_indices.len()));
                }

                let mut pt_lbl = r.point_label.clone();
                if pt_lbl.len() > 20 {
                    pt_lbl.truncate(20);
                }

                let line_txt = format!(
                    "{:<4} {:<6} {:<10} {:<21} {:>9}   {:>9}   {:>9}   {:>9}  {:>7}  {:>6}",
                    r.index + 1,
                    r.function,
                    r.range_token,
                    pt_lbl,
                    pre_ppm,
                    post_ppm,
                    sigma,
                    spec,
                    pct,
                    tur,
                );
                l.set_fill_color(rgb(0.08, 0.10, 0.14));
                l.use_text(line_txt, 7.6, Mm(12.0), Mm(row_y + 0.4), &font_mono);

                // Colored Grade Pill
                let g = r.effective_grade();
                draw_filled_rect(&l, 241.0, row_y - 0.8, 15.0, 4.8, grade_color(g));
                l.set_fill_color(rgb(1.0, 1.0, 1.0));
                l.use_text(grade_str(g), 6.8, Mm(243.2), Mm(row_y + 0.5), &font_bold);

                // Flags
                if !flags.is_empty() {
                    l.set_fill_color(rgb(0.82, 0.25, 0.10));
                    l.use_text(flags, 7.0, Mm(258.5), Mm(row_y + 0.5), &font_bold);
                }
            }
        }

        draw_footer(&l, page_num);
    }

    if results.is_empty() {
        let file = File::create(output_path)?;
        let mut writer = BufWriter::new(file);
        doc.save(&mut writer)
            .map_err(|e| ReportError::Pdf(e.to_string()))?;
        return Ok(());
    }

    // ------------------------------------------------------------------------
    // 2. Summary Vector Bar Chart Page (% of Spec Pre vs Post)
    // ------------------------------------------------------------------------
    let (chart_page, chart_layer) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
    let chart_page_num = table_pages + 1;
    {
        let l = doc.get_page(chart_page).get_layer(chart_layer);
        draw_filled_rect(&l, 10.0, 190.0, 277.0, 11.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        l.use_text(
            "SUMMARY PERFORMANCE OVERVIEW — PRE VS POST (% OF SPECIFICATION)",
            11.0,
            Mm(14.0),
            Mm(193.8),
            &font_bold,
        );

        // Legend
        draw_filled_rect(&l, 195.0, 193.2, 4.0, 4.0, rgb(0.24, 0.48, 0.82));
        l.use_text("Pre (As-Found)", 8.0, Mm(200.5), Mm(194.0), &font);
        draw_filled_rect(&l, 228.0, 193.2, 4.0, 4.0, rgb(0.13, 0.72, 0.36));
        l.use_text("Post (Grade-Colored)", 8.0, Mm(233.5), Mm(194.0), &font);

        let x_left = 24.0f32;
        let x_right = 284.0f32;
        let y_bot = 30.0f32;
        let y_top = 180.0f32;
        let plot_w = x_right - x_left;
        let plot_h = y_top - y_bot;
        let y_zero = y_bot + plot_h * 0.5;
        let max_pct = 150.0f32; // Clamped visual full-scale +/-150% of spec

        let map_y = |pct: f64| -> f32 {
            let clamped = (pct as f32).clamp(-max_pct, max_pct);
            y_zero + (clamped / max_pct) * (plot_h * 0.5)
        };

        draw_filled_rect(&l, x_left, y_bot, plot_w, plot_h, rgb(0.98, 0.99, 1.0));
        draw_stroked_rect(
            &l,
            x_left,
            y_bot,
            plot_w,
            plot_h,
            rgb(0.45, 0.50, 0.58),
            0.7,
        );

        // Reference limit lines: +/-100% (red solid), +/-60% (amber dashed), +/-30% (green dashed), 0%
        for &(lvl, ref col, solid) in &[
            (100.0f64, rgb(0.86, 0.18, 0.18), true),
            (-100.0f64, rgb(0.86, 0.18, 0.18), true),
            (60.0f64, rgb(0.90, 0.60, 0.08), false),
            (-60.0f64, rgb(0.90, 0.60, 0.08), false),
            (30.0f64, rgb(0.15, 0.68, 0.36), false),
            (-30.0f64, rgb(0.15, 0.68, 0.36), false),
        ] {
            let yy = map_y(lvl);
            if solid {
                draw_line_seg(&l, x_left, yy, x_right, yy, col.clone(), 0.9);
            } else {
                draw_dashed_hline(&l, x_left, x_right, yy, 2.5, 1.8, col.clone(), 0.5);
            }
            l.set_fill_color(rgb(0.25, 0.28, 0.32));
            l.use_text(
                format!("{lvl:+.0}%"),
                7.0,
                Mm(11.5),
                Mm(yy - 1.0),
                &font_mono,
            );
        }
        draw_line_seg(
            &l,
            x_left,
            y_zero,
            x_right,
            y_zero,
            rgb(0.20, 0.24, 0.30),
            0.8,
        );
        l.set_fill_color(rgb(0.20, 0.24, 0.30));
        l.use_text("  0%", 7.0, Mm(11.5), Mm(y_zero - 1.0), &font_mono);

        let n_pts = results.len().max(1) as f32;
        let slot_w = plot_w / n_pts;
        let bar_w = (slot_w * 0.36).clamp(0.8, 6.0);

        for (i, r) in results.iter().enumerate() {
            let cx = x_left + (i as f32 + 0.5) * slot_w;

            // Pre bar
            let pre_pct = if r.spec_ppm.abs() > 0.0 {
                (r.pre_stats.mean_ppm / r.spec_ppm) * 100.0
            } else {
                r.pct_of_spec_pre
            };
            let y_pre = map_y(pre_pct);
            let (by0, bh) = if y_pre >= y_zero {
                (y_zero, (y_pre - y_zero).max(0.4))
            } else {
                (y_pre, (y_zero - y_pre).max(0.4))
            };
            let pre_x = if r.post_stats.is_some() {
                cx - bar_w - 0.2
            } else {
                cx - bar_w * 0.5
            };
            draw_filled_rect(&l, pre_x, by0, bar_w, bh, rgb(0.24, 0.48, 0.82));

            // Pre 1-sigma whisker
            if r.spec_ppm.abs() > 0.0 && r.pre_stats.stdev_ppm > 0.0 {
                let sig_pct = (r.pre_stats.stdev_ppm / r.spec_ppm.abs()) * 100.0;
                let wy0 = map_y(pre_pct - sig_pct);
                let wy1 = map_y(pre_pct + sig_pct);
                draw_line_seg(
                    &l,
                    pre_x + bar_w * 0.5,
                    wy0,
                    pre_x + bar_w * 0.5,
                    wy1,
                    rgb(0.10, 0.20, 0.40),
                    0.5,
                );
            }

            // Post bar (if adjusted)
            if let Some(ref ps) = r.post_stats {
                let post_pct = if r.spec_ppm.abs() > 0.0 {
                    (ps.mean_ppm / r.spec_ppm) * 100.0
                } else {
                    r.pct_of_spec_post.unwrap_or(0.0)
                };
                let y_post = map_y(post_pct);
                let (py0, ph) = if y_post >= y_zero {
                    (y_zero, (y_post - y_zero).max(0.4))
                } else {
                    (y_post, (y_zero - y_post).max(0.4))
                };
                let post_x = cx + 0.2;
                draw_filled_rect(&l, post_x, py0, bar_w, ph, grade_color(r.effective_grade()));

                if r.spec_ppm.abs() > 0.0 && ps.stdev_ppm > 0.0 {
                    let sig_pct = (ps.stdev_ppm / r.spec_ppm.abs()) * 100.0;
                    let wy0 = map_y(post_pct - sig_pct);
                    let wy1 = map_y(post_pct + sig_pct);
                    draw_line_seg(
                        &l,
                        post_x + bar_w * 0.5,
                        wy0,
                        post_x + bar_w * 0.5,
                        wy1,
                        rgb(0.10, 0.15, 0.20),
                        0.5,
                    );
                }
            }

            // Compact X-axis index/range label (staggered on dense runs so labels never collide)
            let show_every = if results.len() > 30 { 2 } else { 1 };
            if i % show_every == 0 {
                let mut tok = r.range_token.clone();
                if tok.len() > 7 {
                    tok.truncate(7);
                }
                let ly = if (i / show_every) % 2 == 0 {
                    y_bot - 4.2
                } else {
                    y_bot - 8.2
                };
                l.set_fill_color(rgb(0.20, 0.24, 0.30));
                l.use_text(tok, 6.0, Mm((cx - 4.0).max(x_left)), Mm(ly), &font_mono);
            }
        }

        draw_footer(&l, chart_page_num);
    }

    // ------------------------------------------------------------------------
    // 3. Per-Point Burst Scatter, Drift & Outlier Detail Pages (4-up 2x2 grid)
    // ------------------------------------------------------------------------
    for (chunk_idx, chunk) in results.chunks(4).enumerate() {
        let (d_page, d_layer) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let page_num = table_pages + chart_pages + chunk_idx + 1;
        let l = doc.get_page(d_page).get_layer(d_layer);

        draw_filled_rect(&l, 10.0, 193.0, 277.0, 9.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        l.use_text(
            format!(
                "PER-POINT MEASUREMENT BURST SCATTER, DRIFT & OUTLIERS (POINTS {}..{})",
                chunk_idx * 4 + 1,
                chunk_idx * 4 + chunk.len()
            ),
            10.0,
            Mm(14.0),
            Mm(196.0),
            &font_bold,
        );

        for (p_idx, r) in chunk.iter().enumerate() {
            let col = p_idx % 2;
            let row = p_idx / 2;
            let bx = 12.0 + (col as f32 * 141.0);
            let by = if row == 0 { 106.0 } else { 18.0 };
            let bw = 133.0f32;
            let bh = 81.0f32;

            draw_filled_rect(&l, bx, by, bw, bh, rgb(0.985, 0.99, 0.995));
            draw_stroked_rect(&l, bx, by, bw, bh, rgb(0.70, 0.74, 0.80), 0.5);

            let active = r.post_stats.as_ref().unwrap_or(&r.pre_stats);
            let g = r.effective_grade();
            draw_filled_rect(&l, bx, by + bh - 7.0, bw, 7.0, rgb(0.18, 0.23, 0.31));
            l.set_fill_color(rgb(1.0, 1.0, 1.0));
            l.use_text(
                format!(
                    "#{} {} ({}) — Pre {:+.2} ppm{} | Sigma {:.2} ppm",
                    r.index + 1,
                    r.point_label,
                    r.range_token,
                    r.pre_stats.mean_ppm,
                    r.post_stats
                        .as_ref()
                        .map(|s| format!(" -> Post {:+.2} ppm", s.mean_ppm))
                        .unwrap_or_default(),
                    active.stdev_ppm
                ),
                7.2,
                Mm(bx + 2.5),
                Mm(by + bh - 4.8),
                &font_bold,
            );
            draw_filled_rect(&l, bx + bw - 16.0, by + bh - 6.0, 14.0, 5.0, grade_color(g));
            l.set_fill_color(rgb(1.0, 1.0, 1.0));
            l.use_text(
                grade_str(g),
                6.5,
                Mm(bx + bw - 14.2),
                Mm(by + bh - 4.6),
                &font_bold,
            );

            // Inner plot frame
            let px0 = bx + 16.0;
            let px1 = bx + bw - 4.0;
            let py0 = by + 9.0;
            let py1 = by + bh - 10.0;
            let pw = px1 - px0;
            let ph = py1 - py0;
            draw_filled_rect(&l, px0, py0, pw, ph, rgb(1.0, 1.0, 1.0));
            draw_stroked_rect(&l, px0, py0, pw, ph, rgb(0.55, 0.60, 0.66), 0.4);

            // Auto-scale Y (ppm) around observed samples + +/-1 sigma (and +/-spec when comparable)
            let mut y_min = active.mean_ppm - active.stdev_ppm.max(0.5) * 2.0;
            let mut y_max = active.mean_ppm + active.stdev_ppm.max(0.5) * 2.0;
            for &v in &r.pre_stats.errors_ppm {
                y_min = y_min.min(v);
                y_max = y_max.max(v);
            }
            if let Some(ref ps) = r.post_stats {
                for &v in &ps.errors_ppm {
                    y_min = y_min.min(v);
                    y_max = y_max.max(v);
                }
            }
            if r.spec_ppm > 0.0 && r.spec_ppm <= (y_max.abs().max(y_min.abs()) * 3.0).max(10.0) {
                y_min = y_min.min(-r.spec_ppm * 1.1);
                y_max = y_max.max(r.spec_ppm * 1.1);
            }
            let pad = ((y_max - y_min) * 0.12).max(0.2);
            y_min -= pad;
            y_max += pad;

            let map_py = |ppm: f64| -> f32 {
                let frac = ((ppm - y_min) / (y_max - y_min)).clamp(0.0, 1.0) as f32;
                py0 + frac * ph
            };

            // +/-1 sigma shaded band around active mean
            if active.stdev_ppm > 0.0 {
                let sy0 = map_py(active.mean_ppm - active.stdev_ppm);
                let sy1 = map_py(active.mean_ppm + active.stdev_ppm);
                draw_filled_rect(
                    &l,
                    px0 + 0.3,
                    sy0,
                    pw - 0.6,
                    (sy1 - sy0).max(0.4),
                    rgb(0.91, 0.96, 0.93),
                );
            }

            // Spec lines if inside frame
            if r.spec_ppm > 0.0 {
                for &sp in &[r.spec_ppm, -r.spec_ppm] {
                    if sp >= y_min && sp <= y_max {
                        let sy = map_py(sp);
                        draw_dashed_hline(&l, px0, px1, sy, 2.0, 1.5, rgb(0.86, 0.18, 0.18), 0.5);
                    }
                }
            }

            // Active mean line
            let my = map_py(active.mean_ppm);
            draw_line_seg(&l, px0, my, px1, my, rgb(0.20, 0.55, 0.32), 0.6);

            // Y-axis tick labels
            l.set_fill_color(rgb(0.25, 0.28, 0.32));
            l.use_text(
                format!("{y_max:+.1}"),
                6.0,
                Mm(bx + 1.5),
                Mm(py1 - 2.0),
                &font_mono,
            );
            l.use_text(
                format!("{:+.1}", 0.5 * (y_min + y_max)),
                6.0,
                Mm(bx + 1.5),
                Mm(py0 + ph * 0.5 - 1.0),
                &font_mono,
            );
            l.use_text(
                format!("{y_min:+.1}"),
                6.0,
                Mm(bx + 1.5),
                Mm(py0),
                &font_mono,
            );

            let max_n = r
                .pre_stats
                .errors_ppm
                .len()
                .max(r.post_stats.as_ref().map_or(0, |s| s.errors_ppm.len()))
                .max(1);
            let map_px = |idx: usize| -> f32 {
                if max_n <= 1 {
                    px0 + pw * 0.5
                } else {
                    px0 + 3.0 + (idx as f32 / (max_n - 1) as f32) * (pw - 6.0)
                }
            };

            // Linear drift trend line if `is_trending`
            if active.is_trending && active.errors_ppm.len() >= 2 {
                let n = active.errors_ppm.len();
                let x_mean = (n - 1) as f64 * 0.5;
                let y0_tr = active.mean_ppm + active.slope_ppm_per_read * (0.0 - x_mean);
                let y1_tr = active.mean_ppm + active.slope_ppm_per_read * ((n - 1) as f64 - x_mean);
                draw_line_seg(
                    &l,
                    map_px(0),
                    map_py(y0_tr),
                    map_px(n - 1),
                    map_py(y1_tr),
                    rgb(0.92, 0.52, 0.08),
                    0.9,
                );
            }

            // Pre scatter points (blue diamonds; red if outlier)
            for (idx, &val_ppm) in r.pre_stats.errors_ppm.iter().enumerate() {
                let sx = map_px(idx);
                let sy = map_py(val_ppm);
                let is_out = r.pre_stats.outlier_indices.contains(&idx);
                let col = if is_out {
                    rgb(0.90, 0.12, 0.12)
                } else {
                    rgb(0.20, 0.45, 0.85)
                };
                draw_diamond(&l, sx, sy, if is_out { 1.4 } else { 1.0 }, col);
            }

            // Post scatter points (green squares; red if outlier)
            if let Some(ref ps) = r.post_stats {
                for (idx, &val_ppm) in ps.errors_ppm.iter().enumerate() {
                    let sx = map_px(idx);
                    let sy = map_py(val_ppm);
                    let is_out = ps.outlier_indices.contains(&idx);
                    let r_sz = if is_out { 1.3 } else { 0.95 };
                    let col = if is_out {
                        rgb(0.90, 0.12, 0.12)
                    } else {
                        rgb(0.12, 0.68, 0.34)
                    };
                    draw_filled_rect(&l, sx - r_sz, sy - r_sz, r_sz * 2.0, r_sz * 2.0, col);
                }
            }

            // Caption line beneath plot box
            l.set_fill_color(rgb(0.22, 0.25, 0.30));
            l.use_text(
                format!(
                    "Spec: +/-{:.2} ppm | TUR: {} | Drift: {:+.3} ppm/rd {} | Outliers: {}",
                    r.spec_ppm,
                    r.tur.map_or_else(|| "-".into(), |t| format!("{t:.2}:1")),
                    active.slope_ppm_per_read,
                    if active.is_trending { "[TRENDING]" } else { "" },
                    active.outlier_indices.len()
                ),
                6.4,
                Mm(bx + 2.5),
                Mm(by + 2.5),
                &font,
            );
        }

        draw_footer(&l, page_num);
    }

    let file = File::create(output_path)?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| ReportError::Pdf(e.to_string()))?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CalibrationPhase, SampleBurstStats};

    fn sample_burst(offset_ppm: f64, with_outlier: bool) -> SampleBurstStats {
        let mut rdgs = vec![
            10.0 * (1.0 + (offset_ppm - 0.3) * 1e-6),
            10.0 * (1.0 + (offset_ppm - 0.1) * 1e-6),
            10.0 * (1.0 + (offset_ppm + 0.0) * 1e-6),
            10.0 * (1.0 + (offset_ppm + 0.2) * 1e-6),
            10.0 * (1.0 + (offset_ppm + 0.3) * 1e-6),
            10.0 * (1.0 + (offset_ppm + 0.4) * 1e-6),
            10.0 * (1.0 + (offset_ppm + 0.5) * 1e-6),
            10.0 * (1.0 + (offset_ppm + 0.6) * 1e-6),
        ];
        if with_outlier {
            rdgs.push(10.0 * (1.0 + (offset_ppm + 15.0) * 1e-6));
        }
        SampleBurstStats::compute(10.0, rdgs)
    }

    fn make_result(idx: usize) -> RangePointResult {
        let pre = sample_burst(if idx == 39 { 20.0 } else { 2.4 }, idx % 5 == 0);
        let post = sample_burst(0.15, false);
        let spec_ppm = 3.5;
        let pct_pre = (pre.mean_ppm / spec_ppm) * 100.0;
        let pct_post = (post.mean_ppm / spec_ppm) * 100.0;
        RangePointResult {
            index: idx,
            completed_at: Utc::now(),
            phase: CalibrationPhase::RangeAdjustment,
            function: "DCV".to_string(),
            range_token: format!("DC{}", idx + 1),
            point_label: format!("10V Pt {}", idx + 1),
            nominal: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            spec_ppm,
            ref_uncert_ppm: Some(1.0),
            tur: Some(3.5),
            pre_grade: SpecGrade::from_pct_of_spec(pct_pre),
            post_grade: Some(SpecGrade::from_pct_of_spec(pct_post)),
            pct_of_spec_pre: pct_pre,
            pct_of_spec_post: Some(pct_post),
            pre_stats: pre,
            post_stats: Some(post),
            applied_adjustment: Some(-0.000022),
            notes: "Note with, comma and \"quotes\"".to_string(),
        }
    }

    #[test]
    fn pdf_empty_results_still_produces_valid_pdf() {
        let results = vec![];
        let config = RunConfiguration::default();
        let pdf_path = std::env::temp_dir().join("cal5700_test_empty.pdf");
        generate_pdf_report(
            &results,
            &config,
            "FLUKE 5720A SN 0000100",
            "HP3458A",
            &pdf_path,
        )
        .unwrap();
        let contents = std::fs::read(&pdf_path).unwrap();
        assert!(contents.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&contents).contains("%%EOF"));
    }

    #[test]
    fn pdf_certificate_multipage_with_40_points_and_outliers() {
        let results: Vec<_> = (0..40).map(make_result).collect();
        let config = RunConfiguration {
            perform_adjustment: true,
            ..Default::default()
        };
        let pdf_path = std::env::temp_dir().join("cal5700_test_40_points.pdf");
        generate_pdf_report(
            &results,
            &config,
            "FLUKE 5720A SN 0000100",
            "HP3458A",
            &pdf_path,
        )
        .unwrap();

        let contents = std::fs::read(&pdf_path).unwrap();
        assert!(contents.starts_with(b"%PDF-"));
        assert!(
            contents.len() > 25_000,
            "Vector PDF with 40 points should exceed 25 KB, got {}",
            contents.len()
        );
        let text = String::from_utf8_lossy(&contents);
        assert!(text.contains("%%EOF"));
        let page_count = text.matches("/Type/Page").count() + text.matches("/Type /Page").count();
        // 2 table pages + 1 summary bar chart page + 10 4-up scatter pages = 13 pages
        assert!(
            page_count >= 13,
            "Expected >= 13 pages for 40 points, found {page_count}"
        );
    }

    #[test]
    fn csv_and_json_export_roundtrip() {
        let r0 = make_result(0);
        let mut r1 = make_result(1);
        r1.notes = "Multiline\nnote, with \"quotes\"".to_string();
        let results = vec![r0.clone(), r1];
        let config = RunConfiguration::default();
        let dir = std::env::temp_dir().join("cal5700_report_export_test");
        let _ = std::fs::remove_dir_all(&dir);

        let csv_path = dir.join("results.csv");
        export_results_csv(&results, &csv_path).unwrap();
        let csv_content = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv_content.starts_with("index,completed_at_utc,phase,"));
        assert!(csv_content.contains("\"Note with, comma and \"\"quotes\"\"\""));
        assert!(csv_content.contains("\"Multiline\nnote, with \"\"quotes\"\"\""));
        // 1 header + 1 single-line row + 1 two-line quoted row = 4 physical lines
        assert_eq!(csv_content.lines().count(), 4);

        let json_path = dir.join("results.json");
        export_results_json(&results, &config, &json_path).unwrap();
        let json_content = std::fs::read_to_string(&json_path).unwrap();
        let parsed: JsonBundle = serde_json::from_str(&json_content).unwrap();
        assert_eq!(parsed.total_points, 2);
        assert_eq!(parsed.results.len(), 2);
        assert_eq!(parsed.results[0].range_token, r0.range_token);
    }
}
