//! Deep per-unit 3458A `CAL? 72` & `U180` stability analyzer:
//! - Interactive time- and sample-window slicing (warm-up trim, trailing windows, custom bounds),
//! - Iso-thermal ("matched environmental / same `TEMP?`") record matching and non-parametric
//!   within-temperature-stratum fixed-effects drift estimation,
//! - Four cross-checked temperature-normalized drift estimators (OLS bivariate with 95% CI,
//!   single-band iso-thermal, multi-band fixed-effects iso-thermal, and step-immune Theil-Sen),
//! - Thermal dynamics (warming/cooling hysteresis, sensor lag cross-correlation, occupancy histogram),
//! - Forward drift & calibration-interval horizon projections (`7d` to `365d` + spec thresholds),
//! - Multi-stride overlapping Allan deviation `sigma_y(tau)`, `ACAL` repeatability floor,
//!   `CAL? 1,1` / `CAL? 2,1` continuity checks, and discrete `U180` step-jump detection.

use crate::cal72_monitor::{
    fit_bivariate_time_temp, fit_univariate_ols, Cal72Sample, U180HealthVerdict,
    SN18A_MAX_DRIFT_PPM_PER_DAY, WATCH_DRIFT_PPM_PER_DAY,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Window selection mode for slicing a 3458A `CAL? 72` session.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum AnalysisWindowMode {
    /// Analyze every sample in the slot's session.
    FullSession,
    /// Drop the initial `skip_hours` of thermal soak / warm-up from the start of the session.
    SkipInitialHours(f64),
    /// Analyze only the most recent `trailing_hours` up to the latest sample.
    TrailingHours(f64),
    /// Analyze samples whose `elapsed_hours` fall within `[start_h, end_h]`.
    ElapsedHoursRange { start_h: f64, end_h: f64 },
    /// Analyze samples within inclusive 0-based index bounds `[start_idx, end_idx]`.
    SampleIndexRange { start_idx: usize, end_idx: usize },
}

/// Complete user-configurable parameters for deep per-unit `CAL? 72` analysis.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnalysisWindowSpec {
    pub mode: AnalysisWindowMode,
    /// When `true`, re-references `cal72_ppm = 0` and `window_hours = 0` to the first sample inside
    /// the selected window; when `false`, preserves Day-1 baseline `cal72_ppm` and `elapsed_hours`.
    pub rezero_to_window_start: bool,
    /// Optional explicit reference temperature `T_ref` (`°C`) for temperature-normalized trace
    /// `Delta_norm = Delta - beta * (T - T_ref)`. Defaults to the window's modal `TEMP?` when `None`.
    pub reference_temp_c: Option<f64>,
    /// Optional explicit target temperature `°C` for iso-thermal record matching. When `None`,
    /// automatically selects the recurring `0.1 °C` band with the best span-and-count coverage.
    pub iso_target_temp_c: Option<f64>,
    /// Half-width temperature tolerance (`°C`) around `iso_target_temp_c` (e.g. `0.05` for exact
    /// `0.1 °C` `TEMP?` quantization matches, or `0.10` / `0.25` for broader ambient bands).
    pub iso_tolerance_c: f64,
    /// Expected peak-to-peak room/internal `TEMP?` excursion (`±°C`) folded into forward guard bands.
    pub lab_temp_guard_plus_minus_c: f64,
}

impl Default for AnalysisWindowSpec {
    fn default() -> Self {
        Self {
            mode: AnalysisWindowMode::FullSession,
            rezero_to_window_start: false,
            reference_temp_c: None,
            iso_target_temp_c: None,
            iso_tolerance_c: 0.055,
            lab_temp_guard_plus_minus_c: 1.0,
        }
    }
}

/// One sample inside the active analysis window, augmented with temperature-normalized values.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowedPoint {
    /// Original 0-based index in the full slot history.
    pub original_index: usize,
    pub timestamp_utc: DateTime<Utc>,
    /// Elapsed hours from Day-1 baseline (or from window start if `rezero_to_window_start`).
    pub hours: f64,
    pub temp_c: f64,
    pub cal72: f64,
    /// Raw `CAL? 72` shift (`ppm`) relative to active baseline (`c0` or `c_win0`).
    pub raw_ppm: f64,
    /// Temperature-normalized shift (`ppm`) adjusted to `reference_temp_c`:
    /// `raw_ppm - beta * (temp_c - reference_temp_c)`.
    pub temp_normalized_ppm: f64,
    /// Time-detrended shift (`ppm`) isolating pure thermal sensitivity:
    /// `raw_ppm - alpha * (hours - start_hours) / 24.0`.
    pub time_detrended_ppm: f64,
    /// Whether this record falls inside the active iso-thermal match band `|T - T_iso| <= tol`.
    pub is_iso_matched: bool,
}

/// Summary of one recurring `0.1 °C` (or `0.2 °C`) constant-temperature band across the window.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsoThermalBandSummary {
    pub center_temp_c: f64,
    pub sample_count: usize,
    pub span_hours: f64,
    pub first_ppm: f64,
    pub last_ppm: f64,
    pub net_delta_ppm: f64,
    pub ols_drift_ppm_per_day: Option<f64>,
    pub r2: Option<f64>,
}

/// Individual record matched at a constant internal temperature (`TEMP? = T_target ± tol`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsoThermalMatchRow {
    pub original_index: usize,
    pub timestamp_utc: DateTime<Utc>,
    pub hours_from_first_match: f64,
    pub temp_c: f64,
    pub cal72: f64,
    pub delta_ppm_from_first_match: f64,
    pub step_ppm_per_day_from_prev: Option<f64>,
}

/// Complete iso-thermal ("same environmental temperature over time") matching report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsoThermalReport {
    pub target_temp_c: f64,
    pub tolerance_c: f64,
    pub matched_rows: Vec<IsoThermalMatchRow>,
    pub matched_span_hours: f64,
    pub iso_endpoint_ppm_per_day: Option<f64>,
    pub iso_ols_ppm_per_day: Option<f64>,
    pub iso_ols_r2: Option<f64>,
    pub iso_residual_rms_ppm: Option<f64>,
    /// Top recurring constant-temperature bands available to click/inspect in the window.
    pub recurring_bands: Vec<IsoThermalBandSummary>,
    /// Non-parametric fixed-effects consensus slope (`ppm/day`) pooled across *all* recurring
    /// `0.1 °C` bands (`>= 2` samples), making zero linearity assumptions on `f(TEMP?)`.
    pub multi_band_consensus_ppm_per_day: Option<f64>,
    pub multi_band_count: usize,
}

/// Side-by-side comparison of raw vs 4 independent temperature-adjusted `U180` drift estimators.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedDriftComparison {
    pub reference_temp_c: f64,
    /// Unadjusted SN18A endpoint drift `(Delta_end - Delta_start) / dt_days`.
    pub raw_endpoint_ppm_per_day: Option<f64>,
    /// Unadjusted simple OLS drift `Delta(t)` ignoring temperature.
    pub raw_ols_ppm_per_day: Option<f64>,
    /// Endpoint temperature mismatch `T_end - T_start` (`°C`) biasing `raw_endpoint_ppm_per_day`.
    pub endpoint_temp_mismatch_c: Option<f64>,
    /// 1. Bivariate OLS temperature-decoupled drift `alpha` (`ppm/day`) at `reference_temp_c`.
    pub bivariate_ols_ppm_per_day: Option<f64>,
    /// 95% confidence half-width (`±1.96 * SE(alpha)`, `ppm/day`) on `bivariate_ols_ppm_per_day`.
    pub bivariate_ols_ci95_ppm_per_day: Option<f64>,
    /// Estimated linear tempco `beta` (`ppm/°C`) and its 95% confidence half-width (`±ppm/°C`).
    pub tempco_ppm_per_c: Option<f64>,
    pub tempco_ci95_ppm_per_c: Option<f64>,
    pub bivariate_r2: Option<f64>,
    pub bivariate_residual_rms_ppm: Option<f64>,
    /// 2. Selected single-band iso-thermal OLS slope (`ppm/day`) at `T = iso_target ± tol`.
    pub iso_single_band_ppm_per_day: Option<f64>,
    /// 3. Multi-band fixed-effects iso-thermal slope (`ppm/day`) across all recurring `0.1 °C` strata.
    pub iso_multi_band_ppm_per_day: Option<f64>,
    /// 4. Robust Theil-Sen median pairwise slope (`ppm/day`) on temperature-normalized points
    ///    (immune to isolated step jumps / popcorn events).
    pub robust_theil_sen_ppm_per_day: Option<f64>,
    /// Primary recommended temperature-normalized `U180` drift number (`ppm/day`) and explanation.
    pub recommended_ppm_per_day: Option<f64>,
    pub recommendation_basis: String,
    pub window_verdict: U180HealthVerdict,
}

