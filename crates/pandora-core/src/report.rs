//! Landscape A4 Vector PDF Calibration Certificate (`printpdf`) + CSV/JSON Exporter.
//! Generates dedicated single-stage ISO-style `As-Found` and (when adjustments were performed)
//! `As-Returned` calibration reports with human function names, nominal test points, actual UUT
//! output, reference standard reading in matched units, relative deviation (ppm), full expanded
//! measurement uncertainty $U(k=2)$ (combining DMM/reference spec and Type A repeatability),
//! UUT specification (ppm), and TUR.

use crate::protocol::{
    AcFlatnessPointRecord, AcFlatnessSweepConfig, CalCheckHistoryRow, CalCheckSummary,
    LabEnvSummary, LinearityPointRecord, LinearitySweepConfig, RangePointResult, RunConfiguration,
    SupersededPostStage,
};
use crate::{SampleBurstStats, SpecGrade};
use chrono::Utc;
use printpdf::path::{PaintMode, WindingOrder};
use printpdf::*;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

const DEJAVU_SANS_MONO_TTF: &[u8] = include_bytes!("../assets/DejaVuSansMono.ttf");

fn load_embedded_mono_font(doc: &PdfDocumentReference) -> Result<IndirectFontRef, printpdf::Error> {
    doc.add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
}

/// Draws the approved vector Pandora mark ("Eye in the spark") on a `printpdf` layer at
/// `(x_mm, y_mm)` (bottom-left corner) with square side length `size_mm`.
pub fn draw_pandora_pdf_mark(layer: &PdfLayerReference, x_mm: f32, y_mm: f32, size_mm: f32) {
    let s = size_mm / 64.0;
    let pt = |vx: f32, vy: f32| -> (Point, bool) {
        (
            Point::new(Mm(x_mm + vx * s), Mm(y_mm + (64.0 - vy) * s)),
            false,
        )
    };
    let fill_poly = |rings: Vec<Vec<(Point, bool)>>, r: f32, g: f32, b: f32| {
        layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
        layer.add_polygon(Polygon {
            rings,
            mode: PaintMode::Fill,
            winding_order: WindingOrder::EvenOdd,
        });
    };

    // Flat gold eye (#E8AF2C) — outer diamond with inner eye aperture + pupil
    fill_poly(
        vec![
            vec![
                pt(32.0, 0.8),
                pt(39.1, 6.8),
                pt(49.5, 12.4),
                pt(39.1, 18.0),
                pt(32.0, 24.2),
                pt(24.9, 18.0),
                pt(14.5, 12.4),
                pt(24.9, 6.8),
            ],
            vec![
                pt(21.6, 12.4),
                pt(28.1, 8.9),
                pt(35.8, 8.9),
                pt(42.4, 12.4),
                pt(35.9, 15.9),
                pt(28.2, 15.9),
            ],
        ],
        0.910,
        0.686,
        0.173,
    );
    fill_poly(
        vec![vec![
            pt(32.0, 10.3),
            pt(34.5, 12.4),
            pt(32.0, 14.5),
            pt(29.5, 12.4),
        ]],
        0.910,
        0.686,
        0.173,
    );

    // Tonal box lids (#76D84A)
    fill_poly(
        vec![vec![
            pt(4.0, 20.0),
            pt(12.0, 15.7),
            pt(25.5, 23.0),
            pt(30.0, 30.0),
            pt(30.0, 34.0),
        ]],
        0.463,
        0.847,
        0.290,
    );
    fill_poly(
        vec![vec![
            pt(60.0, 20.0),
            pt(52.0, 15.7),
            pt(38.5, 23.0),
            pt(34.0, 30.0),
            pt(34.0, 34.0),
        ]],
        0.463,
        0.847,
        0.290,
    );

    // Left face (#43A637)
    fill_poly(
        vec![vec![
            pt(4.0, 25.0),
            pt(30.0, 39.0),
            pt(30.0, 62.0),
            pt(4.0, 48.0),
        ]],
        0.263,
        0.651,
        0.216,
    );

    // Right face (#247A3A) with even-odd window cutout
    fill_poly(
        vec![
            vec![
                pt(34.0, 39.0),
                pt(60.0, 25.0),
                pt(60.0, 39.0),
                pt(56.0, 46.0),
                pt(43.0, 53.0),
                pt(43.0, 57.0),
                pt(34.0, 62.0),
            ],
            vec![
                pt(43.0, 40.0),
                pt(43.0, 45.0),
                pt(52.0, 40.0),
                pt(52.0, 35.0),
            ],
        ],
        0.141,
        0.478,
        0.227,
    );
}

#[derive(Debug, Error)]
pub enum ReportError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("PDF generation error: {0}")]
    Pdf(String),
}

/// Which single metrological state a calibration certificate represents.
/// Pre-adjustment (`AsFound`) and post-adjustment (`AsReturned`) are always separate reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificateStage {
    AsFound,
    AsReturned,
}

