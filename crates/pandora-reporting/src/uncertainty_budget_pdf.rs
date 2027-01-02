//! Vector PDF report generator for the Uncertainty Calculation & Specification Review Report.

use chrono::Utc;
use pandora_analysis::uncertainty_budget::*;
use pandora_core::manual_specs::CalInterval;
use pandora_core::protocol::RunConfiguration;
use pandora_core::report::ReportError;
use printpdf::*;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

const DEJAVU_SANS_MONO_TTF: &[u8] = include_bytes!("../assets/JetBrainsMono-Regular.ttf");

/// Generates a detailed Landscape A4 Vector PDF Uncertainty Calculation Report for manual review,
/// documenting printed manufacturer specification limits, confidence basis, user overrides,
/// additional uncertainty contributors (shunts, dividers, calibration standards), RSS combination,
/// and resulting TUR for every test point.
pub fn write_uncertainty_budget_pdf_report(
    path: &Path,
    cfg: &RunConfiguration,
    breakdowns: &[PointUncertaintyBreakdown],
) -> Result<(), ReportError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let (doc, page1, layer1) = PdfDocument::new(
        "Pandora Uncertainty Calculation & Specification Review Report",
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| ReportError::Pdf(e.to_string()))?;

    let budget = &cfg.uncertainty_budget;
    let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let total_pts = breakdowns.len();
    let rows_per_first_page = 24usize;
    let rows_per_cont_page = 34usize;

    let mut page_slices: Vec<(usize, usize)> = Vec::new();
    if total_pts == 0 {
        page_slices.push((0, 0));
    } else {
        let first_end = total_pts.min(rows_per_first_page);
        page_slices.push((0, first_end));
        let mut idx = first_end;
        while idx < total_pts {
            let end = (idx + rows_per_cont_page).min(total_pts);
            page_slices.push((idx, end));
            idx = end;
        }
    }
    let total_pages = page_slices.len();

    let draw_filled_rect = |layer: &printpdf::PdfLayerReference,
                            x: f32,
                            y_bot: f32,
                            w: f32,
                            h: f32,
                            rgb: (f32, f32, f32)| {
        let pts = vec![
            (printpdf::Point::new(Mm(x), Mm(y_bot)), false),
            (printpdf::Point::new(Mm(x + w), Mm(y_bot)), false),
            (printpdf::Point::new(Mm(x + w), Mm(y_bot + h)), false),
            (printpdf::Point::new(Mm(x), Mm(y_bot + h)), false),
        ];
        let poly = printpdf::Polygon {
            rings: vec![pts],
            mode: printpdf::path::PaintMode::Fill,
            winding_order: printpdf::path::WindingOrder::NonZero,
        };
        layer.set_fill_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
        layer.add_polygon(poly);
    };

    let draw_hline = |layer: &printpdf::PdfLayerReference,
                      x1: f32,
                      x2: f32,
                      y_pos: f32,
                      rgb: (f32, f32, f32)| {
        let line = printpdf::Line {
            points: vec![
                (printpdf::Point::new(Mm(x1), Mm(y_pos)), false),
                (printpdf::Point::new(Mm(x2), Mm(y_pos)), false),
            ],
            is_closed: false,
        };
        layer.set_outline_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
        layer.set_outline_thickness(0.4);
        layer.add_line(line);
    };

    for (page_idx, &(start, end)) in page_slices.iter().enumerate() {
        let layer = if page_idx == 0 {
            doc.get_page(page1).get_layer(layer1)
        } else {
            let (p, l) = doc.add_page(Mm(297.0), Mm(210.0), format!("Page {}", page_idx + 1));
            doc.get_page(p).get_layer(l)
        };

        // Top navy banner matching Pandora Results PDF certificate style
        draw_filled_rect(&layer, 0.0, 192.0, 297.0, 18.0, (0.06, 0.11, 0.20));
        crate::report::draw_pandora_pdf_mark(&layer, 278.0, 195.5, 9.5);
        layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
        layer.use_text(
            "PANDORA  —  UNCERTAINTY CALCULATION & SPECIFICATION REVIEW REPORT",
            11.0,
            Mm(10.0),
            Mm(199.0),
            &font,
        );
        layer.set_fill_color(Color::Rgb(Rgb::new(0.78, 0.85, 0.94, None)));
        layer.use_text(
            format!("Page {} / {}   |   {}", page_idx + 1, total_pages, ts),
            7.4,
            Mm(210.0),
            Mm(199.5),
            &font,
        );
        let mut y = 186.5_f32;

        if page_idx == 0 {
            // Subtle metadata summary panel
            draw_filled_rect(&layer, 10.0, 166.5, 277.0, 22.0, (0.95, 0.97, 0.99));
            draw_hline(&layer, 10.0, 287.0, 188.5, (0.76, 0.82, 0.89));
            draw_hline(&layer, 10.0, 287.0, 166.5, (0.76, 0.82, 0.89));
            layer.set_fill_color(Color::Rgb(Rgb::new(0.08, 0.12, 0.18, None)));

            let basis_note = if cfg.ref_spec_interval == CalInterval::Hours24 {
                "Short-term (<=24h): Relative-to-Standards"
            } else {
                "Long-term (90d/1y/2y): Absolute Limits"
            };
            let role_note = if cfg.swap_standard_dut_roles {
                "Roles: A=Standard / B=DUT"
            } else {
                "Roles: A=DUT / B=Standard"
            };
            layer.use_text(
                format!(
                    "Source: {}  |  Reference: {}  |  Interval: {}  |  Confidence: {}  |  {}  |  {}",
                    cfg.calibrator_family.label(),
                    budget.reference_instrument.label(),
                    cfg.ref_spec_interval.as_str(),
                    budget.spec_confidence.label(),
                    basis_note,
                    role_note,
                ),
                7.0,
                Mm(12.5),
                Mm(183.5),
                &font,
            );

            layer.use_text(
                format!(
                    "Global Contributors: CalStd={} ppm | RefExtra={} ppm | Shunt={} ppm | Divider={} ppm | Custom={} | Point Overrides: Src={} Ref={} Ext={}",
                    fmt_opt_ppm(budget.source_cal_std_uncert_ppm),
                    fmt_opt_ppm(budget.ref_meter_extra_uncert_ppm),
                    fmt_opt_ppm(budget.shunt_uncert_ppm),
                    fmt_opt_ppm(budget.divider_uncert_ppm),
                    budget.extra_contributors.iter().filter(|c| c.enabled).count(),
                    budget.per_point_source_overrides.len(),
                    budget.per_point_ref_overrides.len(),
                    budget.per_point_extra_overrides.len(),
                ),
                6.7,
                Mm(12.5),
                Mm(178.0),
                &font,
            );

            layer.set_fill_color(Color::Rgb(Rgb::new(0.25, 0.33, 0.44, None)));
            layer.use_text(
                "Formulas: U_src(ppm) = ppm_output + (floor_SI / |V|)*1e6 [RSS w/ CalStd]; U_ref_comb = sqrt(U_ref^2 + sum(U_extra_i^2)); TUR = U_DUT / U_STD (absolute SI on zero points)",
                6.4,
                Mm(12.5),
                Mm(172.8),
                &font,
            );

            let active_extras: Vec<&UncertaintyContributor> = budget
                .extra_contributors
                .iter()
                .filter(|c| c.enabled)
                .take(4)
                .collect();
            if !active_extras.is_empty() {
                let desc = active_extras
                    .iter()
                    .map(|c| {
                        format!(
                            "{}[{}]: {:.2}ppmV+{:.2}ppmR+{:.2e}SI/{:.2}",
                            truncate_chars(&c.name, 14),
                            c.function_filter,
                            c.ppm_of_value,
                            c.ppm_of_range,
                            c.floor_abs_si,
                            c.divisor
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" ; ");
                layer.use_text(
                    format!("Active Extra Contributors: {}", truncate_chars(&desc, 144)),
                    6.3,
                    Mm(12.5),
                    Mm(168.3),
                    &font,
                );
            }
            y = 161.5;
        }

        // Styled dark-slate table header bar
        draw_filled_rect(&layer, 10.0, y - 1.8, 277.0, 6.2, (0.14, 0.22, 0.34));
        layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
        let header = format!(
            "{:<6} {:<13} {:<9} {:>10} {:>10} {:>10} {:>8} {:>10} {:>8}  {}",
            "FUNC",
            "APPLIED",
            "FREQ",
            "PRINT SRC",
            "EFF SRC",
            "PRINT REF",
            "EXT RSS",
            "COMB REF",
            "TUR",
            "CALCULATION FORMULA"
        );
        layer.use_text(header, 6.4, Mm(11.5), Mm(y), &font);
        y -= 6.2;

        if breakdowns.is_empty() {
            layer.set_fill_color(Color::Rgb(Rgb::new(0.25, 0.30, 0.38, None)));
            layer.use_text(
                "No enabled test points in active verification plan.",
                8.0,
                Mm(12.0),
                Mm(y),
                &font,
            );
        } else {
            for (row_i, row) in breakdowns[start..end].iter().enumerate() {
                if row_i % 2 == 1 {
                    draw_filled_rect(&layer, 10.0, y - 1.5, 277.0, 4.7, (0.96, 0.97, 0.99));
                }
                let is_zero = row.nominal_si.abs() <= 1e-15;
                let src_prt_s = if is_zero {
                    row.source_tolerance_abs_si
                        .map(|v| format!("±{}", fmt_nominal(v, &row.unit)))
                        .unwrap_or_else(|| "—".to_string())
                } else {
                    fmt_opt_ppm(row.source_printed_ppm)
                };
                let src_eff_s = if is_zero {
                    src_prt_s.clone()
                } else {
                    fmt_opt_ppm(row.effective_source_ppm)
                };
                let ref_prt_s = if is_zero {
                    row.ref_tolerance_abs_si
                        .map(|v| format!("±{}", fmt_nominal(v, &row.unit)))
                        .unwrap_or_else(|| "—".to_string())
                } else {
                    fmt_opt_ppm(row.ref_override_ppm.or(row.ref_printed_ppm))
                };
                let ref_comb_s = if is_zero {
                    ref_prt_s.clone()
                } else {
                    fmt_opt_ppm(row.combined_ref_ppm)
                };
                let tur_s = match row.tur {
                    Some(t) if t.is_finite() => format!("{t:.2}:1"),
                    _ => "—".to_string(),
                };
                layer.set_fill_color(Color::Rgb(Rgb::new(0.08, 0.11, 0.16, None)));
                let line = format!(
                    "{:<6} {:<13} {:<9} {:>10} {:>10} {:>10} {:>8} {:>10} {:>8}  {}",
                    truncate_chars(&row.function, 6),
                    truncate_chars(&fmt_nominal(row.nominal_si, &row.unit), 13),
                    truncate_chars(&fmt_freq(row.freq_hz), 9),
                    truncate_chars(&src_prt_s, 10),
                    truncate_chars(&src_eff_s, 10),
                    truncate_chars(&ref_prt_s, 10),
                    if row.extra_rss_ppm > 0.0 {
                        format!("{:.2}", row.extra_rss_ppm)
                    } else {
                        "0.00".to_string()
                    },
                    truncate_chars(&ref_comb_s, 10),
                    tur_s,
                    truncate_chars(&row.formula_summary, 52),
                );
                layer.use_text(line, 6.2, Mm(11.5), Mm(y), &font);
                draw_hline(&layer, 10.0, 287.0, y - 1.5, (0.88, 0.91, 0.95));
                y -= 4.7;
            }
        }
    }

    let file = File::create(path)?;
    doc.save(&mut BufWriter::new(file))
        .map_err(|e| ReportError::Pdf(e.to_string()))?;
    Ok(())
}