/// Occupancy bin for the internal temperature distribution and thermal offset lookup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempHistogramBin {
    pub bin_center_c: f64,
    pub count: usize,
    pub share_pct: f64,
    pub mean_detrended_offset_ppm: f64,
    pub expected_cal72: f64,
}

/// Detailed internal temperature trend, thermal lag, and warming/cooling hysteresis diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempTrendReport {
    pub min_c: f64,
    pub max_c: f64,
    pub mean_c: f64,
    pub modal_c: f64,
    pub std_dev_c: f64,
    pub pk_to_pk_c: f64,
    /// Secular drift of internal `TEMP?` (`°C/day`, e.g. seasonal room shift or clogging fan filter).
    pub ambient_trend_c_per_day: Option<f64>,
    /// Pearson correlation `r` between time-detrended `CAL? 72` and `TEMP?` shifted by `0..=3` cycles.
    pub lag_correlations: Vec<(usize, f64)>,
    pub best_lag_samples: usize,
    /// Mean difference (`ppm`) between warming (`dT/dt > 0`) and cooling (`dT/dt < 0`) branches
    /// after removing linear drift and linear tempco.
    pub hysteresis_gap_ppm: Option<f64>,
    pub histogram_bins: Vec<TempHistogramBin>,
}

/// Projected `CAL? 72` shift at a future horizon (`7d`, `10d`, `30d`, `90d`, `180d`, `365d`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftHorizonRow {
    pub label: String,
    pub horizon_days: f64,
    /// Projected cumulative drift from *end* of window (`alpha * horizon_days`, `ppm`).
    pub delta_from_now_ppm: f64,
    /// Projected total drift from baseline (`current_norm_ppm + alpha * horizon_days`, `ppm`).
    pub total_from_baseline_ppm: f64,
    /// Statistical 95% confidence band (`±ppm`) on the horizon drift.
    pub stat_ci95_ppm: f64,
    /// Worst-case combined envelope (`|delta_from_now| + stat_ci95 + |beta| * lab_temp_guard_c`, `ppm`).
    pub worst_case_with_temp_guard_ppm: f64,
    /// Expected `CAL? 72` numerical value at `reference_temp_c` after `horizon_days`.
    pub projected_cal72: f64,
}

/// Estimated time until un-autocalibrated `U180` drift consumes key metrology budgets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThresholdBudgetRow {
    pub budget_name: String,
    pub limit_ppm: f64,
    /// Estimated days for `|alpha| * days` to reach `limit_ppm` (`None` if `|alpha| < 1e-5`).
    pub days_to_reach: Option<f64>,
    pub status_note: String,
}

/// Forward drift projection and calibration interval budget report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftProjectionReport {
    pub used_drift_ppm_per_day: f64,
    pub used_ci95_ppm_per_day: f64,
    pub used_tempco_ppm_per_c: f64,
    pub lab_temp_guard_c: f64,
    pub horizons: Vec<DriftHorizonRow>,
    pub budgets: Vec<ThresholdBudgetRow>,
}

/// One octave stride in an overlapping Allan deviation `sigma_y(m * tau_0)` analysis.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllanStridePoint {
    pub stride_m: usize,
    pub tau_hours: f64,
    pub raw_allan_ppm: f64,
    pub temp_norm_allan_ppm: f64,
    pub pair_count: usize,
}

/// Discrete step-discontinuity ("popcorn" / switch / thin-film step) detected between consecutive ACALs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepJumpEvent {
    pub original_index: usize,
    pub timestamp_utc: DateTime<Utc>,
    pub elapsed_hours: f64,
    pub dt_hours: f64,
    pub delta_temp_c: f64,
    pub raw_step_ppm: f64,
    pub temp_adjusted_step_ppm: f64,
    pub robust_z_score: f64,
}

/// Short-term noise, `ACAL` repeatability, Allan deviation, reference constant continuity, and step jumps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StabilityAndNoiseReport {
    /// Median interval between consecutive samples in the window (`hours`).
    pub median_cadence_hours: Option<f64>,
    /// Intrinsic `ACAL DCV` cycle-to-cycle repeatability floor (`sigma(d_norm) / sqrt(2)`, `ppm`).
    pub acal_repeatability_floor_ppm: Option<f64>,
    /// Robust `1.4826 * MAD / sqrt(2)` cycle-to-cycle repeatability (`ppm`, unaffected by jumps).
    pub robust_acal_floor_ppm: Option<f64>,
    pub allan_strides: Vec<AllanStridePoint>,
    pub step_jumps: Vec<StepJumpEvent>,
    /// External calibration constant continuity checks (`CAL? 1,1` 40 kOhm and `CAL? 2,1` 7 V LTZ1000).
    pub cal_40k_nominal_ohm: Option<f64>,
    pub cal_40k_span_ppm: Option<f64>,
    pub cal_7v_nominal_v: Option<f64>,
    pub cal_7v_span_ppm: Option<f64>,
    pub external_cal_changed_mid_window: bool,
    /// Live `10 V` `NPLC 100` short-term RMS noise summary (when active noise probes ran).
    pub live_rms_noise_mean_ppm: Option<f64>,
    pub live_rms_noise_max_ppm: Option<f64>,
    /// Live `NPLC 1 vs 100` charge-injection aperture offset summary (when active probes ran).
    pub aperture_offset_mean_ppm: Option<f64>,
    pub aperture_offset_max_abs_ppm: Option<f64>,
}

/// Complete deep-dive analysis result for a single 3458A unit and window specification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepSlotAnalysis {
    pub slot_id: String,
    pub meter_id: String,
    pub total_session_samples: usize,
    pub total_session_span_hours: f64,
    pub window_start_hours: f64,
    pub window_end_hours: f64,
    pub window_span_hours: f64,
    pub baseline_cal72: f64,
    pub latest_cal72: f64,
    pub points: Vec<WindowedPoint>,
    pub drift: NormalizedDriftComparison,
    pub iso_thermal: IsoThermalReport,
    pub temp_trends: TempTrendReport,
    pub projections: DriftProjectionReport,
    pub stability: StabilityAndNoiseReport,
    pub expert_notes: Vec<String>,
}

