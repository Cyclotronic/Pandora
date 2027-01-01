//! Non-PDF CSV/JSON calibration report exporters, certificate stage enums, diverging flatness
//! color-ramp math, and runtime PDF hook registration (populated by `pandora-reporting`).

use crate::protocol::{
    AcFlatnessPointRecord, LabEnvSummary, RangePointResult, RunConfiguration, SupersededPostStage,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use thiserror::Error;

type SessionPdfHook = fn(
    &[RangePointResult],
    &RunConfiguration,
    &str,
    &str,
    &Path,
) -> Result<Vec<PathBuf>, ReportError>;
type DualStagePdfHook = fn(
    &[RangePointResult],
    &RunConfiguration,
    &str,
    &str,
    CertificateStage,
    &Path,
) -> Result<(PathBuf, PathBuf), ReportError>;

#[derive(Clone, Copy)]
pub struct PdfReportHooks {
    pub generate_session: SessionPdfHook,
    pub generate_dual_stage: DualStagePdfHook,
}

static PDF_REPORT_HOOKS: OnceLock<PdfReportHooks> = OnceLock::new();

/// Registers the `pandora-reporting` PDF certificate generators for engine/MCP calls.
pub fn register_pdf_report_hooks(hooks: PdfReportHooks) {
    let _ = PDF_REPORT_HOOKS.set(hooks);
}

pub fn generate_pdf_reports_for_session(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    base_path: &Path,
) -> Result<Vec<PathBuf>, ReportError> {
    let hooks = PDF_REPORT_HOOKS.get().ok_or_else(|| {
        ReportError::Pdf("PDF reporting hooks not registered; call pandora_reporting::install_pdf_report_hooks()".to_string())
    })?;
    (hooks.generate_session)(results, config, calibrator_id, meter_id, base_path)
}

pub fn generate_dual_stage_pdf_reports(
    results: &[RangePointResult],
    config: &RunConfiguration,
    calibrator_id: &str,
    meter_id: &str,
    stage: CertificateStage,
    base_path: &Path,
) -> Result<(PathBuf, PathBuf), ReportError> {
    let hooks = PDF_REPORT_HOOKS.get().ok_or_else(|| {
        ReportError::Pdf("PDF reporting hooks not registered; call pandora_reporting::install_pdf_report_hooks()".to_string())
    })?;
    (hooks.generate_dual_stage)(results, config, calibrator_id, meter_id, stage, base_path)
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
pub struct JsonBundle {
    /// Same version series as the dataset file (`record_upgrade::DATASET_SCHEMA_VERSION`).
    #[serde(default = "bundle_default_schema_version")]
    pub schema_version: u32,
    pub generated_at_utc: chrono::DateTime<chrono::Utc>,
    pub config: RunConfiguration,
    #[serde(default)]
    pub lab_env_summary: Option<LabEnvSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved_plans: Vec<crate::resolved_plan::ResolvedTestPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench_setup: Option<pandora_instruments::ial::BenchSetup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint_inventory: Option<pandora_instruments::ial::FootprintInventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation_profile: Option<crate::live_eval::EvaluationProfile>,
    pub total_points: usize,
    pub results: Vec<RangePointResult>,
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