impl CertificateStage {
    pub const fn banner_title(self) -> &'static str {
        self.banner_title_for(false)
    }

    pub const fn banner_title_for(self, is_datron: bool) -> &'static str {
        match (self, is_datron) {
            (Self::AsFound, false) => {
                "PANDORA - 57XX AS-FOUND CALIBRATION & VERIFICATION CERTIFICATE"
            }
            (Self::AsReturned, false) => {
                "PANDORA - 57XX AS-RETURNED CALIBRATION & VERIFICATION CERTIFICATE"
            }
            (Self::AsFound, true) => {
                "PANDORA - DATRON AS-FOUND CALIBRATION & VERIFICATION CERTIFICATE"
            }
            (Self::AsReturned, true) => {
                "PANDORA - DATRON AS-RETURNED CALIBRATION & VERIFICATION CERTIFICATE"
            }
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::AsFound => "AS-FOUND",
            Self::AsReturned => "AS-RETURNED",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct JsonBundle {
    /// Same version series as the dataset file (`record_upgrade::DATASET_SCHEMA_VERSION`).
    #[serde(default = "bundle_default_schema_version")]
    schema_version: u32,
    generated_at_utc: chrono::DateTime<chrono::Utc>,
    config: RunConfiguration,
    #[serde(default)]
    lab_env_summary: Option<LabEnvSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    resolved_plans: Vec<crate::resolved_plan::ResolvedTestPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bench_setup: Option<pandora_instruments::ial::BenchSetup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    footprint_inventory: Option<pandora_instruments::ial::FootprintInventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evaluation_profile: Option<crate::live_eval::EvaluationProfile>,
    total_points: usize,
    results: Vec<RangePointResult>,
}

fn bundle_default_schema_version() -> u32 {
    1
}

pub fn export_results_json(
    results: &[RangePointResult],
    config: &RunConfiguration,
    json_path: &Path,
) -> Result<(), ReportError> {
    export_results_json_with_plans(results, config, &[], json_path)
}

pub fn export_results_json_with_plans(
    results: &[RangePointResult],
    config: &RunConfiguration,
    resolved_plans: &[crate::resolved_plan::ResolvedTestPlan],
    json_path: &Path,
) -> Result<(), ReportError> {
    let actual_json_path = pandora_transport::resolve_app_path(json_path);
    if let Some(p) = actual_json_path.parent() {
        if !p.as_os_str().is_empty() && !p.exists() {
            std::fs::create_dir_all(p)?;
        }
    }
    let mut safe_config = config.clone();
    if !safe_config.artifact_3458a.security_code.is_empty() {
        safe_config.artifact_3458a.security_code = "<redacted>".to_string();
    }
    if !safe_config.cal_secure_5730a_passcode.is_empty() {
        safe_config.cal_secure_5730a_passcode = "<redacted>".to_string();
    }
    let lab_env_summary = safe_config
        .lab_env_summary
        .clone()
        .or_else(|| LabEnvSummary::from_results(results));
    safe_config.lab_env_summary = lab_env_summary.clone();
    let bench_setup = safe_config.bench_setup.clone();
    let footprint_inventory = safe_config.footprint_inventory.clone();
    let evaluation_profile = safe_config.evaluation_profile.clone();
    let bundle = JsonBundle {
        schema_version: crate::record_upgrade::DATASET_SCHEMA_VERSION,
        generated_at_utc: Utc::now(),
        config: safe_config,
        lab_env_summary,
        resolved_plans: resolved_plans.to_vec(),
        bench_setup,
        footprint_inventory,
        evaluation_profile,
        total_points: results.len(),
        results: results.to_vec(),
    };
    let file = File::create(&actual_json_path)?;
    let writer = BufWriter::new(file);
    serde_json::to_writer_pretty(writer, &bundle)?;
    Ok(())
}

fn esc_csv(s: &str) -> String {
    crate::csv_escape_text(s)
}

/// CSV line for an As-Returned result that a later run replaced on row `r`: the same columns as
/// the row itself with the As-Found columns left empty and `row_kind` set to `superseded`.
fn superseded_csv_row(
    r: &RangePointResult,
    stage: &SupersededPostStage,
    eval_profile_name: &str,
) -> String {
    let mut f: Vec<String> = vec![String::new(); 54];
    f[0] = (r.index + 1).to_string();
    f[1] = stage.completed_at.to_rfc3339();
    f[2] = format!("{:?}", r.phase);
    f[3] = esc_csv(r.human_function_name());
    f[4] = esc_csv(&r.clean_test_point(false));
    f[5] = esc_csv(&r.human_cal_range(false));
    f[6] = pandora_instruments::units::format_trimmed_value(r.nominal, 9);
    f[7] = esc_csv(pandora_instruments::units::display_unit_symbol(&r.unit));
    f[8] = r.freq_hz.to_string();
    f[15] = r.spec_ppm.to_string();
    f[18] = stage.tur.map(|v| format!("{v:.3}")).unwrap_or_default();
    let st = &stage.stats;
    f[22] = st.mean.to_string();
    f[23] = format!("{:.4}", st.mean_ppm);
    f[24] = r
        .measurement_uncert_ppm(st)
        .map(|v| format!("{v:.4}"))
        .unwrap_or_default();
    f[25] = format!("{:.4}", r.total_uncertainty_ppm(st));
    f[26] = format!("{:.2}", r.stage_pct_of_total_uncert(st));
    f[27] = format!("{:?}", r.stage_grade_by_total_uncert(st));
    let verdict = r.stage_verdict(st).short_label();
    f[29] = verdict.to_string();
    f[30] = verdict.to_string();
    f[31] = esc_csv(&r.spec_source);
    f[33] = st.effective_kept_count().to_string();
    f[34] = st.effective_discarded_count().to_string();
    f[41] = esc_csv("Replaced As-Returned result");
    f[43] = "superseded".to_string();
    f[44] = esc_csv(&r.effective_point_id());
    f[45] = esc_csv(stage.run_id.as_deref().unwrap_or(""));
    f[46] = stage.attempt.map(|a| a.to_string()).unwrap_or_default();
    if let Some(ref ctx) = r.capture_context {
        f[49] = esc_csv(
            ctx.source_footprint_id
                .as_ref()
                .map(|id| id.as_str())
                .unwrap_or(""),
        );
        f[50] = esc_csv(
            ctx.reference_footprint_id
                .as_ref()
                .map(|id| id.as_str())
                .unwrap_or(""),
        );
        f[51] = esc_csv(
            &ctx.interconnect_footprint_ids
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
                .join(";"),
        );
        f[52] = esc_csv(
            &ctx.auxiliary_footprint_ids
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
                .join(";"),
        );
    }
    f[53] = esc_csv(eval_profile_name);
    f.join(",")
}

pub fn export_results_csv(
    results: &[RangePointResult],
    csv_path: &Path,
) -> Result<(), ReportError> {
    export_results_csv_with_profile(results, None, csv_path)
}

pub fn export_results_csv_with_profile(
    results: &[RangePointResult],
    evaluation_profile: Option<&crate::live_eval::EvaluationProfile>,
    csv_path: &Path,
) -> Result<(), ReportError> {
    let actual_csv_path = pandora_transport::resolve_app_path(csv_path);
    if let Some(p) = actual_csv_path.parent() {
        if !p.as_os_str().is_empty() && !p.exists() {
            std::fs::create_dir_all(p)?;
        }
    }
    let eval_profile_name = evaluation_profile
        .map(|p| p.profile_name.trim())
        .unwrap_or("");
    let mut w = BufWriter::new(File::create(&actual_csv_path)?);
    writeln!(
        w,
        "index,completed_at_utc,phase,function,test_point,cal_range,uut_output,unit,freq_hz,measured_freq_hz,as_found_std_reading,as_found_deviation,as_found_rel_dev_ppm,as_found_median_ppm,as_found_dmm_uncert_ppm,uut_spec_ppm,as_found_total_uncert_ppm,ref_dmm_uncert_ppm,tur,as_found_pct_total_uncert,as_found_grade,applied_adjustment,as_returned_std_reading,as_returned_rel_dev_ppm,as_returned_dmm_uncert_ppm,as_returned_total_uncert_ppm,as_returned_pct_total_uncert,as_returned_grade,as_found_verdict,as_returned_verdict,verdict,spec_source,skipped_reason,kept_samples,discarded_samples,env_temp_c,env_rh_pct,env_pressure_hpa,env_temp_std_c,env_rh_std_pct,env_pressure_std_hpa,notes,annotation,row_kind,point_id,run_id,attempt,readback_at_utc,failed_attempts,source_footprint_id,reference_footprint_id,interconnect_footprint_ids,auxiliary_footprint_ids,evaluation_profile"
    )?;

    for r in results {
        let pre = &r.pre_stats;
        let is_skipped = r.is_skipped();
        let pre_verdict = r.stage_verdict(pre).short_label();
        let (
            uut_output_str,
            meas_freq_str,
            pre_mean_str,
            pre_dev_str,
            pre_rel_dev_str,
            pre_median_str,
            pre_u_meas,
            pre_tot_u_str,
            ref_uncert,
            tur,
            pre_pct_str,
            pre_grade_str,
            applied_adj,
        ) = if is_skipped {
            (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            )
        } else {
            let pre_u_meas = r
                .measurement_uncert_ppm(pre)
                .map(|v| format!("{v:.4}"))
                .unwrap_or_default();
            let pre_tot_u = r.total_uncertainty_ppm(pre);
            let pre_pct = r.stage_pct_of_total_uncert(pre);
            let pre_g = r.stage_grade_by_total_uncert(pre);
            let ref_uncert = r
                .ref_uncert_ppm
                .map(|v| format!("{v:.4}"))
                .unwrap_or_default();
            let tur = r
                .stage_tur(pre)
                .or(r.tur)
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default();
            let applied_adj = r
                .applied_adjustment
                .map(|v| v.to_string())
                .unwrap_or_default();
            let meas_freq_str = r
                .measured_freq_hz
                .map(|f| format!("{f:.4}"))
                .unwrap_or_default();
            (
                pandora_instruments::units::format_trimmed_value(r.nominal, 9),
                meas_freq_str,
                pre.mean.to_string(),
                esc_csv(&r.format_error_with_unit(pre, false)),
                format!("{:.4}", pre.mean_ppm),
                format!("{:.4}", pre.median_ppm),
                pre_u_meas,
                format!("{:.4}", pre_tot_u),
                ref_uncert,
                tur,
                format!("{:.2}", pre_pct),
                format!("{:?}", pre_g),
                applied_adj,
            )
        };

        let (
            post_mean,
            post_dev,
            post_u,
            post_tot_u,
            post_pct,
            post_grade,
            post_verdict,
            eff_verdict,
        ) = if is_skipped {
            (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                pre_verdict,
            )
        } else {
            match r.post_stats.as_ref() {
                Some(ps) => {
                    let pv = r.stage_verdict(ps).short_label();
                    (
                        ps.mean.to_string(),
                        format!("{:.4}", ps.mean_ppm),
                        r.measurement_uncert_ppm(ps)
                            .map(|v| format!("{v:.4}"))
                            .unwrap_or_default(),
                        format!("{:.4}", r.total_uncertainty_ppm(ps)),
                        format!("{:.2}", r.stage_pct_of_total_uncert(ps)),
                        format!("{:?}", r.stage_grade_by_total_uncert(ps)),
                        pv.to_string(),
                        pv,
                    )
                }
                None => (
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    pre_verdict,
                ),
            }
        };

        let line = format!(
            "{},{},{:?},{},{},{},{},{},{},{},{},{},{},{},{},{:.4},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            r.index + 1,
            r.completed_at.to_rfc3339(),
            r.phase,
            esc_csv(r.human_function_name()),
            esc_csv(&r.clean_test_point(false)),
            esc_csv(&r.human_cal_range(false)),
            uut_output_str,
            esc_csv(pandora_instruments::units::display_unit_symbol(&r.unit)),
            r.freq_hz,
            meas_freq_str,
            pre_mean_str,
            pre_dev_str,
            pre_rel_dev_str,
            pre_median_str,
            pre_u_meas,
            r.spec_ppm,
            pre_tot_u_str,
            ref_uncert,
            tur,
            pre_pct_str,
            pre_grade_str,
            applied_adj,
            post_mean,
            post_dev,
            post_u,
            post_tot_u,
            post_pct,
            post_grade,
            pre_verdict,
            post_verdict,
            eff_verdict,
            esc_csv(&r.spec_source),
            esc_csv(r.skip_reason_text().unwrap_or_default()),
            pre.effective_kept_count(),
            pre.effective_discarded_count(),
            r.env_temp_c.map(|v| format!("{v:.3}")).unwrap_or_default(),
            r.env_rh_pct.map(|v| format!("{v:.2}")).unwrap_or_default(),
            r.env_pressure_hpa
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default(),
            r.env_temp_std_c
                .map(|v| format!("{v:.4}"))
                .unwrap_or_default(),
            r.env_rh_std_pct
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default(),
            r.env_pressure_std_hpa
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default(),
            esc_csv(&r.notes),
            esc_csv(r.annotation.as_deref().unwrap_or("")),
        );
        let failed = r
            .failed_attempts
            .iter()
            .map(|f| {
                format!(
                    "try {} at {}: {}",
                    f.attempt,
                    f.failed_at.to_rfc3339(),
                    f.reason
                )
            })
            .collect::<Vec<_>>()
            .join(" | ");
        let (src_fp_csv, ref_fp_csv, ic_fp_csv, aux_fp_csv) = match r.capture_context.as_ref() {
            Some(ctx) => (
                ctx.source_footprint_id
                    .as_ref()
                    .map(|id| id.as_str().to_string())
                    .unwrap_or_default(),
                ctx.reference_footprint_id
                    .as_ref()
                    .map(|id| id.as_str().to_string())
                    .unwrap_or_default(),
                ctx.interconnect_footprint_ids
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>()
                    .join(";"),
                ctx.auxiliary_footprint_ids
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>()
                    .join(";"),
            ),
            None => (String::new(), String::new(), String::new(), String::new()),
        };
        writeln!(
            w,
            "{line},result,{},{},{},{},{},{},{},{},{},{}",
            esc_csv(&r.effective_point_id()),
            esc_csv(r.run_id.as_deref().unwrap_or("")),
            r.attempt.map(|a| a.to_string()).unwrap_or_default(),
            r.readback_at.map(|t| t.to_rfc3339()).unwrap_or_default(),
            esc_csv(&failed),
            esc_csv(&src_fp_csv),
            esc_csv(&ref_fp_csv),
            esc_csv(&ic_fp_csv),
            esc_csv(&aux_fp_csv),
            esc_csv(eval_profile_name),
        )?;
        for stage in &r.superseded_post {
            writeln!(w, "{}", superseded_csv_row(r, stage, eval_profile_name))?;
        }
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

const REGULAR: &[u8] = include_bytes!("../assets/DejaVuSans.ttf");
const BOLD: &[u8] = include_bytes!("../assets/DejaVuSans-Bold.ttf");

fn mono_face() -> &'static owned_ttf_parser::Face<'static> {
    static FACE: std::sync::OnceLock<owned_ttf_parser::Face<'static>> = std::sync::OnceLock::new();
    FACE.get_or_init(|| {
        owned_ttf_parser::Face::parse(DEJAVU_SANS_MONO_TTF, 0).expect("bundled mono font")
    })
}

fn bold_face() -> &'static owned_ttf_parser::Face<'static> {
    static FACE: std::sync::OnceLock<owned_ttf_parser::Face<'static>> = std::sync::OnceLock::new();
    FACE.get_or_init(|| owned_ttf_parser::Face::parse(BOLD, 0).expect("bundled bold font"))
}

fn face_advance_mm_per_pt(face: &owned_ttf_parser::Face<'_>, text: &str) -> f32 {
    text.chars()
        .filter_map(|ch| face.glyph_index(ch).and_then(|g| face.glyph_hor_advance(g)))
        .map(f32::from)
        .sum::<f32>()
        / f32::from(face.units_per_em())
        * 25.4
        / 72.
}

// printpdf silently skips unmapped glyphs. Keep unsupported input recoverable.
fn pdf_text(text: &str) -> String {
    static COVERAGE: std::sync::OnceLock<Vec<bool>> = std::sync::OnceLock::new();
    let covered = COVERAGE.get_or_init(|| {
        let regular = owned_ttf_parser::Face::parse(REGULAR, 0).unwrap();
        let bold = bold_face();
        (0..=0xffff)
            .map(|i| {
                char::from_u32(i).is_some_and(|ch| {
                    [&regular, bold, mono_face()]
                        .iter()
                        .all(|face| face.glyph_index(ch).is_some())
                })
            })
            .collect()
    });
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let c = match c {
            'Ω' => 'Ω',
            'μ' => 'µ',
            _ => c,
        };
        if covered.get(c as usize) == Some(&true) {
            out.push(c)
        } else {
            out.extend(c.escape_unicode())
        }
    }
    out
}

/// Column widths are relative weights. Position every run independently with a clean
/// inter-column gutter so one wide value cannot push adjacent columns or the tolerance gauge.
#[allow(clippy::too_many_arguments)]
fn table_line_aligned(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    y: f32,
    pt: f32,
    width: f32,
    weights: &[u16],
    left_align: &[bool],
    cells: &[&str],
) {
    assert_eq!(weights.len(), cells.len());
    let face = mono_face();
    let scale = width / f32::from(weights.iter().sum::<u16>());
    let gutter_mm = 2.2_f32;
    let mut x = 11.5;
    for (col, (&weight, cell)) in weights.iter().zip(cells).enumerate() {
        let span = f32::from(weight) * scale;
        let usable = (span - gutter_mm).max(0.8);
        let text = pdf_text(cell);
        let advance = face_advance_mm_per_pt(face, &text);
        let size = pt.min(usable / advance.max(0.001));
        let is_left = left_align.get(col).copied().unwrap_or(col < 2);
        let offset = if is_left {
            0.
        } else {
            (usable - advance * size).max(0.)
        };
        if !text.is_empty() {
            layer.use_text(text, size, Mm(x + offset), Mm(y), font);
        }
        x += span;
    }
}

fn table_line(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    y: f32,
    pt: f32,
    width: f32,
    weights: &[u16],
    cells: &[&str],
) {
    table_line_aligned(layer, font, y, pt, width, weights, &[], cells);
}

fn draw_pdf_text_within(
    layer: &PdfLayerReference,
    text: &str,
    size_pt: f32,
    x_mm: f32,
    y_mm: f32,
    max_right_mm: f32,
    font: &IndirectFontRef,
) {
    let mut norm = text.replace('\u{03BC}', "µ");
    if norm == "OHM" || norm == "Ohm" {
        norm = "Ω".to_string();
    } else {
        norm = norm
            .replace(" MOhm", " MΩ")
            .replace(" kOhm", " kΩ")
            .replace(" uOhm", " µΩ")
            .replace(" Ohm", " Ω")
            .replace(" MOHM", " MΩ")
            .replace(" KOHM", " kΩ")
            .replace(" UOHM", " µΩ")
            .replace(" OHM", " Ω");
    }

    let text = pdf_text(&norm);
    // Measure conservative upper-bound width across Bold & Mono faces so bold headings and
    // monospaced axis labels stay strictly inside `max_right_mm`.
    let width = face_advance_mm_per_pt(bold_face(), &text)
        .max(face_advance_mm_per_pt(mono_face(), &text) * 0.92);
    let size = size_pt.min((max_right_mm - x_mm).max(1.) / width.max(0.001));
    layer.use_text(text, size, Mm(x_mm), Mm(y_mm), font);
}

fn draw_pdf_text(
    layer: &PdfLayerReference,
    text: &str,
    size_pt: f32,
    x_mm: f32,
    y_mm: f32,
    font: &IndirectFontRef,
) {
    draw_pdf_text_within(layer, text, size_pt, x_mm, y_mm, 285.5, font);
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

#[allow(clippy::too_many_arguments)]
fn draw_dashed_vline(
    layer: &PdfLayerReference,
    x: f32,
    y0: f32,
    y1: f32,
    dash_mm: f32,
    gap_mm: f32,
    color: Color,
    thickness_pt: f32,
) {
    let mut y = y0;
    while y < y1 {
        let end = (y + dash_mm).min(y1);
        draw_line_seg(layer, x, y, x, end, color.clone(), thickness_pt);
        y += dash_mm + gap_mm;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_dashed_line_seg(
    layer: &PdfLayerReference,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    dash_mm: f32,
    gap_mm: f32,
    color: Color,
    thickness_pt: f32,
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    if !len.is_finite() || len < 1e-4 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let mut d = 0.0_f32;
    while d < len {
        let end = (d + dash_mm).min(len);
        draw_line_seg(
            layer,
            x0 + ux * d,
            y0 + uy * d,
            x0 + ux * end,
            y0 + uy * end,
            color.clone(),
            thickness_pt,
        );
        d += dash_mm + gap_mm;
    }
}

/// 20-interval (21-stop) diverging color ramp for 2D AC flatness deviation surfaces (`u` in `0.0..=1.0`).
/// Anchored at `u = 0.0` = `#0000FF` (pure blue, `-M`), `u = 0.5` = `#00DD00` (green, `0 ppm`),
/// and `u = 1.0` = `#FF0000` (pure red, `+M`).
pub fn flatness_diverging_rgb_f32(u: f32) -> (f32, f32, f32) {
    let t = u.clamp(0.0, 1.0);
    const STOPS: [(f32, f32, f32); 21] = [
        (0.000, 0.000, 1.000), // 0:  #0000FF (-M)
        (0.000, 0.140, 0.990), // 1:  deep royal blue
        (0.000, 0.280, 0.970), // 2:  cobalt blue
        (0.000, 0.430, 0.950), // 3:  vivid azure
        (0.000, 0.580, 0.920), // 4:  bright sky blue
        (0.000, 0.720, 0.890), // 5:  cerulean cyan
        (0.000, 0.830, 0.820), // 6:  bright cyan
        (0.000, 0.860, 0.660), // 7:  turquoise
        (0.000, 0.865, 0.450), // 8:  aquamarine green
        (0.000, 0.867, 0.220), // 9:  emerald green
        (0.000, 0.867, 0.000), // 10: #00DD00 (0 ppm anchor)
        (0.260, 0.890, 0.000), // 11: vivid lime
        (0.520, 0.910, 0.000), // 12: chartreuse
        (0.780, 0.920, 0.000), // 13: yellow-green
        (0.960, 0.910, 0.000), // 14: vivid yellow
        (0.990, 0.780, 0.000), // 15: gold
        (1.000, 0.630, 0.000), // 16: amber orange
        (1.000, 0.480, 0.000), // 17: vivid orange
        (1.000, 0.330, 0.000), // 18: vermilion
        (1.000, 0.170, 0.000), // 19: scarlet
        (1.000, 0.000, 0.000), // 20: #FF0000 (+M)
    ];
    let scaled = t * ((STOPS.len() - 1) as f32);
    let idx = (scaled.floor() as usize).min(STOPS.len() - 2);
    let frac = scaled - (idx as f32);
    let (r0, g0, b0) = STOPS[idx];
    let (r1, g1, b1) = STOPS[idx + 1];
    (
        r0 + (r1 - r0) * frac,
        g0 + (g1 - g0) * frac,
        b0 + (b1 - b0) * frac,
    )
}

/// 8-bit RGB version of [`flatness_diverging_rgb_f32`] for GUI plotting.
pub fn flatness_diverging_rgb_u8(u: f32) -> [u8; 3] {
    let (r, g, b) = flatness_diverging_rgb_f32(u);
    [
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

/// Computes the symmetric bound `M = max(|error_ppm|)` across finite AC flatness records
/// so `0 ppm` always sits at the exact midpoint (`u = 0.5`) of the diverging color scale `[-M, +M]`.
pub fn flatness_symmetric_bound_ppm(records: &[AcFlatnessPointRecord]) -> f64 {
    let mut m = 0.0_f64;
    for r in records {
        if r.error_ppm.is_finite() {
            m = m.max(r.error_ppm.abs());
        }
    }
    if !m.is_finite() || m < 1e-6 {
        10.0
    } else {
        m
    }
}

/// Knee scale (in ppm) for [`crate::protocol::AcFlatnessColorScale::NonLinear`] (`asinh` compression)
/// giving high visual contrast for deviations `< 50 ppm` while still resolving large outliers.
const FLATNESS_NONLINEAR_KNEE_PPM: f64 = 50.0;

/// Maps a signed deviation `val_ppm` within symmetric bounds `[-sym_max_ppm, +sym_max_ppm]`
/// onto `[0.0, 1.0]` with `0.0 ppm -> 0.5`.
pub fn flatness_ppm_to_ramp_u(
    val_ppm: f64,
    sym_max_ppm: f64,
    scale: crate::protocol::AcFlatnessColorScale,
) -> f32 {
    let m = sym_max_ppm.abs().max(1e-6);
    if !val_ppm.is_finite() {
        return 0.5;
    }
    let s = match scale {
        crate::protocol::AcFlatnessColorScale::Linear => (val_ppm / m).clamp(-1.0, 1.0),
        crate::protocol::AcFlatnessColorScale::NonLinear => {
            let denom = (m / FLATNESS_NONLINEAR_KNEE_PPM).asinh().max(1e-9);
            ((val_ppm / FLATNESS_NONLINEAR_KNEE_PPM).asinh() / denom).clamp(-1.0, 1.0)
        }
    };
    (0.5 + 0.5 * s).clamp(0.0, 1.0) as f32
}

/// Inverse of [`flatness_ppm_to_ramp_u`]: maps a normalized ramp position `u` in `0.0..=1.0`
/// back to the corresponding signed ppm value (used for the 21 colorbar legend ticks).
pub fn flatness_ramp_u_to_ppm(
    u: f64,
    sym_max_ppm: f64,
    scale: crate::protocol::AcFlatnessColorScale,
) -> f64 {
    let m = sym_max_ppm.abs().max(1e-6);
    let s = (2.0 * u.clamp(0.0, 1.0) - 1.0).clamp(-1.0, 1.0);
    match scale {
        crate::protocol::AcFlatnessColorScale::Linear => s * m,
        crate::protocol::AcFlatnessColorScale::NonLinear => {
            let denom = (m / FLATNESS_NONLINEAR_KNEE_PPM).asinh();
            FLATNESS_NONLINEAR_KNEE_PPM * (s * denom).sinh()
        }
    }
}

fn high_contrast_flatness_color(u: f32) -> Color {
    let (r, g, b) = flatness_diverging_rgb_f32(u);
    rgb(r, g, b)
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

#[allow(clippy::too_many_arguments)]
fn draw_row_tolerance_gauge(
    layer: &PdfLayerReference,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    mean_ppm: f64,
    dmm_unc_ppm: Option<f64>,
    spec_ppm: f64,
    grade: SpecGrade,
    verdict: crate::ConformanceVerdict,
) {
    draw_filled_rect(layer, x0, y0, w, h, rgb(0.93, 0.95, 0.98));
    let gx0 = x0 + 1.4;
    let gx1 = x0 + w - 1.4;
    let gw = (gx1 - gx0).max(2.0);
    let cx = gx0 + gw * 0.5;
    let cy = y0 + h * 0.5;

    // +/-60% Pass band and +/-30% Good inner band
    draw_filled_rect(
        layer,
        cx - gw * 0.30,
        y0 + 0.3,
        gw * 0.60,
        h - 0.6,
        rgb(0.88, 0.94, 0.99),
    );
    draw_filled_rect(
        layer,
        cx - gw * 0.15,
        y0 + 0.3,
        gw * 0.30,
        h - 0.6,
        rgb(0.84, 0.96, 0.88),
    );
    draw_stroked_rect(layer, x0, y0, w, h, rgb(0.70, 0.74, 0.80), 0.35);

    // -Spec, 0, +Spec reference ticks
    draw_line_seg(layer, gx0, y0, gx0, y0 + h, rgb(0.82, 0.22, 0.22), 0.55);
    draw_line_seg(layer, gx1, y0, gx1, y0 + h, rgb(0.82, 0.22, 0.22), 0.55);
    draw_line_seg(
        layer,
        cx,
        y0 + 0.2,
        cx,
        y0 + h - 0.2,
        rgb(0.35, 0.40, 0.48),
        0.45,
    );

    if verdict == crate::ConformanceVerdict::NotTested || spec_ppm.abs() <= 1e-12 {
        return;
    }

    let spec = spec_ppm.abs();
    let map_f = |frac: f64| -> f32 {
        let c = frac.clamp(-1.08, 1.08) as f32;
        cx + c * (gw * 0.5)
    };
    let frac_val = mean_ppm / spec;
    if let Some(u) = dmm_unc_ppm.filter(|u| u.is_finite() && *u > 0.0) {
        let uf = u / spec;
        let wx0 = map_f(frac_val - uf);
        let wx1 = map_f(frac_val + uf);
        draw_line_seg(layer, wx0, cy, wx1, cy, rgb(0.18, 0.24, 0.34), 0.65);
        draw_line_seg(
            layer,
            wx0,
            cy - 0.85,
            wx0,
            cy + 0.85,
            rgb(0.18, 0.24, 0.34),
            0.55,
        );
        draw_line_seg(
            layer,
            wx1,
            cy - 0.85,
            wx1,
            cy + 0.85,
            rgb(0.18, 0.24, 0.34),
            0.55,
        );
    }
    draw_diamond(layer, map_f(frac_val), cy, 1.25, grade_color(grade));
}

/// Generates `As-Found` PDF at `primary_output_path`, and when any point in `results` includes
/// post-adjustment measurements (`post_stats.is_some()`), also generates a separate `As-Returned`
/// PDF alongside it. Returns all written PDF paths.
pub fn generate_pdf_reports_for_session(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    primary_output_path: &Path,
) -> Result<Vec<PathBuf>, ReportError> {
    let actual_primary_output_path =
        full_pdf_path_for(&pandora_transport::resolve_app_path(primary_output_path));
    generate_stage_pdf_report(
        results,
        config,
        calibrator_id,
        meter_id,
        CertificateStage::AsFound,
        &actual_primary_output_path,
    )?;
    let mut written = vec![actual_primary_output_path.clone()];

    if results.iter().any(|r| r.post_stats.is_some()) {
        let raw_stem = actual_primary_output_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("pandora_certificate");
        let base_stem = raw_stem
            .strip_suffix("_full")
            .or_else(|| raw_stem.strip_suffix("_summary"))
            .unwrap_or(raw_stem);
        let as_ret_name = if base_stem.contains("as_found") {
            format!("{}_full.pdf", base_stem.replace("as_found", "as_returned"))
        } else {
            format!("{base_stem}_as_returned_full.pdf")
        };
        let as_ret_path = actual_primary_output_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(as_ret_name);
        generate_stage_pdf_report(
            results,
            config,
            calibrator_id,
            meter_id,
            CertificateStage::AsReturned,
            &as_ret_path,
        )?;
        written.push(as_ret_path);
    }

    Ok(written)
}

pub fn generate_pdf_report(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    output_path: &Path,
) -> Result<(), ReportError> {
    let actual_output_path = pandora_transport::resolve_app_path(output_path);
    generate_stage_pdf_report(
        results,
        config,
        calibrator_id,
        meter_id,
        CertificateStage::AsFound,
        &actual_output_path,
    )
}

fn stage_row_view(
    r: &RangePointResult,
    stage: CertificateStage,
) -> Option<(&SampleBurstStats, SpecGrade, f64, crate::ConformanceVerdict)> {
    match stage {
        CertificateStage::AsFound => {
            let st = &r.pre_stats;
            Some((
                st,
                r.stage_grade_by_total_uncert(st),
                r.stage_pct_of_uut_spec(st),
                r.stage_verdict(st),
            ))
        }
        CertificateStage::AsReturned => {
            let ps = r.post_stats.as_ref()?;
            Some((
                ps,
                r.stage_grade_by_total_uncert(ps),
                r.stage_pct_of_uut_spec(ps),
                r.stage_verdict(ps),
            ))
        }
    }
}

fn base_pdf_stem_and_ext(path: &Path) -> (&str, &str) {
    let raw_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("certificate");
    let base_stem = raw_stem
        .strip_suffix("_full")
        .or_else(|| raw_stem.strip_suffix("_summary"))
        .unwrap_or(raw_stem);
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("pdf");
    (base_stem, ext)
}

/// Derives the paired Summary PDF path (`<base>_summary.pdf`) in the same directory as `base_path`.
pub fn summary_pdf_path_for(base_path: &Path) -> PathBuf {
    let (base_stem, ext) = base_pdf_stem_and_ext(base_path);
    base_path.with_file_name(format!("{base_stem}_summary.{ext}"))
}

/// Derives the paired Full PDF path (`<base>_full.pdf`) in the same directory as `base_path`.
pub fn full_pdf_path_for(base_path: &Path) -> PathBuf {
    let (base_stem, ext) = base_pdf_stem_and_ext(base_path);
    base_path.with_file_name(format!("{base_stem}_full.{ext}"))
}

/// Generates both the Full PDF (`<base>_full.pdf`, including per-point sample/uncertainty pages)
/// and the Simplified Summary PDF (`<base>_summary.pdf`, certificate table + performance overview)
/// in the same output directory.
pub fn generate_dual_stage_pdf_reports(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    stage: CertificateStage,
    base_output_path: &Path,
) -> Result<(PathBuf, PathBuf), ReportError> {
    let summary_path = summary_pdf_path_for(base_output_path);
    let full_path = full_pdf_path_for(base_output_path);
    generate_stage_pdf_report_inner(
        results,
        config,
        calibrator_id,
        meter_id,
        stage,
        &summary_path,
        false,
    )?;
    generate_stage_pdf_report_inner(
        results,
        config,
        calibrator_id,
        meter_id,
        stage,
        &full_path,
        true,
    )?;
    Ok((summary_path, full_path))
}

pub fn generate_stage_pdf_report_summary(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    stage: CertificateStage,
    output_path: &Path,
) -> Result<(), ReportError> {
    generate_stage_pdf_report_inner(
        results,
        config,
        calibrator_id,
        meter_id,
        stage,
        output_path,
        false,
    )
}

pub fn generate_stage_pdf_report(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    stage: CertificateStage,
    output_path: &Path,
) -> Result<(), ReportError> {
    generate_stage_pdf_report_inner(
        results,
        config,
        calibrator_id,
        meter_id,
        stage,
        output_path,
        true,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StageSummaryCounts {
    tested: usize,
    skipped: usize,
    planned: usize,
    cnt_good: usize,
    cnt_pass: usize,
    cnt_weak: usize,
    cnt_fail: usize,
    cnt_bad: usize,
    v_pass: usize,
    v_fail: usize,
    v_skip: usize,
    v_indet: usize,
}

fn compute_stage_summary_counts(
    results: &[RangePointResult],
    stage: CertificateStage,
    stage_rows: &[(
        &RangePointResult,
        &SampleBurstStats,
        SpecGrade,
        f64,
        crate::ConformanceVerdict,
    )],
) -> StageSummaryCounts {
    let mut cnt_good = 0usize;
    let mut cnt_pass = 0usize;
    let mut cnt_weak = 0usize;
    let mut cnt_fail = 0usize;
    let mut cnt_bad = 0usize;
    let mut v_pass = 0usize;
    let mut v_fail = 0usize;
    let mut v_skip = 0usize;
    let mut v_indet = 0usize;

    for &(r, _stats, g, _, v) in stage_rows {
        let is_skipped = r.is_skipped() || v == crate::ConformanceVerdict::NotTested;
        if !is_skipped {
            match g {
                SpecGrade::Good => cnt_good += 1,
                SpecGrade::Pass => cnt_pass += 1,
                SpecGrade::Weak => cnt_weak += 1,
                SpecGrade::Fail => cnt_fail += 1,
                SpecGrade::Bad => cnt_bad += 1,
            }
        }
        match v {
            crate::ConformanceVerdict::Pass => v_pass += 1,
            crate::ConformanceVerdict::Fail | crate::ConformanceVerdict::ConditionalFail => {
                v_fail += 1
            }
            crate::ConformanceVerdict::NotTested => v_skip += 1,
            crate::ConformanceVerdict::ConditionalPass
            | crate::ConformanceVerdict::IndeterminateLowTur => v_indet += 1,
        }
    }

    let planned = if stage == CertificateStage::AsFound {
        results.len()
    } else {
        stage_rows.len()
    };
    if stage_rows.len() < planned {
        v_skip += planned - stage_rows.len();
    }
    let tested = stage_rows
        .iter()
        .filter(|&&(r, _, _, _, v)| !r.is_skipped() && v != crate::ConformanceVerdict::NotTested)
        .count();
    let skipped = planned.saturating_sub(tested);

    StageSummaryCounts {
        tested,
        skipped,
        planned,
        cnt_good,
        cnt_pass,
        cnt_weak,
        cnt_fail,
        cnt_bad,
        v_pass,
        v_fail,
        v_skip,
        v_indet,
    }
}

fn format_stage_summary_line(c: StageSummaryCounts) -> String {
    if c.skipped > 0 {
        format!(
            "Tested {} of {} planned points | Points: {}   Skipped: {}   Good (<=30%): {}   Pass (<=60%): {}   Weak (<=100%): {}   Fail (>100%): {}   Bad (>300%): {}   |   Total Uncert = RSS(UUT Spec, DMM Unc)",
            c.tested, c.planned, c.tested, c.skipped, c.cnt_good, c.cnt_pass, c.cnt_weak, c.cnt_fail, c.cnt_bad
        )
    } else {
        format!(
            "Tested {} of {} planned points | Points: {}   Good (<=30%): {}   Pass (<=60%): {}   Weak (<=100%): {}   Fail (>100%): {}   Bad (>300%): {}   |   Total Uncert = RSS(UUT Spec, DMM Unc)",
            c.tested, c.planned, c.tested, c.cnt_good, c.cnt_pass, c.cnt_weak, c.cnt_fail, c.cnt_bad
        )
    }
}

fn format_footprint_spec_summary(
    fp: &pandora_instruments::ial::InstrumentFootprint,
    eval_profile: Option<&crate::live_eval::EvaluationProfile>,
) -> String {
    use crate::live_eval::FootprintSpecSelection;
    use pandora_instruments::ial::InstrumentFamily;

    if fp.family == InstrumentFamily::Interconnect {
        if let Some(ref ic) = fp.interconnect {
            let mut parts = Vec::new();
            if !ic.wire_type.trim().is_empty() {
                parts.push(ic.wire_type.trim().to_string());
            }
            if let Some(len) = ic.length_m {
                parts.push(format!("{len:.2} m"));
            }
            if let Some(emf) = ic.thermal_emf_uv {
                parts.push(format!("EMF {emf:.2} uV"));
            }
            if !parts.is_empty() {
                return format!("Interconnect ({})", parts.join(", "));
            }
        }
        return "Passive Interconnect".to_string();
    }

    if let Some(prof) = eval_profile {
        if let Some(fsp) = prof.footprint_profiles.get(&fp.footprint_id) {
            return match fsp.selection {
                FootprintSpecSelection::PublishedInterval(iv) => {
                    let mut s = format!("Published {}", iv.as_str());
                    if fp.driver_id == "hp_3458a" {
                        if let Some(tier) = fsp.meter_3458a_tier {
                            s.push_str(&format!(" ({})", tier.cert_label()));
                        }
                    } else if matches!(
                        fp.driver_id.as_str(),
                        "fluke_5700a" | "fluke_5700aep" | "fluke_5720a" | "fluke_5730a"
                    ) {
                        s.push_str(&format!(" ({})", fsp.spec_confidence.label()));
                    }
                    s
                }
                FootprintSpecSelection::AsCalibratedReport => {
                    if let Some(rep) = prof.cal_reports.get(&fp.footprint_id) {
                        let cert = if rep.cert_id.trim().is_empty() {
                            "Cert Attached"
                        } else {
                            rep.cert_id.trim()
                        };
                        format!("As-Calibrated ({cert}, {} pts)", rep.points.len())
                    } else {
                        "As-Calibrated Report".to_string()
                    }
                }
                FootprintSpecSelection::CustomFixedPpm(ppm) => format!("Custom ±{ppm:.3} ppm"),
            };
        }
    }
    "Default Spec".to_string()
}

fn dynamic_banner_title(stage: CertificateStage, config: &RunConfiguration) -> String {
    if let (Some(setup), Some(inv)) = (&config.bench_setup, &config.footprint_inventory) {
        let dut = setup
            .active_instances()
            .into_iter()
            .find(|i| i.instrument_type == pandora_instruments::ial::InstrumentType::Dut)
            .and_then(|i| inv.get(&i.footprint_id));
        if let Some(fp) = dut {
            let model_raw = if fp.manufacturer.trim().is_empty() {
                fp.model.trim().to_string()
            } else {
                format!("{} {}", fp.manufacturer.trim(), fp.model.trim())
            };
            let subject = model_raw.trim().to_ascii_uppercase();
            if !subject.is_empty() {
                return format!(
                    "PANDORA - {subject} {} CALIBRATION & VERIFICATION CERTIFICATE",
                    stage.short_label()
                );
            }
        }
        return format!(
            "PANDORA - {} CALIBRATION & VERIFICATION CERTIFICATE",
            stage.short_label()
        );
    }
    stage
        .banner_title_for(config.calibrator_family.is_datron())
        .to_string()
}

fn dynamic_meta_line1(
    config: &RunConfiguration,
    cal_id_tagged: &str,
    meter_id_tagged: &str,
    ref_tier_lbl: &str,
) -> String {
    use pandora_instruments::ial::{InstrumentFamily, InstrumentType};

    if let (Some(setup), Some(inv)) = (&config.bench_setup, &config.footprint_inventory) {
        let active = setup.active_instances();
        if !active.is_empty() {
            let eval_prof = config.evaluation_profile.as_ref();
            let mut dut_part: Option<String> = None;
            let mut ref_part: Option<String> = None;
            let mut extra_count = 0usize;

            for inst in &active {
                let Some(fp) = inv.get(&inst.footprint_id) else {
                    continue;
                };
                if fp.family == InstrumentFamily::Interconnect {
                    extra_count += 1;
                    continue;
                }
                let tag = if fp.display_tag.trim().is_empty() {
                    fp.footprint_id.as_str()
                } else {
                    fp.display_tag.trim()
                };
                let model = if fp.manufacturer.trim().is_empty() {
                    fp.model.trim().to_string()
                } else {
                    format!("{} {}", fp.manufacturer.trim(), fp.model.trim())
                };
                let spec_lbl = format_footprint_spec_summary(fp, eval_prof);
                match inst.instrument_type {
                    InstrumentType::Dut if dut_part.is_none() => {
                        dut_part = Some(format!("DUT: {tag} — {model} ({spec_lbl})"));
                    }
                    InstrumentType::MeasurementReference if ref_part.is_none() => {
                        ref_part = Some(format!("Ref: {tag} — {model} ({spec_lbl})"));
                    }
                    _ => extra_count += 1,
                }
            }

            let mut parts = Vec::new();
            if let Some(d) = dut_part {
                parts.push(d);
            }
            if let Some(r) = ref_part {
                parts.push(r);
            }
            if extra_count > 0 {
                parts.push(format!("+{extra_count} Active Bench Footprint(s)"));
            }
            if !parts.is_empty() {
                return parts.join("  |  ");
            }
        }
    }

    format!(
        "UUT Calibrator: {cal_id_tagged} (Spec: {})  |  Reference Standard: {meter_id_tagged} ({ref_tier_lbl}, Spec: {})",
        config.cal_spec_interval.as_str(),
        config.ref_spec_interval.as_str()
    )
}

fn generate_stage_pdf_report_inner(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    stage: CertificateStage,
    output_path: &Path,
    include_per_point_pages: bool,
) -> Result<(), ReportError> {
    if let Some(p) = output_path.parent() {
        if !p.as_os_str().is_empty() && !p.exists() {
            std::fs::create_dir_all(p)?;
        }
    }

    let stage_rows: Vec<(
        &RangePointResult,
        &SampleBurstStats,
        SpecGrade,
        f64,
        crate::ConformanceVerdict,
    )> = results
        .iter()
        .filter_map(|r| stage_row_view(r, stage).map(|(st, g, pct, v)| (r, st, g, pct, v)))
        .collect();

    let active_footprints: Vec<(
        &pandora_instruments::ial::InstrumentInstance,
        &pandora_instruments::ial::InstrumentFootprint,
    )> = match (&config.bench_setup, &config.footprint_inventory) {
        (Some(setup), Some(inv)) => setup
            .active_instances()
            .into_iter()
            .filter_map(|inst| inv.get(&inst.footprint_id).map(|fp| (inst, fp)))
            .collect(),
        _ => Vec::new(),
    };

    let generated_ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let rows_per_table_page = 22usize;
    let table_pages = if stage_rows.is_empty() {
        1
    } else {
        stage_rows.len().div_ceil(rows_per_table_page)
    };
    let chart_pages = if stage_rows.is_empty() { 0 } else { 1 };
    let detail_pages = if !include_per_point_pages || stage_rows.is_empty() {
        0
    } else {
        stage_rows.len().div_ceil(4)
    };
    let rows_per_footprint_page = 18usize;
    let footprint_pages = if active_footprints.is_empty() {
        0
    } else {
        active_footprints.len().div_ceil(rows_per_footprint_page)
    };
    let total_pages = table_pages + chart_pages + detail_pages + footprint_pages;

    let banner_title_owned = dynamic_banner_title(stage, config);
    let banner_title = banner_title_owned.as_str();
    let (doc, page1, layer1) = PdfDocument::new(banner_title, Mm(297.0), Mm(210.0), "Layer 1");
    let font = doc
        .add_external_font(std::io::Cursor::new(REGULAR))
        .map_err(|e| ReportError::Pdf(e.to_string()))?;
    let font_bold = doc
        .add_external_font(std::io::Cursor::new(BOLD))
        .map_err(|e| ReportError::Pdf(e.to_string()))?;
    let font_mono = load_embedded_mono_font(&doc).map_err(|e| ReportError::Pdf(e.to_string()))?;

    let summary_counts = compute_stage_summary_counts(results, stage, &stage_rows);
    let overall_text = if summary_counts.v_fail > 0 {
        "OVERALL: FAIL"
    } else if summary_counts.v_skip > 0 {
        "OVERALL: INCOMPLETE"
    } else if summary_counts.v_indet > 0 {
        "OVERALL: INDETERMINATE"
    } else if summary_counts.v_pass == summary_counts.planned && summary_counts.planned > 0 {
        "OVERALL: PASS"
    } else {
        "OVERALL: INDETERMINATE"
    };

    let ref_tier_lbl = match config.custom_ref_uncert_ppm {
        Some(u) => format!("Custom Ref ±{u:.2} ppm"),
        None if !config.meter_3458a_enabled && config.meter_5790a_endpoint.is_some() => {
            format!(
                "{} Transfer Standard",
                config.fluke_5790_model.display_name()
            )
        }
        None if config.primary_dmm != crate::PrimaryReferenceDmm::Hp3458A => {
            format!("{} Manual Spec", config.primary_dmm.short_label())
        }
        None => config.effective_meter_ref_tier().cert_label().to_string(),
    };
    let eff_lab_env = if config.lab_config.inclusion.include_lab_sensors_in_reports {
        config
            .lab_env_summary
            .clone()
            .or_else(|| LabEnvSummary::from_results(results))
    } else {
        None
    };
    let mut env_parts: Vec<String> = Vec::new();
    if let Some(id_line) = config.lab_config.identity.format_report_line() {
        env_parts.push(id_line);
    }
    if let Some(ref env) = eff_lab_env.filter(|e| e.sample_count > 0) {
        let std_t = if env.std_temp_c > 0.0 {
            env.std_temp_c
        } else {
            0.5 * (env.max_temp_c - env.min_temp_c).abs()
        };
        let u_env_ppm = std_t * 0.25; // Conservative 0.25 ppm/C ambient tempco contribution (1-sigma)
        let tag_src = if !config
            .lab_config
            .sensors
            .combined
            .sensor_tag
            .trim()
            .is_empty()
        {
            config.lab_config.sensors.combined.sensor_tag.trim()
        } else {
            config.user_tags.thp_sensor.trim()
        };
        let thp_tag = if tag_src.is_empty() {
            String::new()
        } else {
            format!(" [{tag_src}]")
        };
        env_parts.push(format!(
            "Lab Env{thp_tag}: {:+.2} ± {:.2} °C [{:.2}..{:.2}], RH: {:.1} ± {:.1} %, P: {:.1} ± {:.1} hPa (u_env ≈ {:.3} ppm)",
            env.mean_temp_c,
            std_t,
            env.min_temp_c,
            env.max_temp_c,
            env.mean_rh_pct,
            env.std_rh_pct,
            env.mean_pressure_hpa,
            env.std_pressure_hpa,
            u_env_ppm,
        ));
    } else if config.lab_config.inclusion.include_lab_sensors_in_reports {
        env_parts.push(format!(
            "Ambient: {:.2} °C (operator)",
            config.ambient_temp_c
        ));
    }
    if let Some(wx_line) = config
        .lab_config
        .format_weather_report_line(config.latest_weather.as_ref())
    {
        env_parts.push(wx_line);
    }
    let env_header_str = if env_parts.is_empty() {
        "Env: omitted by Lab Configuration".to_string()
    } else {
        env_parts.join(" | ")
    };
    let cal_id_tagged = if config.user_tags.calibrator.trim().is_empty() {
        calibrator_id.to_string()
    } else {
        format!(
            "{calibrator_id} [Tag: {}]",
            config.user_tags.calibrator.trim()
        )
    };
    let meter_tag_str =
        if !config.meter_3458a_enabled && !config.user_tags.meter_5790a.trim().is_empty() {
            format!(" [Tag: {}]", config.user_tags.meter_5790a.trim())
        } else if !config.user_tags.meter_3458a.trim().is_empty() {
            format!(" [Tag: {}]", config.user_tags.meter_3458a.trim())
        } else {
            String::new()
        };
    let meter_id_tagged = format!("{meter_id}{meter_tag_str}");

    let draw_footer = |layer: &PdfLayerReference, p_num: usize| {
        draw_line_seg(layer, 10.0, 12.0, 287.0, 12.0, rgb(0.75, 0.78, 0.82), 0.5);
        layer.set_fill_color(rgb(0.35, 0.38, 0.42));
        draw_pdf_text(
            layer,
            &format!(
                "Generated by Pandora | {} Report | {generated_ts} | Page {p_num} of {total_pages}",
                stage.short_label()
            ),
            7.5,
            10.0,
            7.5,
            &font,
        );
    };

    // ------------------------------------------------------------------------
    // 1. Summary Table Pages (Single-Stage ISO Metrology Layout)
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
        draw_pandora_pdf_mark(&l, 12.5, 190.2, 9.6);
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text_within(&l, banner_title, 11.5, 24.5, 193.5, 205.0, &font_bold);

        let badge_col = match overall_text {
            "OVERALL: PASS" => rgb(0.13, 0.72, 0.36),
            "OVERALL: FAIL" => rgb(0.86, 0.18, 0.18),
            _ => rgb(0.85, 0.55, 0.08),
        };
        draw_filled_rect(&l, 232.0, 190.5, 51.0, 9.0, badge_col);
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(&l, overall_text, 8.2, 234.5, 193.8, &font_bold);

        // Metadata Box
        draw_filled_rect(&l, 10.0, 170.0, 277.0, 16.5, rgb(0.95, 0.96, 0.98));
        draw_stroked_rect(&l, 10.0, 170.0, 277.0, 16.5, rgb(0.78, 0.81, 0.86), 0.5);
        l.set_fill_color(rgb(0.10, 0.12, 0.16));
        let fit_box_pt = |txt: &str, base_pt: f32, bold_factor: f32| -> f32 {
            let est_mm = (txt.chars().count() as f32) * base_pt * bold_factor;
            if est_mm > 268.0 {
                (base_pt * (268.0 / est_mm)).clamp(5.5, base_pt)
            } else {
                base_pt
            }
        };

        let meta_line1 =
            dynamic_meta_line1(config, &cal_id_tagged, &meter_id_tagged, &ref_tier_lbl);
        draw_pdf_text(
            &l,
            &meta_line1,
            fit_box_pt(&meta_line1, 8.0, 0.195),
            13.0,
            181.5,
            &font_bold,
        );
        let kept_cfg = config
            .readings_per_point
            .saturating_sub(config.discard_first_readings)
            .max(1);
        let meta_line2 = format!(
            "Mode: {} ({}) | Harness: {} | {env_header_str} | NPLC: {:.3} | Samples: {} (Rej {}, Keep {})",
            config.operation_mode.title(),
            stage.short_label(),
            config.cable_harness.label(),
            config.nplc,
            config.readings_per_point,
            config.discard_first_readings,
            kept_cfg,
        );
        draw_pdf_text(
            &l,
            &meta_line2,
            fit_box_pt(&meta_line2, 6.8, 0.175),
            13.0,
            176.8,
            &font,
        );
        let summary_line = format_stage_summary_line(summary_counts);
        draw_pdf_text(
            &l,
            &summary_line,
            fit_box_pt(&summary_line, 7.4, 0.185),
            13.0,
            172.2,
            &font_bold,
        );

        // Table Header Bar
        draw_filled_rect(&l, 10.0, 162.0, 277.0, 6.2, rgb(0.16, 0.21, 0.28));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        let columns = [4, 10, 13, 10, 13, 15, 15, 11, 11, 11, 11, 8, 7];
        const STAGE_LEFT: &[bool] = &[
            true, true, true, true, true, false, false, false, false, false, false, false, false,
        ];
        table_line_aligned(
            &l,
            &font_mono,
            164.,
            5.45,
            172.,
            &columns,
            STAGE_LEFT,
            &[
                "#",
                "Function",
                "Test Point",
                "Cal Range",
                "DMM Range",
                "UUT Output",
                "Std Reading",
                "Rel.Dev",
                "DMM Unc",
                "UUT Spec",
                "Total Unc",
                "%Spec",
                "TUR",
            ],
        );
        l.use_text("Tolerance", 6.5, Mm(187.5), Mm(164.0), &font_bold);
        l.use_text("Status", 6.5, Mm(215.2), Mm(164.0), &font_bold);
        l.use_text("Flags / Notes", 6.5, Mm(230.5), Mm(164.0), &font_bold);

        if stage_rows.is_empty() {
            l.set_fill_color(rgb(0.35, 0.38, 0.42));
            l.use_text(
                "No measurement points recorded for this report stage.",
                10.0,
                Mm(14.0),
                Mm(150.0),
                &font,
            );
        } else {
            let start = t_page * rows_per_table_page;
            let end = (start + rows_per_table_page).min(stage_rows.len());
            for (r_offset, &(r, stats, g, pct_val, v)) in stage_rows[start..end].iter().enumerate()
            {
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

                let fn_short = match r.human_function_name() {
                    "Resistance (2W)" => "Res (2W)",
                    other => other,
                };
                let (pt_nom_line, _) = r.chart_tick_two_lines(false);
                let cal_rng = r.human_cal_range(false);
                let dmm_rng = r.human_dmm_range(false);
                let is_skipped_row = r.is_skipped() || v == crate::ConformanceVerdict::NotTested;
                let (uut_raw, std_raw) = if is_skipped_row {
                    ("—".to_string(), "—".to_string())
                } else {
                    r.format_uut_and_standard(stats, false)
                };

                let (rel_dev, dmm_unc, uut_spec, tot_unc, pct, tur) = if is_skipped_row {
                    (
                        "—".to_string(),
                        "—".to_string(),
                        r.format_uut_spec_with_unit(stats, false),
                        "—".to_string(),
                        "—".to_string(),
                        "—".to_string(),
                    )
                } else {
                    (
                        r.format_error_with_unit(stats, false),
                        r.format_dmm_unc_with_unit(stats, false),
                        r.format_uut_spec_with_unit(stats, false),
                        r.format_total_unc_with_unit(stats, false),
                        format!("{pct_val:+.1}%"),
                        r.stage_tur(stats)
                            .or(r.tur)
                            .map(|tv| format!("{tv:.1}:1"))
                            .unwrap_or_else(|| "—".to_string()),
                    )
                };

                let mut flags = String::new();
                if !is_skipped_row {
                    if stats.is_trending {
                        flags.push_str("DRIFT ");
                    }
                    if !stats.outlier_indices.is_empty() {
                        flags.push_str(&format!("OUT({}) ", stats.outlier_indices.len()));
                    }
                }
                if let Some(sr) = r.skip_reason_text() {
                    flags.push_str(sr);
                }
                let flags: String = flags.chars().take(44).collect();

                l.set_fill_color(rgb(0.08, 0.10, 0.14));
                table_line_aligned(
                    &l,
                    &font_mono,
                    row_y + 0.4,
                    5.45,
                    172.,
                    &columns,
                    STAGE_LEFT,
                    &[
                        &(r.index + 1).to_string(),
                        fn_short,
                        &pt_nom_line,
                        &cal_rng,
                        &dmm_rng,
                        &uut_raw,
                        &std_raw,
                        &rel_dev,
                        &dmm_unc,
                        &uut_spec,
                        &tot_unc,
                        &pct,
                        &tur,
                    ],
                );

                // Per-row Tolerance Gauge (-Spec .. 0 .. +Spec + DMM Unc whisker)
                draw_row_tolerance_gauge(
                    &l,
                    184.5,
                    row_y - 0.6,
                    28.0,
                    4.4,
                    stats.mean_ppm,
                    r.measurement_uncert_ppm(stats),
                    r.spec_ppm,
                    g,
                    v,
                );

                // Colored Grade Pill
                if v == crate::ConformanceVerdict::NotTested {
                    draw_filled_rect(&l, 214.5, row_y - 0.8, 14.0, 4.8, rgb(0.6, 0.6, 0.6));
                    l.set_fill_color(rgb(1.0, 1.0, 1.0));
                    l.use_text("SKIP", 6.5, Mm(217.4), Mm(row_y + 0.5), &font_bold);
                } else if v == crate::ConformanceVerdict::Pass
                    || v == crate::ConformanceVerdict::ConditionalPass
                {
                    draw_filled_rect(&l, 214.5, row_y - 0.8, 14.0, 4.8, rgb(0.13, 0.72, 0.36));
                    l.set_fill_color(rgb(1.0, 1.0, 1.0));
                    l.use_text(
                        if v == crate::ConformanceVerdict::ConditionalPass {
                            "PASS*"
                        } else {
                            "PASS"
                        },
                        6.5,
                        Mm(217.2),
                        Mm(row_y + 0.5),
                        &font_bold,
                    );
                } else if v == crate::ConformanceVerdict::IndeterminateLowTur {
                    draw_filled_rect(&l, 214.5, row_y - 0.8, 14.0, 4.8, rgb(0.92, 0.62, 0.05));
                    l.set_fill_color(rgb(1.0, 1.0, 1.0));
                    l.use_text("INDET", 6.5, Mm(215.5), Mm(row_y + 0.5), &font_bold);
                } else {
                    draw_filled_rect(&l, 214.5, row_y - 0.8, 14.0, 4.8, rgb(0.86, 0.18, 0.18));
                    l.set_fill_color(rgb(1.0, 1.0, 1.0));
                    l.use_text(
                        if v == crate::ConformanceVerdict::ConditionalFail {
                            "FAIL*"
                        } else {
                            "FAIL"
                        },
                        6.5,
                        Mm(217.2),
                        Mm(row_y + 0.5),
                        &font_bold,
                    );
                }

                let pdf_note = match (
                    flags.is_empty(),
                    r.annotation
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty()),
                ) {
                    (false, Some(ann)) => format!("{flags} | {ann}"),
                    (true, Some(ann)) => ann.to_string(),
                    (false, None) => flags.clone(),
                    (true, None) => String::new(),
                };
                if !pdf_note.is_empty() {
                    l.set_fill_color(if !flags.is_empty() {
                        rgb(0.82, 0.25, 0.10)
                    } else {
                        rgb(0.15, 0.22, 0.32)
                    });
                    draw_pdf_text(&l, &pdf_note, 6.3, 230.5, row_y + 0.5, &font_bold);
                }
            }
        }

        draw_footer(&l, page_num);
    }

    if stage_rows.is_empty() {
        let file = File::create(output_path)?;
        let mut writer = BufWriter::new(file);
        doc.save(&mut writer)
            .map_err(|e| ReportError::Pdf(e.to_string()))?;
        return Ok(());
    }

    // ------------------------------------------------------------------------
    // 2. Summary Vector Bar Chart Page (% of UUT Specification + +/-U_meas Whiskers)
    // ------------------------------------------------------------------------
    let (chart_page, chart_layer) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
    let chart_page_num = table_pages + 1;
    {
        let l = doc.get_page(chart_page).get_layer(chart_layer);
        draw_filled_rect(&l, 10.0, 190.0, 277.0, 11.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(
            &l,
            &format!(
                "{} PERFORMANCE OVERVIEW — RELATIVE DEVIATION (% OF UUT SPECIFICATION)",
                stage.short_label()
            ),
            10.5,
            14.0,
            193.8,
            &font_bold,
        );

        let x_left = 29.0f32;
        let x_right = 285.0f32;
        let y_bot = 36.5f32;
        let y_top = 180.0f32;
        let plot_w = x_right - x_left;
        let plot_h = y_top - y_bot;
        let y_zero = y_bot + plot_h * 0.5;
        let max_pct = 150.0f32;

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

        // Vertical 90-degree rotated Y-axis title: "% of UUT specification" (#20)
        l.set_fill_color(rgb(0.12, 0.16, 0.22));
        l.begin_text_section();
        l.set_font(&font_bold, 8.2);
        l.set_text_matrix(TextMatrix::TranslateRotate(
            Mm(11.5).into(),
            Mm(y_bot + plot_h * 0.30).into(),
            90.0,
        ));
        l.write_text("% of UUT specification", &font_bold);
        l.end_text_section();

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
                6.8,
                Mm(15.2),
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
        l.use_text("  0%", 6.8, Mm(15.2), Mm(y_zero - 1.0), &font_mono);

        let n_rows = stage_rows.len();
        let n_pts = n_rows.max(1) as f32;
        let slot_w = plot_w / n_pts;
        let bar_w = (slot_w * 0.50).clamp(1.0, 7.5);
        let show_every = if n_rows > 48 { 2 } else { 1 };
        let (tick_pt, tiers) = if n_rows <= 14 {
            (5.8_f32, 1usize)
        } else if n_rows <= 28 {
            (5.2_f32, 2usize)
        } else {
            (4.7_f32, 3usize)
        };
        let char_w_mm = tick_pt * 0.352778 * 0.60;

        for (i, &(r, stats, g, pct_val, v)) in stage_rows.iter().enumerate() {
            let cx = x_left + (i as f32 + 0.5) * slot_w;
            if v != crate::ConformanceVerdict::NotTested && !r.is_skipped() {
                let y_val = map_y(pct_val);
                let (by0, bh) = if y_val >= y_zero {
                    (y_zero, (y_val - y_zero).max(0.4))
                } else {
                    (y_val, (y_zero - y_val).max(0.4))
                };
                let bx0 = cx - bar_w * 0.5;
                draw_filled_rect(&l, bx0, by0, bar_w, bh, grade_color(g));

                // DMM measurement uncertainty U(k=2) whisker as % of UUT Spec
                let uut_denom = r.spec_ppm.abs().max(1e-9);
                if let Some(u_meas) = r.measurement_uncert_ppm(stats) {
                    let u_pct = (u_meas / uut_denom) * 100.0;
                    let wy0 = map_y(pct_val - u_pct);
                    let wy1 = map_y(pct_val + u_pct);
                    draw_line_seg(&l, cx, wy0, cx, wy1, rgb(0.10, 0.16, 0.24), 0.55);
                }
            }

            if i % show_every == 0 {
                // Non-truncated 2-line wrapped X-axis tick label: Line 1 = test point, Line 2 = (range) (#20)
                let (line1, line2) = r.chart_tick_two_lines(false);
                let tier = (i / show_every) % tiers;
                let line_step = tick_pt * 0.42;
                let y1 = y_bot - 3.6 - (tier as f32) * (line_step * 2.35);
                let y2 = y1 - line_step;
                draw_line_seg(
                    &l,
                    cx,
                    y_bot,
                    cx,
                    y1 + tick_pt * 0.32,
                    rgb(0.62, 0.67, 0.75),
                    0.35,
                );
                let w1 = (line1.chars().count() as f32) * char_w_mm;
                let w2 = (line2.chars().count() as f32) * char_w_mm;
                let x1 = (cx - w1 * 0.5).clamp(11.0, (286.0 - w1).max(11.0));
                let x2 = (cx - w2 * 0.5).clamp(11.0, (286.0 - w2).max(11.0));
                l.set_fill_color(rgb(0.16, 0.20, 0.26));
                draw_pdf_text(&l, &line1, tick_pt, x1, y1, &font_mono);
                l.set_fill_color(rgb(0.32, 0.36, 0.44));
                draw_pdf_text(&l, &line2, tick_pt, x2, y2, &font_mono);
            }
        }

        draw_footer(&l, chart_page_num);
    }

    // ------------------------------------------------------------------------
    // 3. Per-Point Measurement Sample Scatter Pages (4-up 2x2 grid, Full PDF only)
    // ------------------------------------------------------------------------
    if include_per_point_pages {
        for (chunk_idx, chunk) in stage_rows.chunks(4).enumerate() {
            let (d_page, d_layer) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
            let page_num = table_pages + chart_pages + chunk_idx + 1;
            let l = doc.get_page(d_page).get_layer(d_layer);

            draw_filled_rect(&l, 10.0, 193.0, 277.0, 9.0, rgb(0.08, 0.12, 0.18));
            l.set_fill_color(rgb(1.0, 1.0, 1.0));
            draw_pdf_text(
                &l,
                &format!(
                    "{} PER-POINT SAMPLE READINGS & MEASUREMENT UNCERTAINTY (POINTS {}..{})",
                    stage.short_label(),
                    chunk_idx * 4 + 1,
                    chunk_idx * 4 + chunk.len()
                ),
                9.8,
                14.0,
                196.0,
                &font_bold,
            );

            for (p_idx, &(r, stats, g, _, v)) in chunk.iter().enumerate() {
                let col = p_idx % 2;
                let row = p_idx / 2;
                let bx = 12.0 + (col as f32 * 141.0);
                let by = if row == 0 { 106.0 } else { 18.0 };
                let bw = 133.0f32;
                let bh = 81.0f32;

                draw_filled_rect(&l, bx, by, bw, bh, rgb(0.985, 0.99, 0.995));
                draw_stroked_rect(&l, bx, by, bw, bh, rgb(0.70, 0.74, 0.80), 0.5);

                let is_skipped_pt = r.is_skipped() || v == crate::ConformanceVerdict::NotTested;
                draw_filled_rect(&l, bx, by + bh - 7.0, bw, 7.0, rgb(0.18, 0.23, 0.31));
                l.set_fill_color(rgb(1.0, 1.0, 1.0));
                let card_hdr = if is_skipped_pt {
                    format!(
                        "#{} {} {} | SKIPPED (no reading)",
                        r.index + 1,
                        r.human_function_name(),
                        r.clean_test_point(false),
                    )
                } else {
                    let (uut_s, std_s) = r.format_uut_and_standard(stats, false);
                    let dev_hdr = r.format_error_with_unit(stats, false);
                    format!(
                        "#{} {} {} | UUT: {} | Std: {} ({})",
                        r.index + 1,
                        r.human_function_name(),
                        r.clean_test_point(false),
                        uut_s,
                        std_s,
                        dev_hdr,
                    )
                };
                draw_pdf_text(&l, &card_hdr, 6.3, bx + 2.2, by + bh - 4.8, &font_bold);
                let badge_c = if is_skipped_pt {
                    rgb(0.55, 0.58, 0.62)
                } else {
                    grade_color(g)
                };
                draw_filled_rect(&l, bx + bw - 15.5, by + bh - 6.0, 13.8, 5.0, badge_c);
                l.set_fill_color(rgb(1.0, 1.0, 1.0));
                l.use_text(
                    if is_skipped_pt { "SKIP" } else { grade_str(g) },
                    6.3,
                    Mm(bx + bw - 13.8),
                    Mm(by + bh - 4.6),
                    &font_bold,
                );

                let px0 = bx + 16.0;
                let px1 = bx + bw - 4.0;
                let py0 = by + 9.0;
                let py1 = by + bh - 10.0;
                let pw = px1 - px0;
                let ph = py1 - py0;
                draw_filled_rect(&l, px0, py0, pw, ph, rgb(1.0, 1.0, 1.0));
                draw_stroked_rect(&l, px0, py0, pw, ph, rgb(0.55, 0.60, 0.66), 0.4);

                if is_skipped_pt {
                    l.set_fill_color(rgb(0.35, 0.38, 0.44));
                    draw_pdf_text(
                        &l,
                        "NOT MEASURED — SKIPPED",
                        8.0,
                        px0 + 18.0,
                        py0 + ph * 0.58,
                        &font_bold,
                    );
                    let reason_txt: String = r
                        .skip_reason_text()
                        .unwrap_or("Skipped without measurement")
                        .chars()
                        .take(58)
                        .collect();
                    l.set_fill_color(rgb(0.42, 0.46, 0.52));
                    draw_pdf_text(&l, &reason_txt, 6.4, px0 + 4.0, py0 + ph * 0.40, &font);
                    l.set_fill_color(rgb(0.22, 0.25, 0.30));
                    draw_pdf_text(
                        &l,
                        &format!(
                            "UUT Spec: {} | Status: SKIPPED | Kept: 0 (Rej: 0)",
                            r.format_uut_spec_with_unit(stats, false),
                        ),
                        5.8,
                        bx + 2.5,
                        by + 2.5,
                        &font_mono,
                    );
                    continue;
                }

                let u_meas = r
                    .measurement_uncert_ppm(stats)
                    .unwrap_or(stats.expanded_u_k2_ppm);

                let mut peak_abs = (stats.mean_ppm.abs() + u_meas.max(0.0)).max(0.05);
                for &v in &stats.errors_ppm {
                    peak_abs = peak_abs.max(v.abs() + u_meas.max(0.0));
                }
                for &v in &stats.discarded_errors_ppm {
                    peak_abs = peak_abs.max(v.abs());
                }
                if r.spec_ppm > 0.0 && r.spec_ppm <= (peak_abs * 3.0).max(10.0) {
                    peak_abs = peak_abs.max(r.spec_ppm * 1.05);
                }
                let y_bound = RangePointResult::nice_standard_symmetric_bound(peak_abs);
                let y_min = -y_bound;
                let y_max = y_bound;

                let map_py = |ppm: f64| -> f32 {
                    let frac = ((ppm - y_min) / (y_max - y_min)).clamp(0.0, 1.0) as f32;
                    py0 + frac * ph
                };

                // +/-U(k=2) shaded measurement uncertainty band around mean
                if u_meas > 0.0 {
                    let sy0 = map_py(stats.mean_ppm - u_meas);
                    let sy1 = map_py(stats.mean_ppm + u_meas);
                    draw_filled_rect(
                        &l,
                        px0 + 0.3,
                        sy0,
                        pw - 0.6,
                        (sy1 - sy0).max(0.4),
                        rgb(0.90, 0.95, 0.99),
                    );
                }

                if r.spec_ppm > 0.0 {
                    for &sp in &[r.spec_ppm, -r.spec_ppm] {
                        if sp >= y_min && sp <= y_max {
                            let sy = map_py(sp);
                            draw_dashed_hline(
                                &l,
                                px0,
                                px1,
                                sy,
                                2.0,
                                1.5,
                                rgb(0.86, 0.18, 0.18),
                                0.5,
                            );
                        }
                    }
                }

                let my = map_py(stats.mean_ppm);
                draw_line_seg(&l, px0, my, px1, my, rgb(0.15, 0.58, 0.34), 0.65);

                l.set_fill_color(rgb(0.25, 0.28, 0.32));
                for (y_val, y_pos) in [
                    (y_max, py1 - 2.0),
                    (0.5 * (y_min + y_max), py0 + ph * 0.5 - 1.0),
                    (y_min, py0),
                ] {
                    l.use_text(
                        format!("{y_val:+.1}"),
                        5.8,
                        Mm(bx + 1.5),
                        Mm(y_pos),
                        &font_mono,
                    );
                }

                let n_disc = stats.discarded_errors_ppm.len();
                let n_kept = stats.errors_ppm.len();
                let total_n = (n_disc + n_kept).max(1);
                let map_px = |idx: usize| -> f32 {
                    if total_n <= 1 {
                        px0 + pw * 0.5
                    } else {
                        px0 + 3.0 + (idx as f32 / (total_n - 1) as f32) * (pw - 6.0)
                    }
                };

                if n_disc > 0 {
                    let cut_x = 0.5 * (map_px(n_disc - 1) + map_px(n_disc));
                    draw_dashed_vline(&l, cut_x, py0, py1, 1.8, 1.4, rgb(0.55, 0.60, 0.68), 0.5);
                    for (di, &dv) in stats.discarded_errors_ppm.iter().enumerate() {
                        draw_diamond(&l, map_px(di), map_py(dv), 0.85, rgb(0.68, 0.72, 0.78));
                    }
                }

                if stats.is_trending && n_kept >= 2 {
                    let x_mean = (n_kept - 1) as f64 * 0.5;
                    let y0_tr = stats.mean_ppm + stats.slope_ppm_per_read * (0.0 - x_mean);
                    let y1_tr =
                        stats.mean_ppm + stats.slope_ppm_per_read * ((n_kept - 1) as f64 - x_mean);
                    draw_line_seg(
                        &l,
                        map_px(n_disc),
                        map_py(y0_tr),
                        map_px(n_disc + n_kept - 1),
                        map_py(y1_tr),
                        rgb(0.92, 0.52, 0.08),
                        0.85,
                    );
                }

                for (idx, &val_ppm) in stats.errors_ppm.iter().enumerate() {
                    let sx = map_px(n_disc + idx);
                    let sy = map_py(val_ppm);
                    let is_out = stats.outlier_indices.contains(&idx);
                    if u_meas > 0.0 {
                        let ey_lo = map_py(val_ppm - u_meas);
                        let ey_hi = map_py(val_ppm + u_meas);
                        let eb_col = if is_out {
                            rgb(0.85, 0.35, 0.35)
                        } else {
                            rgb(0.32, 0.56, 0.82)
                        };
                        draw_line_seg(&l, sx, ey_lo, sx, ey_hi, eb_col.clone(), 0.45);
                        draw_line_seg(&l, sx - 0.8, ey_lo, sx + 0.8, ey_lo, eb_col.clone(), 0.45);
                        draw_line_seg(&l, sx - 0.8, ey_hi, sx + 0.8, ey_hi, eb_col, 0.45);
                    }
                    let col = if is_out {
                        rgb(0.90, 0.12, 0.12)
                    } else {
                        rgb(0.16, 0.48, 0.86)
                    };
                    draw_diamond(&l, sx, sy, if is_out { 1.4 } else { 1.0 }, col);
                }

                let tur_str = r
                    .stage_tur(stats)
                    .or(r.tur)
                    .map_or_else(|| "—".into(), |t| format!("{t:.2}:1"));
                l.set_fill_color(rgb(0.22, 0.25, 0.30));
                draw_pdf_text(
                    &l,
                    &format!(
                        "DMM Unc: {} | UUT Spec: {} | Total Unc: {} | TUR: {} | Kept: {} (Rej: {})",
                        r.format_dmm_unc_with_unit(stats, false),
                        r.format_uut_spec_with_unit(stats, false),
                        r.format_total_unc_with_unit(stats, false),
                        tur_str,
                        stats.effective_kept_count(),
                        stats.effective_discarded_count(),
                    ),
                    5.8,
                    bx + 2.5,
                    by + 2.5,
                    &font_mono,
                );
            }

            draw_footer(&l, page_num);
        }
    }

    // ------------------------------------------------------------------------
    // 4. Dynamic Active Bench Footprints & Evaluation Profile Pages (1..8+)
    // ------------------------------------------------------------------------
    if footprint_pages > 0 {
        let registry = pandora_instruments::ial::DriverRegistry::with_builtin_drivers();
        let env_str = match (&config.bench_setup, &config.footprint_inventory) {
            (Some(setup), Some(inv)) => {
                let env = setup.active_protection_envelope(inv, &registry);
                crate::bench_coordinator::format_protection_envelope(&env)
                    .unwrap_or_else(|| "Unconstrained (Standalone / Passive)".to_string())
            }
            _ => "Unconstrained".to_string(),
        };
        let eval_summary = match config.evaluation_profile.as_ref() {
            Some(prof) => format!(
                "Evaluation Profile: {}  |  Evaluated: {}  |  Per-Point Overrides: {}  |  Attached Digital Certs: {}",
                if prof.profile_name.trim().is_empty() {
                    "Active Profile"
                } else {
                    prof.profile_name.trim()
                },
                prof.evaluated_at_utc.format("%Y-%m-%d %H:%M:%S UTC"),
                prof.user_overrides.len(),
                prof.cal_reports.len(),
            ),
            None => "Evaluation Profile: Default Published Specifications".to_string(),
        };
        let bench_name = config
            .bench_setup
            .as_ref()
            .map(|s| s.name.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("Active Calibration Bench");

        for fp_page in 0..footprint_pages {
            let page_num = table_pages + chart_pages + detail_pages + fp_page + 1;
            let (np, nl) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
            let l = doc.get_page(np).get_layer(nl);

            draw_filled_rect(&l, 10.0, 188.0, 277.0, 14.0, rgb(0.08, 0.12, 0.18));
            draw_pandora_pdf_mark(&l, 12.5, 190.2, 9.6);
            l.set_fill_color(rgb(1.0, 1.0, 1.0));
            draw_pdf_text_within(
                &l,
                "ACTIVE BENCH FOOTPRINTS & EVALUATION PROFILE",
                11.5,
                24.5,
                193.5,
                200.0,
                &font_bold,
            );
            draw_filled_rect(&l, 228.0, 190.5, 55.0, 9.0, rgb(0.18, 0.45, 0.78));
            l.set_fill_color(rgb(1.0, 1.0, 1.0));
            draw_pdf_text(
                &l,
                &format!("{} ACTIVE FOOTPRINT(S)", active_footprints.len()),
                7.6,
                230.5,
                193.8,
                &font_bold,
            );

            // Evaluation Profile & Protection Envelope box
            draw_filled_rect(&l, 10.0, 173.0, 277.0, 13.0, rgb(0.95, 0.96, 0.98));
            draw_stroked_rect(&l, 10.0, 173.0, 277.0, 13.0, rgb(0.78, 0.81, 0.86), 0.5);
            l.set_fill_color(rgb(0.10, 0.12, 0.16));
            draw_pdf_text_within(
                &l,
                &format!("Bench Setup: {bench_name}  |  Downstream Protection Envelope: {env_str}"),
                7.6,
                13.0,
                181.2,
                270.0,
                &font_bold,
            );
            draw_pdf_text_within(&l, &eval_summary, 7.0, 13.0, 175.8, 270.0, &font);

            // Footprint Table Header
            draw_filled_rect(&l, 10.0, 164.0, 277.0, 6.5, rgb(0.16, 0.21, 0.28));
            l.set_fill_color(rgb(1.0, 1.0, 1.0));
            let fp_cols = [4, 18, 16, 18, 16, 22, 16, 36];
            const FP_LEFT: &[bool] = &[true; 8];
            table_line_aligned(
                &l,
                &font_mono,
                166.2,
                5.6,
                272.0,
                &fp_cols,
                FP_LEFT,
                &[
                    "#",
                    "Footprint ID",
                    "Tag",
                    "Role (Type)",
                    "Family",
                    "Model / Driver",
                    "Serial",
                    "Active Spec / Cert / Metadata",
                ],
            );

            let start = fp_page * rows_per_footprint_page;
            let end = (start + rows_per_footprint_page).min(active_footprints.len());
            for (offset, (inst, fp)) in active_footprints[start..end].iter().enumerate() {
                let row_y = 157.5 - (offset as f32 * 7.6);
                if offset % 2 == 1 {
                    draw_filled_rect(&l, 10.0, row_y - 1.8, 277.0, 7.4, rgb(0.96, 0.97, 0.99));
                }
                draw_line_seg(
                    &l,
                    10.0,
                    row_y - 1.8,
                    287.0,
                    row_y - 1.8,
                    rgb(0.88, 0.90, 0.93),
                    0.3,
                );
                let idx_str = (start + offset + 1).to_string();
                let tag_str = if fp.display_tag.trim().is_empty() {
                    "—"
                } else {
                    fp.display_tag.trim()
                };
                let model_str = if fp.manufacturer.trim().is_empty() {
                    fp.model.trim().to_string()
                } else {
                    format!("{} {}", fp.manufacturer.trim(), fp.model.trim())
                };
                let serial_str = if fp.serial_number.trim().is_empty() {
                    "—"
                } else {
                    fp.serial_number.trim()
                };
                let spec_str =
                    format_footprint_spec_summary(fp, config.evaluation_profile.as_ref());

                l.set_fill_color(rgb(0.12, 0.14, 0.18));
                table_line_aligned(
                    &l,
                    &font_mono,
                    row_y,
                    5.5,
                    272.0,
                    &fp_cols,
                    FP_LEFT,
                    &[
                        &idx_str,
                        fp.footprint_id.as_str(),
                        tag_str,
                        inst.instrument_type.label(),
                        fp.family.label(),
                        &model_str,
                        serial_str,
                        &spec_str,
                    ],
                );
            }

            draw_footer(&l, page_num);
        }
    }

    let file = File::create(output_path)?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| ReportError::Pdf(e.to_string()))?;
    writer.flush()?;
    Ok(())
}

/// Generates a Landscape A4 vector PDF report for a Fluke 5700A/5720A/5730A internal `CAL_CHK`
/// (`CalCheck`) execution, including constant/range shift table & bar chart, calibration dates
/// (`CAL_DATE? CAL`, `CAL_DATE? ZERO`), internal `CAL_TEMP? CAL`, historical drift trends across
/// `<model>_<serial>_calcheck_history.csv` runs, and optional attached verification results.
pub fn write_calcheck_pdf_report(
    summary: &CalCheckSummary,
    history: &[CalCheckHistoryRow],
    attached_results: Option<&[RangePointResult]>,
    output_path: &Path,
) -> std::io::Result<PathBuf> {
    if let Some(p) = output_path.parent() {
        if !p.as_os_str().is_empty() && !p.exists() {
            std::fs::create_dir_all(p)?;
        }
    }

    let generated_ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let rows_per_page = 22usize;
    let shift_pages = if summary.shifts.is_empty() {
        summary.raw_report.lines().count().max(1).div_ceil(18)
    } else {
        summary.shifts.len().div_ceil(rows_per_page)
    };
    let hist_pages = usize::from(!history.is_empty());
    let ver_rows = attached_results.unwrap_or(&[]);
    let ver_pages = if ver_rows.is_empty() {
        0
    } else {
        ver_rows.len().div_ceil(rows_per_page)
    };
    let total_pages = shift_pages + hist_pages + ver_pages;

    let custom_banner = if summary.report_title.trim().is_empty() {
        if summary.is_cal_report {
            "PANDORA - CALIBRATION SHIFTS & CONSTANT DRIFT REPORT (CAL_RPT? CAL)".to_string()
        } else {
            "PANDORA - INTERNAL CALCHECK & CONSTANT DRIFT REPORT".to_string()
        }
    } else {
        format!(
            "PANDORA - {}",
            summary.report_title.trim().to_ascii_uppercase()
        )
    };
    let title = custom_banner.as_str();
    let (doc, page1, layer1) = PdfDocument::new(title, Mm(297.0), Mm(210.0), "Layer 1");
    let font = doc
        .add_external_font(std::io::Cursor::new(REGULAR))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let font_bold = doc
        .add_external_font(std::io::Cursor::new(BOLD))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let font_mono =
        load_embedded_mono_font(&doc).map_err(|e| std::io::Error::other(e.to_string()))?;

    let draw_footer = |layer: &PdfLayerReference, p_num: usize| {
        draw_line_seg(layer, 10.0, 12.0, 287.0, 12.0, rgb(0.75, 0.78, 0.82), 0.5);
        layer.set_fill_color(rgb(0.35, 0.38, 0.42));
        draw_pdf_text(
            layer,
            &format!(
                "Generated by Pandora | CalCheck Drift Report | {generated_ts} | Page {p_num} of {total_pages}"
            ),
            7.5,
            10.0,
            7.5,
            &font,
        );
    };

    let mut cur_page = page1;
    let mut cur_layer = layer1;
    let parsed_raw = pandora_instruments::parse_fluke_cal_report(&summary.raw_report);
    let over_spec_count = summary
        .shifts
        .iter()
        .enumerate()
        .filter(|(i, s)| {
            s.pct_of_spec
                .or_else(|| parsed_raw.shifts.get(*i).and_then(|p| p.pct_of_spec))
                .is_some_and(|p| p.abs() > 100.0)
        })
        .count();
    let max_abs_pct_of_spec = summary
        .shifts
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            s.pct_of_spec
                .or_else(|| parsed_raw.shifts.get(i).and_then(|p| p.pct_of_spec))
                .map(f64::abs)
        })
        .fold(0.0_f64, f64::max);
    let has_any_pct_of_spec = summary.shifts.iter().enumerate().any(|(i, s)| {
        s.pct_of_spec
            .or_else(|| parsed_raw.shifts.get(i).and_then(|p| p.pct_of_spec))
            .is_some()
    });
    let spec_interval_txt = if parsed_raw.spec_interval.is_empty() {
        "N/A".to_string()
    } else {
        parsed_raw.spec_interval.clone()
    };
    let confidence_txt = if parsed_raw.confidence.is_empty() {
        "N/A".to_string()
    } else {
        parsed_raw.confidence.clone()
    };
    let status_ok = summary.faults.is_empty() && over_spec_count == 0;

    // 1. CalCheck Shifts & Metadata Pages
    for sp in 0..shift_pages {
        if sp > 0 {
            let (np, nl) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
            cur_page = np;
            cur_layer = nl;
        }
        let l = doc.get_page(cur_page).get_layer(cur_layer);

        draw_filled_rect(&l, 10.0, 188.0, 277.0, 14.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(&l, title, 11.8, 14.0, 193.5, &font_bold);

        let (badge_col, badge_txt) = if !summary.faults.is_empty() {
            (
                rgb(0.86, 0.18, 0.18),
                format!("FAULTS: {}", summary.faults.len()),
            )
        } else if over_spec_count > 0 {
            (
                rgb(0.86, 0.18, 0.18),
                format!("OVER SPEC: {over_spec_count}"),
            )
        } else if status_ok {
            (
                rgb(0.13, 0.72, 0.36),
                if summary.is_cal_report {
                    "CAL_RPT? CAL: OK".to_string()
                } else {
                    "CAL_CHK: NO FAULTS".to_string()
                },
            )
        } else {
            (rgb(0.86, 0.18, 0.18), "CHECK REQUIRED".to_string())
        };
        draw_filled_rect(&l, 232.0, 190.5, 51.0, 9.0, badge_col);
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        l.use_text(badge_txt, 8.2, Mm(235.0), Mm(193.8), &font_bold);

        draw_filled_rect(&l, 10.0, 168.0, 277.0, 18.5, rgb(0.95, 0.96, 0.98));
        draw_stroked_rect(&l, 10.0, 168.0, 277.0, 18.5, rgb(0.78, 0.81, 0.86), 0.5);
        l.set_fill_color(rgb(0.10, 0.12, 0.16));
        l.use_text(
            format!(
                "UUT Calibrator: {}  SN {}  (FW {})    |    Captured: {}",
                summary.model, summary.serial, summary.firmware, summary.captured_at_utc
            ),
            8.3,
            Mm(13.0),
            Mm(182.0),
            &font_bold,
        );
        let cal_temp_txt = if summary.cal_temp_c.is_finite() {
            format!("{:.2} °C", summary.cal_temp_c)
        } else {
            "N/A".to_string()
        };
        l.use_text(
            format!(
                "CAL_DATE? CAL: {}   |   CAL_DATE? ZERO: {}   |   CAL_DAYS? CAL: {} days   |   Internal CAL_TEMP? CAL: {}   |   Interval: {}   |   Confidence: {}",
                summary.cal_date, summary.zero_date, summary.cal_days, cal_temp_txt, spec_interval_txt, confidence_txt
            ),
            7.4,
            Mm(13.0),
            Mm(176.8),
            &font,
        );
        let max_abs_shift = summary
            .shifts
            .iter()
            .map(|s| s.shift_ppm_or_val.abs())
            .fold(0.0_f64, f64::max);
        let peak_shift_txt = if max_abs_shift >= 1_000.0 {
            format!("{:.4} %", max_abs_shift / 10_000.0)
        } else {
            format!("{max_abs_shift:.3} ppm")
        };
        let max_pct_txt = if has_any_pct_of_spec {
            format!("{max_abs_pct_of_spec:.2} %")
        } else {
            "N/A".to_string()
        };
        l.use_text(
            format!(
                "Parsed Entries: {}   |   Peak |Shift|: {}   |   Max |% of Spec|: {}   |   Over-Spec (>100%): {}   |   History Rows: {}   |   Faults: {}",
                summary.shifts.len(),
                peak_shift_txt,
                max_pct_txt,
                over_spec_count,
                history.len(),
                summary.faults.len()
            ),
            7.3,
            Mm(13.0),
            Mm(171.2),
            &font_bold,
        );

        draw_filled_rect(&l, 10.0, 160.5, 277.0, 6.2, rgb(0.16, 0.21, 0.28));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        let columns = [5, 32, 22, 22, 20, 20, 18];
        const CALCHK_LEFT: &[bool] = &[true, true, false, false, false, false, false];
        table_line_aligned(
            &l,
            &font_mono,
            162.5,
            7.0,
            274.,
            &columns,
            CALCHK_LEFT,
            &[
                "#",
                "Constant / Range",
                "Zero / Ref",
                "Abs. Shift",
                "Rel. Shift",
                "Spec Limit",
                "% of Spec",
            ],
        );

        if summary.shifts.is_empty() {
            l.set_fill_color(rgb(0.20, 0.24, 0.30));
            let mut y = 154.0f32;
            for line in summary.raw_report.lines().skip(sp * 18).take(18) {
                table_line(&l, &font_mono, y, 7.2, 274., &[1], &[line.trim()]);
                y -= 5.6;
            }
            if summary.raw_report.trim().is_empty() {
                l.use_text(
                    "CAL_CHK completed cleanly; instrument returned no non-zero check shift lines.",
                    8.5,
                    Mm(14.0),
                    Mm(152.0),
                    &font,
                );
            }
        } else {
            let start = sp * rows_per_page;
            let end = (start + rows_per_page).min(summary.shifts.len());
            for (r_off, entry) in summary.shifts[start..end].iter().enumerate() {
                let abs_idx = start + r_off;
                let row_y = 154.5 - (r_off as f32 * 6.2);
                let parsed_row = parsed_raw.shifts.get(abs_idx);
                let zero_txt = if !entry.zero_shift_text.is_empty() {
                    entry.zero_shift_text.as_str()
                } else {
                    parsed_row
                        .map(|p| p.zero_shift_text.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("—")
                };
                let abs_txt = if !entry.abs_shift_text.is_empty() {
                    entry.abs_shift_text.as_str()
                } else {
                    parsed_row
                        .map(|p| p.abs_shift_text.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("—")
                };
                let rel_fallback = if entry.shift_ppm_or_val.abs() >= 1_000.0 {
                    format!("{:+.4} %", entry.shift_ppm_or_val / 10_000.0)
                } else {
                    format!("{:+.4} ppm", entry.shift_ppm_or_val)
                };
                let rel_txt = if !entry.shift_display.is_empty() {
                    entry.shift_display.as_str()
                } else {
                    parsed_row
                        .map(|p| p.shift_display.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(rel_fallback.as_str())
                };
                let spec_txt = if !entry.spec_text.is_empty() {
                    entry.spec_text.as_str()
                } else {
                    parsed_row
                        .map(|p| p.spec_text.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("—")
                };
                let pct_val = entry
                    .pct_of_spec
                    .or_else(|| parsed_row.and_then(|p| p.pct_of_spec));
                let pct_txt = match pct_val {
                    Some(p) => format!("{p:+.2} %"),
                    None => "—".to_string(),
                };
                let is_over = pct_val.is_some_and(|p| p.abs() > 100.0);
                if is_over {
                    draw_filled_rect(&l, 10.0, row_y - 1.4, 277.0, 6.0, rgb(0.99, 0.93, 0.93));
                } else if r_off % 2 == 1 {
                    draw_filled_rect(&l, 10.0, row_y - 1.4, 277.0, 6.0, rgb(0.96, 0.97, 0.99));
                }
                let name = pandora_instruments::units::human_calibrator_range_label(
                    &entry.constant_or_range,
                );
                if is_over {
                    l.set_fill_color(rgb(0.75, 0.12, 0.12));
                } else {
                    l.set_fill_color(rgb(0.08, 0.10, 0.14));
                }
                table_line_aligned(
                    &l,
                    &font_mono,
                    row_y + 0.4,
                    6.9,
                    274.,
                    &columns,
                    CALCHK_LEFT,
                    &[
                        &(abs_idx + 1).to_string(),
                        &name,
                        zero_txt,
                        abs_txt,
                        rel_txt,
                        spec_txt,
                        &pct_txt,
                    ],
                );
            }
        }

        if sp == shift_pages - 1 && !summary.faults.is_empty() {
            let fy = 22.0f32;
            draw_filled_rect(&l, 10.0, fy, 277.0, 14.0, rgb(0.99, 0.93, 0.93));
            draw_stroked_rect(&l, 10.0, fy, 277.0, 14.0, rgb(0.86, 0.18, 0.18), 0.6);
            l.set_fill_color(rgb(0.70, 0.10, 0.10));
            let joined: String = summary
                .faults
                .iter()
                .take(4)
                .map(|(c, ex)| format!("[{c}] {ex}"))
                .collect::<Vec<_>>()
                .join("  |  ");
            l.use_text(
                format!("Drained Fault Queue: {joined}"),
                7.2,
                Mm(13.0),
                Mm(fy + 5.5),
                &font_bold,
            );
        }

        draw_footer(&l, sp + 1);
    }

    // 2. Historical CalCheck Drift Trend Page
    if !history.is_empty() {
        let (hp, hl) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let p_num = shift_pages + 1;
        let l = doc.get_page(hp).get_layer(hl);

        draw_filled_rect(&l, 10.0, 190.0, 277.0, 11.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(
            &l,
            &format!(
                "CALCHECK HISTORICAL DRIFT TRENDS — {} SN {} ({} RECORDS)",
                summary.model,
                summary.serial,
                history.len()
            ),
            10.2,
            14.0,
            193.8,
            &font_bold,
        );

        let x_left = 26.0f32;
        let x_right = 283.0f32;
        let y_bot = 34.0f32;
        let y_top = 180.0f32;
        let pw = x_right - x_left;
        let ph = y_top - y_bot;
        draw_filled_rect(&l, x_left, y_bot, pw, ph, rgb(0.985, 0.99, 1.0));
        draw_stroked_rect(&l, x_left, y_bot, pw, ph, rgb(0.45, 0.50, 0.58), 0.7);

        let mut max_y = 2.0_f64;
        for h in history {
            if h.shift_ppm_or_val.is_finite() {
                max_y = max_y.max(h.shift_ppm_or_val.abs() * 1.18);
            }
        }
        let y_zero = y_bot + ph * 0.5;
        let map_y = |v: f64| -> f32 {
            let c = (v / max_y).clamp(-1.0, 1.0) as f32;
            y_zero + c * (ph * 0.5)
        };
        draw_line_seg(
            &l,
            x_left,
            y_zero,
            x_right,
            y_zero,
            rgb(0.25, 0.30, 0.36),
            0.7,
        );
        for (val, yp) in [(max_y, y_top - 2.0), (0.0, y_zero - 1.0), (-max_y, y_bot)] {
            l.set_fill_color(rgb(0.25, 0.28, 0.32));
            l.use_text(format!("{val:+.2}"), 6.8, Mm(11.0), Mm(yp), &font_mono);
        }

        // Group history by unique timestamp and constant_or_range
        let mut timestamps: Vec<String> = Vec::new();
        for h in history {
            if !timestamps.contains(&h.captured_at_utc) {
                timestamps.push(h.captured_at_utc.clone());
            }
        }
        let mut series_map: std::collections::BTreeMap<String, Vec<(usize, f64)>> =
            std::collections::BTreeMap::new();
        for h in history {
            if let Some(ti) = timestamps.iter().position(|t| t == &h.captured_at_utc) {
                series_map
                    .entry(h.constant_or_range.clone())
                    .or_default()
                    .push((ti, h.shift_ppm_or_val));
            }
        }
        let palette = [
            rgb(0.16, 0.50, 0.86),
            rgb(0.13, 0.70, 0.38),
            rgb(0.90, 0.52, 0.08),
            rgb(0.75, 0.22, 0.78),
            rgb(0.86, 0.22, 0.22),
            rgb(0.08, 0.65, 0.72),
        ];
        let n_ts = timestamps.len().max(1);
        let parsed_ts: Vec<Option<f64>> = timestamps
            .iter()
            .map(|t| crate::parse_timestamp_to_unix_secs(t))
            .collect();
        let all_ts_valid = parsed_ts.iter().all(|o| o.is_some());
        let (ts_min, ts_max) = if all_ts_valid && !parsed_ts.is_empty() {
            let mn = parsed_ts
                .iter()
                .flatten()
                .copied()
                .fold(f64::INFINITY, f64::min);
            let mx = parsed_ts
                .iter()
                .flatten()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            (mn, mx)
        } else {
            (0.0, 0.0)
        };
        let ts_span = (ts_max - ts_min).max(1.0);
        let map_x = |ti: usize| -> f32 {
            if all_ts_valid && (ts_max - ts_min) > 1e-3 {
                if let Some(t) = parsed_ts.get(ti).copied().flatten() {
                    let frac = ((t - ts_min) / ts_span).clamp(0.0, 1.0) as f32;
                    return x_left + 8.0 + frac * (pw - 16.0);
                }
            }
            if n_ts <= 1 {
                x_left + pw * 0.5
            } else {
                x_left + 8.0 + (ti as f32 / (n_ts - 1) as f32) * (pw - 16.0)
            }
        };

        // Draw adaptive UTC timestamp tick labels along bottom X-axis
        if all_ts_valid && (ts_max - ts_min) > 1e-3 {
            let (ticks, _) = crate::choose_utc_timestamp_ticks(ts_min, ts_max, 5);
            let mut last_r = f32::NEG_INFINITY;
            for t in ticks {
                let frac = ((t - ts_min) / ts_span).clamp(0.0, 1.0) as f32;
                let gx = x_left + 8.0 + frac * (pw - 16.0);
                let lbl = crate::format_utc_timestamp_tick(t, ts_span);
                let est_w = (lbl.len() as f32) * 1.15;
                let lx = (gx - est_w * 0.5).clamp(x_left, (x_right - est_w).max(x_left));
                if lx >= last_r + 2.5 {
                    l.set_fill_color(rgb(0.25, 0.28, 0.32));
                    l.use_text(lbl, 5.6, Mm(lx), Mm(y_bot - 3.8), &font_mono);
                    last_r = lx + est_w;
                }
            }
            l.set_fill_color(rgb(0.42, 0.46, 0.52));
            l.use_text("UTC", 5.4, Mm(x_right - 8.0), Mm(y_bot - 6.2), &font_mono);
        }

        for (s_idx, (_name, pts)) in series_map.iter().take(12).enumerate() {
            let col = palette[s_idx % palette.len()].clone();
            for win in pts.windows(2) {
                draw_line_seg(
                    &l,
                    map_x(win[0].0),
                    map_y(win[0].1),
                    map_x(win[1].0),
                    map_y(win[1].1),
                    col.clone(),
                    0.85,
                );
            }
            for &(ti, v) in pts {
                draw_diamond(&l, map_x(ti), map_y(v), 1.1, col.clone());
            }
        }

        draw_footer(&l, p_num);
    }

    // 3. Optional Attached Verification Results Pages
    for vp in 0..ver_pages {
        let (ap, al) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let p_num = shift_pages + hist_pages + vp + 1;
        let l = doc.get_page(ap).get_layer(al);

        draw_filled_rect(&l, 10.0, 190.0, 277.0, 11.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(
            &l,
            "ATTACHED EXTERNAL VERIFICATION RESULTS SUMMARY",
            10.2,
            14.0,
            193.8,
            &font_bold,
        );

        draw_filled_rect(&l, 10.0, 181.0, 277.0, 6.2, rgb(0.16, 0.21, 0.28));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        let columns = [5, 14, 17, 19, 19, 12, 12, 10];
        table_line(
            &l,
            &font_mono,
            183.,
            7.,
            274.,
            &columns,
            &[
                "#",
                "Function",
                "Test Point",
                "UUT Output",
                "Std Reading",
                "Rel.Dev",
                "UUT Spec",
                "Verdict",
            ],
        );

        let start = vp * rows_per_page;
        let end = (start + rows_per_page).min(ver_rows.len());
        for (r_off, r) in ver_rows[start..end].iter().enumerate() {
            let row_y = 174.5 - (r_off as f32 * 6.4);
            if r_off % 2 == 1 {
                draw_filled_rect(&l, 10.0, row_y - 1.4, 277.0, 6.0, rgb(0.96, 0.97, 0.99));
            }
            let st = r.post_stats.as_ref().unwrap_or(&r.pre_stats);
            let verdict = r.stage_verdict(st);
            let (uut_raw, std_raw, rel_dev_str) =
                if r.is_skipped() || verdict == crate::ConformanceVerdict::NotTested {
                    ("—".to_string(), "—".to_string(), "—".to_string())
                } else {
                    let (u, s) = r.format_uut_and_standard(st, false);
                    (u, s, format!("{:+.2}", st.mean_ppm))
                };

            l.set_fill_color(rgb(0.08, 0.10, 0.14));
            table_line(
                &l,
                &font_mono,
                row_y + 0.4,
                6.9,
                274.,
                &columns,
                &[
                    &(r.index + 1).to_string(),
                    r.human_function_name(),
                    &r.clean_test_point(false),
                    &uut_raw,
                    &std_raw,
                    &rel_dev_str,
                    &format!("{:.2}", r.spec_ppm),
                    verdict.short_label(),
                ],
            );
        }

        draw_footer(&l, p_num);
    }

    let file = File::create(output_path)?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    writer.flush()?;
    Ok(output_path.to_path_buf())
}

/// Generates a Landscape A4 PDF Calibration Shift / Constants Report from a parsed
/// Fluke 5790A / 5790B `CAL_RPT? ACTIVE|STORED|CONSTS` readout.
pub fn write_5790a_cal_pdf_report(
    report: &pandora_instruments::Fluke5790ACalReport,
    user_tag: &str,
    output_path: &Path,
) -> std::io::Result<PathBuf> {
    if let Some(p) = output_path.parent() {
        if !p.as_os_str().is_empty() && !p.exists() {
            std::fs::create_dir_all(p)?;
        }
    }

    let generated_ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let parsed = &report.parsed;
    let is_consts = !parsed.constants.is_empty() && parsed.shifts.is_empty();
    let rows_per_page = 24usize;
    let data_pages = if is_consts {
        parsed.constants.len().max(1).div_ceil(rows_per_page)
    } else if !parsed.shifts.is_empty() {
        parsed.shifts.len().max(1).div_ceil(rows_per_page)
    } else {
        report.report_text.lines().count().max(1).div_ceil(24)
    };
    let total_pages = data_pages.max(1);

    let title = format!(
        "PANDORA - FLUKE {} CALIBRATION REPORT ({})",
        report.model.to_ascii_uppercase(),
        report.kind.scpi_arg()
    );
    let (doc, page1, layer1) = PdfDocument::new(&title, Mm(297.0), Mm(210.0), "Layer 1");
    let font = doc
        .add_external_font(std::io::Cursor::new(REGULAR))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let font_bold = doc
        .add_external_font(std::io::Cursor::new(BOLD))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let font_mono =
        load_embedded_mono_font(&doc).map_err(|e| std::io::Error::other(e.to_string()))?;

    let draw_footer = |layer: &PdfLayerReference, p_num: usize| {
        draw_line_seg(layer, 10.0, 12.0, 287.0, 12.0, rgb(0.75, 0.78, 0.82), 0.5);
        layer.set_fill_color(rgb(0.35, 0.38, 0.42));
        draw_pdf_text(
            layer,
            &format!(
                "Generated by Pandora | Fluke {} Calibration Report ({}) | {generated_ts} | Page {p_num} of {total_pages}",
                report.model,
                report.kind.scpi_arg()
            ),
            7.5,
            10.0,
            7.5,
            &font,
        );
    };

    let (badge_col, badge_txt) = if is_consts {
        (
            rgb(0.16, 0.46, 0.78),
            format!("{} CONSTANTS", parsed.constants.len()),
        )
    } else if parsed.over_spec_count == 0 {
        (
            rgb(0.13, 0.72, 0.36),
            format!(
                "IN SPEC (MAX {:.1}%)",
                parsed.max_abs_pct_of_spec.unwrap_or(0.0)
            ),
        )
    } else {
        (
            rgb(0.86, 0.18, 0.18),
            format!("OVER SPEC: {}", parsed.over_spec_count),
        )
    };

    let mut cur_page = page1;
    let mut cur_layer = layer1;
    for sp in 0..total_pages {
        if sp > 0 {
            let (np, nl) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
            cur_page = np;
            cur_layer = nl;
        }
        let l = doc.get_page(cur_page).get_layer(cur_layer);

        // Header banner
        draw_filled_rect(&l, 10.0, 188.0, 277.0, 14.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(&l, &title, 11.4, 14.0, 193.5, &font_bold);

        draw_filled_rect(&l, 228.0, 190.5, 55.0, 9.0, badge_col.clone());
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        l.use_text(&badge_txt, 8.0, Mm(231.0), Mm(193.8), &font_bold);

        // Metadata box
        draw_filled_rect(&l, 10.0, 166.0, 277.0, 20.5, rgb(0.95, 0.96, 0.98));
        draw_stroked_rect(&l, 10.0, 166.0, 277.0, 20.5, rgb(0.78, 0.81, 0.86), 0.5);
        l.set_fill_color(rgb(0.10, 0.12, 0.16));
        let tag_suffix = if user_tag.trim().is_empty() {
            String::new()
        } else {
            format!(" [{}]", user_tag.trim())
        };
        let fw_info = if parsed.software_versions.is_empty() {
            "N/A".to_string()
        } else {
            parsed.software_versions.clone()
        };
        draw_pdf_text(
            &l,
            &format!(
                "Instrument: Fluke {} SN {}{}   |   FW: {}   |   Report: {}",
                report.model,
                if report.serial.is_empty() {
                    "N/A"
                } else {
                    report.serial.as_str()
                },
                tag_suffix,
                fw_info,
                if parsed.report_title.is_empty() {
                    report.kind.label()
                } else {
                    parsed.report_title.as_str()
                }
            ),
            8.0,
            13.0,
            181.5,
            &font_bold,
        );
        let dates_summary = if parsed.dates.is_empty() {
            format!(
                "Cal Date: {}   |   Printed: {}   |   Read Time: {:.1} s",
                report.cal_date,
                if parsed.printed_on.is_empty() {
                    "N/A"
                } else {
                    parsed.printed_on.as_str()
                },
                report.elapsed_secs
            )
        } else {
            parsed
                .dates
                .iter()
                .map(|d| format!("{}: {}", d.cal_type, d.active_date_temp))
                .collect::<Vec<_>>()
                .join("  |  ")
        };
        draw_pdf_text(&l, &dates_summary, 7.2, 13.0, 175.0, &font);
        let kpi_line = if is_consts {
            format!(
                "Total Constants: {}   |   Printed: {}   |   Read Time: {:.1} s",
                parsed.constants.len(),
                parsed.printed_on,
                report.elapsed_secs
            )
        } else {
            format!(
                "Total Shift Rows: {}   |   Max |% of Spec|: {:.1}%   |   Over-Spec (>100%): {}   |   Read Time: {:.1} s",
                parsed.shifts.len(),
                parsed.max_abs_pct_of_spec.unwrap_or(0.0),
                parsed.over_spec_count,
                report.elapsed_secs
            )
        };
        draw_pdf_text(&l, &kpi_line, 7.4, 13.0, 169.0, &font);

        // Table header
        let hdr_y = 158.0_f32;
        draw_filled_rect(&l, 10.0, hdr_y, 277.0, 6.2, rgb(0.14, 0.19, 0.27));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));

        if is_consts {
            let cols = [13.0, 62.0, 112.0, 168.0, 210.0, 250.0];
            let hdrs = [
                "Range",
                "Description",
                "Constant Name",
                "ACTIVE",
                "STORED",
                "OLD",
            ];
            for (x, h) in cols.iter().zip(hdrs.iter()) {
                draw_pdf_text(&l, h, 7.4, *x, hdr_y + 1.8, &font_bold);
            }
            let start = sp * rows_per_page;
            let end = (start + rows_per_page).min(parsed.constants.len());
            for (ri, c) in parsed.constants[start..end].iter().enumerate() {
                let row_y = hdr_y - 5.8 - (ri as f32) * 5.8;
                if ri % 2 == 1 {
                    draw_filled_rect(&l, 10.0, row_y - 1.2, 277.0, 5.8, rgb(0.96, 0.97, 0.99));
                }
                l.set_fill_color(rgb(0.10, 0.12, 0.16));
                draw_pdf_text(&l, &c.range, 6.9, cols[0], row_y, &font_mono);
                draw_pdf_text(&l, &c.description, 6.9, cols[1], row_y, &font_mono);
                draw_pdf_text(&l, &c.name, 6.9, cols[2], row_y, &font_mono);
                draw_pdf_text(
                    &l,
                    &format!("{:+.6e}", c.active),
                    6.9,
                    cols[3],
                    row_y,
                    &font_mono,
                );
                draw_pdf_text(
                    &l,
                    &format!("{:+.6e}", c.stored),
                    6.9,
                    cols[4],
                    row_y,
                    &font_mono,
                );
                draw_pdf_text(
                    &l,
                    &format!("{:+.6e}", c.old),
                    6.9,
                    cols[5],
                    row_y,
                    &font_mono,
                );
            }
        } else if !parsed.shifts.is_empty() {
            let cols = [13.0, 62.0, 110.0, 132.0, 178.0, 224.0, 258.0];
            let hdrs = [
                "Range",
                "Frequency / Point",
                "Direct",
                "Shift",
                "90-Day Spec",
                "% of Spec",
                "Status",
            ];
            for (x, h) in cols.iter().zip(hdrs.iter()) {
                draw_pdf_text(&l, h, 7.4, *x, hdr_y + 1.8, &font_bold);
            }
            let start = sp * rows_per_page;
            let end = (start + rows_per_page).min(parsed.shifts.len());
            for (ri, s) in parsed.shifts[start..end].iter().enumerate() {
                let row_y = hdr_y - 5.8 - (ri as f32) * 5.8;
                if ri % 2 == 1 {
                    draw_filled_rect(&l, 10.0, row_y - 1.2, 277.0, 5.8, rgb(0.96, 0.97, 0.99));
                }
                l.set_fill_color(rgb(0.10, 0.12, 0.16));
                draw_pdf_text(&l, &s.range, 6.9, cols[0], row_y, &font_mono);
                draw_pdf_text(&l, &s.frequency, 6.9, cols[1], row_y, &font_mono);
                draw_pdf_text(
                    &l,
                    if s.is_direct_cal { "***" } else { "-" },
                    6.9,
                    cols[2],
                    row_y,
                    &font_mono,
                );
                draw_pdf_text(&l, &s.shift_display, 6.9, cols[3], row_y, &font_mono);
                draw_pdf_text(&l, &s.spec_display, 6.9, cols[4], row_y, &font_mono);
                let (pct_str, st_str, st_col) = match s.pct_of_spec {
                    Some(p) if p.abs() > 100.0 => {
                        (format!("{p:+.1} %"), "OVER", rgb(0.82, 0.14, 0.14))
                    }
                    Some(p) if p.abs() >= 75.0 => {
                        (format!("{p:+.1} %"), "WARN", rgb(0.78, 0.44, 0.04))
                    }
                    Some(p) => (format!("{p:+.1} %"), "PASS", rgb(0.10, 0.56, 0.26)),
                    None => ("-".to_string(), "INFO", rgb(0.38, 0.42, 0.48)),
                };
                draw_pdf_text(&l, &pct_str, 6.9, cols[5], row_y, &font_mono);
                l.set_fill_color(st_col);
                draw_pdf_text(&l, st_str, 6.9, cols[6], row_y, &font_bold);
            }
        } else {
            draw_pdf_text(
                &l,
                "Verbatim Instrument Report",
                7.4,
                13.0,
                hdr_y + 1.8,
                &font_bold,
            );
            let lines: Vec<&str> = report.report_text.lines().collect();
            let start = sp * 24;
            let end = (start + 24).min(lines.len());
            l.set_fill_color(rgb(0.10, 0.12, 0.16));
            for (ri, line) in lines[start..end].iter().enumerate() {
                let row_y = hdr_y - 5.8 - (ri as f32) * 5.8;
                draw_pdf_text(&l, line, 6.8, 13.0, row_y, &font_mono);
            }
        }

        draw_footer(&l, sp + 1);
    }

    let file = File::create(output_path)?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    writer.flush()?;
    Ok(output_path.to_path_buf())
}

/// Generates a Landscape A4 PDF 2D AC Flatness (`Amplitude × Frequency`) Sweep Report.
pub fn write_ac_flatness_pdf_report(
    sweep: &AcFlatnessSweepConfig,
    records: &[AcFlatnessPointRecord],
    calibrator_id: &str,
    primary_meter_id: &str,
    output_path: &Path,
) -> std::io::Result<PathBuf> {
    let actual_path = pandora_transport::resolve_app_path(output_path);
    if let Some(parent) = actual_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let generated_ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let rows_per_page = 24usize;
    let table_pages = records.len().max(1).div_ceil(rows_per_page);
    let total_pages = 2 + table_pages;
    let is_wbv = sweep.is_wideband();
    let title = if is_wbv {
        "DUT OPTION 03 WIDEBAND ACV (WBV) FLATNESS SWEEP REPORT"
    } else {
        "DUT 2D AC FLATNESS (AMPLITUDE x FREQUENCY) SWEEP REPORT"
    };

    let (doc, page1, layer1) = PdfDocument::new(title, Mm(297.0), Mm(210.0), "Layer 1");
    let font = doc
        .add_external_font(std::io::Cursor::new(REGULAR))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let font_bold = doc
        .add_external_font(std::io::Cursor::new(BOLD))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let font_mono =
        load_embedded_mono_font(&doc).map_err(|e| std::io::Error::other(e.to_string()))?;

    let unit_symbol = pandora_instruments::units::display_unit_symbol(&sweep.unit);
    let draw_footer = |layer: &PdfLayerReference, p_num: usize| {
        draw_line_seg(layer, 10.0, 11.5, 287.0, 11.5, rgb(0.75, 0.78, 0.82), 0.5);
        layer.set_fill_color(rgb(0.35, 0.38, 0.42));
        layer.use_text(
            format!(
                "Generated by Pandora | {title} | {generated_ts} | Page {p_num} of {total_pages}"
            ),
            7.2,
            Mm(10.0),
            Mm(7.2),
            &font,
        );
    };

    // Page 1: Deviation vs Frequency Family Scatter Plot
    {
        let l = doc.get_page(page1).get_layer(layer1);
        draw_filled_rect(&l, 0.0, 0.0, 297.0, 210.0, rgb(1.0, 1.0, 1.0));
        draw_filled_rect(&l, 10.0, 189.0, 277.0, 12.5, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(&l, title, 11.2, 14.0, 193.8, &font_bold);

        draw_filled_rect(&l, 10.0, 173.5, 277.0, 13.5, rgb(0.95, 0.97, 0.99));
        draw_stroked_rect(&l, 10.0, 173.5, 277.0, 13.5, rgb(0.78, 0.82, 0.88), 0.5);

        let max_err_ppm = records
            .iter()
            .map(|r| r.error_ppm.abs())
            .fold(0.0_f64, f64::max);
        let max_flat_ppm = records
            .iter()
            .filter_map(|r| r.flatness_vs_ref_ppm.map(f64::abs))
            .fold(0.0_f64, f64::max);
        let max_mdb = records
            .iter()
            .filter(|r| r.error_db.is_finite())
            .map(|r| (r.error_db * 1000.0).abs())
            .fold(0.0_f64, f64::max);

        l.set_fill_color(rgb(0.10, 0.13, 0.18));
        draw_pdf_text(
            &l,
            &format!(
                "Source / UUT: {calibrator_id}   |   Reference Standard: {primary_meter_id} ({})",
                sweep.ref_meter.label()
            ),
            7.8,
            13.0,
            182.0,
            &font_bold,
        );
        draw_pdf_text(
            &l,
            &format!(
                "Function: {} | Amp: {:.4}..{:.4} {unit_symbol} (step {:.4}) | Freq: {:.1}..{:.1} Hz (Ref {:.4} {unit_symbol} @ {:.0} Hz) | Peak |Dev|: {} | Peak |Flatness|: {:+.2} ppm | Peak |Gain|: {:.2} mdB",
                sweep.function,
                sweep.amp_start,
                sweep.amp_stop,
                sweep.amp_step,
                sweep.freq_start_hz,
                sweep.freq_stop_hz,
                sweep.ref_amp,
                sweep.ref_freq_hz,
                RangePointResult::format_rel_ppm_or_pct(max_err_ppm, false, false),
                max_flat_ppm,
                max_mdb,
            ),
            7.0,
            13.0,
            176.4,
            &font,
        );

        let x_left = 29.0_f32;
        let x_right = 284.0_f32;
        let y_bot = 27.0_f32;
        let y_top = 164.0_f32;
        let pw = x_right - x_left;
        let ph = y_top - y_bot;
        draw_filled_rect(&l, x_left, y_bot, pw, ph, rgb(0.995, 0.997, 1.0));

        // Span X-axis frequency scale across configured Start C .. Stop D AND all measured
        // records (including past runs / reruns) so no historical datapoints are clipped or clamped.
        let mut f_min_cfg = sweep.freq_start_hz.min(sweep.freq_stop_hz).max(1.0);
        let mut f_max_cfg = sweep
            .freq_start_hz
            .max(sweep.freq_stop_hz)
            .max(f_min_cfg * 1.05);
        for r in records {
            let f = r.programmed_freq_hz.max(1.0);
            f_min_cfg = f_min_cfg.min(f);
            f_max_cfg = f_max_cfg.max(f);
        }
        if (f_max_cfg - f_min_cfg).abs() < 1e-6 {
            f_min_cfg = (f_min_cfg * 0.9).max(1.0);
            f_max_cfg = f_max_cfg * 1.1 + 1.0;
        }
        let l_min = f_min_cfg.log10();
        let l_max = f_max_cfg.log10().max(l_min + 0.05);

        let mut y_lo = f64::INFINITY;
        let mut y_hi = f64::NEG_INFINITY;
        for r in records {
            y_lo = y_lo.min(r.error_ppm - r.stdev_ppm.abs());
            y_hi = y_hi.max(r.error_ppm + r.stdev_ppm.abs());
        }
        if !y_lo.is_finite() || !y_hi.is_finite() {
            y_lo = -10.0;
            y_hi = 10.0;
        }
        let y_pad = ((y_hi - y_lo) * 0.12).max(1.0);
        y_lo -= y_pad;
        y_hi += y_pad;

        let map_x = |f: f64| -> f32 {
            let lf = f.clamp(f_min_cfg, f_max_cfg).log10();
            x_left + (((lf - l_min) / (l_max - l_min)).clamp(0.0, 1.0) as f32) * pw
        };
        let map_y = |ppm: f64| -> f32 {
            y_bot + (((ppm - y_lo) / (y_hi - y_lo)).clamp(0.0, 1.0) as f32) * ph
        };

        for k in 0..=8 {
            let frac = (k as f64) / 8.0;
            let yv = y_lo + (y_hi - y_lo) * frac;
            let yp = map_y(yv);
            draw_dashed_hline(
                &l,
                x_left,
                x_right,
                yp,
                1.8,
                1.6,
                rgb(0.84, 0.87, 0.92),
                0.35,
            );
            l.set_fill_color(rgb(0.22, 0.26, 0.32));
            draw_pdf_text(
                &l,
                &RangePointResult::format_rel_ppm_or_pct(yv, true, false),
                5.8,
                11.2,
                yp - 0.8,
                &font_mono,
            );
        }
        // Logarithmic decade grid lines + minor ticks (2..9 per decade) matched to Start C .. Stop D
        let max_dec = l_max.ceil() as i32;
        let min_dec = l_min.floor() as i32;
        let format_freq_tick = |f: f64| -> String {
            if f >= 1e6 {
                let m = f / 1e6;
                if (m - m.round()).abs() < 1e-2 {
                    format!("{:.0} MHz", m.round())
                } else {
                    format!("{m:.2} MHz")
                }
            } else if f >= 1e3 {
                let k = f / 1e3;
                if (k - k.round()).abs() < 1e-2 {
                    format!("{:.0} kHz", k.round())
                } else {
                    format!("{k:.1} kHz")
                }
            } else {
                format!("{f:.0} Hz")
            }
        };
        for dec in min_dec..=max_dec {
            let base = 10.0_f64.powi(dec);
            if base >= f_min_cfg && base <= f_max_cfg {
                let xp = map_x(base);
                draw_dashed_vline(&l, xp, y_bot, y_top, 1.8, 1.6, rgb(0.78, 0.82, 0.88), 0.45);
                l.set_fill_color(rgb(0.20, 0.24, 0.30));
                let tick_lbl = format_freq_tick(base);
                let tick_w_mm = face_advance_mm_per_pt(mono_face(), &tick_lbl) * 5.8;
                let tick_x = (xp - tick_w_mm * 0.5).clamp(x_left, 285.5 - tick_w_mm);
                l.use_text(tick_lbl, 5.8, Mm(tick_x), Mm(y_bot - 4.2), &font_mono);
            }
            for m in 2..=9 {
                let fm = base * (m as f64);
                if fm > f_min_cfg && fm < f_max_cfg {
                    let xp = map_x(fm);
                    draw_line_seg(&l, xp, y_bot, xp, y_bot + 2.0, rgb(0.55, 0.60, 0.68), 0.35);
                    draw_line_seg(&l, xp, y_bot, xp, y_top, rgb(0.92, 0.94, 0.97), 0.2);
                }
            }
        }
        // Always label Start C and Stop D boundary ticks cleanly
        for boundary_f in [f_min_cfg, f_max_cfg] {
            let xp = map_x(boundary_f);
            let tick_lbl = format_freq_tick(boundary_f);
            let tick_w_mm = face_advance_mm_per_pt(mono_face(), &tick_lbl) * 5.8;
            let tick_x = (xp - tick_w_mm * 0.5).clamp(x_left, 285.5 - tick_w_mm);
            l.set_fill_color(rgb(0.14, 0.18, 0.24));
            l.use_text(tick_lbl, 5.8, Mm(tick_x), Mm(y_bot - 8.0), &font_mono);
        }
        if y_lo <= 0.0 && y_hi >= 0.0 {
            let y0 = map_y(0.0);
            draw_line_seg(&l, x_left, y0, x_right, y0, rgb(0.25, 0.30, 0.38), 0.7);
        }
        draw_stroked_rect(&l, x_left, y_bot, pw, ph, rgb(0.32, 0.37, 0.45), 0.75);
        l.set_fill_color(rgb(0.12, 0.16, 0.22));
        l.use_text(
            format!(
                "Programmed Frequency (log10: {} .. {})",
                format_freq_tick(f_min_cfg),
                format_freq_tick(f_max_cfg)
            ),
            8.0,
            Mm(x_left + pw * 0.30),
            Mm(15.2),
            &font_bold,
        );
        l.use_text(
            "Deviation from Programmed Amplitude (ppm / %)",
            8.0,
            Mm(x_left),
            Mm(y_top + 2.6),
            &font_bold,
        );

        let palette = [
            rgb(0.06, 0.45, 0.82),
            rgb(0.08, 0.62, 0.34),
            rgb(0.84, 0.44, 0.04),
            rgb(0.58, 0.20, 0.74),
            rgb(0.80, 0.16, 0.24),
            rgb(0.06, 0.56, 0.62),
        ];
        // Connect datapoints per distinct programmed amplitude (across all runs / reruns)
        // with a dashed approximation line before markers so past runs never collide on amp_index.
        let mut by_amp: std::collections::BTreeMap<i64, Vec<&AcFlatnessPointRecord>> =
            std::collections::BTreeMap::new();
        for r in records {
            if !r.is_reference_point {
                let amp_key = (r.programmed_amplitude.abs() * 1e9).round() as i64;
                by_amp.entry(amp_key).or_default().push(r);
            }
        }
        let mut amp_color_idx: std::collections::BTreeMap<i64, usize> =
            std::collections::BTreeMap::new();
        for (color_slot, (amp_key, mut pts)) in by_amp.into_iter().enumerate() {
            amp_color_idx.insert(amp_key, color_slot);
            pts.sort_by(|a, b| a.programmed_freq_hz.total_cmp(&b.programmed_freq_hz));
            let col = palette[color_slot % palette.len()].clone();
            for pair in pts.windows(2) {
                let x0 = map_x(pair[0].programmed_freq_hz);
                let y0 = map_y(pair[0].error_ppm);
                let x1 = map_x(pair[1].programmed_freq_hz);
                let y1 = map_y(pair[1].error_ppm);
                draw_dashed_line_seg(&l, x0, y0, x1, y1, 2.0, 1.4, col.clone(), 0.75);
            }
        }
        for r in records {
            let amp_key = (r.programmed_amplitude.abs() * 1e9).round() as i64;
            let col = if r.is_reference_point {
                rgb(0.10, 0.10, 0.12)
            } else {
                let slot = amp_color_idx.get(&amp_key).copied().unwrap_or(r.amp_index);
                palette[slot % palette.len()].clone()
            };
            let xp = map_x(r.programmed_freq_hz);
            let yp = map_y(r.error_ppm);
            draw_diamond(
                &l,
                xp,
                yp,
                if r.is_reference_point { 1.75 } else { 1.35 },
                col,
            );
        }

        draw_footer(&l, 1);

        // Page 2: Interpolated 2D Surface Chart (log10 Frequency [Start C..Stop D] x Amplitude [Start A..Stop B])
        let (sp, sl) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let ls = doc.get_page(sp).get_layer(sl);
        draw_filled_rect(&ls, 0.0, 0.0, 297.0, 210.0, rgb(1.0, 1.0, 1.0));
        draw_filled_rect(&ls, 10.0, 189.0, 277.0, 12.5, rgb(0.08, 0.12, 0.18));
        ls.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(
            &ls,
            &format!("{title} — 2D INTERPOLATED SURFACE"),
            10.8,
            14.0,
            193.8,
            &font_bold,
        );

        let sx_left = 29.0_f32;
        let sx_right = 258.0_f32;
        let sy_bot = 27.0_f32;
        let sy_top = 176.0_f32;
        let spw = sx_right - sx_left;
        let sph = sy_top - sy_bot;
        draw_filled_rect(&ls, sx_left, sy_bot, spw, sph, rgb(0.96, 0.97, 0.99));

        // Span Y scale across configured Start A .. Stop B AND all measured records (past runs +
        // reruns) so interpolation, markers, and scale coloring use every measured point.
        let mut a_min = sweep.amp_start.min(sweep.amp_stop).abs();
        let mut a_max = sweep.amp_start.max(sweep.amp_stop).abs();
        for r in records {
            let a = r.programmed_amplitude.abs();
            a_min = a_min.min(a);
            a_max = a_max.max(a);
        }
        if (a_max - a_min).abs() < 1e-12 {
            a_min = (a_min * 0.9).max(0.0);
            a_max = a_max * 1.1 + 1e-6;
        }
        // Symmetric bounds [-M, +M] anchored at 0 ppm = green in the exact middle of the scale
        let sym_max = flatness_symmetric_bound_ppm(records);
        let color_scale = sweep.color_scale;

        // Render smooth 20-stop diverging inverse-distance interpolated 2D surface cells over (log10(f), amp)
        if !records.is_empty() {
            let nx = 80usize;
            let ny = 40usize;
            let cw = spw / (nx as f32);
            let ch = sph / (ny as f32);
            let pts_norm: Vec<(f64, f64, f64)> = records
                .iter()
                .map(|r| {
                    let ux = ((r.programmed_freq_hz.clamp(f_min_cfg, f_max_cfg).log10() - l_min)
                        / (l_max - l_min))
                        .clamp(0.0, 1.0);
                    let uy =
                        ((r.programmed_amplitude.abs() - a_min) / (a_max - a_min)).clamp(0.0, 1.0);
                    (ux, uy, r.error_ppm)
                })
                .collect();
            for ix in 0..nx {
                let ux = (ix as f64 + 0.5) / (nx as f64);
                for iy in 0..ny {
                    let uy = (iy as f64 + 0.5) / (ny as f64);
                    let mut w_sum = 0.0_f64;
                    let mut v_sum = 0.0_f64;
                    for &(px, py, val) in &pts_norm {
                        let d2 = (ux - px).powi(2) + (uy - py).powi(2);
                        let w = 1.0 / (d2 + 1.2e-4);
                        w_sum += w;
                        v_sum += w * val;
                    }
                    let val = if w_sum > 0.0 { v_sum / w_sum } else { 0.0 };
                    let u = flatness_ppm_to_ramp_u(val, sym_max, color_scale);
                    let col = high_contrast_flatness_color(u);
                    draw_filled_rect(
                        &ls,
                        sx_left + (ix as f32) * cw,
                        sy_bot + (iy as f32) * ch,
                        cw + 0.08,
                        ch + 0.08,
                        col,
                    );
                }
            }

            // Low-contrast grid overlaid on the 2D surface matching Y (Amplitude) and X (Frequency) scales
            let grid_col = rgb(0.22, 0.25, 0.30);
            for k in 1..8 {
                let frac = (k as f32) / 8.0;
                let yp = sy_bot + frac * sph;
                draw_dashed_hline(&ls, sx_left, sx_right, yp, 1.4, 2.2, grid_col.clone(), 0.25);
            }
            for dec in min_dec..=max_dec {
                let base = 10.0_f64.powi(dec);
                if base > f_min_cfg && base < f_max_cfg {
                    let xp = sx_left + (((base.log10() - l_min) / (l_max - l_min)) as f32) * spw;
                    draw_dashed_vline(&ls, xp, sy_bot, sy_top, 1.4, 2.2, grid_col.clone(), 0.28);
                }
                for m in [2, 5] {
                    let fm = base * (m as f64);
                    if fm > f_min_cfg && fm < f_max_cfg {
                        let xp = sx_left + (((fm.log10() - l_min) / (l_max - l_min)) as f32) * spw;
                        draw_dashed_vline(
                            &ls,
                            xp,
                            sy_bot,
                            sy_top,
                            1.0,
                            3.0,
                            grid_col.clone(),
                            0.18,
                        );
                    }
                }
            }

            // Overlay measured points as crisp dark-outlined markers
            for &(px, py, _) in &pts_norm {
                let cx = sx_left + (px as f32) * spw;
                let cy = sy_bot + (py as f32) * sph;
                draw_diamond(&ls, cx, cy, 0.95, rgb(1.0, 1.0, 1.0));
                draw_diamond(&ls, cx, cy, 0.65, rgb(0.08, 0.10, 0.14));
            }
        }

        // Surface Y-axis (Amplitude: Start A .. Stop B) ticks
        for k in 0..=8 {
            let frac = (k as f64) / 8.0;
            let av = a_min + (a_max - a_min) * frac;
            let yp = sy_bot + (frac as f32) * sph;
            draw_line_seg(
                &ls,
                sx_left - 1.5,
                yp,
                sx_left,
                yp,
                rgb(0.32, 0.37, 0.45),
                0.5,
            );
            ls.set_fill_color(rgb(0.20, 0.24, 0.30));
            draw_pdf_text(
                &ls,
                &format!("{av:.3} {unit_symbol}"),
                5.8,
                10.5,
                yp - 0.8,
                &font_mono,
            );
        }
        // Surface X-axis (log10 Frequency: Start C .. Stop D) ticks + minor ticks
        for dec in min_dec..=max_dec {
            let base = 10.0_f64.powi(dec);
            if base >= f_min_cfg && base <= f_max_cfg {
                let lf = base.log10();
                let xp = sx_left + (((lf - l_min) / (l_max - l_min)) as f32) * spw;
                draw_line_seg(
                    &ls,
                    xp,
                    sy_bot - 1.5,
                    xp,
                    sy_bot,
                    rgb(0.32, 0.37, 0.45),
                    0.5,
                );
                ls.set_fill_color(rgb(0.20, 0.24, 0.30));
                let tick_lbl = format_freq_tick(base);
                let tick_w_mm = face_advance_mm_per_pt(mono_face(), &tick_lbl) * 5.8;
                let tick_x = (xp - tick_w_mm * 0.5).clamp(sx_left, sx_right - tick_w_mm);
                ls.use_text(tick_lbl, 5.8, Mm(tick_x), Mm(sy_bot - 4.4), &font_mono);
            }
            for m in 2..=9 {
                let fm = base * (m as f64);
                if fm > f_min_cfg && fm < f_max_cfg {
                    let xp = sx_left + (((fm.log10() - l_min) / (l_max - l_min)) as f32) * spw;
                    draw_line_seg(
                        &ls,
                        xp,
                        sy_bot,
                        xp,
                        sy_bot + 1.8,
                        rgb(0.35, 0.40, 0.48),
                        0.35,
                    );
                }
            }
        }
        for boundary_f in [f_min_cfg, f_max_cfg] {
            let xp = sx_left + (((boundary_f.log10() - l_min) / (l_max - l_min)) as f32) * spw;
            let tick_lbl = format_freq_tick(boundary_f);
            let tick_w_mm = face_advance_mm_per_pt(mono_face(), &tick_lbl) * 5.8;
            let tick_x = (xp - tick_w_mm * 0.5).clamp(sx_left, sx_right - tick_w_mm);
            ls.set_fill_color(rgb(0.14, 0.18, 0.24));
            ls.use_text(tick_lbl, 5.8, Mm(tick_x), Mm(sy_bot - 8.2), &font_mono);
        }
        draw_stroked_rect(&ls, sx_left, sy_bot, spw, sph, rgb(0.28, 0.33, 0.40), 0.75);

        // 20-interval / 21-tick symmetric diverging colorbar legend on the right (-M .. 0 .. +M)
        let cb_x = 264.0_f32;
        let cb_w = 6.0_f32;
        let cb_steps = 80usize;
        let cb_h = sph / (cb_steps as f32);
        for k in 0..cb_steps {
            let u = (k as f32 + 0.5) / (cb_steps as f32);
            let col = high_contrast_flatness_color(u);
            draw_filled_rect(
                &ls,
                cb_x,
                sy_bot + (k as f32) * cb_h,
                cb_w,
                cb_h + 0.08,
                col,
            );
        }
        draw_stroked_rect(&ls, cb_x, sy_bot, cb_w, sph, rgb(0.28, 0.33, 0.40), 0.55);
        ls.set_fill_color(rgb(0.16, 0.20, 0.26));
        let n_cb_ticks = 20usize; // 21 ticks from 0..=20 (k=10 is exact 0 ppm green)
        for k in 0..=n_cb_ticks {
            let frac = (k as f64) / (n_cb_ticks as f64);
            let val = flatness_ramp_u_to_ppm(frac, sym_max, color_scale);
            let yp = sy_bot + (frac as f32) * sph;
            draw_line_seg(
                &ls,
                cb_x + cb_w,
                yp,
                cb_x + cb_w + 1.4,
                yp,
                rgb(0.25, 0.30, 0.38),
                if k == 10 { 0.7 } else { 0.4 },
            );
            let lbl = RangePointResult::format_rel_ppm_or_pct(val, true, false);
            draw_pdf_text(
                &ls,
                &lbl,
                4.5,
                cb_x + cb_w + 1.9,
                (yp - 0.7).clamp(sy_bot - 1.0, sy_top - 1.0),
                &font_mono,
            );
        }
        let scale_hdr = match color_scale {
            crate::protocol::AcFlatnessColorScale::Linear => "Dev (Lin)",
            crate::protocol::AcFlatnessColorScale::NonLinear => "Dev (NL)",
        };
        draw_pdf_text(&ls, scale_hdr, 5.2, cb_x - 0.5, sy_top + 2.4, &font_bold);

        ls.set_fill_color(rgb(0.12, 0.16, 0.22));
        ls.use_text(
            format!(
                "Programmed Frequency (log10: {} .. {})",
                format_freq_tick(f_min_cfg),
                format_freq_tick(f_max_cfg)
            ),
            8.0,
            Mm(sx_left + spw * 0.26),
            Mm(15.2),
            &font_bold,
        );
        ls.use_text(
            format!(
                "2D Interpolated Deviation Surface (Amplitude [{:.3}..{:.3} {unit_symbol}] vs Frequency [{}..{}])",
                a_min,
                a_max,
                format_freq_tick(f_min_cfg),
                format_freq_tick(f_max_cfg)
            ),
            7.8,
            Mm(sx_left),
            Mm(sy_top + 2.6),
            &font_bold,
        );
        draw_footer(&ls, 2);
    }

    // Pages 3..N: Tabular Data
    for p_idx in 0..table_pages {
        let (np, nl) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let l = doc.get_page(np).get_layer(nl);
        draw_filled_rect(&l, 0.0, 0.0, 297.0, 210.0, rgb(1.0, 1.0, 1.0));
        draw_filled_rect(&l, 10.0, 190.0, 277.0, 11.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(
            &l,
            &format!("{title} — DATA TABLE (PAGE {})", p_idx + 1),
            10.0,
            14.0,
            193.8,
            &font_bold,
        );

        draw_filled_rect(&l, 10.0, 181.5, 277.0, 6.2, rgb(0.16, 0.21, 0.28));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        let columns = [5, 12, 16, 13, 18, 13, 13, 11, 11, 10];
        table_line(
            &l,
            &font_mono,
            183.4,
            6.2,
            274.,
            &columns,
            &[
                "#",
                "Cal Rng",
                "Amplitude",
                "Freq (Hz)",
                "Std Mean",
                "Deviation",
                "Flatness",
                "Gain(mdB)",
                "1-sigma",
                "%Spec",
            ],
        );

        let start = p_idx * rows_per_page;
        let end = (start + rows_per_page).min(records.len());
        for (row_off, r) in records[start..end].iter().enumerate() {
            let ry = 175.4 - (row_off as f32 * 6.5);
            if row_off % 2 == 1 {
                draw_filled_rect(&l, 10.0, ry - 1.4, 277.0, 6.2, rgb(0.96, 0.97, 0.99));
            }
            let rng_h = pandora_instruments::units::human_calibrator_range_label(&r.range_token);
            let dev_s = RangePointResult::format_rel_ppm_or_pct(r.error_ppm, true, false);
            let flat_s = r
                .flatness_vs_ref_ppm
                .map(|fv| RangePointResult::format_rel_ppm_or_pct(fv, true, false))
                .unwrap_or_else(|| "—".to_string());
            let pct_s = r
                .pct_of_spec
                .map(|p| format!("{p:+.1}%"))
                .unwrap_or_else(|| "—".to_string());
            l.set_fill_color(rgb(0.08, 0.10, 0.14));
            table_line(
                &l,
                &font_mono,
                ry + 0.4,
                6.2,
                274.,
                &columns,
                &[
                    &(r.point_index + 1).to_string(),
                    &rng_h,
                    &format!("{:.5} {unit_symbol}", r.programmed_amplitude),
                    &format!("{:.2}", r.programmed_freq_hz),
                    &format!("{:.7} {unit_symbol}", r.measured_mean),
                    &dev_s,
                    &flat_s,
                    &if r.error_db.is_finite() {
                        format!("{:+.3}", r.error_db * 1000.)
                    } else {
                        "—".to_string()
                    },
                    &RangePointResult::format_rel_ppm_or_pct(r.stdev_ppm, false, false),
                    &pct_s,
                ],
            );
        }
        draw_footer(&l, 3 + p_idx);
    }

    let file = File::create(&actual_path)?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    writer.flush()?;
    Ok(actual_path)
}

/// Generates a Landscape A4 PDF Linearity / AC Flatness Sweep Report (`output_path`) featuring:
/// - Page 1: Full-page light-theme vector INL / Flatness chart with physical `-FS..+FS` X-axis,
///   dense reference grid, `±1σ` repeatability error bars with end-caps, and multi-meter traces.
/// - Pages 2..N: Complete recorded step-by-step measurement & THP environment data table.
pub fn write_linearity_pdf_report(
    sweep: &LinearitySweepConfig,
    records: &[LinearityPointRecord],
    calibrator_id: &str,
    primary_meter_id: &str,
    output_path: &Path,
) -> std::io::Result<PathBuf> {
    let actual_path = pandora_transport::resolve_app_path(output_path);
    if let Some(parent) = actual_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let generated_ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let rows_per_page = 24usize;
    let table_pages = records.len().max(1).div_ceil(rows_per_page);
    let total_pages = 1 + table_pages;

    let title = if sweep.function == "ACV" || sweep.function == "ACI" {
        "DUT AC FLATNESS & TRANSFER LINEARITY SWEEP REPORT"
    } else {
        "DUT DAC LINEARITY (BEST-FIT INL) SWEEP REPORT"
    };

    let (doc, page1, layer1) = PdfDocument::new(title, Mm(297.0), Mm(210.0), "Layer 1");
    let font = doc
        .add_external_font(std::io::Cursor::new(REGULAR))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let font_bold = doc
        .add_external_font(std::io::Cursor::new(BOLD))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let font_mono =
        load_embedded_mono_font(&doc).map_err(|e| std::io::Error::other(e.to_string()))?;

    let range_label = pandora_instruments::units::human_calibrator_range_label(&sweep.range_token);
    let unit_symbol = pandora_instruments::units::display_unit_symbol(&sweep.unit);

    let draw_footer = |layer: &PdfLayerReference, p_num: usize| {
        draw_line_seg(layer, 10.0, 11.5, 287.0, 11.5, rgb(0.75, 0.78, 0.82), 0.5);
        layer.set_fill_color(rgb(0.35, 0.38, 0.42));
        draw_pdf_text(
            layer,
            &format!(
                "Linearity & Flatness Metrology Report | {} {} (FS = {} {}) | {} | Page {} of {}",
                sweep.function,
                range_label,
                sweep.full_scale_value,
                unit_symbol,
                generated_ts,
                p_num,
                total_pages
            ),
            7.4,
            10.0,
            7.2,
            &font,
        );
    };

    // Page 1: Dedicated Full-Page Light-Theme Vector INL / Flatness Chart
    {
        let l = doc.get_page(page1).get_layer(layer1);
        draw_filled_rect(&l, 0.0, 0.0, 297.0, 210.0, rgb(1.0, 1.0, 1.0));
        draw_filled_rect(&l, 10.0, 189.0, 277.0, 12.5, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(&l, title, 11.2, 14.0, 193.8, &font_bold);

        draw_filled_rect(&l, 10.0, 173.5, 277.0, 13.5, rgb(0.95, 0.97, 0.99));
        draw_stroked_rect(&l, 10.0, 173.5, 277.0, 13.5, rgb(0.78, 0.82, 0.88), 0.5);

        let peak_inl = records
            .iter()
            .map(|r| r.inl_residual_ppm_fs.abs())
            .fold(0.0_f64, f64::max);
        let (min_inl, max_inl) = if records.is_empty() {
            (0.0, 0.0)
        } else {
            (
                records
                    .iter()
                    .map(|r| r.inl_residual_ppm_fs)
                    .fold(f64::INFINITY, f64::min),
                records
                    .iter()
                    .map(|r| r.inl_residual_ppm_fs)
                    .fold(f64::NEG_INFINITY, f64::max),
            )
        };
        let pp_inl = (max_inl - min_inl).max(0.0);
        let mean_sigma = if records.is_empty() {
            0.0
        } else {
            records.iter().map(|r| r.stdev_ppm_fs).sum::<f64>() / (records.len() as f64)
        };
        let env_txt = records
            .iter()
            .find_map(|r| {
                r.env_temp_c.map(|t| {
                    let rh = r
                        .env_rh_pct
                        .map(|h| format!(", {h:.1}% RH"))
                        .unwrap_or_default();
                    let p = r
                        .env_pressure_hpa
                        .map(|pr| format!(", {pr:.1} hPa"))
                        .unwrap_or_default();
                    format!("{t:.2} C{rh}{p}")
                })
            })
            .or_else(|| {
                records
                    .iter()
                    .find_map(|r| r.meter_temp_c.map(|mt| format!("DMM TEMP {mt:.2} C")))
            })
            .unwrap_or_else(|| "Unmonitored".to_string());

        l.set_fill_color(rgb(0.10, 0.13, 0.18));
        draw_pdf_text(
            &l,
            &format!(
                "Source / UUT: {}   |   Primary Ref DMM: {} (+{} Aux)   |   Env: {}",
                calibrator_id,
                primary_meter_id,
                records.first().map(|r| r.aux_readings.len()).unwrap_or(0),
                env_txt
            ),
            7.6,
            13.0,
            182.0,
            &font_bold,
        );
        draw_pdf_text(
            &l,
            &format!(
                "Function: {} ({})   |   Span: {:.1}%..{:.1}% FS ({} pts, {})   |   NPLC: {:.2}   |   Soak: {:.1}s   |   Kept/Discard: {}/{}   |   Peak |INL|: {:.3} ppm FS   |   p-p INL: {:.3} ppm FS   |   Mean 1-sigma: {:.3} ppm FS",
                sweep.function,
                range_label,
                sweep.start_pct_fs,
                sweep.stop_pct_fs,
                records.len(),
                if sweep.randomized_order { "Randomized" } else { "Sequential" },
                sweep.nplc,
                sweep.soak_secs,
                sweep.samples_per_step.saturating_sub(sweep.reject_first_samples),
                sweep.reject_first_samples,
                peak_inl,
                pp_inl,
                mean_sigma
            ),
            7.1,
            13.0,
            176.4,
            &font,
        );

        let x_left = 28.0_f32;
        let x_right = 284.0_f32;
        let y_bot = 27.0_f32;
        let y_top = 164.0_f32;
        let pw = x_right - x_left;
        let ph = y_top - y_bot;

        draw_filled_rect(&l, x_left, y_bot, pw, ph, rgb(0.995, 0.997, 1.0));

        let fs = sweep.full_scale_value.abs().max(1e-9);
        let mut x_min = (sweep.start_pct_fs.min(sweep.stop_pct_fs) / 100.0) * fs;
        let mut x_max = (sweep.start_pct_fs.max(sweep.stop_pct_fs) / 100.0) * fs;
        if (x_max - x_min).abs() < 1e-12 {
            x_min -= 1.0;
            x_max += 1.0;
        }
        // Keep x-axis strictly within user-defined sweep bounds (no overshoot padding).
        let x_lo = x_min;
        let x_hi = x_max;

        let mut y_lo_data = -0.05_f64;
        let mut y_hi_data = 0.05_f64;
        for r in records {
            let y = r.inl_residual_ppm_fs;
            let sig = r.stdev_ppm_fs.abs();
            y_lo_data = y_lo_data.min(y - sig);
            y_hi_data = y_hi_data.max(y + sig);
            for aux in &r.aux_readings {
                let ay = aux.inl_residual_ppm_fs;
                let asig = aux.stdev_ppm_fs.abs();
                y_lo_data = y_lo_data.min(ay - asig);
                y_hi_data = y_hi_data.max(ay + asig);
            }
        }
        let y_half = crate::RangePointResult::nice_standard_symmetric_bound(
            y_lo_data.abs().max(y_hi_data.abs()),
        );
        let y_lo = -y_half;
        let y_hi = y_half;

        let map_x = |xv: f64| -> f32 {
            x_left + (((xv - x_lo) / (x_hi - x_lo)).clamp(0.0, 1.0) as f32) * pw
        };
        let map_y = |yv: f64| -> f32 {
            y_bot + (((yv - y_lo) / (y_hi - y_lo)).clamp(0.0, 1.0) as f32) * ph
        };

        let n_x_ticks = 10usize;
        for ti in 0..=n_x_ticks {
            let frac = ti as f64 / (n_x_ticks as f64);
            let xv = x_min + frac * (x_max - x_min);
            let xp = map_x(xv);
            draw_line_seg(&l, xp, y_bot, xp, y_top, rgb(0.88, 0.90, 0.94), 0.4);
            draw_line_seg(&l, xp, y_bot - 1.3, xp, y_bot, rgb(0.35, 0.40, 0.48), 0.6);
            l.set_fill_color(rgb(0.20, 0.24, 0.30));
            let lbl = if fs >= 1.0 {
                format!("{xv:+.2}")
            } else {
                format!("{xv:+.4}")
            };
            let tick_w_mm = face_advance_mm_per_pt(mono_face(), &lbl) * 6.8;
            let tick_x = (xp - tick_w_mm * 0.5).clamp(x_left - 2.0, 285.5 - tick_w_mm);
            draw_pdf_text(&l, &lbl, 6.8, tick_x, y_bot - 4.5, &font_mono);
        }

        let n_y_ticks = 8usize;
        for yi in 0..=n_y_ticks {
            let frac = yi as f64 / (n_y_ticks as f64);
            let yv = y_lo + frac * (y_hi - y_lo);
            let yp = map_y(yv);
            let is_zero = yv.abs() < (y_hi - y_lo) * 0.01;
            if is_zero {
                draw_dashed_hline(
                    &l,
                    x_left,
                    x_right,
                    yp,
                    2.2,
                    1.4,
                    rgb(0.28, 0.34, 0.42),
                    0.75,
                );
            } else {
                draw_line_seg(&l, x_left, yp, x_right, yp, rgb(0.88, 0.90, 0.94), 0.4);
            }
            draw_line_seg(&l, x_left - 1.3, yp, x_left, yp, rgb(0.35, 0.40, 0.48), 0.6);
            l.set_fill_color(rgb(0.20, 0.24, 0.30));
            draw_pdf_text(&l, &format!("{yv:+.3}"), 6.8, 11.5, yp - 0.8, &font_mono);
        }

        draw_stroked_rect(&l, x_left, y_bot, pw, ph, rgb(0.32, 0.37, 0.45), 0.75);

        l.set_fill_color(rgb(0.12, 0.16, 0.22));
        draw_pdf_text(
            &l,
            &format!("Nominal Setpoint ({unit_symbol})"),
            8.2,
            x_left + pw * 0.42,
            16.2,
            &font_bold,
        );
        draw_pdf_text(
            &l,
            "Best-Fit INL Residual +/- 1-sigma (ppm of FS)",
            8.0,
            x_left,
            y_top + 2.6,
            &font_bold,
        );

        let trace_colors = [
            rgb(0.06, 0.45, 0.82),
            rgb(0.08, 0.62, 0.34),
            rgb(0.84, 0.44, 0.04),
            rgb(0.58, 0.20, 0.74),
            rgb(0.80, 0.16, 0.24),
            rgb(0.06, 0.56, 0.62),
            rgb(0.45, 0.52, 0.10),
            rgb(0.35, 0.38, 0.46),
        ];

        let mut sorted: Vec<&LinearityPointRecord> = records.iter().collect();
        sorted.sort_by(|a, b| a.nominal.total_cmp(&b.nominal));

        if !sorted.is_empty() {
            let p_col = trace_colors[0].clone();
            let err_col = rgb(0.32, 0.56, 0.84);
            // ~5 linewidths (5 * 0.65 pt = 1.14 mm total width -> ±0.57 mm half-cap), clamped to step spacing
            let cap_mm = (pw / (sorted.len().max(1) as f32) * 0.32).clamp(0.18, 0.57);
            for r in &sorted {
                let xp = map_x(r.nominal);
                let y_mid = r.inl_residual_ppm_fs;
                let sig = r.stdev_ppm_fs.abs();
                if sig > 0.0 {
                    let y_lo_p = map_y(y_mid - sig);
                    let y_hi_p = map_y(y_mid + sig);
                    draw_line_seg(&l, xp, y_lo_p, xp, y_hi_p, err_col.clone(), 0.65);
                    draw_line_seg(
                        &l,
                        xp - cap_mm,
                        y_lo_p,
                        xp + cap_mm,
                        y_lo_p,
                        err_col.clone(),
                        0.65,
                    );
                    draw_line_seg(
                        &l,
                        xp - cap_mm,
                        y_hi_p,
                        xp + cap_mm,
                        y_hi_p,
                        err_col.clone(),
                        0.65,
                    );
                }
            }
            for win in sorted.windows(2) {
                draw_line_seg(
                    &l,
                    map_x(win[0].nominal),
                    map_y(win[0].inl_residual_ppm_fs),
                    map_x(win[1].nominal),
                    map_y(win[1].inl_residual_ppm_fs),
                    p_col.clone(),
                    1.1,
                );
            }
            for r in &sorted {
                draw_diamond(
                    &l,
                    map_x(r.nominal),
                    map_y(r.inl_residual_ppm_fs),
                    1.25,
                    p_col.clone(),
                );
            }
        }

        let aux_cnt = sorted.first().map(|r| r.aux_readings.len()).unwrap_or(0);
        let mut legend_entries: Vec<(String, Color)> = vec![(
            format!("Primary ({primary_meter_id})"),
            trace_colors[0].clone(),
        )];
        for ai in 0..aux_cnt {
            let col = trace_colors[(ai + 1) % trace_colors.len()].clone();
            let mut aux_pts: Vec<(f64, f64, f64)> = Vec::new();
            let mut aux_lbl = format!("Aux #{}", ai + 1);
            for r in &sorted {
                if let Some(ar) = r.aux_readings.get(ai) {
                    aux_lbl = ar.label.clone();
                    aux_pts.push((r.nominal, ar.inl_residual_ppm_fs, ar.stdev_ppm_fs.abs()));
                }
            }
            for &(xv, yv, sig) in &aux_pts {
                if sig > 0.0 {
                    let xp = map_x(xv);
                    let y0 = map_y(yv - sig);
                    let y1 = map_y(yv + sig);
                    draw_line_seg(&l, xp, y0, xp, y1, col.clone(), 0.5);
                }
            }
            for win in aux_pts.windows(2) {
                draw_line_seg(
                    &l,
                    map_x(win[0].0),
                    map_y(win[0].1),
                    map_x(win[1].0),
                    map_y(win[1].1),
                    col.clone(),
                    0.95,
                );
            }
            for &(xv, yv, _) in &aux_pts {
                draw_diamond(&l, map_x(xv), map_y(yv), 1.05, col.clone());
            }
            legend_entries.push((aux_lbl, col));
        }

        let mut lx = 122.0_f32;
        for (lbl, col) in legend_entries.iter().take(5) {
            draw_line_seg(&l, lx, y_top + 3.6, lx + 5.0, y_top + 3.6, col.clone(), 1.3);
            draw_diamond(&l, lx + 2.5, y_top + 3.6, 1.0, col.clone());
            l.set_fill_color(rgb(0.14, 0.18, 0.24));
            let mut short = lbl.clone();
            if short.len() > 22 {
                short = short.chars().take(22).collect();
            }
            l.use_text(short, 6.9, Mm(lx + 6.2), Mm(y_top + 2.6), &font);
            lx += 33.0;
        }

        draw_footer(&l, 1);
    }

    // Pages 2..N: Complete Recorded Linearity Sweep Data Table
    for tp in 0..table_pages {
        let (pg, ly) = doc.add_page(Mm(297.0), Mm(210.0), "Layer 1");
        let l = doc.get_page(pg).get_layer(ly);
        draw_filled_rect(&l, 0.0, 0.0, 297.0, 210.0, rgb(1.0, 1.0, 1.0));
        draw_filled_rect(&l, 10.0, 190.0, 277.0, 11.0, rgb(0.08, 0.12, 0.18));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(
            &l,
            &format!(
                "RECORDED LINEARITY SWEEP DATA — {} {} ({} STEPS)",
                sweep.function,
                range_label,
                records.len()
            ),
            10.2,
            14.0,
            193.8,
            &font_bold,
        );

        draw_filled_rect(&l, 10.0, 181.0, 277.0, 6.2, rgb(0.16, 0.21, 0.28));
        l.set_fill_color(rgb(1.0, 1.0, 1.0));
        let columns = [5, 5, 9, 17, 19, 13, 13, 11, 9, 21];
        table_line(
            &l,
            &font_mono,
            183.,
            6.9,
            274.,
            &columns,
            &[
                "Step",
                "Ord",
                "% FS",
                "Nominal",
                "Measured Mean",
                "Raw ppmFS",
                "INL ppmFS",
                "1-sig ppm",
                "Kept",
                "DMM / Lab THP",
            ],
        );

        let start = tp * rows_per_page;
        let end = (start + rows_per_page).min(records.len());
        for (r_off, r) in records[start..end].iter().enumerate() {
            let row_y = 174.5 - (r_off as f32 * 6.4);
            if r_off % 2 == 1 {
                draw_filled_rect(&l, 10.0, row_y - 1.4, 277.0, 6.0, rgb(0.96, 0.97, 0.99));
            }
            let thp = match (r.env_temp_c, r.env_rh_pct, r.meter_temp_c) {
                (Some(et), Some(rh), _) => format!("{et:.2}C {rh:.1}%RH"),
                (Some(et), None, _) => format!("Lab {et:.2}C"),
                (None, _, Some(mt)) => format!("DMM {mt:.2}C"),
                _ => "-".to_string(),
            };
            let row_unit = pandora_instruments::units::display_unit_symbol(&r.unit);
            l.set_fill_color(rgb(0.08, 0.10, 0.14));
            table_line(
                &l,
                &font_mono,
                row_y + 0.4,
                6.7,
                274.,
                &columns,
                &[
                    &(r.step_index + 1).to_string(),
                    &(r.sweep_order_index + 1).to_string(),
                    &format!("{:+.1}%", r.pct_full_scale),
                    &format!("{:+.7} {row_unit}", r.nominal),
                    &format!("{:+.8} {row_unit}", r.measured_mean),
                    &format!("{:+.3}", r.raw_error_ppm_fs),
                    &format!("{:+.3}", r.inl_residual_ppm_fs),
                    &format!("{:.3}", r.stdev_ppm_fs),
                    &r.kept_samples.to_string(),
                    &thp,
                ],
            );
        }

        draw_footer(&l, tp + 2);
    }

    let file = File::create(&actual_path)?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    writer.flush()?;
    Ok(actual_path)
}

/// Embedded Markdown source for the Pandora Protocol Spell (`.pps`) Language & Formatting Guide.
pub const PROTOCOL_SPELL_GUIDE_MD: &str = include_str!("../../../docs/PROTOCOL_SPELL_GUIDE.md");

/// Generates a multi-page A4 Portrait PDF copy of the Pandora Protocol Spell (`.pps`)
/// Language & Formatting Guide (with syntax tables, loops, gates, macros, and examples).
pub fn write_protocol_spell_guide_pdf(path: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let (doc, page1, layer1) = PdfDocument::new(
        "Pandora Protocol Spell (.pps) Language & Formatting Guide",
        Mm(210.0),
        Mm(297.0),
        "Layer 1",
    );
    let font_reg = doc
        .add_builtin_font(BuiltinFont::Helvetica)
        .map_err(|e| e.to_string())?;
    let font_bold = doc
        .add_builtin_font(BuiltinFont::HelveticaBold)
        .map_err(|e| e.to_string())?;
    let font_mono = doc
        .add_builtin_font(BuiltinFont::Courier)
        .map_err(|e| e.to_string())?;

    let mut cur_layer = doc.get_page(page1).get_layer(layer1);
    let mut page_num = 1usize;

    let draw_page_chrome = |layer: &PdfLayerReference, pno: usize| {
        draw_filled_rect(layer, 0.0, 0.0, 210.0, 297.0, rgb(1.0, 1.0, 1.0));
        draw_filled_rect(layer, 10.0, 276.0, 190.0, 13.0, rgb(0.08, 0.12, 0.18));
        layer.set_fill_color(rgb(1.0, 1.0, 1.0));
        draw_pdf_text(
            layer,
            "PANDORA PROTOCOL SPELL (.pps) — LANGUAGE & FORMATTING GUIDE",
            10.2,
            14.0,
            281.0,
            &font_bold,
        );
        layer.set_fill_color(rgb(0.35, 0.40, 0.48));
        draw_pdf_text(
            layer,
            &format!("Pandora Metrology Suite • Page {pno}"),
            7.2,
            14.0,
            9.5,
            &font_reg,
        );
    };

    draw_page_chrome(&cur_layer, page_num);
    let mut y = 269.0_f32;
    let mut in_code = false;

    for raw_line in PROTOCOL_SPELL_GUIDE_MD.lines() {
        let trimmed = raw_line.trim_end();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            y -= 2.2;
            continue;
        }
        let needed_h = if trimmed.starts_with("# ") {
            9.0
        } else if trimmed.starts_with("## ") {
            7.5
        } else if trimmed.starts_with("### ") {
            6.2
        } else if in_code {
            4.0
        } else {
            4.6
        };
        if y - needed_h < 18.0 {
            page_num += 1;
            let (np, nl) = doc.add_page(Mm(210.0), Mm(297.0), "Layer 1");
            cur_layer = doc.get_page(np).get_layer(nl);
            draw_page_chrome(&cur_layer, page_num);
            y = 269.0;
        }
        if trimmed.is_empty() {
            y -= 3.0;
            continue;
        }
        if trimmed == "---" {
            draw_line_seg(&cur_layer, 14.0, y, 196.0, y, rgb(0.75, 0.80, 0.86), 0.5);
            y -= 4.0;
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            cur_layer.set_fill_color(rgb(0.08, 0.14, 0.24));
            draw_pdf_text(&cur_layer, h1, 13.0, 14.0, y, &font_bold);
            y -= 8.0;
        } else if let Some(h2) = trimmed.strip_prefix("## ") {
            y -= 1.5;
            cur_layer.set_fill_color(rgb(0.10, 0.24, 0.44));
            draw_pdf_text(&cur_layer, h2, 10.6, 14.0, y, &font_bold);
            y -= 6.2;
        } else if let Some(h3) = trimmed.strip_prefix("### ") {
            cur_layer.set_fill_color(rgb(0.16, 0.22, 0.30));
            draw_pdf_text(&cur_layer, h3, 9.2, 14.0, y, &font_bold);
            y -= 5.2;
        } else if in_code {
            draw_filled_rect(&cur_layer, 14.0, y - 1.2, 182.0, 4.0, rgb(0.95, 0.96, 0.98));
            cur_layer.set_fill_color(rgb(0.12, 0.16, 0.22));
            let clipped: String = trimmed.chars().take(102).collect();
            draw_pdf_text(&cur_layer, &clipped, 7.0, 16.0, y, &font_mono);
            y -= 3.9;
        } else {
            let clean = trimmed.replace("**", "").replace('`', "").replace("`", "");
            cur_layer.set_fill_color(rgb(0.16, 0.20, 0.26));
            let font_use = if clean.starts_with('|') {
                &font_mono
            } else {
                &font_reg
            };
            let pt_sz = if clean.starts_with('|') { 6.6 } else { 8.0 };
            let max_chars = if clean.starts_with('|') { 108 } else { 106 };
            let mut rem = clean.as_str();
            while !rem.is_empty() {
                if y < 18.0 {
                    page_num += 1;
                    let (np, nl) = doc.add_page(Mm(210.0), Mm(297.0), "Layer 1");
                    cur_layer = doc.get_page(np).get_layer(nl);
                    draw_page_chrome(&cur_layer, page_num);
                    y = 269.0;
                }
                let take_bytes = rem
                    .char_indices()
                    .nth(max_chars)
                    .map(|(idx, _)| idx)
                    .unwrap_or(rem.len());
                let split_at = if take_bytes < rem.len() {
                    rem[..take_bytes]
                        .rfind(' ')
                        .filter(|&p| p > max_chars / 2)
                        .unwrap_or(take_bytes)
                } else {
                    take_bytes
                };
                let chunk = rem[..split_at].trim_end();
                draw_pdf_text(&cur_layer, chunk, pt_sz, 14.0, y, font_use);
                y -= if clean.starts_with('|') { 3.8 } else { 4.3 };
                rem = rem[split_at..].trim_start();
            }
        }
    }

    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut writer = std::io::BufWriter::new(file);
    doc.save(&mut writer).map_err(|e| e.to_string())?;
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CalibrationPhase, SampleBurstStats};

    fn sample_burst(offset_ppm: f64, with_outlier: bool) -> SampleBurstStats {
        let mut rdgs = vec![
            10.0 * (1.0 + (offset_ppm + 12.0) * 1e-6),
            10.0 * (1.0 + (offset_ppm + 6.0) * 1e-6),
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
        SampleBurstStats::compute_with_discard(10.0, rdgs, 2, Some(1.0))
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
            nominal_setpoint: Some(10.0),
            nominal: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_freq_hz: None,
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
            spec_source: "UNCERT?".to_string(),
            skipped_reason: None,
            env_temp_c: Some(23.12),
            env_rh_pct: Some(44.5),
            env_pressure_hpa: Some(1013.2),
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 0,
            env_temp_samples_c: Vec::new(),
            env_rh_samples_pct: Vec::new(),
            env_pressure_samples_hpa: Vec::new(),
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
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
    fn pdf_certificate_multipage_and_separate_as_found_as_returned() {
        let results: Vec<_> = (0..40).map(make_result).collect();
        let config = RunConfiguration {
            perform_adjustment: true,
            discard_first_readings: 2,
            ..Default::default()
        };
        let dir = std::env::temp_dir().join("cal5700_pdf_stage_split_test");
        let _ = std::fs::remove_dir_all(&dir);
        let pdf_path = dir.join("cal5700_as_found_test.pdf");
        let written = generate_pdf_reports_for_session(
            &results,
            &config,
            "FLUKE 5720A SN 0000100",
            "HP3458A",
            &pdf_path,
        )
        .unwrap();
        assert_eq!(
            written.len(),
            2,
            "Should write separate As-Found and As-Returned PDFs"
        );
        assert!(written[0]
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .ends_with("_full.pdf"));
        assert!(written[1]
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .ends_with("_full.pdf"));
        for p in &written {
            let contents = std::fs::read(p).unwrap();
            assert!(contents.starts_with(b"%PDF-"));
            assert!(contents.len() > 25_000);
            let text = String::from_utf8_lossy(&contents);
            assert!(text.contains("%%EOF"));
            let page_count =
                text.matches("/Type/Page").count() + text.matches("/Type /Page").count();
            assert!(page_count >= 13);
        }
        let (summary_p, full_p) = generate_dual_stage_pdf_reports(
            &results,
            &config,
            "FLUKE 5720A SN 0000100",
            "HP3458A",
            CertificateStage::AsFound,
            &pdf_path,
        )
        .unwrap();
        assert_eq!(
            summary_p.file_name().and_then(|s| s.to_str()),
            Some("cal5700_as_found_test_summary.pdf")
        );
        assert_eq!(
            full_p.file_name().and_then(|s| s.to_str()),
            Some("cal5700_as_found_test_full.pdf")
        );
        assert!(summary_p.exists() && full_p.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn csv_lists_superseded_stages_as_marked_rows_and_new_columns() {
        let mut row = make_result(0);
        row.point_id = "DCV_R1_1e1_0.000HZ".into();
        row.run_id = Some("run-2".into());
        row.attempt = Some(2);
        row.readback_at = Some(row.completed_at);
        row.failed_attempts = vec![crate::protocol::FailedAttempt {
            attempt: 1,
            failed_at: row.completed_at,
            reason: "read timeout, retried".into(),
        }];
        let old_at = row.completed_at - chrono::Duration::minutes(30);
        row.superseded_post = vec![SupersededPostStage {
            completed_at: old_at,
            run_id: Some("run-1".into()),
            attempt: Some(1),
            stats: sample_burst(7.5, false),
            grade: SpecGrade::Weak,
            pct_of_spec: 50.0,
            tur: None,
        }];
        let plain = make_result(1);
        let dir = std::env::temp_dir().join("pandora_csv_superseded_test");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("r.csv");
        export_results_csv(&[row, plain], &path).unwrap();
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\r\n", "\n");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "header, row, its superseded row, next row");
        let header: Vec<&str> = lines[0].split(',').collect();
        assert_eq!(
            &header[43..],
            [
                "row_kind",
                "point_id",
                "run_id",
                "attempt",
                "readback_at_utc",
                "failed_attempts",
                "source_footprint_id",
                "reference_footprint_id",
                "interconnect_footprint_ids",
                "auxiliary_footprint_ids",
                "evaluation_profile"
            ]
        );
        assert!(lines[1].contains(",result,DCV_R1_1e1_0.000HZ,run-2,2,"));
        assert!(lines[1].contains("try 1 at"));
        assert!(
            lines[1].contains("\"read timeout, retried\"")
                || lines[1].contains("read timeout, retried")
        );
        assert!(lines[2].contains(",superseded,DCV_R1_1e1_0.000HZ,run-1,1,"));
        assert!(lines[2].contains(&old_at.to_rfc3339()));
        assert!(lines[3].contains(",result,"));
        let _ = std::fs::remove_dir_all(&dir);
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
        assert_eq!(csv_content.lines().count(), 4);

        let json_path = dir.join("results.json");
        export_results_json(&results, &config, &json_path).unwrap();
        let json_content = std::fs::read_to_string(&json_path).unwrap();
        let parsed: JsonBundle = serde_json::from_str(&json_content).unwrap();
        assert_eq!(parsed.total_points, 2);
        assert_eq!(parsed.results.len(), 2);
        assert_eq!(parsed.results[0].range_token, r0.range_token);
    }

    #[test]
    fn export_results_csv_protects_formula_prefixed_text_cells_while_leaving_numeric_columns_unchanged(
    ) {
        let mut r = make_result(0);
        r.nominal = -10.0;
        r.pre_stats =
            SampleBurstStats::compute(-10.0, vec![-10.000_05, -10.000_05, -10.000_05, -10.000_05]);
        r.notes = "=HYPERLINK(\"http://192.0.2.1\",\"click\")".to_string();
        r.annotation = Some("+cmd|' /C calc'!A0".to_string());
        r.spec_source = "@SUM(1,2)".to_string();
        r.skipped_reason = None;
        r.run_id = Some("=1+1".to_string());

        let mut r_skip = make_result(1);
        r_skip.skipped_reason = Some("-1+1".to_string());

        let dir = std::env::temp_dir().join("pandora_results_csv_formula_test");
        let _ = std::fs::remove_dir_all(&dir);
        let csv_path = dir.join("results.csv");
        export_results_csv(&[r, r_skip], &csv_path).unwrap();
        let text = std::fs::read_to_string(&csv_path).unwrap();
        let data_line = text.lines().nth(1).expect("measured data row");
        let skip_line = text.lines().nth(2).expect("skipped data row");

        // Every formula-prefixed text cell is neutralized with a leading apostrophe:
        assert!(data_line.contains("'=HYPERLINK("));
        assert!(data_line.contains("'+cmd|' /C calc'!A0"));
        assert!(data_line.contains("'@SUM(1,2)"));
        assert!(skip_line.contains("'-1+1"));
        assert!(data_line.contains("'=1+1"));
        // True numeric columns remain unprefixed numbers (including negative nominal & mean):
        assert!(data_line.contains(",-10,"));
        assert!(data_line.contains(",-10.00005,"));
        assert!(!data_line.contains(",'-10,"));
        assert!(!data_line.contains(",'-10.00005,"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hfl_tier_sample_rejection_and_unadjusted_single_pdf_report() {
        use crate::manual_specs::{
            meter_3458a_uncertainty_for_tier, CalInterval, Meter3458ARefTier,
        };

        // 1. 3458A HFL (2 ppm/yr) < Opt 002 (4 ppm/yr) < Standard (8 ppm/yr) on 10 V DCV 1-Year
        let u_std = meter_3458a_uncertainty_for_tier(
            "DCV",
            10.0,
            0.0,
            CalInterval::Year1,
            Meter3458ARefTier::Standard,
            None,
        )
        .unwrap();
        let u_opt = meter_3458a_uncertainty_for_tier(
            "DCV",
            10.0,
            0.0,
            CalInterval::Year1,
            Meter3458ARefTier::Opt002,
            None,
        )
        .unwrap();
        let u_hfl = meter_3458a_uncertainty_for_tier(
            "DCV",
            10.0,
            0.0,
            CalInterval::Year1,
            Meter3458ARefTier::Hfl,
            None,
        )
        .unwrap();
        assert!(
            u_hfl < u_opt && u_opt < u_std,
            "Expected HFL ({u_hfl}) < Opt002 ({u_opt}) < Std ({u_std})"
        );

        // 2. Reject first 500 of 600 samples (e.g. 1 A self-heating transient)
        let mut raw = Vec::with_capacity(600);
        for i in 0..500 {
            raw.push(1.0 + (80.0 - 0.15 * i as f64) * 1e-6);
        }
        for _ in 500..600 {
            raw.push(1.0 + 2.0e-6); // settled at +2.0 ppm
        }
        let stats = crate::SampleBurstStats::compute_with_discard(1.0, raw, 500, Some(3.1));
        assert_eq!(stats.discarded_readings.len(), 500);
        assert_eq!(stats.readings.len(), 100);
        assert!((stats.mean_ppm - 2.0).abs() < 1e-6);
        assert!(stats.full_meas_uncert_ppm.unwrap() >= 3.1);

        // 3. Unadjusted (As-Found only) session writes ONLY 1 PDF, with Resistance human label & UUT Output
        let mut r = make_result(0);
        r.function = "OHM".to_string();
        r.nominal_setpoint = Some(1900.0);
        r.nominal = 1899.8747;
        r.unit = "OHM".to_string();
        r.pre_stats = crate::SampleBurstStats::compute_with_discard(
            1899.8747,
            vec![1899.8490, 1899.8488, 1899.8491],
            0,
            Some(2.2),
        );
        r.post_stats = None;
        r.post_grade = None;
        r.pct_of_spec_post = None;
        assert_eq!(r.human_function_name(), "Resistance");
        assert_eq!(r.clean_test_point(true), "1.9 kOhm");
        let (uut_s, std_s) = r.format_uut_and_standard(&r.pre_stats, true);
        assert!(uut_s.contains("1.899875 kOhm"), "Got uut_s={uut_s}");
        assert!(std_s.contains("1.899849 kOhm"), "Got std_s={std_s}");
        let dmm_u = r.measurement_uncert_ppm(&r.pre_stats).unwrap();
        let tot_u = r.total_uncertainty_ppm(&r.pre_stats);
        assert!(
            (tot_u - r.spec_ppm.hypot(dmm_u)).abs() < 1e-9,
            "Total Uncertainty must equal RSS(UUT Spec, DMM Uncert)"
        );

        let dir = std::env::temp_dir().join("cal5700_pdf_single_asfound_test");
        let _ = std::fs::remove_dir_all(&dir);
        let written = generate_pdf_reports_for_session(
            &[r],
            &RunConfiguration::default(),
            "FLUKE 5720A SN 0000100",
            "HP3458A",
            &dir.join("cal5700_as_found_only.pdf"),
        )
        .unwrap();
        assert_eq!(
            written.len(),
            1,
            "As-Found only run must NOT emit an empty As-Returned PDF"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calcheck_pdf_report_with_history_and_attached_results() {
        use pandora_instruments::fluke5700::CalCheckShiftEntry;
        let summary = CalCheckSummary {
            captured_at_utc: "2026-12-07T07:50:00Z".to_string(),
            model: "Fluke5720A".to_string(),
            serial: "0000100".to_string(),
            firmware: "1.4".to_string(),
            cal_date: "15 MAY 25".to_string(),
            zero_date: "06 DEC 26".to_string(),
            cal_days: 205,
            cal_temp_c: 23.18,
            raw_report: "DC11V, +0.35\nOHM10K, -0.22".to_string(),
            shifts: vec![
                CalCheckShiftEntry {
                    constant_or_range: "DC11V".to_string(),
                    shift_ppm_or_val: 0.35,
                    raw_line: "DC11V, +0.35".to_string(),
                    ..Default::default()
                },
                CalCheckShiftEntry {
                    constant_or_range: "OHM10K".to_string(),
                    shift_ppm_or_val: -0.22,
                    raw_line: "OHM10K, -0.22".to_string(),
                    ..Default::default()
                },
            ],
            faults: Vec::new(),
            history_csv_path: None,
            report_title: String::new(),
            report_txt_path: None,
            is_cal_report: false,
        };
        let history = vec![
            CalCheckHistoryRow {
                captured_at_utc: "2026-11-01T00:00:00Z".to_string(),
                model: "Fluke5720A".to_string(),
                serial: "0000100".to_string(),
                firmware: "1.4".to_string(),
                cal_date: "15 MAY 25".to_string(),
                zero_date: "01 NOV 26".to_string(),
                cal_days: 170,
                cal_temp_c: 23.05,
                constant_or_range: "DC11V".to_string(),
                shift_ppm_or_val: 0.18,
                fault_count: 0,
            },
            CalCheckHistoryRow {
                captured_at_utc: "2026-12-07T07:50:00Z".to_string(),
                model: "Fluke5720A".to_string(),
                serial: "0000100".to_string(),
                firmware: "1.4".to_string(),
                cal_date: "15 MAY 25".to_string(),
                zero_date: "06 DEC 26".to_string(),
                cal_days: 205,
                cal_temp_c: 23.18,
                constant_or_range: "DC11V".to_string(),
                shift_ppm_or_val: 0.35,
                fault_count: 0,
            },
        ];
        let attached = vec![make_result(0)];
        let dir = std::env::temp_dir().join("cal5700_calcheck_pdf_test");
        let _ = std::fs::remove_dir_all(&dir);
        let out_pdf = write_calcheck_pdf_report(
            &summary,
            &history,
            Some(&attached),
            &dir.join("calcheck_report.pdf"),
        )
        .unwrap();
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&bytes).contains("%%EOF"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn linearity_pdf_report_renders_vector_chart_and_table() {
        let sweep = LinearitySweepConfig::default();
        let mut records = Vec::new();
        for i in 0..=10 {
            let pct = -100.0 + (i as f64) * 20.0;
            let nom = (pct / 100.0) * 10.0;
            let inl = 0.08 * (nom / 10.0 * std::f64::consts::PI).sin();
            records.push(LinearityPointRecord {
                step_index: i,
                sweep_order_index: i,
                completed_at: Utc::now(),
                function: "DCV".to_string(),
                range_token: "DC11V".to_string(),
                pct_full_scale: pct,
                nominal: nom,
                unit: "V".to_string(),
                freq_hz: 0.0,
                measured_mean: nom + inl * 1e-5,
                measured_median: nom + inl * 1e-5,
                raw_error_ppm_fs: inl,
                inl_residual_ppm_fs: inl,
                stdev_ppm_fs: 0.025,
                kept_samples: 12,
                discarded_samples: 4,
                meter_temp_c: Some(36.4),
                env_temp_c: Some(23.15),
                env_rh_pct: Some(44.2),
                env_pressure_hpa: Some(1012.8),
                aux_readings: Vec::new(),
                raw_readings: Vec::new(),
                discarded_readings: Vec::new(),
                annotation: None,
                spec_ppm: None,
                ref_uncert_ppm: None,
                tur: None,
                pct_of_spec: None,
                grade: None,
                spec_source: None,
                capture_context: None,
            });
        }
        let dir = std::env::temp_dir().join("cal5700_linearity_pdf_test");
        let _ = std::fs::remove_dir_all(&dir);
        let out_pdf = write_linearity_pdf_report(
            &sweep,
            &records,
            "Fluke 5720A SN 0000100",
            "HP 3458A Opt 002",
            &dir.join("linearity_report.pdf"),
        )
        .unwrap();
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&bytes).contains("%%EOF"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pdf_and_csv_render_omega_symbol_and_trimmed_nominal() {
        let mut r_ohm = make_result(0);
        r_ohm.function = "OHM".to_string();
        r_ohm.range_token = "OHM10K".to_string();
        r_ohm.point_label = "10 kOhm".to_string();
        r_ohm.nominal_setpoint = Some(10_000.0);
        r_ohm.nominal = 10_000.0;
        r_ohm.unit = "OHM".to_string();
        r_ohm.pre_stats = SampleBurstStats::compute_with_discard(
            10_000.0,
            vec![10_000.01, 10_000.02, 10_000.00],
            0,
            Some(2.0),
        );
        r_ohm.post_stats = None;
        r_ohm.post_grade = None;
        r_ohm.pct_of_spec_post = None;

        let mut r_dcv = make_result(1);
        r_dcv.function = "DCV".to_string();
        r_dcv.range_token = "DC11V".to_string();
        r_dcv.point_label = "10 V".to_string();
        r_dcv.nominal_setpoint = Some(10.0);
        r_dcv.nominal = 10.000001;
        r_dcv.unit = "V".to_string();
        r_dcv.pre_stats = SampleBurstStats::compute_with_discard(
            10.000001,
            vec![10.000002, 10.000001, 10.000000],
            0,
            Some(1.0),
        );
        r_dcv.post_stats = None;
        r_dcv.post_grade = None;
        r_dcv.pct_of_spec_post = None;

        let results = vec![r_ohm, r_dcv];
        let config = RunConfiguration::default();
        let dir = std::env::temp_dir().join("cal5700_pdf_omega_symbol_test");
        let _ = std::fs::remove_dir_all(&dir);

        let csv_path = dir.join("omega_results.csv");
        export_results_csv(&results, &csv_path).unwrap();
        let csv_content = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv_content.contains("10 kΩ"));
        assert!(csv_content.contains(",Ω,"));
        assert!(csv_content.contains(",10.000001,"));

        let pdf_path = dir.join("omega_report.pdf");
        generate_pdf_report(
            &results,
            &config,
            "FLUKE 5720A SN 0000100",
            "HP3458A",
            &pdf_path,
        )
        .unwrap();
        let bytes = std::fs::read(&pdf_path).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let pdf_lossy = String::from_utf8_lossy(&bytes);
        assert!(pdf_lossy.contains("%%EOF"));
        assert!(!pdf_lossy.contains("/Symbol"));
        let document = lopdf::Document::load_mem(&bytes).unwrap();
        let mut maps = 0;
        for obj in document.objects.values() {
            if let Ok(reference) = obj
                .as_dict()
                .and_then(|d| d.get(b"ToUnicode"))
                .and_then(|v| v.as_reference())
            {
                maps += 1;
                let stream = document.get_object(reference).unwrap().as_stream().unwrap();
                let data = stream
                    .decompressed_content()
                    .unwrap_or_else(|_| stream.content.clone());
                let cmap = String::from_utf8(data).unwrap();
                assert!(cmap.to_lowercase().contains("<03a9>"));
                let mut remaining = 0;
                for line in cmap.lines() {
                    if let Some(n) = line.trim().strip_suffix(" beginbfchar") {
                        remaining = n.parse::<usize>().unwrap();
                        assert!((1..=100).contains(&remaining));
                    } else if remaining > 0 {
                        let dest = line
                            .split_whitespace()
                            .nth(1)
                            .unwrap()
                            .trim_matches(['<', '>']);
                        assert_eq!(dest.len(), 4);
                        assert!(char::from_u32(u32::from_str_radix(dest, 16).unwrap()).is_some());
                        remaining -= 1;
                    }
                }
                assert_eq!(remaining, 0);
            }
        }
        assert!(maps >= 3);
        assert_eq!(pdf_text("100 Ω ± 5 μΩ 𝕚"), r"100 Ω ± 5 µΩ \u{1d55a}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v062_pdf_zero_units_over500ppm_pct_cal_range_and_ac_flatness_report() {
        let mut r_zero = make_result(0);
        r_zero.function = "DCV".to_string();
        r_zero.range_token = "DC220MV".to_string();
        r_zero.point_label = "0 V (Locked DC220MV)".to_string();
        r_zero.nominal_setpoint = Some(0.0);
        r_zero.nominal = 0.0;
        r_zero.unit = "V".to_string();
        r_zero.spec_ppm = 15.91;
        r_zero.pre_stats = SampleBurstStats::compute_with_discard_and_scale(
            0.0,
            Some(0.22),
            vec![0.35e-6, 0.42e-6, 0.39e-6, 0.40e-6],
            0,
            Some(1.0),
        );
        r_zero.post_stats = None;
        r_zero.post_grade = None;
        r_zero.pct_of_spec_post = None;
        r_zero.env_temp_samples_c = vec![23.08, 23.10, 23.13, 23.09];
        r_zero.env_rh_samples_pct = vec![44.1, 44.3, 44.0, 44.2];
        r_zero.env_pressure_samples_hpa = vec![1012.8, 1012.9, 1012.7, 1012.8];

        let mut r_neg = make_result(1);
        r_neg.function = "DCV".to_string();
        r_neg.range_token = "DC220MV".to_string();
        r_neg.point_label = "-19 mV".to_string();
        r_neg.nominal_setpoint = Some(-0.019);
        r_neg.nominal = -0.019;
        r_neg.unit = "V".to_string();
        r_neg.spec_ppm = 12.5;
        r_neg.pre_stats = SampleBurstStats::compute_with_discard(
            -0.019,
            vec![-0.01900004, -0.01900003, -0.01900005, -0.01900004],
            0,
            Some(2.0),
        );
        r_neg.post_stats = None;
        r_neg.post_grade = None;
        r_neg.pct_of_spec_post = None;

        let mut r_ac_pct = make_result(2);
        r_ac_pct.function = "ACV".to_string();
        r_ac_pct.range_token = "AC2_2MV".to_string();
        r_ac_pct.point_label = "2 mV @ 500 kHz".to_string();
        r_ac_pct.nominal_setpoint = Some(0.002);
        r_ac_pct.nominal = 0.002;
        r_ac_pct.unit = "V".to_string();
        r_ac_pct.freq_hz = 500_000.0;
        r_ac_pct.spec_ppm = 12_800.0; // 1.28% (> 500 ppm -> must format as %)
        r_ac_pct.pre_stats = SampleBurstStats::compute_with_discard(
            0.002,
            vec![0.0020013, 0.0020012, 0.0020014, 0.0020013],
            0,
            Some(650.0),
        );
        r_ac_pct.post_stats = None;
        r_ac_pct.post_grade = None;
        r_ac_pct.pct_of_spec_post = None;

        let mut r_hv_skip = make_result(3);
        r_hv_skip.function = "DCV".to_string();
        r_hv_skip.range_token = "DC1000V".to_string();
        r_hv_skip.point_label = "1000 V".to_string();
        r_hv_skip.nominal_setpoint = Some(1000.0);
        r_hv_skip.nominal = 0.0;
        r_hv_skip.unit = "V".to_string();
        r_hv_skip.skipped_reason = Some("HV >100 V safety lock is active".to_string());
        r_hv_skip.pre_stats = SampleBurstStats::compute_with_discard(1000.0, Vec::new(), 0, None);
        r_hv_skip.post_stats = None;
        r_hv_skip.post_grade = None;
        r_hv_skip.pct_of_spec_post = None;

        let mut config = RunConfiguration::default();
        config.user_tags.calibrator = "Lab-5720A".to_string();
        config.user_tags.meter_3458a = "Gold-3458A".to_string();
        config.user_tags.thp_sensor = "Bench-BME280".to_string();

        let dir = std::env::temp_dir().join("pandora_v062_pdf_verify");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pts = vec![r_zero, r_neg, r_ac_pct, r_hv_skip];
        let csv_out = dir.join("cert_v062.csv");
        export_results_csv(&pts, &csv_out).unwrap();
        let csv_txt = std::fs::read_to_string(&csv_out).unwrap();
        assert!(csv_txt.contains("cal_range"));
        assert!(csv_txt.contains("220 mV"));
        assert!(csv_txt.contains("µV"));
        assert!(csv_txt.contains("env_temp_std_c"));
        assert!(csv_txt.contains("HV >100 V safety lock is active"));

        let json_out = dir.join("cert_v062.json");
        export_results_json(&pts, &config, &json_out).unwrap();
        let json_txt = std::fs::read_to_string(&json_out).unwrap();
        assert!(json_txt.contains("Lab-5720A"));
        assert!(json_txt.contains("std_temp_c"));

        let cert_pdf = dir.join("cert_v062.pdf");
        generate_pdf_report(
            &pts,
            &config,
            "FLUKE 5720A SN 0000100",
            "HP 3458A",
            &cert_pdf,
        )
        .unwrap();
        if let Ok(preview_out) = std::env::var("PANDORA_TEST_PDF_OUT") {
            let _ = std::fs::copy(&cert_pdf, preview_out);
        }
        let bytes = std::fs::read(&cert_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let txt = String::from_utf8_lossy(&bytes);
        assert!(txt.contains("%%EOF"));
        let page_count = txt.matches("/Type/Page").count() + txt.matches("/Type /Page").count();
        assert!(
            page_count >= 3,
            "expected table + overview chart + scatter pages, got {page_count}"
        );

        // Verify 2D AC Flatness PDF report
        let flat_cfg = AcFlatnessSweepConfig::default();
        let flat_recs = vec![AcFlatnessPointRecord {
            point_index: 0,
            amp_index: 0,
            freq_index: 0,
            completed_at: Utc::now(),
            function: "ACV".into(),
            range_token: "AC2_2V".into(),
            programmed_amplitude: 1.0,
            unit: "V".into(),
            programmed_freq_hz: 1000.0,
            measured_freq_hz: Some(1000.0),
            measured_mean: 1.000012,
            measured_median: 1.000012,
            abs_error: 12e-6,
            error_ppm: 12.0,
            error_pct: 0.0012,
            error_db: 0.000104,
            flatness_vs_ref_ppm: Some(0.0),
            stdev_ppm: 1.5,
            ref_uncert_ppm: Some(18.0),
            uut_spec_ppm: Some(45.0),
            pct_of_spec: Some(26.7),
            kept_samples: 8,
            discarded_samples: 2,
            meter_temp_c: None,
            env_temp_c: Some(23.1),
            env_rh_pct: Some(44.0),
            env_pressure_hpa: Some(1013.0),
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            is_reference_point: false,
            annotation: None,
            tur: None,
            grade: None,
            spec_source: None,
            capture_context: None,
        }];
        let flat_pdf = write_ac_flatness_pdf_report(
            &flat_cfg,
            &flat_recs,
            "Fluke 5720A SN 0000100",
            "Fluke 5790A SN 0000100",
            &dir.join("ac_flatness.pdf"),
        )
        .unwrap();
        let flat_bytes = std::fs::read(&flat_pdf).unwrap();
        assert!(flat_bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&flat_bytes).contains("%%EOF"));

        if let Ok(accept_dir) = std::env::var("PANDORA_ACCEPT_PDF_DIR") {
            let ad = PathBuf::from(accept_dir);
            let _ = std::fs::create_dir_all(&ad);
            let _ = std::fs::copy(&cert_pdf, ad.join("cert_v062.pdf"));
            let _ = std::fs::copy(&flat_pdf, ad.join("ac_flatness.pdf"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ac_flatness_pdf_spans_all_past_runs_beyond_last_sweep_config() {
        let dir = std::env::temp_dir().join(format!(
            "cal5700_flat_multirun_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(2)
        ));
        let _ = std::fs::create_dir_all(&dir);
        // Last run config only covers 5..10 V and 1 kHz..10 kHz
        let sweep = AcFlatnessSweepConfig {
            amp_start: 5.0,
            amp_stop: 10.0,
            freq_start_hz: 1_000.0,
            freq_stop_hz: 10_000.0,
            ..Default::default()
        };

        let make_pt =
            |idx: usize, amp_idx: usize, amp: f64, freq: f64, err_ppm: f64| AcFlatnessPointRecord {
                point_index: idx,
                amp_index: amp_idx,
                freq_index: 0,
                completed_at: Utc::now(),
                function: "ACV".into(),
                range_token: "R6".into(),
                programmed_amplitude: amp,
                unit: "V".into(),
                programmed_freq_hz: freq,
                measured_freq_hz: Some(freq),
                measured_mean: amp * (1.0 + err_ppm * 1e-6),
                measured_median: amp * (1.0 + err_ppm * 1e-6),
                abs_error: amp * err_ppm * 1e-6,
                error_ppm: err_ppm,
                error_pct: err_ppm / 10_000.0,
                error_db: 0.0,
                flatness_vs_ref_ppm: Some(err_ppm),
                stdev_ppm: 1.0,
                ref_uncert_ppm: Some(15.0),
                uut_spec_ppm: Some(50.0),
                pct_of_spec: Some(err_ppm.abs() / 50.0 * 100.0),
                kept_samples: 5,
                discarded_samples: 1,
                meter_temp_c: None,
                env_temp_c: Some(23.0),
                env_rh_pct: Some(45.0),
                env_pressure_hpa: Some(1013.0),
                raw_readings: Vec::new(),
                discarded_readings: Vec::new(),
                is_reference_point: false,
                annotation: None,
                tur: None,
                grade: None,
                spec_source: None,
                capture_context: None,
            };
        // Past run had 1.0 V @ 100 Hz and 20.0 V @ 100 kHz; last run has 5.0 V @ 1 kHz (same amp_index=0)
        let recs = vec![
            make_pt(0, 0, 1.0, 100.0, -35.0),
            make_pt(1, 1, 20.0, 100_000.0, 42.0),
            make_pt(2, 0, 5.0, 1_000.0, 5.0),
            make_pt(3, 1, 10.0, 10_000.0, 12.0),
        ];
        let pdf = write_ac_flatness_pdf_report(
            &sweep,
            &recs,
            "Datron 4808 SN 0000100",
            "Fluke 5790A SN 0000100",
            &dir.join("ac_flatness_multirun.pdf"),
        )
        .unwrap();
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&bytes).contains("%%EOF"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pdf_long_headings_scientific_values_and_calcheck_layout() {
        let mut r_sci = make_result(0);
        r_sci.function = "DCI".to_string();
        r_sci.range_token = "DCI220UA".to_string();
        r_sci.point_label = "-1.00000045e-07 A".to_string();
        r_sci.nominal_setpoint = Some(-1.000_000_45e-7);
        r_sci.nominal = -1.000_000_45e-7;
        r_sci.unit = "A".to_string();
        r_sci.spec_ppm = 85.0;
        r_sci.pre_stats = SampleBurstStats::compute_with_discard(
            -1.000_000_45e-7,
            vec![-1.000_012e-7, -1.000_015e-7, -1.000_011e-7, -1.000_014e-7],
            0,
            Some(12.0),
        );
        r_sci.pre_stats.is_trending = true;
        r_sci.pre_stats.outlier_indices = vec![1];
        r_sci.skipped_reason = Some("Extended guardband thermal check active".to_string());

        let mut cfg = RunConfiguration {
            calibrator_family: crate::CalibratorFamily::Datron4808,
            ..Default::default()
        };
        cfg.user_tags.calibrator = "Primary Multifunction Standard Bench A Rack 2".to_string();
        cfg.user_tags.meter_3458a = "Reference 8.5-Digit Transfer Multimeter Gold".to_string();
        cfg.user_tags.thp_sensor = "Metrology Lab Environmental Probe North".to_string();

        let dir = std::env::temp_dir().join("pandora_pdf_long_stress");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let stress_pdf = dir.join("long_stress_cert.pdf");
        generate_stage_pdf_report(
            &[r_sci],
            &cfg,
            "DATRON / WAVETEK 4808 MULTIFUNCTION CALIBRATOR SN 0000100",
            "HP / KEYSIGHT 3458A OPT 002 HFL REFERENCE MULTIMETER",
            CertificateStage::AsReturned,
            &stress_pdf,
        )
        .unwrap();
        let bytes = std::fs::read(&stress_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(!String::from_utf8_lossy(&bytes).contains("/Symbol"));

        use pandora_instruments::fluke5700::CalCheckShiftEntry;
        let calchk = CalCheckSummary {
            captured_at_utc: "2026-12-13T06:00:00Z".into(),
            model: "Fluke 5720A".into(),
            serial: "0000100".into(),
            firmware: "V1.4+B+*".into(),
            cal_date: "15 MAY 25".into(),
            zero_date: "12 DEC 26".into(),
            cal_days: 212,
            cal_temp_c: 23.15,
            raw_report: "DC11V, +0.35\nOHM10K, -0.22".into(),
            shifts: vec![
                CalCheckShiftEntry {
                    constant_or_range: "DC11V".into(),
                    shift_ppm_or_val: 0.35,
                    raw_line: "DC11V, +0.35".into(),
                    ..Default::default()
                },
                CalCheckShiftEntry {
                    constant_or_range: "OHM10K".into(),
                    shift_ppm_or_val: -0.22,
                    raw_line: "OHM10K, -0.22".into(),
                    ..Default::default()
                },
            ],
            faults: Vec::new(),
            history_csv_path: None,
            report_title: String::new(),
            report_txt_path: None,
            is_cal_report: false,
        };
        let calchk_pdf = dir.join("calcheck_aligned.pdf");
        write_calcheck_pdf_report(&calchk, &[], None, &calchk_pdf).unwrap();
        assert!(calchk_pdf.exists());

        if let Ok(accept_dir) = std::env::var("PANDORA_ACCEPT_PDF_DIR") {
            let ad = PathBuf::from(accept_dir);
            let _ = std::fs::create_dir_all(&ad);
            let _ = std::fs::copy(&stress_pdf, ad.join("long_stress_cert.pdf"));
            let _ = std::fs::copy(&calchk_pdf, ad.join("calcheck_aligned.pdf"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn protocol_spell_guide_pdf_renders_valid_multipage_document() {
        let dir =
            std::env::temp_dir().join(format!("pandora_spell_guide_pdf_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let pdf_path = dir.join("PROTOCOL_SPELL_GUIDE.pdf");
        write_protocol_spell_guide_pdf(&pdf_path).expect("spell guide PDF should generate");
        let bytes = std::fs::read(&pdf_path).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(bytes.len() > 2_000, "PDF should contain full guide content");
        if let Ok(out_override) = std::env::var("PANDORA_WRITE_SPELL_GUIDE_PDF") {
            let _ = std::fs::copy(&pdf_path, out_override);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flatness_20_stop_diverging_ramp_and_scales_are_symmetric_and_invertible() {
        use crate::protocol::AcFlatnessColorScale;

        let c_min = flatness_diverging_rgb_u8(0.0);
        let c_mid = flatness_diverging_rgb_u8(0.5);
        let c_max = flatness_diverging_rgb_u8(1.0);
        assert_eq!(c_min, [0, 0, 255], "-M must anchor to pure blue #0000FF");
        assert_eq!(c_mid, [0, 221, 0], "0 ppm must anchor to green #00DD00");
        assert_eq!(c_max, [255, 0, 0], "+M must anchor to pure red #FF0000");

        let sym_max = 500.0;
        for scale in AcFlatnessColorScale::ALL {
            assert!(
                (flatness_ppm_to_ramp_u(0.0, sym_max, scale) - 0.5).abs() < 1e-6,
                "0 ppm must map to midpoint u=0.5"
            );
            for v in [-500.0, -120.0, -25.0, 0.0, 25.0, 120.0, 500.0] {
                let u = flatness_ppm_to_ramp_u(v, sym_max, scale);
                let rt = flatness_ramp_u_to_ppm(f64::from(u), sym_max, scale);
                assert!(
                    (rt - v).abs() < 0.05,
                    "round-trip mismatch for {v} ppm on {scale:?}: got {rt}"
                );
            }
        }
        // NonLinear scale must allocate strictly more ramp span to <50 ppm deviations
        let u_lin_30 = flatness_ppm_to_ramp_u(30.0, sym_max, AcFlatnessColorScale::Linear);
        let u_nl_30 = flatness_ppm_to_ramp_u(30.0, sym_max, AcFlatnessColorScale::NonLinear);
        assert!(
            (u_nl_30 - 0.5) > (u_lin_30 - 0.5) * 2.0,
            "NonLinear scale should enhance <50 ppm contrast"
        );
    }

    #[test]
    fn skipped_and_faulted_points_have_no_readings_deviations_or_grades_in_csv_and_certificate() {
        let mut pts = Vec::new();
        for idx in 0..5 {
            let mut m = make_result(idx);
            m.post_stats = None;
            m.post_grade = None;
            m.pct_of_spec_post = None;
            pts.push(m);
        }

        let mut skipped = make_result(5);
        skipped.function = "DCV".to_string();
        skipped.range_token = "DC1000V".to_string();
        skipped.point_label = "1000 V".to_string();
        skipped.nominal_setpoint = Some(1000.0);
        skipped.nominal = 0.0;
        skipped.unit = "V".to_string();
        skipped.spec_ppm = 10.0;
        skipped.ref_uncert_ppm = None;
        skipped.tur = None;
        skipped.pre_stats = SampleBurstStats::compute_with_discard(1000.0, Vec::new(), 0, None);
        skipped.post_stats = None;
        skipped.post_grade = None;
        skipped.pct_of_spec_post = None;
        skipped.skipped_reason = Some("HV >100 V safety lock is active".to_string());
        pts.push(skipped);

        // Verify certificate summary counts: 5 measured + 1 skipped -> Points: 5, Skipped: 1,
        // and skipped point is NOT added to Good or any grade bucket.
        let stage_rows: Vec<_> = pts
            .iter()
            .filter_map(|r| {
                stage_row_view(r, CertificateStage::AsFound)
                    .map(|(st, g, pct, v)| (r, st, g, pct, v))
            })
            .collect();
        let counts = compute_stage_summary_counts(&pts, CertificateStage::AsFound, &stage_rows);
        assert_eq!(counts.planned, 6);
        assert_eq!(counts.tested, 5);
        assert_eq!(counts.skipped, 1);
        assert_eq!(
            counts.cnt_good + counts.cnt_pass + counts.cnt_weak + counts.cnt_fail + counts.cnt_bad,
            5
        );
        let summary_line = format_stage_summary_line(counts);
        assert!(summary_line.contains("Tested 5 of 6 planned points"));
        assert!(summary_line.contains("Points: 5"));
        assert!(summary_line.contains("Skipped: 1"));
        assert!(!summary_line.contains("Points: 6"));

        // Verify CSV export leaves reading, deviation, uncertainty, %Total, and grade empty
        // while keeping SKIP verdict and skip reason.
        let dir = std::env::temp_dir().join("pandora_skipped_point_regression");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let csv_path = dir.join("results.csv");
        export_results_csv(&pts, &csv_path).unwrap();
        let csv_txt = std::fs::read_to_string(&csv_path).unwrap();
        let lines: Vec<&str> = csv_txt.lines().collect();
        assert_eq!(lines.len(), 7);
        let cols: Vec<&str> = lines[0].split(',').collect();
        let parse_csv_row = |line: &str| -> Vec<String> {
            let mut out = Vec::new();
            let mut cur = String::new();
            let mut in_q = false;
            let mut chars = line.chars().peekable();
            while let Some(ch) = chars.next() {
                if in_q {
                    if ch == '"' {
                        if chars.peek() == Some(&'"') {
                            chars.next();
                            cur.push('"');
                        } else {
                            in_q = false;
                        }
                    } else {
                        cur.push(ch);
                    }
                } else if ch == '"' {
                    in_q = true;
                } else if ch == ',' {
                    out.push(std::mem::take(&mut cur));
                } else {
                    cur.push(ch);
                }
            }
            out.push(cur);
            out
        };
        let skip_row = parse_csv_row(lines[6]);
        assert_eq!(skip_row.len(), cols.len());
        let at = |name: &str| skip_row[cols.iter().position(|c| *c == name).unwrap()].as_str();
        assert_eq!(at("uut_output"), "");
        assert_eq!(at("as_found_std_reading"), "");
        assert_eq!(at("as_found_deviation"), "");
        assert_eq!(at("as_found_rel_dev_ppm"), "");
        assert_eq!(at("as_found_median_ppm"), "");
        assert_eq!(at("as_found_dmm_uncert_ppm"), "");
        assert_eq!(at("as_found_total_uncert_ppm"), "");
        assert_eq!(at("ref_dmm_uncert_ppm"), "");
        assert_eq!(at("tur"), "");
        assert_eq!(at("as_found_pct_total_uncert"), "");
        assert_eq!(at("as_found_grade"), "");
        assert_eq!(at("as_found_verdict"), "SKIP");
        assert_eq!(at("verdict"), "SKIP");
        assert_eq!(at("skipped_reason"), "HV >100 V safety lock is active");

        // Verify Full PDF certificate builds cleanly with per-point scatter pages enabled.
        let pdf_path = dir.join("cert_full.pdf");
        generate_stage_pdf_report(
            &pts,
            &RunConfiguration::default(),
            "Fluke 5720A",
            "HP 3458A",
            CertificateStage::AsFound,
            &pdf_path,
        )
        .unwrap();
        let pdf_bytes = std::fs::read(&pdf_path).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&pdf_bytes).contains("%%EOF"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generalized_pdf_csv_json_render_active_footprints_and_eval_profile_without_bleed() {
        use crate::live_eval::{
            EvaluationProfile, FootprintSpecProfile, FootprintSpecSelection, UserPointOverride,
        };
        use crate::manual_specs::CalInterval;
        use pandora_instruments::ial::{
            BenchSetup, FootprintId, FootprintInventory, InstrumentFamily, InstrumentFootprint,
            InstrumentInstance, InstrumentType, InterconnectMetadata,
        };

        let dir = std::env::temp_dir().join("pandora_phase5_generalized_reports_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut inv = FootprintInventory::default();
        inv.upsert(InstrumentFootprint {
            footprint_id: FootprintId::new("FP_4808_A").unwrap(),
            serial_number: "SN-4808-001".into(),
            family: InstrumentFamily::Calibrator,
            driver_id: "datron_4808".into(),
            manufacturer: "Datron".into(),
            model: "4808".into(),
            display_tag: "Lab-4808".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        });
        inv.upsert(InstrumentFootprint {
            footprint_id: FootprintId::new("FP_1281_A").unwrap(),
            serial_number: "SN-1281-002".into(),
            family: InstrumentFamily::Multimeter,
            driver_id: "datron_1281".into(),
            manufacturer: "Datron".into(),
            model: "1281".into(),
            display_tag: "Ref-1281".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: None,
            fixed_point_standard: None,
        });
        inv.upsert(InstrumentFootprint {
            footprint_id: FootprintId::new("FP_LEAD_01").unwrap(),
            serial_number: "LEAD-01".into(),
            family: InstrumentFamily::Interconnect,
            driver_id: "generic_interconnect".into(),
            manufacturer: "Pomona".into(),
            model: "PTFE-2W".into(),
            display_tag: "Low-EMF Lead".into(),
            user_notes: String::new(),
            pdf_report_path: None,
            pdf_report_sha256: None,
            cal_report_id: None,
            interconnect: Some(InterconnectMetadata {
                wire_type: "PTFE Shielded Copper".into(),
                length_m: Some(1.2),
                connector_type: "Low-Thermal Spade".into(),
                thermal_emf_uv: Some(0.15),
                lead_resistance_ohm: Some(0.018),
            }),
            fixed_point_standard: None,
        });

        let setup = BenchSetup {
            name: "Datron 4808 + 1281 Bench".into(),
            description: String::new(),
            instances: vec![
                InstrumentInstance {
                    footprint_id: FootprintId::new("FP_4808_A").unwrap(),
                    instrument_type: InstrumentType::Dut,
                    enabled: true,
                    selected_spec_interval: Some("90d".into()),
                    pre_commands: None,
                    endpoint_override: None,
                },
                InstrumentInstance {
                    footprint_id: FootprintId::new("FP_1281_A").unwrap(),
                    instrument_type: InstrumentType::MeasurementReference,
                    enabled: true,
                    selected_spec_interval: Some("90d".into()),
                    pre_commands: None,
                    endpoint_override: None,
                },
                InstrumentInstance {
                    footprint_id: FootprintId::new("FP_LEAD_01").unwrap(),
                    instrument_type: InstrumentType::Auxiliary,
                    enabled: true,
                    selected_spec_interval: None,
                    pre_commands: None,
                    endpoint_override: None,
                },
            ],
        };

        let mut profile = EvaluationProfile::new("Datron 90d Evaluation");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            FootprintId::new("FP_4808_A").unwrap(),
            "datron_4808",
            CalInterval::Days90,
        ));
        let mut ref_prof = FootprintSpecProfile::published(
            FootprintId::new("FP_1281_A").unwrap(),
            "datron_1281",
            CalInterval::Days90,
        );
        ref_prof.selection = FootprintSpecSelection::CustomFixedPpm(1.5);
        profile.set_footprint_profile(ref_prof);
        profile.set_user_override(
            "DCV|10|0",
            &FootprintId::new("FP_4808_A").unwrap(),
            UserPointOverride::new(4.2),
        );

        let cfg = RunConfiguration {
            calibrator_family: crate::CalibratorFamily::Datron4808,
            primary_dmm: crate::PrimaryReferenceDmm::Datron1281,
            bench_setup: Some(setup),
            footprint_inventory: Some(inv),
            evaluation_profile: Some(profile.clone()),
            ..Default::default()
        };

        let coord = crate::bench_coordinator::BenchCoordinator::from_config(&cfg).unwrap();
        let mut pt = make_result(0);
        pt.readback_source = Some(crate::ReadbackSource::Datron1281);
        pt.point_id = "DCV|10|0".into();
        coord.stamp_point(&mut pt, &cfg);
        let pts = vec![pt];

        // 1. Dynamic banner & metadata line have zero 3458A/5720A bleed.
        let banner = dynamic_banner_title(CertificateStage::AsFound, &cfg);
        assert!(banner.contains("DATRON 4808"));
        assert!(!banner.contains("57XX"));
        assert!(!banner.contains("5720A"));
        assert!(!banner.contains("3458A"));

        let meta1 = dynamic_meta_line1(&cfg, "Datron 4808", "Datron 1281", "Datron 1281");
        assert!(meta1.contains("Lab-4808"));
        assert!(meta1.contains("Ref-1281"));
        assert!(meta1.contains("+1 Active Bench Footprint(s)"));
        assert!(!meta1.contains("3458A"));
        assert!(!meta1.contains("5720A"));

        // 2. CSV export includes the 5 IAL columns populated from CaptureHardwareContext + EvaluationProfile.
        let csv_path = dir.join("datron_bench.csv");
        export_results_csv_with_profile(&pts, Some(&profile), &csv_path).unwrap();
        let csv_txt = std::fs::read_to_string(&csv_path).unwrap();
        let mut lines = csv_txt.lines();
        let header = lines.next().unwrap();
        let row = lines.next().unwrap();
        assert!(header.ends_with("source_footprint_id,reference_footprint_id,interconnect_footprint_ids,auxiliary_footprint_ids,evaluation_profile"));
        assert!(row.contains("FP_4808_A"));
        assert!(row.contains("FP_1281_A"));
        assert!(row.contains("FP_LEAD_01"));
        assert!(row.contains("Datron 90d Evaluation"));

        // 3. JSON export embeds bench_setup, footprint_inventory, and evaluation_profile.
        let json_path = dir.join("datron_bench.json");
        export_results_json_with_plans(&pts, &cfg, &[], &json_path).unwrap();
        let json_txt = std::fs::read_to_string(&json_path).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json_txt).unwrap();
        assert_eq!(v["bench_setup"]["name"], "Datron 4808 + 1281 Bench");
        assert_eq!(
            v["evaluation_profile"]["profile_name"],
            "Datron 90d Evaluation"
        );
        assert!(v["footprint_inventory"]["footprints"]["FP_4808_A"].is_object());
        assert!(v["footprint_inventory"]["footprints"]["FP_LEAD_01"].is_object());

        // 4. PDF export builds cleanly including the dynamic Active Bench Footprints & Evaluation Profile page.
        let pdf_path = dir.join("datron_bench.pdf");
        generate_stage_pdf_report_summary(
            &pts,
            &cfg,
            "Datron 4808",
            "Datron 1281",
            CertificateStage::AsFound,
            &pdf_path,
        )
        .unwrap();
        let pdf_bytes = std::fs::read(&pdf_path).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&pdf_bytes).contains("%%EOF"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