/// Computes the complete per-unit [`DeepSlotAnalysis`] for `samples` under `spec`.
pub fn analyze_slot_deep(
    slot_id: &str,
    samples: &[Cal72Sample],
    spec: &AnalysisWindowSpec,
) -> DeepSlotAnalysis {
    let total_n = samples.len();
    let total_span_h = match (samples.first(), samples.last()) {
        (Some(f), Some(l)) => (l.elapsed_hours - f.elapsed_hours).max(0.0),
        _ => 0.0,
    };
    let meter_id = samples
        .last()
        .map(|s| s.meter_id.clone())
        .unwrap_or_else(|| "HP3458A".into());

    // 1. Filter indices matching `spec.mode`
    let sliced: Vec<(usize, &Cal72Sample)> = filter_window_samples(samples, spec.mode);
    if sliced.is_empty() {
        return empty_deep_analysis(slot_id, &meter_id, total_n, total_span_h, spec);
    }

    let first_s = sliced.first().unwrap().1;
    let last_s = sliced.last().unwrap().1;
    let win_start_h = first_s.elapsed_hours;
    let win_end_h = last_s.elapsed_hours;
    let win_span_h = (win_end_h - win_start_h).max(0.0);
    let win_span_days = win_span_h / 24.0;

    let global_c0 = samples
        .first()
        .map(|s| if s.cal72.abs() > 1e-12 { s.cal72 } else { 1.0 })
        .unwrap_or(1.0);
    let active_c0 = if spec.rezero_to_window_start {
        if first_s.cal72.abs() > 1e-12 {
            first_s.cal72
        } else {
            1.0
        }
    } else {
        global_c0
    };
    let h_offset = if spec.rezero_to_window_start {
        win_start_h
    } else {
        0.0
    };

    // Build `(t_days_rel, temp_c, raw_ppm)` inside the window
    let mut t_days_rel = Vec::with_capacity(sliced.len());
    let mut temps = Vec::with_capacity(sliced.len());
    let mut raw_ppms = Vec::with_capacity(sliced.len());
    for &(_, s) in &sliced {
        t_days_rel.push((s.elapsed_hours - win_start_h) / 24.0);
        temps.push(s.temp_c);
        raw_ppms.push(((s.cal72 - active_c0) / active_c0) * 1e6);
    }

    // Modal temperature (0.5 °C histogram peak) & reference temperature
    let modal_c = compute_modal_temp_half_c(&temps);
    let ref_temp_c = spec.reference_temp_c.unwrap_or(modal_c);

    // 2. Bivariate OLS + Standard Errors (95% CI)
    let biv = fit_bivariate_with_se(&t_days_rel, &temps, &raw_ppms, ref_temp_c);
    let simple_time = fit_univariate_ols(&t_days_rel, &raw_ppms);

    let raw_endpoint_ppm_per_day = if win_span_days >= (5.0 / 1440.0) && raw_ppms.len() >= 2 {
        Some((raw_ppms[raw_ppms.len() - 1] - raw_ppms[0]) / win_span_days)
    } else {
        None
    };
    let endpoint_temp_mismatch_c = if temps.len() >= 2 {
        Some(temps[temps.len() - 1] - temps[0])
    } else {
        None
    };

    let (alpha_used_for_traces, beta_used_for_traces) = if let Some(ref b) = biv {
        (b.alpha_ppm_per_day, b.beta_ppm_per_c)
    } else if let Some((_, sl, _)) = simple_time {
        (sl, 0.0)
    } else {
        (raw_endpoint_ppm_per_day.unwrap_or(0.0), 0.0)
    };

    // 3. Iso-Thermal ("Matched Environmental / Same TEMP?") Analysis
    let iso_tol = spec.iso_tolerance_c.clamp(0.01, 2.0);
    let iso_report =
        compute_iso_thermal_report(&sliced, &raw_ppms, spec.iso_target_temp_c, iso_tol);

    // Build WindowedPoint vector with iso-matched flags
    let mut points = Vec::with_capacity(sliced.len());
    for (k, &(orig_idx, s)) in sliced.iter().enumerate() {
        let r_ppm = raw_ppms[k];
        let norm_ppm = r_ppm - beta_used_for_traces * (s.temp_c - ref_temp_c);
        let detrend_ppm = r_ppm - alpha_used_for_traces * t_days_rel[k];
        let is_matched = (s.temp_c - iso_report.target_temp_c).abs() <= iso_tol;
        points.push(WindowedPoint {
            original_index: orig_idx,
            timestamp_utc: s.timestamp_utc,
            hours: s.elapsed_hours - h_offset,
            temp_c: s.temp_c,
            cal72: s.cal72,
            raw_ppm: r_ppm,
            temp_normalized_ppm: norm_ppm,
            time_detrended_ppm: detrend_ppm,
            is_iso_matched: is_matched,
        });
    }

    // 7. Noise, Allan Deviation, Step-Jump Detector, & CAL? 1,1 / 2,1 Continuity
    let stability = compute_stability_and_noise(&sliced, &points);

    // 4. Step- & Outlier-Immune Continuous Slope (removes discrete Heaviside step jumps first,
    //    then takes Theil-Sen median pairwise slope so neither popcorn steps nor single-cycle
    //    outliers bias the continuous aging estimate).
    let mut destepped_norm = Vec::with_capacity(points.len());
    let mut cum_jump = 0.0;
    let mut jump_iter = stability.step_jumps.iter().peekable();
    for p in &points {
        while let Some(j) = jump_iter.peek() {
            if j.original_index <= p.original_index {
                cum_jump += j.temp_adjusted_step_ppm;
                jump_iter.next();
            } else {
                break;
            }
        }
        destepped_norm.push(p.temp_normalized_ppm - cum_jump);
    }
    let robust_theil_sen = compute_theil_sen_slope(&t_days_rel, &destepped_norm, win_span_days);

    // Choose primary recommended normalized drift rate
    let (recommended_ppm_per_day, recommendation_basis) = if let Some(ref b) = biv {
        (
            Some(b.alpha_ppm_per_day),
            format!(
                "Bivariate OLS decoupled at T_ref = {ref_temp_c:.2} °C (R² = {:.3})",
                b.r2
            ),
        )
    } else if let Some(multi_iso) = iso_report.multi_band_consensus_ppm_per_day {
        (
            Some(multi_iso),
            format!(
                "Multi-band iso-thermal consensus across {} constant-TEMP? strata (ΔT < 0.4 °C for bivariate OLS)",
                iso_report.multi_band_count
            ),
        )
    } else if let Some(single_iso) = iso_report.iso_ols_ppm_per_day {
        (
            Some(single_iso),
            format!(
                "Iso-thermal matched TEMP? = {:.1} ± {:.2} °C ({} pts)",
                iso_report.target_temp_c,
                iso_report.tolerance_c,
                iso_report.matched_rows.len()
            ),
        )
    } else if let Some((_, sl, _)) = simple_time {
        (
            Some(sl),
            "Unadjusted time OLS (temperature nearly constant across window)".into(),
        )
    } else {
        (
            raw_endpoint_ppm_per_day,
            "Two-point SN18A endpoint slope".into(),
        )
    };

    // Verdict within this window
    let any_hw_err = sliced.iter().any(|(_, s)| {
        s.err_codes.contains("114")
            || s.err_codes.contains("204")
            || s.err_codes.contains("205")
            || s.err_codes.contains("209")
    });
    let window_verdict = classify_window_verdict(
        sliced.len(),
        win_span_hours_for_verdict(win_span_h),
        any_hw_err,
        recommended_ppm_per_day,
    );

    let drift = NormalizedDriftComparison {
        reference_temp_c: ref_temp_c,
        raw_endpoint_ppm_per_day,
        raw_ols_ppm_per_day: simple_time.map(|(_, s, _)| s),
        endpoint_temp_mismatch_c,
        bivariate_ols_ppm_per_day: biv.as_ref().map(|b| b.alpha_ppm_per_day),
        bivariate_ols_ci95_ppm_per_day: biv.as_ref().and_then(|b| b.se_alpha.map(|se| 1.96 * se)),
        tempco_ppm_per_c: biv.as_ref().map(|b| b.beta_ppm_per_c),
        tempco_ci95_ppm_per_c: biv.as_ref().and_then(|b| b.se_beta.map(|se| 1.96 * se)),
        bivariate_r2: biv.as_ref().map(|b| b.r2),
        bivariate_residual_rms_ppm: biv.as_ref().map(|b| b.residual_rms_ppm),
        iso_single_band_ppm_per_day: iso_report.iso_ols_ppm_per_day,
        iso_multi_band_ppm_per_day: iso_report.multi_band_consensus_ppm_per_day,
        robust_theil_sen_ppm_per_day: robust_theil_sen,
        recommended_ppm_per_day,
        recommendation_basis,
        window_verdict,
    };

    // 5. Thermal Trends, Lag Cross-Correlation, Hysteresis, & Occupancy Histogram
    let detrended_ppms: Vec<f64> = points.iter().map(|p| p.time_detrended_ppm).collect();
    let temp_trends = compute_temp_trends(
        &t_days_rel,
        &temps,
        &detrended_ppms,
        modal_c,
        ref_temp_c,
        active_c0,
        beta_used_for_traces,
    );

    // 6. Forward Drift Projections & Calibration Budget Horizons
    let latest_norm_ppm = points.last().map(|p| p.temp_normalized_ppm).unwrap_or(0.0);
    let projections = compute_drift_projections(
        active_c0,
        latest_norm_ppm,
        recommended_ppm_per_day.unwrap_or(0.0),
        drift.bivariate_ols_ci95_ppm_per_day.unwrap_or(0.0),
        beta_used_for_traces,
        spec.lab_temp_guard_plus_minus_c.abs(),
    );

    // 8. Synthesize concise engineering findings
    let expert_notes =
        build_expert_notes(&drift, &iso_report, &temp_trends, &stability, win_span_h);

    DeepSlotAnalysis {
        slot_id: slot_id.to_string(),
        meter_id,
        total_session_samples: total_n,
        total_session_span_hours: total_span_h,
        window_start_hours: win_start_h,
        window_end_hours: win_end_h,
        window_span_hours: win_span_h,
        baseline_cal72: active_c0,
        latest_cal72: last_s.cal72,
        points,
        drift,
        iso_thermal: iso_report,
        temp_trends,
        projections,
        stability,
        expert_notes,
    }
}

#[inline]
fn win_span_hours_for_verdict(h: f64) -> f64 {
    h.max(0.0)
}

fn filter_window_samples(
    samples: &[Cal72Sample],
    mode: AnalysisWindowMode,
) -> Vec<(usize, &Cal72Sample)> {
    if samples.is_empty() {
        return Vec::new();
    }
    let first_h = samples.first().unwrap().elapsed_hours;
    let last_h = samples.last().unwrap().elapsed_hours;
    match mode {
        AnalysisWindowMode::FullSession => samples.iter().enumerate().collect(),
        AnalysisWindowMode::SkipInitialHours(skip_h) => {
            let min_h = first_h + skip_h.max(0.0);
            samples
                .iter()
                .enumerate()
                .filter(|(_, s)| s.elapsed_hours + 1e-9 >= min_h)
                .collect()
        }
        AnalysisWindowMode::TrailingHours(trail_h) => {
            let min_h = (last_h - trail_h.max(0.0)).max(first_h);
            samples
                .iter()
                .enumerate()
                .filter(|(_, s)| s.elapsed_hours + 1e-9 >= min_h)
                .collect()
        }
        AnalysisWindowMode::ElapsedHoursRange { start_h, end_h } => {
            let lo = start_h.min(end_h);
            let hi = start_h.max(end_h);
            samples
                .iter()
                .enumerate()
                .filter(|(_, s)| s.elapsed_hours + 1e-9 >= lo && s.elapsed_hours - 1e-9 <= hi)
                .collect()
        }
        AnalysisWindowMode::SampleIndexRange { start_idx, end_idx } => {
            let lo = start_idx.min(end_idx).min(samples.len().saturating_sub(1));
            let hi = start_idx.max(end_idx).min(samples.len().saturating_sub(1));
            samples
                .iter()
                .enumerate()
                .skip(lo)
                .take(hi - lo + 1)
                .collect()
        }
    }
}

struct BivariateWithSe {
    alpha_ppm_per_day: f64,
    se_alpha: Option<f64>,
    beta_ppm_per_c: f64,
    se_beta: Option<f64>,
    r2: f64,
    residual_rms_ppm: f64,
}

fn fit_bivariate_with_se(
    t_days: &[f64],
    temps_c: &[f64],
    y_ppm: &[f64],
    ref_temp_c: f64,
) -> Option<BivariateWithSe> {
    let (intercept_ppm, alpha_ppm_per_day, beta_ppm_per_c, r2, residual_rms_ppm) =
        fit_bivariate_time_temp(t_days, temps_c, y_ppm, ref_temp_c)?;
    let n = t_days.len();
    let nf = n as f64;
    let mean_t = t_days.iter().sum::<f64>() / nf;
    let mean_u = temps_c.iter().map(|&tc| tc - ref_temp_c).sum::<f64>() / nf;

    let mut s_tt = 0.0;
    let mut s_uu = 0.0;
    let mut s_tu = 0.0;
    let mut ss_res = 0.0;
    for i in 0..n {
        let dt = t_days[i] - mean_t;
        let du = (temps_c[i] - ref_temp_c) - mean_u;
        s_tt += dt * dt;
        s_uu += du * du;
        s_tu += dt * du;
        let pred = intercept_ppm
            + alpha_ppm_per_day * t_days[i]
            + beta_ppm_per_c * (temps_c[i] - ref_temp_c);
        let err = y_ppm[i] - pred;
        ss_res += err * err;
    }

    let det = s_tt * s_uu - s_tu * s_tu;
    let (se_alpha, se_beta) = if n > 3 && det > 1e-15 {
        let sigma2 = ss_res / ((n - 3) as f64);
        let var_a = (sigma2 * s_uu / det).max(0.0);
        let var_b = (sigma2 * s_tt / det).max(0.0);
        (Some(var_a.sqrt()), Some(var_b.sqrt()))
    } else {
        (None, None)
    };

    Some(BivariateWithSe {
        alpha_ppm_per_day,
        se_alpha,
        beta_ppm_per_c,
        se_beta,
        r2,
        residual_rms_ppm,
    })
}

fn compute_modal_temp_half_c(temps: &[f64]) -> f64 {
    if temps.is_empty() {
        return 35.0;
    }
    let mut buckets: BTreeMap<i32, usize> = BTreeMap::new();
    for &t in temps {
        let k = (t * 2.0).round() as i32;
        *buckets.entry(k).or_insert(0) += 1;
    }
    buckets
        .into_iter()
        .max_by_key(|&(_, cnt)| cnt)
        .map(|(k, _)| (k as f64) * 0.5)
        .unwrap_or(temps[0])
}

fn compute_iso_thermal_report(
    sliced: &[(usize, &Cal72Sample)],
    raw_ppms: &[f64],
    explicit_target: Option<f64>,
    tolerance_c: f64,
) -> IsoThermalReport {
    // Group into exact `0.1 °C` quantized buckets (`(temp_c * 10.0).round()`)
    let mut tenths: BTreeMap<i32, Vec<usize>> = BTreeMap::new();
    for (k, &(_, s)) in sliced.iter().enumerate() {
        let bucket = (s.temp_c * 10.0).round() as i32;
        tenths.entry(bucket).or_default().push(k);
    }

    let mut recurring_bands: Vec<IsoThermalBandSummary> = Vec::new();
    // Fixed-effects within-stratum accumulator: `sum_k sum_i (t_ki - t_k_bar)(y_ki - y_k_bar) / sum_k sum_i (t_ki - t_k_bar)^2`
    let mut fe_num = 0.0;
    let mut fe_den = 0.0;
    let mut fe_strata_count = 0usize;

    for (bucket_10x, idxs) in &tenths {
        if idxs.len() < 2 {
            continue;
        }
        let t0_h = sliced[idxs[0]].1.elapsed_hours;
        let t_last_h = sliced[*idxs.last().unwrap()].1.elapsed_hours;
        let span_h = (t_last_h - t0_h).max(0.0);
        if span_h < 1.0 {
            continue;
        }

        let b_days: Vec<f64> = idxs
            .iter()
            .map(|&i| (sliced[i].1.elapsed_hours - t0_h) / 24.0)
            .collect();
        let b_ppms: Vec<f64> = idxs.iter().map(|&i| raw_ppms[i]).collect();

        // Accumulate into multi-band fixed-effects estimator
        let n_b = b_days.len() as f64;
        let mean_t = b_days.iter().sum::<f64>() / n_b;
        let mean_y = b_ppms.iter().sum::<f64>() / n_b;
        let mut s_xx = 0.0;
        let mut s_xy = 0.0;
        for j in 0..b_days.len() {
            let dx = b_days[j] - mean_t;
            s_xx += dx * dx;
            s_xy += dx * (b_ppms[j] - mean_y);
        }
        if s_xx > 1e-8 {
            fe_num += s_xy;
            fe_den += s_xx;
            fe_strata_count += 1;
        }

        let ols = fit_univariate_ols(&b_days, &b_ppms);
        recurring_bands.push(IsoThermalBandSummary {
            center_temp_c: (*bucket_10x as f64) * 0.1,
            sample_count: idxs.len(),
            span_hours: span_h,
            first_ppm: b_ppms[0],
            last_ppm: *b_ppms.last().unwrap(),
            net_delta_ppm: *b_ppms.last().unwrap() - b_ppms[0],
            ols_drift_ppm_per_day: ols.map(|(_, sl, _)| sl),
            r2: ols.map(|(_, _, r2)| r2),
        });
    }

    // Rank recurring bands by coverage score (`span_hours * ln(count + 1)`)
    recurring_bands.sort_by(|a, b| {
        let score_a = a.span_hours * ((a.sample_count as f64 + 1.0).ln());
        let score_b = b.span_hours * ((b.sample_count as f64 + 1.0).ln());
        score_b
            .partial_cmp(&score_a)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let default_target = recurring_bands
        .first()
        .map(|b| b.center_temp_c)
        .or_else(|| sliced.first().map(|(_, s)| (s.temp_c * 10.0).round() * 0.1))
        .unwrap_or(35.0);
    let target_temp_c = explicit_target.unwrap_or(default_target);
    recurring_bands.truncate(10);

    // Filter records matching `|T_i - target_temp_c| <= tolerance_c`
    let matched_k: Vec<usize> = sliced
        .iter()
        .enumerate()
        .filter_map(|(k, &(_, s))| ((s.temp_c - target_temp_c).abs() <= tolerance_c).then_some(k))
        .collect();

    let mut matched_rows = Vec::with_capacity(matched_k.len());
    let mut m_days = Vec::with_capacity(matched_k.len());
    let mut m_ppms = Vec::with_capacity(matched_k.len());

    if let Some(&first_k) = matched_k.first() {
        let first_h = sliced[first_k].1.elapsed_hours;
        let first_c = sliced[first_k].1.cal72.max(1e-12);
        let mut prev_h_ppm: Option<(f64, f64)> = None;

        for &k in &matched_k {
            let (orig_idx, s) = sliced[k];
            let dh = (s.elapsed_hours - first_h).max(0.0);
            let d_ppm = ((s.cal72 - first_c) / first_c) * 1e6;
            let step_rate = prev_h_ppm.and_then(|(ph, pp)| {
                let dt_d = (dh - ph) / 24.0;
                (dt_d >= (5.0 / 1440.0)).then_some((d_ppm - pp) / dt_d)
            });
            prev_h_ppm = Some((dh, d_ppm));
            m_days.push(dh / 24.0);
            m_ppms.push(d_ppm);
            matched_rows.push(IsoThermalMatchRow {
                original_index: orig_idx,
                timestamp_utc: s.timestamp_utc,
                hours_from_first_match: dh,
                temp_c: s.temp_c,
                cal72: s.cal72,
                delta_ppm_from_first_match: d_ppm,
                step_ppm_per_day_from_prev: step_rate,
            });
        }
    }

    let matched_span_hours = matched_rows
        .last()
        .map(|r| r.hours_from_first_match)
        .unwrap_or(0.0);
    let iso_endpoint_ppm_per_day = if matched_span_hours >= 0.5 && matched_rows.len() >= 2 {
        Some(matched_rows.last().unwrap().delta_ppm_from_first_match / (matched_span_hours / 24.0))
    } else {
        None
    };

    let iso_ols = fit_univariate_ols(&m_days, &m_ppms);
    let iso_residual_rms_ppm = iso_ols.map(|(ic, sl, _)| {
        let ss: f64 = m_days
            .iter()
            .zip(m_ppms.iter())
            .map(|(&d, &y)| {
                let e = y - (ic + sl * d);
                e * e
            })
            .sum();
        (ss / (m_days.len().max(1) as f64)).sqrt()
    });

    let multi_band_consensus_ppm_per_day = (fe_den > 1e-6).then_some(fe_num / fe_den);

    IsoThermalReport {
        target_temp_c,
        tolerance_c,
        matched_rows,
        matched_span_hours,
        iso_endpoint_ppm_per_day,
        iso_ols_ppm_per_day: iso_ols.map(|(_, s, _)| s),
        iso_ols_r2: iso_ols.map(|(_, _, r2)| r2),
        iso_residual_rms_ppm,
        recurring_bands,
        multi_band_consensus_ppm_per_day,
        multi_band_count: fe_strata_count,
    }
}

fn compute_theil_sen_slope(t_days: &[f64], y_ppm: &[f64], span_days: f64) -> Option<f64> {
    let n = t_days.len();
    if n < 3 || span_days < (10.0 / 1440.0) {
        return None;
    }
    // Subsample deterministically to <= 180 points so O(N^2) pairwise median stays instantaneous
    let stride = (n / 180).max(1);
    let idx: Vec<usize> = (0..n).step_by(stride).collect();
    let min_dt = (span_days * 0.08).max(1.0 / 24.0).min(span_days * 0.5);

    let mut slopes = Vec::new();
    for a in 0..idx.len() {
        for b in (a + 1)..idx.len() {
            let i = idx[a];
            let j = idx[b];
            let dt = t_days[j] - t_days[i];
            if dt >= min_dt {
                slopes.push((y_ppm[j] - y_ppm[i]) / dt);
            }
        }
    }
    if slopes.is_empty() {
        return None;
    }
    slopes.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    let mid = slopes.len() / 2;
    if slopes.len() % 2 == 1 {
        Some(slopes[mid])
    } else {
        Some(0.5 * (slopes[mid - 1] + slopes[mid]))
    }
}

fn classify_window_verdict(
    n: usize,
    span_hours: f64,
    any_hw_err: bool,
    drift_ppm_per_day: Option<f64>,
) -> U180HealthVerdict {
    if any_hw_err {
        return U180HealthVerdict::CriticalHardwareFault;
    }
    if n < 2 {
        return U180HealthVerdict::CollectingBaseline;
    }
    let rate = drift_ppm_per_day.unwrap_or(0.0).abs();
    if span_hours < 24.0 {
        if rate > SN18A_MAX_DRIFT_PPM_PER_DAY * 1.5 {
            U180HealthVerdict::MarginalWatch
        } else {
            U180HealthVerdict::WarmingUpNominal
        }
    } else if rate > SN18A_MAX_DRIFT_PPM_PER_DAY {
        U180HealthVerdict::Sn18aDriftFail
    } else if rate > WATCH_DRIFT_PPM_PER_DAY {
        U180HealthVerdict::MarginalWatch
    } else if rate <= 0.05 {
        U180HealthVerdict::ReferenceGrade
    } else {
        U180HealthVerdict::HealthyPass
    }
}

fn compute_temp_trends(
    t_days: &[f64],
    temps: &[f64],
    detrended_ppms: &[f64],
    modal_c: f64,
    ref_temp_c: f64,
    baseline_cal72: f64,
    beta_ppm_per_c: f64,
) -> TempTrendReport {
    let n = temps.len();
    let min_c = temps.iter().copied().fold(f64::INFINITY, f64::min);
    let max_c = temps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mean_c = temps.iter().sum::<f64>() / (n.max(1) as f64);
    let var_c = temps
        .iter()
        .map(|&t| {
            let d = t - mean_c;
            d * d
        })
        .sum::<f64>()
        / (n.max(1) as f64);
    let std_dev_c = var_c.sqrt();
    let pk_to_pk_c = (max_c - min_c).max(0.0);

    let ambient_trend_c_per_day = fit_univariate_ols(t_days, temps).map(|(_, s, _)| s);

    // Thermal lag cross-correlations for lags 0, 1, 2, 3 samples
    let mut lag_correlations = Vec::new();
    let mut best_lag = 0usize;
    let mut best_abs_r = -1.0_f64;
    for lag in 0..=3 {
        if n > lag + 3 {
            let x_lag = &temps[..(n - lag)];
            let y_cur = &detrended_ppms[lag..];
            if let Some(r) = pearson_r(x_lag, y_cur) {
                if r.abs() > best_abs_r {
                    best_abs_r = r.abs();
                    best_lag = lag;
                }
                lag_correlations.push((lag, r));
            }
        }
    }

    // Warming vs cooling hysteresis check on residuals `detrended_ppm - beta * (T - ref_temp_c)`
    let mut warming_res = Vec::new();
    let mut cooling_res = Vec::new();
    for i in 1..n {
        let dt_h = (t_days[i] - t_days[i - 1]) * 24.0;
        if dt_h <= 0.01 {
            continue;
        }
        let d_temp_rate = (temps[i] - temps[i - 1]) / dt_h;
        let res = detrended_ppms[i] - beta_ppm_per_c * (temps[i] - ref_temp_c);
        if d_temp_rate >= 0.05 {
            warming_res.push(res);
        } else if d_temp_rate <= -0.05 {
            cooling_res.push(res);
        }
    }
    let hysteresis_gap_ppm = if warming_res.len() >= 3 && cooling_res.len() >= 3 {
        let w_mean = warming_res.iter().sum::<f64>() / (warming_res.len() as f64);
        let c_mean = cooling_res.iter().sum::<f64>() / (cooling_res.len() as f64);
        Some(w_mean - c_mean)
    } else {
        None
    };

    // 0.5 °C occupancy histogram with empirical detrended offset
    let mean_detrended = detrended_ppms.iter().sum::<f64>() / (n.max(1) as f64);
    let mut bins_map: BTreeMap<i32, Vec<f64>> = BTreeMap::new();
    for i in 0..n {
        let b = (temps[i] * 2.0).round() as i32;
        bins_map
            .entry(b)
            .or_default()
            .push(detrended_ppms[i] - mean_detrended);
    }
    let mut histogram_bins: Vec<TempHistogramBin> = bins_map
        .into_iter()
        .map(|(b, vals)| {
            let center = (b as f64) * 0.5;
            let cnt = vals.len();
            let emp_off = vals.iter().sum::<f64>() / (cnt as f64);
            let model_off = beta_ppm_per_c * (center - ref_temp_c);
            let chosen_off = if beta_ppm_per_c.abs() > 1e-6 {
                model_off
            } else {
                emp_off
            };
            TempHistogramBin {
                bin_center_c: center,
                count: cnt,
                share_pct: (cnt as f64) * 100.0 / (n.max(1) as f64),
                mean_detrended_offset_ppm: emp_off,
                expected_cal72: baseline_cal72 * (1.0 + chosen_off * 1e-6),
            }
        })
        .collect();
    histogram_bins.sort_by(|a, b| {
        a.bin_center_c
            .partial_cmp(&b.bin_center_c)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    TempTrendReport {
        min_c,
        max_c,
        mean_c,
        modal_c,
        std_dev_c,
        pk_to_pk_c,
        ambient_trend_c_per_day,
        lag_correlations,
        best_lag_samples: best_lag,
        hysteresis_gap_ppm,
        histogram_bins,
    }
}

fn pearson_r(x: &[f64], y: &[f64]) -> Option<f64> {
    let n = x.len().min(y.len());
    if n < 3 {
        return None;
    }
    let nf = n as f64;
    let mx = x[..n].iter().sum::<f64>() / nf;
    let my = y[..n].iter().sum::<f64>() / nf;
    let mut s_xy = 0.0;
    let mut s_xx = 0.0;
    let mut s_yy = 0.0;
    for i in 0..n {
        let dx = x[i] - mx;
        let dy = y[i] - my;
        s_xy += dx * dy;
        s_xx += dx * dx;
        s_yy += dy * dy;
    }
    let den = (s_xx * s_yy).sqrt();
    (den > 1e-12).then_some((s_xy / den).clamp(-1.0, 1.0))
}

fn compute_drift_projections(
    baseline_cal72: f64,
    latest_norm_ppm: f64,
    alpha_ppm_per_day: f64,
    ci95_ppm_per_day: f64,
    beta_ppm_per_c: f64,
    lab_temp_guard_c: f64,
) -> DriftProjectionReport {
    let specs = [
        ("24 Hours (+1 d)", 1.0),
        ("1 Week (+7 d)", 7.0),
        ("SN18A Window (+10 d)", 10.0),
        ("1 Month (+30 d)", 30.0),
        ("90-Day Spec (+90 d)", 90.0),
        ("6 Months (+180 d)", 180.0),
        ("1-Year Spec (+365 d)", 365.0),
    ];

    let thermal_guard_ppm = beta_ppm_per_c.abs() * lab_temp_guard_c;
    let horizons = specs
        .into_iter()
        .map(|(lbl, days)| {
            let d_now = alpha_ppm_per_day * days;
            let tot = latest_norm_ppm + d_now;
            let ci = ci95_ppm_per_day * days;
            let worst = d_now.abs() + ci + thermal_guard_ppm;
            DriftHorizonRow {
                label: lbl.to_string(),
                horizon_days: days,
                delta_from_now_ppm: d_now,
                total_from_baseline_ppm: tot,
                stat_ci95_ppm: ci,
                worst_case_with_temp_guard_ppm: worst,
                projected_cal72: baseline_cal72 * (1.0 + tot * 1e-6),
            }
        })
        .collect();

    let abs_a = alpha_ppm_per_day.abs();
    let budget_defs = [
        (
            "0.50 ppm Sub-ppm Transfer Guard (run ACAL DCV before)",
            0.50,
        ),
        ("1.00 ppm Routine Lab Guard", 1.00),
        ("2.60 ppm 3458A Opt 002 90-Day 10 V Spec", 2.60),
        ("4.00 ppm 3458A Opt 002 1-Yr / Std 90-Day Spec", 4.00),
        ("8.00 ppm 3458A Standard 1-Year 10 V Spec", 8.00),
    ];
    let budgets = budget_defs
        .into_iter()
        .map(|(name, lim)| {
            let days_opt = (abs_a >= 1e-5).then_some(lim / abs_a);
            let status_note = match days_opt {
                None => "Negligible drift (> 100 yrs)".to_string(),
                Some(d) if d < 2.0 => {
                    format!("Consumed in {:.1} hours without ACAL DCV!", d * 24.0)
                }
                Some(d) if d < 30.0 => format!("Consumed in {d:.1} days without ACAL DCV"),
                Some(d) if d <= 365.0 => format!("Holds for {d:.0} days between ACALs"),
                Some(d) => format!("Holds > {:.1} years ({d:.0} d)", d / 365.25),
            };
            ThresholdBudgetRow {
                budget_name: name.to_string(),
                limit_ppm: lim,
                days_to_reach: days_opt,
                status_note,
            }
        })
        .collect();

    DriftProjectionReport {
        used_drift_ppm_per_day: alpha_ppm_per_day,
        used_ci95_ppm_per_day: ci95_ppm_per_day,
        used_tempco_ppm_per_c: beta_ppm_per_c,
        lab_temp_guard_c,
        horizons,
        budgets,
    }
}

fn compute_stability_and_noise(
    sliced: &[(usize, &Cal72Sample)],
    points: &[WindowedPoint],
) -> StabilityAndNoiseReport {
    let n = points.len();
    let mut dt_list = Vec::new();
    let mut adj_steps = Vec::new();
    let mut raw_steps = Vec::new();

    for i in 1..n {
        let dt_h = (points[i].hours - points[i - 1].hours).max(0.0);
        if dt_h > 0.0 {
            dt_list.push(dt_h);
        }
        raw_steps.push(points[i].raw_ppm - points[i - 1].raw_ppm);
        adj_steps.push(points[i].temp_normalized_ppm - points[i - 1].temp_normalized_ppm);
    }

    let median_cadence_hours = median_of_slice(&dt_list);
    let acal_repeatability_floor_ppm = if adj_steps.len() >= 2 {
        let ss: f64 = adj_steps.iter().map(|&d| d * d).sum();
        Some((ss / (2.0 * adj_steps.len() as f64)).sqrt())
    } else {
        None
    };

    // Robust MAD repeatability & step-jump detection
    let (robust_acal_floor_ppm, step_jumps) = if adj_steps.len() >= 4 {
        let med = median_of_slice(&adj_steps).unwrap_or(0.0);
        let abs_devs: Vec<f64> = adj_steps.iter().map(|&d| (d - med).abs()).collect();
        let mad = median_of_slice(&abs_devs).unwrap_or(0.0);
        let sigma_rob = (1.4826 * mad).max(0.03);
        let rob_floor = sigma_rob / std::f64::consts::SQRT_2;

        let mut jumps = Vec::new();
        for i in 1..n {
            let step_adj = adj_steps[i - 1];
            let z = (step_adj - med).abs() / sigma_rob;
            if z >= 4.5 && step_adj.abs() >= 0.65 {
                jumps.push(StepJumpEvent {
                    original_index: points[i].original_index,
                    timestamp_utc: points[i].timestamp_utc,
                    elapsed_hours: points[i].hours,
                    dt_hours: (points[i].hours - points[i - 1].hours).max(0.0),
                    delta_temp_c: points[i].temp_c - points[i - 1].temp_c,
                    raw_step_ppm: raw_steps[i - 1],
                    temp_adjusted_step_ppm: step_adj,
                    robust_z_score: z,
                });
            }
        }
        (Some(rob_floor), jumps)
    } else {
        (acal_repeatability_floor_ppm, Vec::new())
    };

    // Multi-stride overlapping Allan deviation `sigma_y(m * tau_0)` on fractional CAL? 72 ppm
    let tau0_h = median_cadence_hours.unwrap_or(1.0).max(1.0 / 60.0);
    let mut allan_strides = Vec::new();
    for &m in &[1usize, 2, 4, 8, 16, 32, 64] {
        if n < m + 2 {
            break;
        }
        // Fractional frequency/gain step over stride `m`: `y_bar_k = x[k + m] - x[k]` (or point-to-point overlapping difference)
        let pair_cnt = n - m - 1;
        if pair_cnt < 1 {
            break;
        }
        let mut sum_raw = 0.0;
        let mut sum_norm = 0.0;
        let mut used = 0usize;
        for k in 0..(n - m) {
            let d_raw = points[k + m].raw_ppm - points[k].raw_ppm;
            let d_norm = points[k + m].temp_normalized_ppm - points[k].temp_normalized_ppm;
            sum_raw += d_raw * d_raw;
            sum_norm += d_norm * d_norm;
            used += 1;
        }
        if used > 0 {
            allan_strides.push(AllanStridePoint {
                stride_m: m,
                tau_hours: (m as f64) * tau0_h,
                raw_allan_ppm: (sum_raw / (2.0 * used as f64)).sqrt(),
                temp_norm_allan_ppm: (sum_norm / (2.0 * used as f64)).sqrt(),
                pair_count: used,
            });
        }
    }

    // External `CAL? 1,1` (40k) and `CAL? 2,1` (7V) continuity check
    let c40k_vals: Vec<f64> = sliced.iter().filter_map(|(_, s)| s.cal_40k_ohm).collect();
    let (cal_40k_nominal_ohm, cal_40k_span_ppm) = span_nominal_and_ppm(&c40k_vals);

    let c7v_vals: Vec<f64> = sliced.iter().filter_map(|(_, s)| s.cal_7v_ref).collect();
    let (cal_7v_nominal_v, cal_7v_span_ppm) = span_nominal_and_ppm(&c7v_vals);

    let external_cal_changed_mid_window =
        cal_40k_span_ppm.unwrap_or(0.0) > 0.05 || cal_7v_span_ppm.unwrap_or(0.0) > 0.05;

    // Live 10 V RMS noise & NPLC 1/100 aperture offset stats
    let noises: Vec<f64> = sliced.iter().filter_map(|(_, s)| s.rms_noise_ppm).collect();
    let live_rms_noise_mean_ppm =
        (!noises.is_empty()).then(|| noises.iter().sum::<f64>() / (noises.len() as f64));
    let live_rms_noise_max_ppm =
        (!noises.is_empty()).then(|| noises.iter().copied().fold(0.0_f64, f64::max));

    let ap_offs: Vec<f64> = sliced
        .iter()
        .filter_map(|(_, s)| s.nplc1_vs_100_ppm)
        .collect();
    let aperture_offset_mean_ppm =
        (!ap_offs.is_empty()).then(|| ap_offs.iter().sum::<f64>() / (ap_offs.len() as f64));
    let aperture_offset_max_abs_ppm =
        (!ap_offs.is_empty()).then(|| ap_offs.iter().map(|v| v.abs()).fold(0.0_f64, f64::max));

    StabilityAndNoiseReport {
        median_cadence_hours,
        acal_repeatability_floor_ppm,
        robust_acal_floor_ppm,
        allan_strides,
        step_jumps,
        cal_40k_nominal_ohm,
        cal_40k_span_ppm,
        cal_7v_nominal_v,
        cal_7v_span_ppm,
        external_cal_changed_mid_window,
        live_rms_noise_mean_ppm,
        live_rms_noise_max_ppm,
        aperture_offset_mean_ppm,
        aperture_offset_max_abs_ppm,
    }
}

fn span_nominal_and_ppm(vals: &[f64]) -> (Option<f64>, Option<f64>) {
    if vals.is_empty() {
        return (None, None);
    }
    let nom = vals[0];
    if nom.abs() < 1e-12 {
        return (Some(nom), Some(0.0));
    }
    let lo = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    (Some(nom), Some(((hi - lo) / nom.abs()) * 1e6))
}

fn median_of_slice(vals: &[f64]) -> Option<f64> {
    if vals.is_empty() {
        return None;
    }
    let mut sorted = vals.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let m = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[m])
    } else {
        Some(0.5 * (sorted[m - 1] + sorted[m]))
    }
}

fn build_expert_notes(
    drift: &NormalizedDriftComparison,
    iso: &IsoThermalReport,
    temp: &TempTrendReport,
    stab: &StabilityAndNoiseReport,
    span_hours: f64,
) -> Vec<String> {
    let mut notes = Vec::new();

    if let Some(rec) = drift.recommended_ppm_per_day {
        let sn_status = if rec.abs() > SN18A_MAX_DRIFT_PPM_PER_DAY {
            "EXCEEDS Agilent Service Note 3458A-18A (±0.43 ppm/day) — A3 U180 drift confirmed"
        } else if rec.abs() > WATCH_DRIFT_PPM_PER_DAY {
            "Within ±0.43 ppm/day ceiling, above ±0.20 ppm/day watch band"
        } else {
            "Comfortably within Service Note 3458A-18A (±0.43 ppm/day)"
        };
        notes.push(format!(
            "Normalized U180 Drift: {rec:+.4} ppm/day ({}) — {sn_status}.",
            drift.recommendation_basis
        ));
    }

    if let (Some(iso_s), Some(multi_s)) = (
        drift.iso_single_band_ppm_per_day,
        drift.iso_multi_band_ppm_per_day,
    ) {
        notes.push(format!(
            "Model-Free Same-Temp Verification: {iso_s:+.4} ppm/day at exact {:.1} ± {:.2} °C ({} matched records over {:.1} h); {multi_s:+.4} ppm/day pooled across {} constant-TEMP? strata.",
            iso.target_temp_c,
            iso.tolerance_c,
            iso.matched_rows.len(),
            iso.matched_span_hours,
            iso.multi_band_count
        ));
    }

    if let (Some(ols_a), Some(rob_a)) = (
        drift.bivariate_ols_ppm_per_day,
        drift.robust_theil_sen_ppm_per_day,
    ) {
        let gap = (ols_a - rob_a).abs();
        if gap > 0.25 && !stab.step_jumps.is_empty() {
            notes.push(format!(
                "Step-Jump vs Smooth Aging Split: OLS slope ({ols_a:+.3} ppm/d) differs from step-immune Theil-Sen median slope ({rob_a:+.3} ppm/d) because {} discrete step jump(s) occurred in this window.",
                stab.step_jumps.len()
            ));
        }
    }

    if !stab.step_jumps.is_empty() {
        let worst = stab
            .step_jumps
            .iter()
            .max_by(|a, b| {
                a.temp_adjusted_step_ppm
                    .abs()
                    .partial_cmp(&b.temp_adjusted_step_ppm.abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap();
        notes.push(format!(
            "Discrete Step Discontinuity Detected: {} ACAL step jump(s) flagged (largest: {:+.2} ppm temp-adjusted over {:.2} h at t = {:.1} h). Inspect Tab 4 or analyze pre/post windows separately.",
            stab.step_jumps.len(),
            worst.temp_adjusted_step_ppm,
            worst.dt_hours,
            worst.elapsed_hours
        ));
    }

    if temp.best_lag_samples > 0 {
        notes.push(format!(
            "Thermal Lag Detected: CAL? 72 correlates most strongly with TEMP? delayed by {} cycle(s), indicating thermal time-constant lag between the temperature sensor and A3/A9.",
            temp.best_lag_samples
        ));
    }

    if stab.external_cal_changed_mid_window {
        notes.push(
            "External CAL Constant Change Warning: CAL? 1,1 (40 kOhm) or CAL? 2,1 (7 V ref) shifted during this window — slice before or after the external calibration event.".into(),
        );
    }

    if span_hours < 168.0 {
        notes.push(format!(
            "Window Span ({:.1} h / {:.2} d): Agilent Service Note 3458A-18A recommends 7–10 days (168–240 h) for a formal certificate verdict.",
            span_hours,
            span_hours / 24.0
        ));
    }

    notes
}

fn empty_deep_analysis(
    slot_id: &str,
    meter_id: &str,
    total_n: usize,
    total_span_h: f64,
    spec: &AnalysisWindowSpec,
) -> DeepSlotAnalysis {
    let ref_t = spec.reference_temp_c.unwrap_or(35.0);
    DeepSlotAnalysis {
        slot_id: slot_id.to_string(),
        meter_id: meter_id.to_string(),
        total_session_samples: total_n,
        total_session_span_hours: total_span_h,
        window_start_hours: 0.0,
        window_end_hours: 0.0,
        window_span_hours: 0.0,
        baseline_cal72: 1.0,
        latest_cal72: 1.0,
        points: Vec::new(),
        drift: NormalizedDriftComparison {
            reference_temp_c: ref_t,
            raw_endpoint_ppm_per_day: None,
            raw_ols_ppm_per_day: None,
            endpoint_temp_mismatch_c: None,
            bivariate_ols_ppm_per_day: None,
            bivariate_ols_ci95_ppm_per_day: None,
            tempco_ppm_per_c: None,
            tempco_ci95_ppm_per_c: None,
            bivariate_r2: None,
            bivariate_residual_rms_ppm: None,
            iso_single_band_ppm_per_day: None,
            iso_multi_band_ppm_per_day: None,
            robust_theil_sen_ppm_per_day: None,
            recommended_ppm_per_day: None,
            recommendation_basis: "No samples in selected window".into(),
            window_verdict: U180HealthVerdict::CollectingBaseline,
        },
        iso_thermal: IsoThermalReport {
            target_temp_c: ref_t,
            tolerance_c: spec.iso_tolerance_c,
            matched_rows: Vec::new(),
            matched_span_hours: 0.0,
            iso_endpoint_ppm_per_day: None,
            iso_ols_ppm_per_day: None,
            iso_ols_r2: None,
            iso_residual_rms_ppm: None,
            recurring_bands: Vec::new(),
            multi_band_consensus_ppm_per_day: None,
            multi_band_count: 0,
        },
        temp_trends: TempTrendReport {
            min_c: 0.0,
            max_c: 0.0,
            mean_c: 0.0,
            modal_c: ref_t,
            std_dev_c: 0.0,
            pk_to_pk_c: 0.0,
            ambient_trend_c_per_day: None,
            lag_correlations: Vec::new(),
            best_lag_samples: 0,
            hysteresis_gap_ppm: None,
            histogram_bins: Vec::new(),
        },
        projections: compute_drift_projections(
            1.0,
            0.0,
            0.0,
            0.0,
            0.0,
            spec.lab_temp_guard_plus_minus_c.abs(),
        ),
        stability: StabilityAndNoiseReport {
            median_cadence_hours: None,
            acal_repeatability_floor_ppm: None,
            robust_acal_floor_ppm: None,
            allan_strides: Vec::new(),
            step_jumps: Vec::new(),
            cal_40k_nominal_ohm: None,
            cal_40k_span_ppm: None,
            cal_7v_nominal_v: None,
            cal_7v_span_ppm: None,
            external_cal_changed_mid_window: false,
            live_rms_noise_mean_ppm: None,
            live_rms_noise_max_ppm: None,
            aperture_offset_mean_ppm: None,
            aperture_offset_max_abs_ppm: None,
        },
        expert_notes: vec!["No samples fall inside the active window bounds.".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cal72_monitor::{ingest_external_log_str, renormalize_samples};
    use chrono::TimeZone;

    #[test]
    fn iso_thermal_matching_and_window_slicing_recover_true_u180_drift_and_step_jumps() {
        let t0 = Utc.with_ymd_and_hms(2026, 11, 25, 0, 0, 0).unwrap();
        let c0 = 1.001_680_00_f64;
        let true_alpha = -0.65_f64; // ppm/day U180 drift
        let true_beta = -0.40_f64; // ppm/°C tempco
        let mut samples = Vec::new();

        // 8 days, 2-hour cadence (97 points), diurnal 38.5..40.5 °C quantized to 0.1 °C,
        // plus an initial +1.2 ppm warm-up transient in first 6 hours AND a -4.0 ppm step jump at t = 120 h!
        for i in 0..=96 {
            let h = (i as f64) * 2.0;
            let days = h / 24.0;
            let raw_t = 39.5 + 1.0 * (2.0 * std::f64::consts::PI * (h / 24.0)).sin();
            let temp_c = (raw_t * 10.0).round() * 0.1;
            let warmup = if h < 6.0 { 1.2 * (1.0 - h / 6.0) } else { 0.0 };
            let jump = if h >= 120.0 { -4.0 } else { 0.0 };
            let ppm = warmup + jump + true_alpha * days + true_beta * (temp_c - 39.5);
            samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::hours(i * 2),
                elapsed_hours: h,
                slot_id: "slot_1".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c,
                cal72: c0 * (1.0 + ppm * 1e-6),
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: Some(39_999.42),
                cal_7v_ref: Some(7.197_86),
                calnum: Some(100 + i as u32),
                dcv_mean_v: None,
                rms_noise_ppm: Some(0.009),
                allan_dev_ppm: Some(0.007),
                nplc1_vs_100_ppm: Some(0.02),
                err_codes: String::new(),
            });
        }
        renormalize_samples(&mut samples);

        // 1. Full window detects the discrete -4.0 ppm step jump at t = 120 h!
        let full = analyze_slot_deep("slot_1", &samples, &AnalysisWindowSpec::default());
        assert!(!full.stability.step_jumps.is_empty());
        assert!(full
            .stability
            .step_jumps
            .iter()
            .any(|j| (j.elapsed_hours - 120.0).abs() < 0.1
                && (j.temp_adjusted_step_ppm - (-4.0)).abs() < 0.25));
        // Robust Theil-Sen slope stays closer to -0.65 ppm/d than OLS (-1.15 ppm/d pulled by -4 ppm jump)
        let ols_full = full.drift.bivariate_ols_ppm_per_day.unwrap();
        let rob_full = full.drift.robust_theil_sen_ppm_per_day.unwrap();
        assert!(ols_full < -1.0);
        assert!(rob_full > ols_full + 0.15);

        // 2. Slice custom window `[8.0 h .. 118.0 h]` (post-warmup, pre-step-jump!) and verify
        //    both Bivariate OLS AND exact Iso-Thermal (`39.5 ± 0.05 °C`) recover `-0.65 ppm/day`!
        let clean_spec = AnalysisWindowSpec {
            mode: AnalysisWindowMode::ElapsedHoursRange {
                start_h: 8.0,
                end_h: 118.0,
            },
            rezero_to_window_start: true,
            reference_temp_c: Some(39.5),
            iso_target_temp_c: Some(39.5),
            iso_tolerance_c: 0.055,
            lab_temp_guard_plus_minus_c: 1.0,
        };
        let clean = analyze_slot_deep("slot_1", &samples, &clean_spec);
        assert!(clean.stability.step_jumps.is_empty());
        assert!((clean.drift.bivariate_ols_ppm_per_day.unwrap() - true_alpha).abs() < 0.01);
        assert!((clean.drift.tempco_ppm_per_c.unwrap() - true_beta).abs() < 0.01);
        assert!((clean.iso_thermal.iso_ols_ppm_per_day.unwrap() - true_alpha).abs() < 0.02);
        assert!(
            (clean.iso_thermal.multi_band_consensus_ppm_per_day.unwrap() - true_alpha).abs() < 0.02
        );
        assert!(clean.iso_thermal.matched_rows.len() >= 6);
        assert!(!clean.stability.allan_strides.is_empty());
    }

    #[test]
    fn wingpib_imported_session_analyzes_iso_thermal_and_projections() {
        let wingpib_csv = "\
SerialNumber,TESTUNIT01,,,,,,,,,,,,,,,,,
,,,,,,,,,,,,,,,,,,
Day,Date,Time,Temp,CAL? 72,CAL? 1,1 40k,CAL? 2,1 Vref,CAL? 1,1 Dev,CAL? 2,1 Dev,Days From Day 1,Days From Last,Drift ppm Day 1,Avg ppm/day,Drift ppm Last,Notes
1,11/25/26,8:00,39.6,1.00168400,39.9994224E+03,7.19786417E+00,0,0,0,0,0,0,0,[AUTO] ACAL DCV,,,,
2,11/26/26,8:00,40.2,1.00168150,39.9994224E+03,7.19786417E+00,0,0,1.0,1.0,-2.50,2.50,-2.50,[AUTO] ACAL DCV,,,,
3,11/27/26,8:00,39.6,1.00168000,39.9994224E+03,7.19786417E+00,0,0,2.0,1.0,-3.99,2.00,-1.50,[AUTO] ACAL DCV,,,,
4,11/28/26,8:00,39.0,1.00167850,39.9994224E+03,7.19786417E+00,0,0,3.0,1.0,-5.49,1.83,-1.50,[AUTO] ACAL DCV,,,,
5,11/29/26,8:00,39.6,1.00167600,39.9994224E+03,7.19786417E+00,0,0,0,0,0,0,0,[AUTO] ACAL DCV,,,,
";
        let samples = ingest_external_log_str(wingpib_csv, "slot_1").unwrap();
        assert_eq!(samples.len(), 5);
        assert_eq!(samples[0].meter_id, "HP3458A (TESTUNIT01)");
        let deep = analyze_slot_deep("slot_1", &samples, &AnalysisWindowSpec::default());
        // At exact 39.6 °C (days 0, 2, 4), CAL? 72 dropped ~ -1.9967 ppm/day!
        let iso_slope = deep.iso_thermal.iso_ols_ppm_per_day.unwrap();
        assert!((iso_slope - (-1.9967)).abs() < 0.02);
        assert_eq!(deep.projections.horizons.len(), 7);
    }
}
