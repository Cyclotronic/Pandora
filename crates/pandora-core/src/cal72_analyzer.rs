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
    available_constants_in_samples, classify_u180_verdict_with_limit, constant_display_label,
    constant_kpi_stability_title, constant_uses_40k_ref, constant_uses_ltz_ref,
    fit_bivariate_time_temp_full, fit_univariate_ols, fit_univariate_ols_with_ci95,
    residual_autocorr_diagnostics, summarize_hp3458a_errors_refs, Cal72Sample, U180HealthVerdict,
    DEFAULT_DRIFT_LIMIT_PPM_PER_DAY, SN18A_MAX_DRIFT_PPM_PER_DAY, WATCH_DRIFT_PPM_PER_DAY,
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

fn default_constant_key() -> String {
    "CAL72".to_string()
}

fn default_true() -> bool {
    true
}

fn default_analyzer_drift_limit() -> f64 {
    DEFAULT_DRIFT_LIMIT_PPM_PER_DAY
}

/// Trend model used for forward stability forecasting and shaded 95% prediction cones.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum ForecastTrendModel {
    /// First-order linear drift (`y(t) = a + b·t`) using the recommended temp-normalized drift rate.
    Linear,
    /// Second-order polynomial drift (`y(t) = c0 + c1·t + c2·t²`) capturing aging curvature.
    #[default]
    Polynomial2,
    /// Logarithmic aging drift (`y(t) = a + b·ln(t + 1)`), classic resistor/reference stabilization curve.
    Logarithmic,
    /// Exponential drift (`y(t) = y_off + exp(a + b·t)` via shifted log-linear OLS).
    Exponential,
}

impl ForecastTrendModel {
    pub const ALL: [Self; 4] = [
        Self::Polynomial2,
        Self::Linear,
        Self::Logarithmic,
        Self::Exponential,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Polynomial2 => "Polynomial (2nd order)",
            Self::Logarithmic => "Logarithmic",
            Self::Exponential => "Exponential",
        }
    }

    pub fn api_key(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Polynomial2 => "poly2",
            Self::Logarithmic => "log",
            Self::Exponential => "exp",
        }
    }

    pub fn from_api_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "linear" => Self::Linear,
            "log" | "logarithmic" => Self::Logarithmic,
            "exp" | "exponential" => Self::Exponential,
            _ => Self::Polynomial2,
        }
    }
}

/// Complete user-configurable parameters for deep per-unit `CAL? 72` (or multi-constant) analysis.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnalysisWindowSpec {
    pub mode: AnalysisWindowMode,
    /// Selected 3458A calibration constant key (`"CAL72"`, `"CAL73"`, `"CAL78_R10k"`, `"CAL2"`, etc.).
    #[serde(default = "default_constant_key")]
    pub constant_key: String,
    /// Automatically rescale DCV/DCI constants for external 10 V calibration updates to `CAL? 2,1` (LTZ1000)
    /// (and Ohms constants for updates to `CAL? 1,1` 40 kOhm) so external cal steps do not masquerade as drift.
    #[serde(default = "default_true")]
    pub compensate_ltz_steps: bool,
    /// Reference `0 ppm` to the mean of the first 3 ACAL points rather than only the single initial sample.
    #[serde(default)]
    pub baseline_first_3_acals: bool,
    /// Daily drift watch limit (`ppm/day`, default `0.05 ppm/day`).
    #[serde(default = "default_analyzer_drift_limit")]
    pub drift_limit_ppm_per_day: f64,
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
    /// Selected forward prediction trend model (defaults to `Polynomial2`).
    #[serde(default)]
    pub forecast_model: ForecastTrendModel,
}

impl Default for AnalysisWindowSpec {
    fn default() -> Self {
        Self {
            mode: AnalysisWindowMode::FullSession,
            constant_key: default_constant_key(),
            compensate_ltz_steps: true,
            baseline_first_3_acals: false,
            drift_limit_ppm_per_day: DEFAULT_DRIFT_LIMIT_PPM_PER_DAY,
            rezero_to_window_start: false,
            reference_temp_c: None,
            iso_target_temp_c: None,
            iso_tolerance_c: 0.055,
            lab_temp_guard_plus_minus_c: 1.0,
            forecast_model: ForecastTrendModel::Polynomial2,
        }
    }
}

/// One sample inside the active analysis window, augmented with temperature- and LTZ-normalized values.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowedPoint {
    /// Original 0-based index in the full slot history.
    pub original_index: usize,
    pub timestamp_utc: DateTime<Utc>,
    /// Elapsed hours from Day-1 baseline (or from window start if `rezero_to_window_start`).
    pub hours: f64,
    pub temp_c: f64,
    /// Active constant numerical value (`CAL? 72` by default, or selected constant).
    pub cal72: f64,
    /// Unadjusted raw constant shift (`ppm`) relative to active baseline (`c0` or `c_win0`).
    pub raw_ppm: f64,
    /// Relative shift (`ppm`) of `CAL? 2,1` (7 V LTZ1000 ref) from baseline, when recorded.
    #[serde(default)]
    pub ltz_shift_ppm: Option<f64>,
    /// Relative shift (`ppm`) of `CAL? 1,1` (40 kOhm ref) from baseline, when recorded.
    #[serde(default)]
    pub r40k_shift_ppm: Option<f64>,
    /// Constant shift (`ppm`) after external calibration reference step rescaling (before tempco removal).
    #[serde(default)]
    pub ltz_dejumped_ppm: f64,
    /// High-resolution `CAL? 175` (`ACAL DCV`) internal temperature (`°C`), falling back to `CAL? 176` (`ACAL OHMS`) on legacy logs.
    #[serde(default)]
    pub acal_temp_176_c: Option<f64>,
    /// True when `acal_temp_176_c` came from `CAL? 175` (`ACAL DCV` temp) rather than legacy `CAL? 176`.
    #[serde(default)]
    pub acal_temp_is_175: bool,
    /// Temperature- and LTZ-normalized shift (`ppm`) adjusted to `reference_temp_c`:
    /// `ltz_dejumped_ppm - beta * (temp_c - reference_temp_c)`.
    pub temp_normalized_ppm: f64,
    /// Time-detrended shift (`ppm`) isolating pure thermal sensitivity:
    /// `raw_ppm - alpha * (hours - start_hours) / 24.0`.
    pub time_detrended_ppm: f64,
    /// Whether this record falls inside the active iso-thermal match band `|T - T_iso| <= tol`.
    pub is_iso_matched: bool,
    /// Fitted temperature-normalized regression curve value (`ppm`) at `reference_temp_c`.
    #[serde(default)]
    pub ols_fitted_ppm: f64,
    /// Point-wise 95% Student-`t` + AR(1)/HAC confidence half-width (`±ppm`) on `ols_fitted_ppm`.
    #[serde(default)]
    pub ols_ci95_band_ppm: f64,
    /// Regression residual `observed_ppm - model_ppm` (`ppm`) for residual diagnostics.
    #[serde(default)]
    pub ols_residual_ppm: f64,
    /// Local rate of temperature change `dT/dt` (`°C/hour`) for thermal hysteresis direction.
    #[serde(default)]
    pub temp_rate_c_per_h: f64,
    /// Lab ambient temperature (`°C`) from LAN THP sensor, when recorded.
    #[serde(default)]
    pub env_temp_c: Option<f64>,
    /// Lab ambient relative humidity (`%RH`) from LAN THP sensor, when recorded.
    #[serde(default)]
    pub env_rh_pct: Option<f64>,
    /// Lab ambient barometric pressure (`hPa`) from LAN THP sensor, when recorded.
    #[serde(default)]
    pub env_pressure_hpa: Option<f64>,
}

/// Environmental THP (Temperature / Humidity / Pressure) stability correlation analysis.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThpEnvironmentalAnalysis {
    pub temp_samples: usize,
    pub rh_samples: usize,
    pub pressure_samples: usize,
    pub temp_mean_c: Option<f64>,
    pub temp_min_c: Option<f64>,
    pub temp_max_c: Option<f64>,
    /// OLS sensitivity of time-detrended constant (`ppm`) vs lab ambient temperature (`ppm/°C`).
    pub temp_slope_ppm_per_c: Option<f64>,
    pub temp_r2: Option<f64>,
    /// Mean internal-minus-ambient thermal rise (`TEMP? - env_temp_c`, `°C`).
    pub internal_minus_ambient_mean_c: Option<f64>,
    pub rh_mean_pct: Option<f64>,
    pub rh_min_pct: Option<f64>,
    pub rh_max_pct: Option<f64>,
    /// OLS sensitivity of time-detrended constant (`ppm`) vs lab relative humidity (`ppm/%RH`).
    pub rh_slope_ppm_per_pct: Option<f64>,
    pub rh_r2: Option<f64>,
    pub pressure_mean_hpa: Option<f64>,
    pub pressure_min_hpa: Option<f64>,
    pub pressure_max_hpa: Option<f64>,
    /// OLS sensitivity of time-detrended constant (`ppm`) vs barometric pressure (`ppm/hPa`).
    pub pressure_slope_ppm_per_hpa: Option<f64>,
    pub pressure_r2: Option<f64>,
    pub summary_verdict: String,
}

impl ThpEnvironmentalAnalysis {
    pub fn has_any_data(&self) -> bool {
        self.temp_samples > 0 || self.rh_samples > 0 || self.pressure_samples > 0
    }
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
    #[serde(default)]
    pub iso_ols_ci95_ppm_per_day: Option<f64>,
    pub iso_ols_r2: Option<f64>,
    pub iso_residual_rms_ppm: Option<f64>,
    /// Top recurring constant-temperature bands available to click/inspect in the window.
    pub recurring_bands: Vec<IsoThermalBandSummary>,
    /// Non-parametric fixed-effects consensus slope (`ppm/day`) pooled across *all* recurring
    /// `0.1 °C` bands (`>= 2` samples), making zero linearity assumptions on `f(TEMP?)`.
    pub multi_band_consensus_ppm_per_day: Option<f64>,
    #[serde(default)]
    pub multi_band_ci95_ppm_per_day: Option<f64>,
    pub multi_band_count: usize,
}

/// Side-by-side comparison of raw vs 4 independent temperature-adjusted `U180` drift estimators.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedDriftComparison {
    pub reference_temp_c: f64,
    /// Offset (`ppm`) between initial Day-0 baseline temperature and `23.0 °C` (`beta * (23.0 - T_0)`).
    #[serde(default)]
    pub temp_norm_23c_offset_ppm: f64,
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
    #[serde(default)]
    pub r_time_temp: Option<f64>,
    #[serde(default)]
    pub collinearity_vif: Option<f64>,
    #[serde(default)]
    pub ar1_rho: Option<f64>,
    #[serde(default)]
    pub durbin_watson: Option<f64>,
    #[serde(default)]
    pub effective_n: Option<f64>,
    #[serde(default)]
    pub quadratic_tempco_ppm_per_c2: Option<f64>,
    /// 2. Selected single-band iso-thermal OLS slope (`ppm/day`) at `T = iso_target ± tol`.
    pub iso_single_band_ppm_per_day: Option<f64>,
    #[serde(default)]
    pub iso_single_band_ci95_ppm_per_day: Option<f64>,
    /// 3. Multi-band fixed-effects iso-thermal slope (`ppm/day`) across all recurring `0.1 °C` strata.
    pub iso_multi_band_ppm_per_day: Option<f64>,
    #[serde(default)]
    pub iso_multi_band_ci95_ppm_per_day: Option<f64>,
    /// 4. Robust Theil-Sen median pairwise slope (`ppm/day`) on temperature-normalized points
    ///    (immune to isolated step jumps / popcorn events).
    pub robust_theil_sen_ppm_per_day: Option<f64>,
    #[serde(default)]
    pub theil_sen_ci95_ppm_per_day: Option<f64>,
    #[serde(default)]
    pub theil_sen_ci_bounds_ppm_per_day: Option<(f64, f64)>,
    /// Primary recommended temperature-normalized `U180` drift number (`ppm/day`), its 95% CI, and explanation.
    pub recommended_ppm_per_day: Option<f64>,
    #[serde(default)]
    pub recommended_ci95_ppm_per_day: Option<f64>,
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
    /// Parabolic thermal curve `y_detrend = c + beta1 * (T - T_ref) + beta2 * (T - T_ref)^2`.
    #[serde(default)]
    pub quadratic_beta1_ppm_per_c: Option<f64>,
    #[serde(default)]
    pub quadratic_beta2_ppm_per_c2: Option<f64>,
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
    /// Lower 95% confidence bound on hold time (`limit / (|alpha| + CI95)`).
    #[serde(default)]
    pub days_ci_low: Option<f64>,
    /// Upper 95% confidence bound on hold time (`limit / max(0, |alpha| - CI95)`, `None` if zero-drift is inside CI).
    #[serde(default)]
    pub days_ci_high: Option<f64>,
    pub status_note: String,
}

/// One sampled point along the forward 30-day prediction trajectory & shaded cones.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForecastCurvePoint {
    pub delta_days: f64,
    pub delta_from_now_ppm: f64,
    pub predicted_ppm: f64,
    pub stat_ci95_ppm: f64,
    pub total_guard_ppm: f64,
}

/// Forward drift projection and calibration interval budget report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftProjectionReport {
    pub used_drift_ppm_per_day: f64,
    pub used_ci95_ppm_per_day: f64,
    pub used_tempco_ppm_per_c: f64,
    pub lab_temp_guard_c: f64,
    #[serde(default)]
    pub forecast_model: ForecastTrendModel,
    #[serde(default)]
    pub effective_model: ForecastTrendModel,
    #[serde(default)]
    pub model_summary: String,
    #[serde(default)]
    pub model_r2: Option<f64>,
    #[serde(default)]
    pub curve_30d: Vec<ForecastCurvePoint>,
    pub horizons: Vec<DriftHorizonRow>,
    pub budgets: Vec<ThresholdBudgetRow>,
}

/// One octave stride in a block-averaged overlapping Allan deviation `sigma_y(m * tau_0)` analysis.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllanStridePoint {
    pub stride_m: usize,
    pub tau_hours: f64,
    pub raw_allan_ppm: f64,
    pub temp_norm_allan_ppm: f64,
    pub pair_count: usize,
    /// Equivalent degrees of freedom (`chi^2` EDF) for this overlapping `m`-sample stride.
    #[serde(default)]
    pub edf: f64,
    #[serde(default)]
    pub raw_ci_low_ppm: f64,
    #[serde(default)]
    pub raw_ci_high_ppm: f64,
    #[serde(default)]
    pub norm_ci_low_ppm: f64,
    #[serde(default)]
    pub norm_ci_high_ppm: f64,
    /// True when `edf >= 4.5` (high statistical confidence; plotted solid rather than dimmed).
    #[serde(default)]
    pub reliable: bool,
    /// Power-law noise model identified from the Allan log-log slope and used for NIST SP 1065 Table 5 EDF
    /// (`"White FM"`, `"Flicker FM"`, or `"Random Walk FM"`).
    #[serde(default)]
    pub noise_type: String,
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
    /// Detection threshold (`max(4.5 * sigma_rob, 0.65)`, `ppm`) drawn on the step-innovation chart.
    #[serde(default)]
    pub step_threshold_ppm: Option<f64>,
    /// Detrended step innovations `(hours, innov_ppm)` for visual step-vs-noise inspection.
    #[serde(default)]
    pub detrended_step_innovations: Vec<(f64, f64)>,
    /// Residual autocorrelation function `(lag_k, rho_k)` for lags `1..=8`.
    #[serde(default)]
    pub residual_acf: Vec<(usize, f64)>,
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
    #[serde(default = "default_constant_key")]
    pub active_constant_key: String,
    #[serde(default)]
    pub active_constant_label: String,
    #[serde(default)]
    pub available_constants: Vec<(String, String, usize)>,
    #[serde(default)]
    pub start_timestamp_utc: Option<DateTime<Utc>>,
    pub total_session_samples: usize,
    pub total_session_span_hours: f64,
    pub window_start_hours: f64,
    pub window_end_hours: f64,
    pub window_span_hours: f64,
    pub baseline_cal72: f64,
    pub latest_cal72: f64,
    #[serde(default)]
    pub ltz_drift_ppm_per_day: Option<f64>,
    #[serde(default)]
    pub ltz_drift_ppm_per_year: Option<f64>,
    #[serde(default)]
    pub ltz_intercept_ppm: Option<f64>,
    /// `(hours, ltz_shift_ppm)` markers at external 10 V calibration updates to `CAL? 2,1` (red diamonds).
    #[serde(default)]
    pub ltz_ext_cal_points: Vec<(f64, f64)>,
    #[serde(default)]
    pub r40k_drift_ppm_per_year: Option<f64>,
    pub points: Vec<WindowedPoint>,
    pub drift: NormalizedDriftComparison,
    pub iso_thermal: IsoThermalReport,
    pub temp_trends: TempTrendReport,
    pub projections: DriftProjectionReport,
    pub stability: StabilityAndNoiseReport,
    #[serde(default)]
    pub thp: ThpEnvironmentalAnalysis,
    pub expert_notes: Vec<String>,
}

impl DeepSlotAnalysis {
    /// Returns the dynamic KPI Box #1 header (`"1. CAL? 72 10V Gain Stability"` or the active
    /// `CAL? <n>` official name + `" Stability"`, avoiding generic `"Drift"` wording).
    pub fn kpi_stability_title(&self) -> String {
        format!(
            "1. {} Stability",
            constant_kpi_stability_title(&self.active_constant_key)
        )
    }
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
    let available_constants = available_constants_in_samples(samples);

    let req_key = if spec.constant_key.trim().is_empty() {
        "CAL72"
    } else {
        spec.constant_key.trim()
    };
    let active_key = if crate::cal72_monitor::is_known_constant_key(req_key)
        || samples.iter().any(|s| s.constant_value(req_key).is_some())
    {
        req_key.to_string()
    } else {
        "CAL72".to_string()
    };
    let active_label = constant_display_label(&active_key);

    // 1. Filter indices matching `spec.mode` where `active_key` has a finite value
    let sliced: Vec<(usize, &Cal72Sample)> = filter_window_samples(samples, spec.mode)
        .into_iter()
        .filter(|(_, s)| s.constant_value(&active_key).is_some())
        .collect();
    if sliced.is_empty() {
        return empty_deep_analysis(
            slot_id,
            &meter_id,
            &active_key,
            &active_label,
            available_constants,
            total_n,
            total_span_h,
            spec,
        );
    }

    let first_s = sliced.first().unwrap().1;
    let last_s = sliced.last().unwrap().1;
    let win_start_h = first_s.elapsed_hours;
    let win_end_h = last_s.elapsed_hours;
    let win_span_h = (win_end_h - win_start_h).max(0.0);
    let win_span_days = win_span_h / 24.0;

    let compute_baseline = |iter_vals: Vec<f64>| -> f64 {
        if iter_vals.is_empty() {
            return 1.0;
        }
        let v = if spec.baseline_first_3_acals {
            let take_n = iter_vals.len().min(3);
            iter_vals[..take_n].iter().sum::<f64>() / (take_n as f64)
        } else {
            iter_vals[0]
        };
        if v.abs() > 1e-12 {
            v
        } else {
            1.0
        }
    };

    let global_c0 = compute_baseline(
        samples
            .iter()
            .filter_map(|s| s.constant_value(&active_key))
            .take(3)
            .collect(),
    );
    let active_c0 = if spec.rezero_to_window_start {
        compute_baseline(
            sliced
                .iter()
                .filter_map(|(_, s)| s.constant_value(&active_key))
                .take(3)
                .collect(),
        )
    } else {
        global_c0
    };
    let h_offset = if spec.rezero_to_window_start {
        win_start_h
    } else {
        0.0
    };
    let start_timestamp_utc = if spec.rezero_to_window_start {
        Some(first_s.timestamp_utc)
    } else {
        samples.first().map(|s| s.timestamp_utc)
    };

    // Baseline `CAL? 2,1` (LTZ1000 7V) and `CAL? 1,1` (40 kOhm) for external calibration step tracking
    let ref_slice_for_v0: Vec<&Cal72Sample> = if spec.rezero_to_window_start {
        sliced.iter().map(|(_, s)| *s).collect()
    } else {
        samples.iter().collect()
    };
    let vref_0 = ref_slice_for_v0
        .iter()
        .find_map(|s| s.cal_7v_ref.filter(|v| v.is_finite() && v.abs() > 1.0));
    let r40k_0 = ref_slice_for_v0
        .iter()
        .find_map(|s| s.cal_40k_ohm.filter(|v| v.is_finite() && v.abs() > 100.0));

    // Build `(t_days_rel, temp_c, const_vals, raw_ppms, ltz_shifts, r40k_shifts)` inside the window
    let mut t_days_rel = Vec::with_capacity(sliced.len());
    let mut temps = Vec::with_capacity(sliced.len());
    let mut const_vals = Vec::with_capacity(sliced.len());
    let mut raw_ppms = Vec::with_capacity(sliced.len());
    let mut ltz_opt_ppms: Vec<Option<f64>> = Vec::with_capacity(sliced.len());
    let mut r40k_opt_ppms: Vec<Option<f64>> = Vec::with_capacity(sliced.len());
    let mut ltz_ext_cal_points: Vec<(f64, f64)> = Vec::new();
    let mut prev_vref_seen: Option<f64> = None;

    for &(_, s) in &sliced {
        let val = s.constant_value(&active_key).unwrap_or(active_c0);
        let h_plot = s.elapsed_hours - h_offset;
        t_days_rel.push((s.elapsed_hours - win_start_h) / 24.0);
        temps.push(s.temp_c);
        const_vals.push(val);
        raw_ppms.push(((val - active_c0) / active_c0) * 1e6);

        let ltz_sh = match (vref_0, s.cal_7v_ref) {
            (Some(v0), Some(vi)) if vi.is_finite() && vi.abs() > 1.0 => {
                let sh = ((vi - v0) / v0) * 1e6;
                let is_new_epoch = prev_vref_seen
                    .map(|pv| ((vi - pv).abs() / v0) * 1e6 > 0.05)
                    .unwrap_or(true);
                if is_new_epoch {
                    ltz_ext_cal_points.push((h_plot, sh));
                }
                prev_vref_seen = Some(vi);
                Some(sh)
            }
            _ => None,
        };
        ltz_opt_ppms.push(ltz_sh);

        let r40_sh = match (r40k_0, s.cal_40k_ohm) {
            (Some(r0), Some(ri)) if ri.is_finite() && ri.abs() > 100.0 => {
                Some(((ri - r0) / r0) * 1e6)
            }
            _ => None,
        };
        r40k_opt_ppms.push(r40_sh);
    }

    // Append final LTZ point if `CAL? 2,1` is recorded so the LTZ reference line spans the chart cleanly
    if let (Some(&(_, s_last)), Some(Some(last_sh))) = (sliced.last(), ltz_opt_ppms.last()) {
        let h_end = s_last.elapsed_hours - h_offset;
        let should_push_end = match ltz_ext_cal_points.last() {
            Some(&(ph, _)) => (h_end - ph).abs() > 1e-6,
            None => true,
        };
        if should_push_end {
            ltz_ext_cal_points.push((h_end, *last_sh));
        }
    }

    // Fit LTZ1000 (`CAL? 2,1`) and 40 kOhm (`CAL? 1,1`) secular reference drift (`ppm/day` & `ppm/year`)
    let mut ltz_t_d = Vec::new();
    let mut ltz_y = Vec::new();
    let mut ltz_min = f64::INFINITY;
    let mut ltz_max = f64::NEG_INFINITY;
    for (i, opt_sh) in ltz_opt_ppms.iter().enumerate() {
        if let Some(sh) = *opt_sh {
            ltz_t_d.push(t_days_rel[i]);
            ltz_y.push(sh);
            ltz_min = ltz_min.min(sh);
            ltz_max = ltz_max.max(sh);
        }
    }
    let ltz_span_ppm = if ltz_max >= ltz_min {
        ltz_max - ltz_min
    } else {
        0.0
    };
    let (ltz_intercept_ppm, ltz_drift_ppm_per_day, ltz_drift_ppm_per_year) =
        if ltz_t_d.len() >= 2 && win_span_days >= 0.04 && ltz_span_ppm > 0.01 {
            if let Some((ic, sl, _)) = fit_univariate_ols(&ltz_t_d, &ltz_y) {
                (Some(ic), Some(sl), Some(sl * 365.25))
            } else {
                (None, None, None)
            }
        } else {
            (None, None, None)
        };

    let mut r40_t_d = Vec::new();
    let mut r40_y = Vec::new();
    let mut r40_min = f64::INFINITY;
    let mut r40_max = f64::NEG_INFINITY;
    for (i, opt_sh) in r40k_opt_ppms.iter().enumerate() {
        if let Some(sh) = *opt_sh {
            r40_t_d.push(t_days_rel[i]);
            r40_y.push(sh);
            r40_min = r40_min.min(sh);
            r40_max = r40_max.max(sh);
        }
    }
    let r40_span_ppm = if r40_max >= r40_min {
        r40_max - r40_min
    } else {
        0.0
    };
    let r40k_drift_ppm_per_year =
        if r40_t_d.len() >= 2 && win_span_days >= 0.04 && r40_span_ppm > 0.01 {
            fit_univariate_ols(&r40_t_d, &r40_y).map(|(_, sl, _)| sl * 365.25)
        } else {
            None
        };

    // Apply external calibration reference step rescaling (`CAL? 2,1` for DCV/DCI, `CAL? 1,1` for Ohms)
    let apply_ltz_comp =
        spec.compensate_ltz_steps && constant_uses_ltz_ref(&active_key) && ltz_span_ppm > 0.05;
    let apply_r40_comp =
        spec.compensate_ltz_steps && constant_uses_40k_ref(&active_key) && r40_span_ppm > 0.05;

    let mut dejumped_ppms = Vec::with_capacity(sliced.len());
    let mut carry_ltz = 0.0_f64;
    let mut carry_r40 = 0.0_f64;
    for k in 0..sliced.len() {
        if let Some(sh) = ltz_opt_ppms[k] {
            carry_ltz = sh;
        }
        if let Some(sh) = r40k_opt_ppms[k] {
            carry_r40 = sh;
        }
        let adj = if apply_ltz_comp {
            if active_key == "CAL97_DCI1mA" && r40_span_ppm > 0.05 {
                raw_ppms[k] - carry_ltz + carry_r40
            } else {
                raw_ppms[k] - carry_ltz
            }
        } else if apply_r40_comp {
            raw_ppms[k] - carry_r40
        } else {
            raw_ppms[k]
        };
        dejumped_ppms.push(adj);
    }

    // Modal temperature (0.5 °C histogram peak) & reference temperature
    let modal_c = compute_modal_temp_half_c(&temps);
    let ref_temp_c = spec.reference_temp_c.unwrap_or(modal_c);

    // 2. Bivariate OLS + Student-t / AR(1) HAC Standard Errors (95% CI, VIF <= 10 guard)
    let temp_span = temps.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - temps.iter().copied().fold(f64::INFINITY, f64::min);
    let biv = if temp_span >= 0.20 {
        fit_bivariate_time_temp_full(&t_days_rel, &temps, &dejumped_ppms, ref_temp_c)
    } else {
        None
    };
    let simple_time = fit_univariate_ols_with_ci95(&t_days_rel, &dejumped_ppms);

    let raw_endpoint_ppm_per_day = if win_span_days >= (5.0 / 1440.0) && dejumped_ppms.len() >= 2 {
        Some((dejumped_ppms[dejumped_ppms.len() - 1] - dejumped_ppms[0]) / win_span_days)
    } else {
        None
    };
    let endpoint_temp_mismatch_c = if temps.len() >= 2 {
        Some(temps[temps.len() - 1] - temps[0])
    } else {
        None
    };

    let (intercept_for_traces, alpha_used_for_traces, beta_used_for_traces) =
        if let Some(ref b) = biv {
            (
                b.intercept_at_t0_tref,
                b.alpha_ppm_per_day,
                b.beta_ppm_per_c,
            )
        } else if let Some((ic, sl, _, _, _, _, _, _, _)) = simple_time {
            (ic, sl, 0.0)
        } else {
            (
                dejumped_ppms.first().copied().unwrap_or(0.0),
                raw_endpoint_ppm_per_day.unwrap_or(0.0),
                0.0,
            )
        };

    // 3. Iso-Thermal ("Matched Environmental / Same TEMP?") Analysis
    let iso_tol = spec.iso_tolerance_c.clamp(0.01, 2.0);
    let iso_report = compute_iso_thermal_report(
        &sliced,
        &const_vals,
        &dejumped_ppms,
        apply_ltz_comp || apply_r40_comp,
        spec.iso_target_temp_c,
        iso_tol,
    );

    // Build WindowedPoint vector with iso-matched flags, OLS fitted curve, 95% CI band, residual, and dT/dt.
    // Zero-reference `temp_normalized_ppm` to the active baseline (`s[0]` by default, or mean of first 3 ACALs
    // when `baseline_first_3_acals` is enabled) so BOTH `raw_ppm` AND `temp_normalized_ppm` originate cleanly
    // at `(0.000 d, 0.000 ppm)` at the initial ACAL baseline!
    let baseline_temp_c = if spec.baseline_first_3_acals {
        let take_t = sliced.len().min(3);
        sliced[..take_t].iter().map(|(_, s)| s.temp_c).sum::<f64>() / (take_t as f64)
    } else {
        first_s.temp_c
    };
    let baseline_dj_ppm = if spec.baseline_first_3_acals {
        let take_d = dejumped_ppms.len().min(3);
        dejumped_ppms[..take_d].iter().sum::<f64>() / (take_d as f64)
    } else {
        dejumped_ppms.first().copied().unwrap_or(0.0)
    };
    let initial_norm_shift_ppm =
        baseline_dj_ppm - beta_used_for_traces * (baseline_temp_c - ref_temp_c);
    let temp_norm_23c_offset_ppm = beta_used_for_traces * (23.0 - baseline_temp_c);

    let n_win = sliced.len();
    let nf_win = (n_win.max(1)) as f64;
    let mut points = Vec::with_capacity(n_win);
    for (k, &(orig_idx, s)) in sliced.iter().enumerate() {
        let r_ppm = raw_ppms[k];
        let dj_ppm = dejumped_ppms[k];
        let t_d = t_days_rel[k].max(0.0);
        let norm_ppm =
            (dj_ppm - beta_used_for_traces * (s.temp_c - ref_temp_c)) - initial_norm_shift_ppm;
        let detrend_ppm = dj_ppm - alpha_used_for_traces * t_d;
        let is_matched = (s.temp_c - iso_report.target_temp_c).abs() <= iso_tol;
        let fitted_norm_ppm =
            (intercept_for_traces - initial_norm_shift_ppm) + alpha_used_for_traces * t_d;
        let ols_residual_ppm = norm_ppm - fitted_norm_ppm;

        let ols_ci95_band_ppm = if let Some(ref b) = biv {
            let dt = t_d - b.mean_t_days;
            let du_ref = ref_temp_c - b.mean_temp_c;
            let quad_cov =
                (dt * dt * b.s_uu - 2.0 * dt * du_ref * b.s_tc + du_ref * du_ref * b.s_tt).max(0.0);
            let var_fit = b.hac_sigma2 * ((1.0 / nf_win) + quad_cov / b.det.max(1e-18));
            b.t_crit_95 * var_fit.max(0.0).sqrt()
        } else if let Some((_, _, _, _, _, mx, sxx, hs2, tc)) = simple_time {
            if sxx > 1e-15 && hs2 > 0.0 {
                let dx = t_d - mx;
                tc * (hs2 * ((1.0 / nf_win) + (dx * dx) / sxx)).max(0.0).sqrt()
            } else {
                0.0
            }
        } else {
            0.0
        };

        let temp_rate_c_per_h = if k > 0 {
            let dt_h = (sliced[k].1.elapsed_hours - sliced[k - 1].1.elapsed_hours).max(0.0);
            if dt_h >= 1e-3 {
                (s.temp_c - sliced[k - 1].1.temp_c) / dt_h
            } else {
                0.0
            }
        } else if n_win >= 2 {
            let dt_h = (sliced[1].1.elapsed_hours - s.elapsed_hours).max(0.0);
            if dt_h >= 1e-3 {
                (sliced[1].1.temp_c - s.temp_c) / dt_h
            } else {
                0.0
            }
        } else {
            0.0
        };

        points.push(WindowedPoint {
            original_index: orig_idx,
            timestamp_utc: s.timestamp_utc,
            hours: (s.elapsed_hours - h_offset).max(0.0),
            temp_c: s.temp_c,
            cal72: const_vals[k],
            raw_ppm: r_ppm,
            ltz_shift_ppm: ltz_opt_ppms[k],
            r40k_shift_ppm: r40k_opt_ppms[k],
            ltz_dejumped_ppm: dj_ppm,
            acal_temp_176_c: s
                .constant_value("CAL175_ACAL_DCV_TEMP")
                .or_else(|| s.constant_value("CAL176_ACAL_OHMS_TEMP")),
            acal_temp_is_175: s.constant_value("CAL175_ACAL_DCV_TEMP").is_some(),
            temp_normalized_ppm: norm_ppm,
            time_detrended_ppm: detrend_ppm,
            is_iso_matched: is_matched,
            ols_fitted_ppm: fitted_norm_ppm,
            ols_ci95_band_ppm,
            ols_residual_ppm,
            temp_rate_c_per_h,
            env_temp_c: s.env_temp_c,
            env_rh_pct: s.env_rh_pct,
            env_pressure_hpa: s.env_pressure_hpa,
        });
    }

    // 7. Noise, Block-Averaged Allan Deviation, Step-Jump Detector, & CAL? 1,1 / 2,1 Continuity
    let stability = compute_stability_and_noise(&sliced, &points);

    // 4. Step- & Outlier-Immune Continuous Slope (removes discrete Heaviside step jumps first,
    //    then refits step-adjusted Bivariate OLS AND all-pairs Theil-Sen with HAC-adjusted Sen CI).
    let mut destepped_norm = Vec::with_capacity(points.len());
    let mut destepped_raw = Vec::with_capacity(points.len());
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
        destepped_raw.push(p.ltz_dejumped_ppm - cum_jump);
    }

    let destep_biv = if !stability.step_jumps.is_empty() && n_win >= 5 {
        fit_bivariate_time_temp_full(&t_days_rel, &temps, &destepped_raw, ref_temp_c)
    } else {
        None
    };

    let (robust_theil_sen, theil_sen_ci95, theil_sen_bounds) =
        compute_theil_sen_slope_with_ci95(&t_days_rel, &destepped_norm, win_span_days);

    // 5. Thermal Trends, Lag Cross-Correlation, Hysteresis, Parabolic Tempco & Histogram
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

    // Choose primary recommended normalized drift rate AND propagate its 95% CI across every fallback.
    // When persistent step discontinuities exist (H5), prefer step-adjusted Bivariate OLS so continuous
    // U180 aging rate and CI are not distorted by a discrete calibration/popcorn step.
    let (recommended_ppm_per_day, recommended_ci95_ppm_per_day, recommendation_basis) =
        if let Some(ref db) = destep_biv {
            (
                Some(db.alpha_ppm_per_day),
                db.ci95_alpha.or(theil_sen_ci95),
                format!(
                    "Step-adjusted Bivariate OLS ({} step(s) removed) at T_ref = {ref_temp_c:.2} °C (R² = {:.3}, VIF = {:.2})",
                    stability.step_jumps.len(),
                    db.r2,
                    db.vif
                ),
            )
        } else if let Some(ref b) = biv {
            (
                Some(b.alpha_ppm_per_day),
                b.ci95_alpha.or(theil_sen_ci95),
                format!(
                    "Bivariate OLS decoupled at T_ref = {ref_temp_c:.2} °C (R² = {:.3}, VIF = {:.2})",
                    b.r2, b.vif
                ),
            )
        } else if let Some(multi_iso) = iso_report.multi_band_consensus_ppm_per_day {
            (
                Some(multi_iso),
                iso_report.multi_band_ci95_ppm_per_day.or(theil_sen_ci95),
                format!(
                    "Multi-band iso-thermal fixed-effects across {} constant-TEMP? strata",
                    iso_report.multi_band_count
                ),
            )
        } else if let Some(single_iso) = iso_report.iso_ols_ppm_per_day {
            (
                Some(single_iso),
                iso_report.iso_ols_ci95_ppm_per_day.or(theil_sen_ci95),
                format!(
                    "Iso-thermal matched TEMP? = {:.1} ± {:.2} °C ({} pts)",
                    iso_report.target_temp_c,
                    iso_report.tolerance_c,
                    iso_report.matched_rows.len()
                ),
            )
        } else if let Some((_, sl, _, ci, _, _, _, _, _)) = simple_time {
            (
                Some(sl),
                ci.or(theil_sen_ci95),
                "Unadjusted time OLS (constant TEMP? or collinear thermal ramp)".into(),
            )
        } else {
            (
                raw_endpoint_ppm_per_day,
                theil_sen_ci95,
                "Two-point SN18A endpoint slope".into(),
            )
        };

    // Verdict within this window using shared CI-aware SN18A classifier (H3/H4)
    let window_sample_refs: Vec<&Cal72Sample> = sliced.iter().map(|(_, s)| *s).collect();
    let err_summary = summarize_hp3458a_errors_refs(&window_sample_refs);
    let window_verdict = classify_u180_verdict_with_limit(
        sliced.len(),
        win_span_hours_for_verdict(win_span_h),
        err_summary.triggers_critical_a3_verdict(),
        recommended_ppm_per_day,
        recommended_ci95_ppm_per_day,
        destep_biv
            .as_ref()
            .or(biv.as_ref())
            .map(|b| b.beta_ppm_per_c),
        stability.live_rms_noise_mean_ppm,
        stability.aperture_offset_mean_ppm,
        spec.drift_limit_ppm_per_day,
    );

    let fallback_resid_rms = biv
        .as_ref()
        .map(|b| b.residual_rms_ppm)
        .or(iso_report.iso_residual_rms_ppm)
        .or_else(|| simple_time.map(|(_, _, _, _, rms, _, _, _, _)| rms))
        .unwrap_or(0.0);

    let drift = NormalizedDriftComparison {
        reference_temp_c: ref_temp_c,
        temp_norm_23c_offset_ppm,
        raw_endpoint_ppm_per_day,
        raw_ols_ppm_per_day: simple_time.map(|(_, s, _, _, _, _, _, _, _)| s),
        endpoint_temp_mismatch_c,
        bivariate_ols_ppm_per_day: biv.as_ref().map(|b| b.alpha_ppm_per_day),
        bivariate_ols_ci95_ppm_per_day: biv.as_ref().and_then(|b| b.ci95_alpha),
        tempco_ppm_per_c: biv.as_ref().map(|b| b.beta_ppm_per_c),
        tempco_ci95_ppm_per_c: biv.as_ref().and_then(|b| b.ci95_beta),
        bivariate_r2: biv.as_ref().map(|b| b.r2),
        bivariate_residual_rms_ppm: biv.as_ref().map(|b| b.residual_rms_ppm),
        r_time_temp: biv.as_ref().map(|b| b.r_time_temp),
        collinearity_vif: biv.as_ref().map(|b| b.vif),
        ar1_rho: biv.as_ref().map(|b| b.ar1_rho),
        durbin_watson: biv.as_ref().map(|b| b.durbin_watson),
        effective_n: biv.as_ref().map(|b| b.effective_n),
        quadratic_tempco_ppm_per_c2: temp_trends.quadratic_beta2_ppm_per_c2,
        iso_single_band_ppm_per_day: iso_report.iso_ols_ppm_per_day,
        iso_single_band_ci95_ppm_per_day: iso_report.iso_ols_ci95_ppm_per_day,
        iso_multi_band_ppm_per_day: iso_report.multi_band_consensus_ppm_per_day,
        iso_multi_band_ci95_ppm_per_day: iso_report.multi_band_ci95_ppm_per_day,
        robust_theil_sen_ppm_per_day: robust_theil_sen,
        theil_sen_ci95_ppm_per_day: theil_sen_ci95,
        theil_sen_ci_bounds_ppm_per_day: theil_sen_bounds,
        recommended_ppm_per_day,
        recommended_ci95_ppm_per_day,
        recommendation_basis,
        window_verdict,
    };

    // 6. Forward Drift Projections & Calibration Budget Horizons (including forecast scatter)
    let latest_norm_ppm = points.last().map(|p| p.temp_normalized_ppm).unwrap_or(0.0);
    let mut last_acal_h = win_start_h;
    for &(_, s) in &sliced {
        if s.event_kind.contains("ACAL") || s.event_kind == "IMPORTED" {
            last_acal_h = s.elapsed_hours;
        }
    }
    let hours_since_last_acal = (win_end_h - last_acal_h).max(0.0);

    let projections = compute_drift_projections(
        active_c0,
        latest_norm_ppm,
        recommended_ppm_per_day.unwrap_or(0.0),
        recommended_ci95_ppm_per_day.unwrap_or(0.0),
        fallback_resid_rms,
        n_win,
        beta_used_for_traces,
        spec.lab_temp_guard_plus_minus_c.abs(),
        hours_since_last_acal,
        spec.forecast_model,
        &points,
    );

    // 8. Synthesize concise engineering findings
    let mut expert_notes =
        build_expert_notes(&drift, &iso_report, &temp_trends, &stability, win_span_h);
    expert_notes.extend(err_summary.format_findings());
    if apply_ltz_comp {
        if let Some(yr) = ltz_drift_ppm_per_year {
            expert_notes.insert(
                0,
                format!(
                    "LTZ1000 Step Rescaling Active: removed CAL? 2,1 external-cal shift ({ltz_span_ppm:.2} ppm span; LTZ1000 aging {yr:+.2} ppm/yr)."
                ),
            );
        } else {
            expert_notes.insert(
                0,
                format!(
                    "LTZ1000 Step Rescaling Active: removed CAL? 2,1 external-cal shift ({ltz_span_ppm:.2} ppm span)."
                ),
            );
        }
    }

    let thp = compute_thp_environmental_analysis(&points);
    if thp.has_any_data() && !thp.summary_verdict.is_empty() {
        expert_notes.push(format!("Lab THP Analysis: {}", thp.summary_verdict));
    }

    DeepSlotAnalysis {
        slot_id: slot_id.to_string(),
        meter_id,
        active_constant_key: active_key,
        active_constant_label: active_label,
        available_constants,
        start_timestamp_utc,
        total_session_samples: total_n,
        total_session_span_hours: total_span_h,
        window_start_hours: win_start_h,
        window_end_hours: win_end_h,
        window_span_hours: win_span_h,
        baseline_cal72: active_c0,
        latest_cal72: const_vals.last().copied().unwrap_or(last_s.cal72),
        ltz_drift_ppm_per_day,
        ltz_drift_ppm_per_year,
        ltz_intercept_ppm,
        ltz_ext_cal_points,
        r40k_drift_ppm_per_year,
        points,
        drift,
        iso_thermal: iso_report,
        temp_trends,
        projections,
        stability,
        thp,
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

fn compute_modal_temp_half_c(temps: &[f64]) -> f64 {
    if temps.is_empty() {
        return 35.0;
    }
    let mut buckets: BTreeMap<i32, usize> = BTreeMap::new();
    for &t in temps {
        let k = (t * 2.0).round() as i32;
        *buckets.entry(k).or_insert(0) += 1;
    }
    // Tie-break deterministically toward the lower bin key (`a.0.cmp(&b.0)`), matching `compute_temp_histogram`
    buckets
        .into_iter()
        .min_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)))
        .map(|(k, _)| (k as f64) * 0.5)
        .unwrap_or(temps[0])
}

fn compute_iso_thermal_report(
    sliced: &[(usize, &Cal72Sample)],
    const_vals: &[f64],
    raw_ppms: &[f64],
    ref_step_compensated: bool,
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
    let mut fe_centered_pairs: Vec<(f64, f64)> = Vec::new();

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
            let dy = b_ppms[j] - mean_y;
            s_xx += dx * dx;
            s_xy += dx * dy;
        }
        if s_xx > 1e-8 {
            fe_num += s_xy;
            fe_den += s_xx;
            fe_strata_count += 1;
            for j in 0..b_days.len() {
                fe_centered_pairs.push((b_days[j] - mean_t, b_ppms[j] - mean_y));
            }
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
        let first_c = const_vals[first_k].abs().max(1e-12);
        let first_ppm = raw_ppms[first_k];
        let mut prev_h_ppm: Option<(f64, f64)> = None;

        for &k in &matched_k {
            let (orig_idx, s) = sliced[k];
            let dh = (s.elapsed_hours - first_h).max(0.0);
            let d_ppm = if ref_step_compensated {
                raw_ppms[k] - first_ppm
            } else {
                ((const_vals[k] - const_vals[first_k]) / first_c) * 1e6
            };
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
                cal72: const_vals[k],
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

    let iso_ols = fit_univariate_ols_with_ci95(&m_days, &m_ppms);
    let multi_band_consensus_ppm_per_day = (fe_den > 1e-6).then_some(fe_num / fe_den);
    let multi_band_ci95_ppm_per_day = multi_band_consensus_ppm_per_day.and_then(|beta_fe| {
        let n_fe = fe_centered_pairs.len();
        if n_fe <= fe_strata_count + 1 || fe_den <= 1e-9 {
            return None;
        }
        let df_fe = (n_fe - fe_strata_count - 1) as f64;
        let sse_within: f64 = fe_centered_pairs
            .iter()
            .map(|&(dx, dy)| (dy - beta_fe * dx).powi(2))
            .sum();
        let se_fe = (sse_within / (df_fe * fe_den)).max(0.0).sqrt();
        Some(crate::student_t_crit_95(df_fe) * se_fe)
    });

    IsoThermalReport {
        target_temp_c,
        tolerance_c,
        matched_rows,
        matched_span_hours,
        iso_endpoint_ppm_per_day,
        iso_ols_ppm_per_day: iso_ols.map(|(_, s, _, _, _, _, _, _, _)| s),
        iso_ols_ci95_ppm_per_day: iso_ols.and_then(|(_, _, _, ci, _, _, _, _, _)| ci),
        iso_ols_r2: iso_ols.map(|(_, _, r2, _, _, _, _, _, _)| r2),
        iso_residual_rms_ppm: iso_ols.map(|(_, _, _, _, rms, _, _, _, _)| rms),
        recurring_bands,
        multi_band_consensus_ppm_per_day,
        multi_band_ci95_ppm_per_day,
        multi_band_count: fe_strata_count,
    }
}

/// Computes exact all-pairs Theil-Sen median slope and Sen's non-parametric 95% confidence half-width
/// across distinct timestamps (`k <= 400`), inflating Kendall variance under residual autocorrelation.
fn compute_theil_sen_slope_with_ci95(
    t_days: &[f64],
    y_ppm: &[f64],
    span_days: f64,
) -> (Option<f64>, Option<f64>, Option<(f64, f64)>) {
    let n = t_days.len().min(y_ppm.len());
    if n < 3 || span_days < (10.0 / 1440.0) {
        return (None, None, None);
    }
    // Keep all points up to `n = 400` (avoiding diurnal stride aliasing); for huge multi-year logs,
    // use non-integer Golden/linear index interpolation across the full span.
    let idx: Vec<usize> = if n <= 400 {
        (0..n).collect()
    } else {
        (0..400).map(|s| (s * (n - 1)) / 399).collect()
    };

    // Deduplicate identical timestamps so `m_len == k_eff * (k_eff - 1) / 2` holds strictly for Sen's rank CI!
    let mut uniq_pts: Vec<(f64, f64)> = Vec::with_capacity(idx.len());
    for &i in &idx {
        let t = t_days[i];
        let y = y_ppm[i];
        if !t.is_finite() || !y.is_finite() {
            continue;
        }
        if uniq_pts
            .last()
            .is_some_and(|&(prev_t, _)| (t - prev_t).abs() <= 1e-9)
        {
            continue;
        }
        uniq_pts.push((t, y));
    }
    let k_len = uniq_pts.len();
    if k_len < 3 {
        return (None, None, None);
    }

    let mut slopes = Vec::with_capacity(k_len * (k_len - 1) / 2);
    for a in 0..k_len {
        for b in (a + 1)..k_len {
            let dt = uniq_pts[b].0 - uniq_pts[a].0;
            if dt > 1e-9 {
                slopes.push((uniq_pts[b].1 - uniq_pts[a].1) / dt);
            }
        }
    }
    if slopes.is_empty() {
        return (None, None, None);
    }
    slopes.sort_by(|x, y| x.total_cmp(y));
    let m_len = slopes.len();
    let mid = m_len / 2;
    let med = if m_len % 2 == 1 {
        slopes[mid]
    } else {
        0.5 * (slopes[mid - 1] + slopes[mid])
    };

    let ci95 = if k_len >= 4 && m_len >= 6 {
        // Estimate residual autocorrelation around the Theil-Sen line to adjust Kendall variance
        let ts_t: Vec<f64> = uniq_pts.iter().map(|p| p.0).collect();
        let mut intercepts: Vec<f64> = uniq_pts.iter().map(|&(t, y)| y - med * t).collect();
        intercepts.sort_by(|a, b| a.total_cmp(b));
        let med_int = intercepts[intercepts.len() / 2];
        let ts_res: Vec<f64> = uniq_pts
            .iter()
            .map(|&(t, y)| y - (med_int + med * t))
            .collect();
        let (_, _, hac_mult, _) = residual_autocorr_diagnostics(&ts_t, &ts_res);

        let k = k_len as f64;
        let var_kendall = (k * (k - 1.0) * (2.0 * k + 5.0) / 18.0) * (hac_mult * hac_mult);
        let c_alpha = 1.959_964 * var_kendall.sqrt();
        let lo_rank = (((m_len as f64 - c_alpha) * 0.5).floor().max(0.0) as usize)
            .saturating_sub(1)
            .min(m_len - 1);
        let hi_rank = (((m_len as f64 + c_alpha) * 0.5).ceil().max(0.0) as usize).min(m_len - 1);
        let ci_bound_tuple = (slopes[lo_rank], slopes[hi_rank]);
        (
            Some(0.5 * (slopes[hi_rank] - slopes[lo_rank]).max(0.0)),
            Some(ci_bound_tuple),
        )
    } else {
        (None, None)
    };

    (Some(med), ci95.0, ci95.1)
}

/// Fits centered parabolic thermal curve `y_detrend - my = beta1 * (u - mu) + beta2 * (u^2 - mq)`,
/// requiring `VIF <= 10.0` AND 95% Student-`t` significance on `beta2` before reporting curvature.
fn fit_quadratic_tempco(
    temps: &[f64],
    detrended_ppms: &[f64],
    ref_temp_c: f64,
    pk_to_pk_c: f64,
) -> Option<(f64, f64)> {
    let n = temps.len().min(detrended_ppms.len());
    if n < 5 || pk_to_pk_c < 0.60 {
        return None;
    }
    let nf = n as f64;
    let us: Vec<f64> = temps[..n].iter().map(|&t| t - ref_temp_c).collect();
    let qs: Vec<f64> = us.iter().map(|&u| u * u).collect();
    let mu = us.iter().sum::<f64>() / nf;
    let mq = qs.iter().sum::<f64>() / nf;
    let my = detrended_ppms[..n].iter().sum::<f64>() / nf;

    let mut suu = 0.0;
    let mut sqq = 0.0;
    let mut suq = 0.0;
    let mut suy = 0.0;
    let mut sqy = 0.0;
    for i in 0..n {
        let du = us[i] - mu;
        let dq = qs[i] - mq;
        let dy = detrended_ppms[i] - my;
        suu += du * du;
        sqq += dq * dq;
        suq += du * dq;
        suy += du * dy;
        sqy += dq * dy;
    }
    let det = suu * sqq - suq * suq;
    // Enforce `VIF <= 10.0` (`r^2 <= 0.90`) AND 95% Student-t significance on `beta2` (`n >= 6`)
    if n < 6 || suu <= 1e-8 || sqq <= 1e-8 || det <= 1e-10 || (suq * suq) > 0.90 * suu * sqq {
        return None;
    }
    let beta1 = (suy * sqq - sqy * suq) / det;
    let beta2 = (sqy * suu - suy * suq) / det;
    let sse_quad: f64 = (0..n)
        .map(|i| {
            let pred = my + beta1 * (us[i] - mu) + beta2 * (qs[i] - mq);
            (detrended_ppms[i] - pred).powi(2)
        })
        .sum();
    let df_q = (n - 3) as f64;
    let s2 = sse_quad / df_q;
    let se_b2 = ((s2 * suu) / det).max(0.0).sqrt();
    if se_b2 > 1e-12 && (beta2.abs() / se_b2) < crate::student_t_crit_95(df_q) {
        return None;
    }
    Some((beta1, beta2))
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
    let var_c = if n >= 2 {
        temps
            .iter()
            .map(|&t| {
                let d = t - mean_c;
                d * d
            })
            .sum::<f64>()
            / ((n - 1) as f64)
    } else {
        0.0
    };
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

    let quad = fit_quadratic_tempco(temps, detrended_ppms, ref_temp_c, pk_to_pk_c);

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
        quadratic_beta1_ppm_per_c: quad.map(|(b1, _)| b1),
        quadratic_beta2_ppm_per_c2: quad.map(|(_, b2)| b2),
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

fn invert_3x3(m: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c01 = -(m[1][0] * m[2][2] - m[1][2] * m[2][0]);
    let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];

    let c10 = -(m[0][1] * m[2][2] - m[0][2] * m[2][1]);
    let c11 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
    let c12 = -(m[0][0] * m[2][1] - m[0][1] * m[2][0]);

    let c20 = m[0][1] * m[1][2] - m[0][2] * m[1][1];
    let c21 = -(m[0][0] * m[1][2] - m[0][2] * m[1][0]);
    let c22 = m[0][0] * m[1][1] - m[0][1] * m[1][0];

    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    if !det.is_finite() || det.abs() <= 1e-18 {
        return None;
    }
    let inv_det = 1.0 / det;
    let inv = [
        [c00 * inv_det, c10 * inv_det, c20 * inv_det],
        [c01 * inv_det, c11 * inv_det, c21 * inv_det],
        [c02 * inv_det, c12 * inv_det, c22 * inv_det],
    ];
    if inv.iter().flatten().all(|v| v.is_finite()) {
        Some(inv)
    } else {
        None
    }
}

enum FittedForecastTrend {
    Linear {
        alpha_ppm_per_day: f64,
        ci95_ppm_per_day: f64,
        obs_pred_ci: f64,
    },
    Polynomial2 {
        t_now: f64,
        t_mean: f64,
        c1: f64,
        c2: f64,
        inv_xtx: [[f64; 3]; 3],
        t_crit_s: f64,
    },
    Logarithmic {
        t_now: f64,
        z_bar: f64,
        s_zz: f64,
        n: f64,
        b: f64,
        t_crit_s: f64,
    },
    Exponential {
        t_now: f64,
        t_bar: f64,
        s_tt: f64,
        n: f64,
        a: f64,
        b: f64,
        t_crit_sw: f64,
        obs_pred_ci: f64,
    },
}

impl FittedForecastTrend {
    fn eval(&self, dt_days: f64) -> (f64, f64) {
        let dt = dt_days.max(0.0);
        match *self {
            Self::Linear {
                alpha_ppm_per_day,
                ci95_ppm_per_day,
                obs_pred_ci,
            } => {
                let d_now = alpha_ppm_per_day * dt;
                let slope_ci = ci95_ppm_per_day * dt;
                let pred_ci = (slope_ci * slope_ci + obs_pred_ci * obs_pred_ci).sqrt();
                (d_now, pred_ci)
            }
            Self::Polynomial2 {
                t_now,
                t_mean,
                c1,
                c2,
                inv_xtx,
                t_crit_s,
            } => {
                let u_now = t_now - t_mean;
                let u_f = (t_now + dt) - t_mean;
                let d_now = c1 * (u_f - u_now) + c2 * (u_f * u_f - u_now * u_now);
                let xf = [1.0, u_f, u_f * u_f];
                let mut lev = 0.0;
                for i in 0..3 {
                    let mut row_dot = 0.0;
                    for j in 0..3 {
                        row_dot += inv_xtx[i][j] * xf[j];
                    }
                    lev += xf[i] * row_dot;
                }
                let pred_ci = t_crit_s * (1.0 + lev.max(0.0)).sqrt();
                (
                    if d_now.is_finite() { d_now } else { 0.0 },
                    if pred_ci.is_finite() { pred_ci } else { 0.0 },
                )
            }
            Self::Logarithmic {
                t_now,
                z_bar,
                s_zz,
                n,
                b,
                t_crit_s,
            } => {
                let z_now = (t_now + 1.0).ln();
                let z_f = (t_now + dt + 1.0).ln();
                let d_now = b * (z_f - z_now);
                let lev = 1.0 / n + (z_f - z_bar).powi(2) / s_zz;
                let pred_ci = t_crit_s * (1.0 + lev.max(0.0)).sqrt();
                (
                    if d_now.is_finite() { d_now } else { 0.0 },
                    if pred_ci.is_finite() { pred_ci } else { 0.0 },
                )
            }
            Self::Exponential {
                t_now,
                t_bar,
                s_tt,
                n,
                a,
                b,
                t_crit_sw,
                obs_pred_ci,
            } => {
                let w_now = (a + b * t_now).clamp(-30.0, 30.0);
                let w_f = (a + b * (t_now + dt)).clamp(-30.0, 30.0);
                let d_now = w_f.exp() - w_now.exp();
                let lev = 1.0 / n + (t_now + dt - t_bar).powi(2) / s_tt;
                let w_ci = (t_crit_sw * (1.0 + lev.max(0.0)).sqrt()).min(15.0);
                let hi = (w_f + w_ci).clamp(-30.0, 30.0).exp();
                let lo = (w_f - w_ci).clamp(-30.0, 30.0).exp();
                let pred_ci = (0.5 * (hi - lo)).abs().max(obs_pred_ci);
                (
                    if d_now.is_finite() { d_now } else { 0.0 },
                    if pred_ci.is_finite() { pred_ci } else { 0.0 },
                )
            }
        }
    }
}

fn find_days_to_reach_threshold<F: Fn(f64) -> f64>(metric: F, limit: f64) -> Option<f64> {
    if !limit.is_finite() || limit <= 0.0 {
        return None;
    }
    let max_days = 36_500.0_f64;
    let steps = 200;
    let mut prev_t = 0.0_f64;
    for k in 1..=steps {
        let frac = k as f64 / steps as f64;
        let t = 0.01_f64 * (max_days / 0.01_f64).powf(frac);
        let val = metric(t);
        if val.is_finite() && val >= limit {
            let mut lo = prev_t;
            let mut hi = t;
            for _ in 0..40 {
                let mid = 0.5 * (lo + hi);
                if metric(mid) >= limit {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            return Some(hi);
        }
        prev_t = t;
    }
    None
}

fn compute_r2_from_residuals(ys: &[f64], sse: f64) -> Option<f64> {
    if ys.len() < 2 {
        return None;
    }
    let mean = ys.iter().sum::<f64>() / ys.len() as f64;
    let sst: f64 = ys.iter().map(|y| (y - mean).powi(2)).sum();
    if sst <= 1e-18 {
        return None;
    }
    Some((1.0 - sse / sst).clamp(0.0, 1.0))
}

#[allow(clippy::too_many_arguments)]
fn fit_forecast_trend(
    requested: ForecastTrendModel,
    points: &[WindowedPoint],
    alpha_ppm_per_day: f64,
    ci95_ppm_per_day: f64,
    obs_pred_ci: f64,
) -> (FittedForecastTrend, ForecastTrendModel, String, Option<f64>) {
    let linear_fallback = |note: Option<&str>| {
        let summary = match note {
            Some(reason) => format!(
                "Linear fallback ({reason}): α = {alpha_ppm_per_day:+.4} ± {ci95_ppm_per_day:.4} ppm/d"
            ),
            None => format!(
                "Linear: α = {alpha_ppm_per_day:+.4} ± {ci95_ppm_per_day:.4} ppm/d"
            ),
        };
        (
            FittedForecastTrend::Linear {
                alpha_ppm_per_day,
                ci95_ppm_per_day,
                obs_pred_ci,
            },
            ForecastTrendModel::Linear,
            summary,
            None,
        )
    };

    if requested == ForecastTrendModel::Linear || points.len() < 3 {
        return if requested == ForecastTrendModel::Linear {
            linear_fallback(None)
        } else {
            linear_fallback(Some("need ≥3 samples"))
        };
    }

    let t0_h = points.first().map(|p| p.hours).unwrap_or(0.0);
    let ts: Vec<f64> = points
        .iter()
        .map(|p| ((p.hours - t0_h) / 24.0).max(0.0))
        .collect();
    let ys: Vec<f64> = points.iter().map(|p| p.temp_normalized_ppm).collect();
    let n = ts.len();
    let n_f = n as f64;
    let t_now = ts.last().copied().unwrap_or(0.0);

    match requested {
        ForecastTrendModel::Linear => linear_fallback(None),
        ForecastTrendModel::Polynomial2 => {
            if n < 4 {
                return linear_fallback(Some("need ≥4 samples for 2nd-order polynomial"));
            }
            let t_mean = ts.iter().sum::<f64>() / n_f;
            let mut xtx = [[0.0_f64; 3]; 3];
            let mut xty = [0.0_f64; 3];
            for (&t, &y) in ts.iter().zip(ys.iter()) {
                let u = t - t_mean;
                let row = [1.0, u, u * u];
                for i in 0..3 {
                    xty[i] += row[i] * y;
                    for j in 0..3 {
                        xtx[i][j] += row[i] * row[j];
                    }
                }
            }
            let Some(inv_xtx) = invert_3x3(xtx) else {
                return linear_fallback(Some("collinear time span"));
            };
            let mut beta = [0.0_f64; 3];
            for i in 0..3 {
                beta[i] = inv_xtx[i][0] * xty[0] + inv_xtx[i][1] * xty[1] + inv_xtx[i][2] * xty[2];
            }
            if !beta.iter().all(|v| v.is_finite()) {
                return linear_fallback(Some("non-finite polynomial fit"));
            }
            let sse: f64 = ts
                .iter()
                .zip(ys.iter())
                .map(|(&t, &y)| {
                    let u = t - t_mean;
                    let yhat = beta[0] + beta[1] * u + beta[2] * u * u;
                    (y - yhat).powi(2)
                })
                .sum();
            let df = (n - 3).max(1) as f64;
            let s_res = (sse / df).sqrt();
            let t_crit_s = crate::student_t_crit_95(df) * s_res;
            let r2 = compute_r2_from_residuals(&ys, sse);
            let r2_txt = r2.map(|v| format!(", R² = {v:.3}")).unwrap_or_default();
            let summary = format!(
                "Polynomial (2nd order): c1 = {:+.4} ppm/d, c2 = {:+.5} ppm/d²{r2_txt}",
                beta[1], beta[2]
            );
            (
                FittedForecastTrend::Polynomial2 {
                    t_now,
                    t_mean,
                    c1: beta[1],
                    c2: beta[2],
                    inv_xtx,
                    t_crit_s,
                },
                ForecastTrendModel::Polynomial2,
                summary,
                r2,
            )
        }
        ForecastTrendModel::Logarithmic => {
            let zs: Vec<f64> = ts.iter().map(|&t| (t + 1.0).ln()).collect();
            let z_bar = zs.iter().sum::<f64>() / n_f;
            let y_bar = ys.iter().sum::<f64>() / n_f;
            let mut s_zz = 0.0;
            let mut s_zy = 0.0;
            for (&z, &y) in zs.iter().zip(ys.iter()) {
                let dz = z - z_bar;
                s_zz += dz * dz;
                s_zy += dz * (y - y_bar);
            }
            if s_zz <= 1e-12 {
                return linear_fallback(Some("zero time span"));
            }
            let b = s_zy / s_zz;
            let a = y_bar - b * z_bar;
            let sse: f64 = zs
                .iter()
                .zip(ys.iter())
                .map(|(&z, &y)| (y - (a + b * z)).powi(2))
                .sum();
            let df = (n - 2).max(1) as f64;
            let s_res = (sse / df).sqrt();
            let t_crit_s = crate::student_t_crit_95(df) * s_res;
            let r2 = compute_r2_from_residuals(&ys, sse);
            let r2_txt = r2.map(|v| format!(", R² = {v:.3}")).unwrap_or_default();
            let summary = format!("Logarithmic: y(t) = {a:+.4} {b:+.4}·ln(t+1){r2_txt}");
            (
                FittedForecastTrend::Logarithmic {
                    t_now,
                    z_bar,
                    s_zz,
                    n: n_f,
                    b,
                    t_crit_s,
                },
                ForecastTrendModel::Logarithmic,
                summary,
                r2,
            )
        }
        ForecastTrendModel::Exponential => {
            let t_bar = ts.iter().sum::<f64>() / n_f;
            let s_tt: f64 = ts.iter().map(|&t| (t - t_bar).powi(2)).sum();
            if s_tt <= 1e-12 {
                return linear_fallback(Some("zero time span"));
            }
            let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
            let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let span_y = (max_y - min_y).max(0.0);
            let y_off = min_y - (0.1 * span_y).max(1.0);
            let ws: Vec<f64> = ys.iter().map(|&y| (y - y_off).max(1e-9).ln()).collect();
            let w_bar = ws.iter().sum::<f64>() / n_f;
            let s_tw: f64 = ts
                .iter()
                .zip(ws.iter())
                .map(|(&t, &w)| (t - t_bar) * (w - w_bar))
                .sum();
            let b = s_tw / s_tt;
            let a = w_bar - b * t_bar;
            if !a.is_finite() || !b.is_finite() {
                return linear_fallback(Some("non-finite exponential fit"));
            }
            let sse_w: f64 = ts
                .iter()
                .zip(ws.iter())
                .map(|(&t, &w)| (w - (a + b * t)).powi(2))
                .sum();
            let sse_y: f64 = ts
                .iter()
                .zip(ys.iter())
                .map(|(&t, &y)| {
                    let yhat = y_off + (a + b * t).clamp(-30.0, 30.0).exp();
                    (y - yhat).powi(2)
                })
                .sum();
            let df = (n - 2).max(1) as f64;
            let s_w = (sse_w / df).sqrt();
            let t_crit_sw = crate::student_t_crit_95(df) * s_w;
            let r2 = compute_r2_from_residuals(&ys, sse_y);
            let r2_txt = r2.map(|v| format!(", R² = {v:.3}")).unwrap_or_default();
            let summary = format!("Exponential: rate b = {b:+.5} /day{r2_txt}");
            (
                FittedForecastTrend::Exponential {
                    t_now,
                    t_bar,
                    s_tt,
                    n: n_f,
                    a,
                    b,
                    t_crit_sw,
                    obs_pred_ci,
                },
                ForecastTrendModel::Exponential,
                summary,
                r2,
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_drift_projections(
    baseline_cal72: f64,
    latest_norm_ppm: f64,
    alpha_ppm_per_day: f64,
    ci95_ppm_per_day: f64,
    residual_rms_ppm: f64,
    sample_count: usize,
    beta_ppm_per_c: f64,
    lab_temp_guard_c: f64,
    hours_since_last_acal: f64,
    forecast_model: ForecastTrendModel,
    points: &[WindowedPoint],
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
    let obs_pred_ci = if sample_count >= 3 && residual_rms_ppm > 0.0 {
        let df = (sample_count.saturating_sub(3).max(1)) as f64;
        crate::student_t_crit_95(df) * residual_rms_ppm * (1.0 + 1.0 / (sample_count as f64)).sqrt()
    } else {
        0.0
    };

    let (fitted, effective_model, model_summary, model_r2) = fit_forecast_trend(
        forecast_model,
        points,
        alpha_ppm_per_day,
        ci95_ppm_per_day,
        obs_pred_ci,
    );

    let curve_30d: Vec<ForecastCurvePoint> = (0..=20)
        .map(|s| {
            let dt = 30.0 * (s as f64 / 20.0);
            let (d_now, pred_ci) = fitted.eval(dt);
            ForecastCurvePoint {
                delta_days: dt,
                delta_from_now_ppm: d_now,
                predicted_ppm: latest_norm_ppm + d_now,
                stat_ci95_ppm: pred_ci,
                total_guard_ppm: pred_ci + thermal_guard_ppm,
            }
        })
        .collect();

    let horizons = specs
        .into_iter()
        .map(|(lbl, days)| {
            let (d_now, pred_ci) = fitted.eval(days);
            let tot = latest_norm_ppm + d_now;
            let worst = d_now.abs() + pred_ci + thermal_guard_ppm;
            DriftHorizonRow {
                label: lbl.to_string(),
                horizon_days: days,
                delta_from_now_ppm: d_now,
                total_from_baseline_ppm: tot,
                stat_ci95_ppm: pred_ci,
                worst_case_with_temp_guard_ppm: worst,
                projected_cal72: baseline_cal72 * (1.0 + tot * 1e-6),
            }
        })
        .collect();

    let abs_a = alpha_ppm_per_day.abs();
    let rate_fast = abs_a + ci95_ppm_per_day.max(0.0);
    let rate_slow = (abs_a - ci95_ppm_per_day.max(0.0)).max(0.0);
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
            let cur_abs = (hours_since_last_acal / 24.0) * abs_a;
            let (days_opt, days_ci_low, days_ci_high) = if effective_model == ForecastTrendModel::Linear {
                (
                    (abs_a >= 1e-5).then_some(lim / abs_a),
                    (rate_fast >= 1e-5).then_some(lim / rate_fast),
                    (rate_slow >= 1e-5).then_some(lim / rate_slow),
                )
            } else {
                (
                    find_days_to_reach_threshold(|dt| fitted.eval(dt).0.abs(), lim),
                    find_days_to_reach_threshold(
                        |dt| {
                            let (d, ci) = fitted.eval(dt);
                            d.abs() + ci
                        },
                        lim,
                    ),
                    find_days_to_reach_threshold(
                        |dt| {
                            let (d, ci) = fitted.eval(dt);
                            (d.abs() - ci).max(0.0)
                        },
                        lim,
                    ),
                )
            };

            let status_note = if cur_abs >= lim {
                match days_opt {
                    Some(fd) if fd < 2.0 => format!(
                        "Exceeded uncalibrated budget! ({cur_abs:+.2} ppm since last ACAL) — run ACAL DCV (holds {:.1} h)",
                        fd * 24.0
                    ),
                    Some(fd) => format!(
                        "Exceeded uncalibrated budget! ({cur_abs:+.2} ppm since last ACAL) — run ACAL DCV (holds {fd:.1} d)"
                    ),
                    None => format!("Exceeded uncalibrated budget! ({cur_abs:+.2} ppm since last ACAL) — run ACAL DCV"),
                }
            } else if effective_model == ForecastTrendModel::Linear
                && (abs_a < 1e-5 || (rate_slow <= 0.0 && abs_a < WATCH_DRIFT_PPM_PER_DAY))
            {
                match days_opt {
                    None => "Negligible drift (> 100 yrs)".to_string(),
                    Some(d) if d > 365.0 => format!("Slope within noise (> {:.1} yrs)", d / 365.25),
                    Some(d) => format!("~{d:.0} d remaining (slope CI includes 0)"),
                }
            } else {
                match days_opt {
                    None => "Negligible drift (> 100 yrs)".to_string(),
                    Some(d) if d < 2.0 => {
                        format!("Remaining: {:.1} hours before ACAL DCV!", d * 24.0)
                    }
                    Some(d) if d < 30.0 => format!("Remaining: {d:.1} days before ACAL DCV"),
                    Some(d) if d <= 365.0 => format!("Remaining: {d:.0} days before ACAL DCV"),
                    Some(d) => format!("Holds > {:.1} years ({d:.0} d)", d / 365.25),
                }
            };
            ThresholdBudgetRow {
                budget_name: name.to_string(),
                limit_ppm: lim,
                days_to_reach: days_opt,
                days_ci_low,
                days_ci_high,
                status_note,
            }
        })
        .collect();

    DriftProjectionReport {
        used_drift_ppm_per_day: alpha_ppm_per_day,
        used_ci95_ppm_per_day: ci95_ppm_per_day,
        used_tempco_ppm_per_c: beta_ppm_per_c,
        lab_temp_guard_c,
        forecast_model,
        effective_model,
        model_summary,
        model_r2,
        curve_30d,
        horizons,
        budgets,
    }
}

/// Wilson-Hilferty cube-root approximation to `chi^2(edf, p)` (`z = -1.95996` for `0.025`, `+1.95996` for `0.975`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AllanNoiseType {
    White,
    Flicker,
    RandomWalk,
}

impl AllanNoiseType {
    fn label(self) -> &'static str {
        match self {
            Self::White => "White FM",
            Self::Flicker => "Flicker FM",
            Self::RandomWalk => "Random Walk FM",
        }
    }
}

/// Identifies the dominant power-law noise regime from the log-log Allan deviation slope
/// `d(ln sigma_y) / d(ln tau)` per NIST SP 1065 §5.6 (`-0.5` White FM, `0.0` Flicker FM,
/// `+0.5` Random Walk FM).
fn identify_allan_noise_type(pairs: &[(f64, f64)]) -> AllanNoiseType {
    let pts: Vec<(f64, f64)> = pairs
        .iter()
        .copied()
        .filter(|&(tau, sig)| tau > 0.0 && sig > 0.0 && tau.is_finite() && sig.is_finite())
        .map(|(tau, sig)| (tau.ln(), sig.ln()))
        .collect();
    if pts.len() < 2 {
        return AllanNoiseType::White;
    }
    let n = pts.len() as f64;
    let mx = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    for (x, y) in pts {
        let dx = x - mx;
        sxx += dx * dx;
        sxy += dx * (y - my);
    }
    if sxx <= 1e-12 {
        return AllanNoiseType::White;
    }
    let slope = sxy / sxx;
    if slope > 0.25 {
        AllanNoiseType::RandomWalk
    } else if slope > -0.25 {
        AllanNoiseType::Flicker
    } else {
        AllanNoiseType::White
    }
}

/// Equivalent degrees of freedom (`edf`) for overlapping Allan variance per NIST SP 1065 Table 5.
fn allan_overlapping_edf(n_pts: f64, m: usize, used: usize, noise: AllanNoiseType) -> f64 {
    let mf = m as f64;
    let m2 = mf * mf;
    match noise {
        AllanNoiseType::White => {
            if m == 1 {
                let uf = used as f64;
                (2.0 * uf * uf / (3.0 * uf - 1.0).max(1.0)).max(1.0)
            } else {
                let base = (3.0 * (n_pts - 1.0) / (2.0 * mf)) - (2.0 * (n_pts - 2.0) / n_pts);
                (base * (4.0 * m2 / (4.0 * m2 + 5.0))).max(1.0)
            }
        }
        AllanNoiseType::Flicker => {
            if m == 1 {
                let num = 2.0 * (n_pts - 2.0).max(1.0).powi(2);
                let den = (2.3 * n_pts - 4.9).max(1.0);
                (num / den).max(1.0)
            } else {
                let num = 5.0 * n_pts * n_pts;
                let den = (4.0 * mf * (n_pts + 3.0 * mf)).max(1.0);
                (num / den).max(1.0)
            }
        }
        AllanNoiseType::RandomWalk => {
            if n_pts <= 3.0 {
                1.0
            } else {
                let a = (n_pts - 2.0) / (mf * (n_pts - 3.0).powi(2));
                let b = (n_pts - 1.0).powi(2) - 3.0 * mf * (n_pts - 1.0) + 4.0 * m2;
                (a * b).max(1.0)
            }
        }
    }
}

fn allan_ci95_bounds(sigma_hat: f64, edf: f64) -> (f64, f64) {
    if sigma_hat <= 0.0 || !sigma_hat.is_finite() {
        return (0.0, 0.0);
    }
    let v = edf.max(1.0);
    let chi_hi = crate::chi2_quantile(v, 0.975);
    let chi_lo = crate::chi2_quantile(v, 0.025);
    (
        sigma_hat * (v / chi_hi).sqrt(),
        sigma_hat * (v / chi_lo).sqrt(),
    )
}

fn compute_stability_and_noise(
    sliced: &[(usize, &Cal72Sample)],
    points: &[WindowedPoint],
) -> StabilityAndNoiseReport {
    let n = points.len();
    let mut dt_list = Vec::new();
    let mut raw_steps = Vec::new();

    for i in 1..n {
        let dt_h = (points[i].hours - points[i - 1].hours).max(0.0);
        if dt_h > 0.0 {
            dt_list.push(dt_h);
        }
        raw_steps.push(points[i].raw_ppm - points[i - 1].raw_ppm);
    }

    let median_cadence_hours = median_of_slice(&dt_list);
    let tau0_h = median_cadence_hours.unwrap_or(1.0).max(1e-4);

    // 1. Estimate preliminary median normal-cadence slope (`ppm/day`) so multi-day pauses or steep
    //    secular aging never masquerade as discrete Heaviside step jumps or inflate ACAL noise floor.
    let mut step_rates = Vec::new();
    for i in 1..n {
        let dt_h = points[i].hours - points[i - 1].hours;
        if dt_h >= 0.20 * tau0_h && dt_h <= 2.2 * tau0_h && dt_h > 1e-4 {
            let d_norm = points[i].temp_normalized_ppm - points[i - 1].temp_normalized_ppm;
            step_rates.push(d_norm / (dt_h / 24.0));
        }
    }
    let prelim_alpha_ppm_per_day = median_of_slice(&step_rates).unwrap_or(0.0);

    let mut detrended_step_innovations = Vec::with_capacity(n.saturating_sub(1));
    let mut normal_active_innovs = Vec::new();
    for i in 1..n {
        let dt_h = (points[i].hours - points[i - 1].hours).max(0.0);
        let d_norm = points[i].temp_normalized_ppm - points[i - 1].temp_normalized_ppm;
        let innov = d_norm - prelim_alpha_ppm_per_day * (dt_h / 24.0);
        detrended_step_innovations.push((points[i].hours, innov));
        let is_passive_repeat = (points[i].cal72 - points[i - 1].cal72).abs() < 1e-13;
        if dt_h <= 2.2 * tau0_h && !is_passive_repeat {
            normal_active_innovs.push(innov);
        }
    }
    if normal_active_innovs.is_empty() {
        for &(_, inv) in &detrended_step_innovations {
            normal_active_innovs.push(inv);
        }
    }

    let acal_repeatability_floor_ppm = if normal_active_innovs.len() >= 2 {
        let ss: f64 = normal_active_innovs.iter().map(|&d| d * d).sum();
        Some((ss / (2.0 * normal_active_innovs.len() as f64)).sqrt())
    } else {
        None
    };

    // 2. `dt`-aware, persistence-verified step-jump detector
    let (robust_acal_floor_ppm, step_threshold_ppm, step_jumps) =
        if detrended_step_innovations.len() >= 4 {
            let med = median_of_slice(&normal_active_innovs).unwrap_or(0.0);
            let abs_devs: Vec<f64> = normal_active_innovs
                .iter()
                .map(|&d| (d - med).abs())
                .collect();
            let mad = median_of_slice(&abs_devs).unwrap_or(0.0);
            let sigma_rob = 1.4826 * mad;
            let rob_floor = sigma_rob / std::f64::consts::SQRT_2;
            let thresh = (4.5 * sigma_rob).max(0.65);

            // Detrended level series `L[k] = norm[k] - prelim_alpha * (hours[k] - hours[0]) / 24`
            let h0 = points.first().map(|p| p.hours).unwrap_or(0.0);
            let detrended_levels: Vec<f64> = points
                .iter()
                .map(|p| p.temp_normalized_ppm - prelim_alpha_ppm_per_day * ((p.hours - h0) / 24.0))
                .collect();

            let mut jumps = Vec::new();
            for i in 1..n {
                let dt_h = (points[i].hours - points[i - 1].hours).max(0.0);
                // Guard 1: never flag a multi-cycle logging pause as an instantaneous step jump!
                if dt_h > 2.2 * tau0_h {
                    continue;
                }
                let innov = detrended_step_innovations[i - 1].1;
                let z = (innov - med).abs() / sigma_rob;
                if z >= 4.5 && innov.abs() >= 0.65 {
                    // Guard 2: require post-step persistence (`post_slice.len() >= 2`!) so neither a
                    // single-cycle glitch NOR an unconfirmed final-sample reading is accepted as persistent.
                    let pre_slice = &detrended_levels[i.saturating_sub(3)..i];
                    let post_slice = &detrended_levels[i..(i + 3).min(n)];
                    let persistent = if post_slice.len() >= 2 && !pre_slice.is_empty() {
                        let med_pre = median_of_slice(pre_slice).unwrap_or(detrended_levels[i - 1]);
                        let med_post = median_of_slice(post_slice).unwrap_or(detrended_levels[i]);
                        (med_post - med_pre) * innov.signum() >= 0.45 * innov.abs()
                    } else {
                        false
                    };
                    if persistent {
                        jumps.push(StepJumpEvent {
                            original_index: points[i].original_index,
                            timestamp_utc: points[i].timestamp_utc,
                            elapsed_hours: points[i].hours,
                            dt_hours: dt_h,
                            delta_temp_c: points[i].temp_c - points[i - 1].temp_c,
                            raw_step_ppm: raw_steps[i - 1],
                            temp_adjusted_step_ppm: innov,
                            robust_z_score: z,
                        });
                    }
                }
            }
            (Some(rob_floor), Some(thresh), jumps)
        } else {
            (acal_repeatability_floor_ppm, None, Vec::new())
        };

    // Exclude verified step-jump innovations from `acal_repeatability_floor_ppm` so discrete steps
    // do not inflate the reported ACAL cycle-to-cycle repeatability floor!
    let clean_innovs: Vec<f64> = if let Some(th) = step_threshold_ppm {
        normal_active_innovs
            .iter()
            .copied()
            .filter(|&d| d.abs() < th)
            .collect()
    } else {
        normal_active_innovs.clone()
    };
    let acal_repeatability_floor_ppm = if clean_innovs.len() >= 2 {
        let ss: f64 = clean_innovs.iter().map(|&d| d * d).sum();
        Some((ss / (2.0 * clean_innovs.len() as f64)).sqrt())
    } else {
        acal_repeatability_floor_ppm
    };

    // 3. True Block-Averaged Overlapping Allan Deviation `sigma_y(m * tau_0)` on fractional `CAL? 72` ppm:
    //    `bar_y_k^{(m)} = (1 / m) * sum_{j=0}^{m-1} y_{k+j}`,
    //    `sigma_y^2(m * tau_0) = 1 / (2 * M) * sum_k (bar_y_{k+m}^{(m)} - bar_y_k^{(m)})^2`,
    //    filtering out any block pair straddling a cadence gap (`|dt - tau_0| > 0.45 * tau_0`).
    let mut pref_raw = Vec::with_capacity(n + 1);
    let mut pref_norm = Vec::with_capacity(n + 1);
    let mut gap_prefix = Vec::with_capacity(n);
    pref_raw.push(0.0);
    pref_norm.push(0.0);
    let mut cum_gaps = 0usize;
    for i in 0..n {
        pref_raw.push(pref_raw[i] + points[i].raw_ppm);
        pref_norm.push(pref_norm[i] + points[i].temp_normalized_ppm);
        if i > 0 {
            let dt_h = points[i].hours - points[i - 1].hours;
            if (dt_h - tau0_h).abs() > 0.45 * tau0_h {
                cum_gaps += 1;
            }
        }
        gap_prefix.push(cum_gaps);
    }

    let mut raw_strides = Vec::new();
    for &m in &[1usize, 2, 4, 8, 16, 32, 64] {
        if n < 2 * m {
            break;
        }
        let mf = m as f64;
        let expected_span_h = ((2 * m - 1) as f64) * tau0_h;
        let mut sum_raw = 0.0;
        let mut sum_norm = 0.0;
        let mut used = 0usize;

        for k in 0..=(n - 2 * m) {
            let end_idx = k + 2 * m - 1;
            if gap_prefix[end_idx] != gap_prefix[k] {
                continue;
            }
            let actual_span_h = points[end_idx].hours - points[k].hours;
            if (actual_span_h - expected_span_h).abs() > 0.35 * expected_span_h.max(tau0_h) {
                continue;
            }
            let bar_raw_1 = (pref_raw[k + m] - pref_raw[k]) / mf;
            let bar_raw_2 = (pref_raw[k + 2 * m] - pref_raw[k + m]) / mf;
            let bar_norm_1 = (pref_norm[k + m] - pref_norm[k]) / mf;
            let bar_norm_2 = (pref_norm[k + 2 * m] - pref_norm[k + m]) / mf;
            let d_raw = bar_raw_2 - bar_raw_1;
            let d_norm = bar_norm_2 - bar_norm_1;
            sum_raw += d_raw * d_raw;
            sum_norm += d_norm * d_norm;
            used += 1;
        }

        if used > 0 {
            let raw_allan_ppm = (sum_raw / (2.0 * used as f64)).sqrt();
            let temp_norm_allan_ppm = (sum_norm / (2.0 * used as f64)).sqrt();
            let n_eff_pts = (used + 2 * m - 1) as f64;
            raw_strides.push((
                m,
                mf * tau0_h,
                raw_allan_ppm,
                temp_norm_allan_ppm,
                used,
                n_eff_pts,
            ));
        }
    }

    let raw_pairs: Vec<(f64, f64)> = raw_strides
        .iter()
        .filter(|s| s.4 >= 6)
        .map(|s| (s.1, s.2))
        .collect();
    let norm_pairs: Vec<(f64, f64)> = raw_strides
        .iter()
        .filter(|s| s.4 >= 6)
        .map(|s| (s.1, s.3))
        .collect();
    // Require at least 3 well-supported strides (`used >= 6`) before departing from White FM
    // so short series (e.g. N=10 where only m=1 is reliable) use exact White FM EDF.
    let raw_noise = if raw_pairs.len() >= 3 {
        identify_allan_noise_type(&raw_pairs)
    } else {
        AllanNoiseType::White
    };
    let norm_noise = if norm_pairs.len() >= 3 {
        identify_allan_noise_type(&norm_pairs)
    } else {
        AllanNoiseType::White
    };

    let mut allan_strides = Vec::with_capacity(raw_strides.len());
    for (m, tau_hours, raw_allan_ppm, temp_norm_allan_ppm, used, n_eff_pts) in raw_strides {
        let edf_raw = allan_overlapping_edf(n_eff_pts, m, used, raw_noise);
        let edf_norm = allan_overlapping_edf(n_eff_pts, m, used, norm_noise);
        let (raw_ci_low_ppm, raw_ci_high_ppm) = allan_ci95_bounds(raw_allan_ppm, edf_raw);
        let (norm_ci_low_ppm, norm_ci_high_ppm) = allan_ci95_bounds(temp_norm_allan_ppm, edf_norm);
        allan_strides.push(AllanStridePoint {
            stride_m: m,
            tau_hours,
            raw_allan_ppm,
            temp_norm_allan_ppm,
            pair_count: used,
            edf: edf_norm,
            raw_ci_low_ppm,
            raw_ci_high_ppm,
            norm_ci_low_ppm,
            norm_ci_high_ppm,
            reliable: edf_norm >= 4.5,
            noise_type: norm_noise.label().to_string(),
        });
    }

    // 4. Residual Autocorrelation Function (`ACF`, lags `1..=8`) across normal-cadence points
    let mut residual_acf = Vec::new();
    let res_vec: Vec<f64> = points.iter().map(|p| p.ols_residual_ppm).collect();
    let res_sse: f64 = res_vec.iter().map(|&e| e * e).sum();
    if n >= 5 && res_sse > 1e-18 {
        for lag in 1..=8usize {
            if n <= lag + 2 {
                break;
            }
            let mut cov = 0.0;
            let mut cnt = 0usize;
            for i in lag..n {
                if gap_prefix[i] == gap_prefix[i - lag] {
                    cov += res_vec[i] * res_vec[i - lag];
                    cnt += 1;
                }
            }
            if cnt >= 2 {
                residual_acf.push((lag, (cov / res_sse).clamp(-1.0, 1.0)));
            }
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
        step_threshold_ppm,
        detrended_step_innovations,
        residual_acf,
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
    sorted.sort_by(|a, b| a.total_cmp(b));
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
        let ci_txt = drift
            .recommended_ci95_ppm_per_day
            .map(|c| format!(" ± {c:.4}"))
            .unwrap_or_default();
        let sn_status = if rec.abs() > SN18A_MAX_DRIFT_PPM_PER_DAY {
            "EXCEEDS Agilent Service Note 3458A-18A (±0.43 ppm/day) — A3 U180 drift confirmed"
        } else if rec.abs() > WATCH_DRIFT_PPM_PER_DAY {
            "Within ±0.43 ppm/day ceiling, above ±0.20 ppm/day watch band"
        } else {
            "Comfortably within Service Note 3458A-18A (±0.43 ppm/day)"
        };
        notes.push(format!(
            "Normalized U180 Drift: {rec:+.4}{ci_txt} ppm/day ({}) — {sn_status}.",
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
                "Step-Jump vs Smooth Aging Split: OLS slope ({ols_a:+.3} ppm/d) differs from de-stepped Theil-Sen continuous slope ({rob_a:+.3} ppm/d) because {} discrete step jump(s) occurred in this window.",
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
                    .total_cmp(&b.temp_adjusted_step_ppm.abs())
            })
            .unwrap();
        notes.push(format!(
            "Discrete Step Discontinuity Detected: {} persistent ACAL step jump(s) flagged (largest: {:+.2} ppm detrended over {:.2} h at t = {:.1} h). Inspect Tab 4 or slice pre/post windows separately.",
            stab.step_jumps.len(),
            worst.temp_adjusted_step_ppm,
            worst.dt_hours,
            worst.elapsed_hours
        ));
    }

    if let Some(b2) = temp.quadratic_beta2_ppm_per_c2 {
        if b2.abs() >= 0.03 {
            notes.push(format!(
                "Non-Linear Parabolic Tempco: quadratic curvature β₂ = {b2:+.3} ppm/°C² detected across {:.2} °C TEMP? swing.",
                temp.pk_to_pk_c
            ));
        }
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

#[allow(clippy::too_many_arguments)]
fn empty_deep_analysis(
    slot_id: &str,
    meter_id: &str,
    active_key: &str,
    active_label: &str,
    available_constants: Vec<(String, String, usize)>,
    total_n: usize,
    total_span_h: f64,
    spec: &AnalysisWindowSpec,
) -> DeepSlotAnalysis {
    let ref_t = spec.reference_temp_c.unwrap_or(35.0);
    DeepSlotAnalysis {
        slot_id: slot_id.to_string(),
        meter_id: meter_id.to_string(),
        active_constant_key: active_key.to_string(),
        active_constant_label: active_label.to_string(),
        available_constants,
        start_timestamp_utc: None,
        total_session_samples: total_n,
        total_session_span_hours: total_span_h,
        window_start_hours: 0.0,
        window_end_hours: 0.0,
        window_span_hours: 0.0,
        baseline_cal72: 1.0,
        latest_cal72: 1.0,
        ltz_drift_ppm_per_day: None,
        ltz_drift_ppm_per_year: None,
        ltz_intercept_ppm: None,
        ltz_ext_cal_points: Vec::new(),
        r40k_drift_ppm_per_year: None,
        points: Vec::new(),
        drift: NormalizedDriftComparison {
            reference_temp_c: ref_t,
            temp_norm_23c_offset_ppm: 0.0,
            raw_endpoint_ppm_per_day: None,
            raw_ols_ppm_per_day: None,
            endpoint_temp_mismatch_c: None,
            bivariate_ols_ppm_per_day: None,
            bivariate_ols_ci95_ppm_per_day: None,
            tempco_ppm_per_c: None,
            tempco_ci95_ppm_per_c: None,
            bivariate_r2: None,
            bivariate_residual_rms_ppm: None,
            r_time_temp: None,
            collinearity_vif: None,
            ar1_rho: None,
            durbin_watson: None,
            effective_n: None,
            quadratic_tempco_ppm_per_c2: None,
            iso_single_band_ppm_per_day: None,
            iso_single_band_ci95_ppm_per_day: None,
            iso_multi_band_ppm_per_day: None,
            iso_multi_band_ci95_ppm_per_day: None,
            robust_theil_sen_ppm_per_day: None,
            theil_sen_ci95_ppm_per_day: None,
            theil_sen_ci_bounds_ppm_per_day: None,
            recommended_ppm_per_day: None,
            recommended_ci95_ppm_per_day: None,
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
            iso_ols_ci95_ppm_per_day: None,
            iso_ols_r2: None,
            iso_residual_rms_ppm: None,
            recurring_bands: Vec::new(),
            multi_band_consensus_ppm_per_day: None,
            multi_band_ci95_ppm_per_day: None,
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
            quadratic_beta1_ppm_per_c: None,
            quadratic_beta2_ppm_per_c2: None,
            histogram_bins: Vec::new(),
        },
        projections: compute_drift_projections(
            1.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0,
            0.0,
            spec.lab_temp_guard_plus_minus_c.abs(),
            0.0,
            spec.forecast_model,
            &[],
        ),
        stability: StabilityAndNoiseReport {
            median_cadence_hours: None,
            acal_repeatability_floor_ppm: None,
            robust_acal_floor_ppm: None,
            step_threshold_ppm: None,
            detrended_step_innovations: Vec::new(),
            residual_acf: Vec::new(),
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
        thp: ThpEnvironmentalAnalysis::default(),
        expert_notes: vec!["No samples fall inside the active window bounds.".into()],
    }
}

fn compute_thp_environmental_analysis(points: &[WindowedPoint]) -> ThpEnvironmentalAnalysis {
    let mut out = ThpEnvironmentalAnalysis::default();

    type ThpFitStats = (
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
    );
    let fit_channel = |pairs: &[(f64, f64)]| -> ThpFitStats {
        if pairs.is_empty() {
            return (None, None, None, None, None);
        }
        let mut sum = 0.0;
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        let mut xs = Vec::with_capacity(pairs.len());
        let mut ys = Vec::with_capacity(pairs.len());
        for &(x, y) in pairs {
            sum += x;
            min_v = min_v.min(x);
            max_v = max_v.max(x);
            xs.push(x);
            ys.push(y);
        }
        let mean = sum / (pairs.len() as f64);
        let (slope, r2) = if pairs.len() >= 3 && (max_v - min_v) > 1e-6 {
            fit_univariate_ols(&xs, &ys)
                .map(|(s, _int, r2)| (Some(s), Some(r2)))
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        (Some(mean), Some(min_v), Some(max_v), slope, r2)
    };

    let t_pairs: Vec<(f64, f64)> = points
        .iter()
        .filter_map(|p| {
            p.env_temp_c
                .filter(|v| v.is_finite())
                .map(|v| (v, p.time_detrended_ppm))
        })
        .collect();
    let rh_pairs: Vec<(f64, f64)> = points
        .iter()
        .filter_map(|p| {
            p.env_rh_pct
                .filter(|v| v.is_finite())
                .map(|v| (v, p.time_detrended_ppm))
        })
        .collect();
    let p_pairs: Vec<(f64, f64)> = points
        .iter()
        .filter_map(|p| {
            p.env_pressure_hpa
                .filter(|v| v.is_finite())
                .map(|v| (v, p.time_detrended_ppm))
        })
        .collect();

    out.temp_samples = t_pairs.len();
    out.rh_samples = rh_pairs.len();
    out.pressure_samples = p_pairs.len();

    let (tm, tmin, tmax, tslope, tr2) = fit_channel(&t_pairs);
    out.temp_mean_c = tm;
    out.temp_min_c = tmin;
    out.temp_max_c = tmax;
    out.temp_slope_ppm_per_c = tslope;
    out.temp_r2 = tr2;

    let dt_vals: Vec<f64> = points
        .iter()
        .filter_map(|p| p.env_temp_c.filter(|v| v.is_finite()).map(|t| p.temp_c - t))
        .collect();
    if !dt_vals.is_empty() {
        out.internal_minus_ambient_mean_c =
            Some(dt_vals.iter().sum::<f64>() / (dt_vals.len() as f64));
    }

    let (rhm, rhmin, rhmax, rhslope, rhr2) = fit_channel(&rh_pairs);
    out.rh_mean_pct = rhm;
    out.rh_min_pct = rhmin;
    out.rh_max_pct = rhmax;
    out.rh_slope_ppm_per_pct = rhslope;
    out.rh_r2 = rhr2;

    let (pm, pmin, pmax, pslope, pr2) = fit_channel(&p_pairs);
    out.pressure_mean_hpa = pm;
    out.pressure_min_hpa = pmin;
    out.pressure_max_hpa = pmax;
    out.pressure_slope_ppm_per_hpa = pslope;
    out.pressure_r2 = pr2;

    if out.has_any_data() {
        let mut parts = Vec::new();
        if let (Some(s), Some(r2)) = (out.temp_slope_ppm_per_c, out.temp_r2) {
            parts.push(format!("Ambient T: {s:+.3} ppm/°C (R²={r2:.2})"));
        }
        if let (Some(s), Some(r2)) = (out.rh_slope_ppm_per_pct, out.rh_r2) {
            parts.push(format!("RH: {s:+.4} ppm/%RH (R²={r2:.2})"));
        }
        if let (Some(s), Some(r2)) = (out.pressure_slope_ppm_per_hpa, out.pressure_r2) {
            parts.push(format!("Pressure: {s:+.5} ppm/hPa (R²={r2:.2})"));
        }
        if let Some(dt) = out.internal_minus_ambient_mean_c {
            parts.push(format!("Internal ΔT = +{dt:.2} °C"));
        }
        out.summary_verdict = if parts.is_empty() {
            format!(
                "THP logged ({} T / {} RH / {} P samples; collect ≥3 varied points for regression)",
                out.temp_samples, out.rh_samples, out.pressure_samples
            )
        } else {
            parts.join(" • ")
        };
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cal72_monitor::{
        classify_u180_verdict, ingest_external_log_str, renormalize_samples,
    };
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
                temp_imputed: false,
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
                extra_constants: BTreeMap::new(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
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
            ..AnalysisWindowSpec::default()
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
        assert!(clean.drift.recommended_ci95_ppm_per_day.is_some());
    }

    #[test]
    fn block_averaged_allan_scales_as_tau_minus_half_on_white_noise_and_filters_gaps() {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let c0 = 1.0_f64;
        // Deterministic PRNG (`xorshift64` + Box-Muller-like 12-uniform sum) white Gaussian noise (`sigma ≈ 0.10 ppm`)
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next_norm = || -> f64 {
            let mut s = -6.0_f64;
            for _ in 0..12 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                s += (state as f64) / (u64::MAX as f64);
            }
            s
        };

        let mut samples = Vec::new();
        let mut h = 0.0_f64;
        for i in 0..256 {
            // Inject a 48-hour logging pause in the middle to verify gap filtering!
            if i == 128 {
                h += 48.0;
            } else if i > 0 {
                h += 1.0;
            }
            let ppm = 0.10 * next_norm();
            samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::minutes((h * 60.0) as i64),
                elapsed_hours: h,
                slot_id: "slot_wn".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c: 35.0,
                temp_imputed: false,
                cal72: c0 * (1.0 + ppm * 1e-6),
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(1),
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: BTreeMap::new(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
            });
        }
        renormalize_samples(&mut samples);
        let deep = analyze_slot_deep("slot_wn", &samples, &AnalysisWindowSpec::default());
        let s1 = deep
            .stability
            .allan_strides
            .iter()
            .find(|s| s.stride_m == 1)
            .expect("m=1 stride");
        let s4 = deep
            .stability
            .allan_strides
            .iter()
            .find(|s| s.stride_m == 4)
            .expect("m=4 stride");
        let s16 = deep
            .stability
            .allan_strides
            .iter()
            .find(|s| s.stride_m == 16)
            .expect("m=16 stride");

        // Block-averaged Allan deviation on white noise MUST decrease ~ 1/sqrt(m):
        // `s4 / s1 ≈ 0.50` and `s16 / s1 ≈ 0.25` (whereas raw point-difference stayed ~ 1.00!).
        let ratio_4_1 = s4.temp_norm_allan_ppm / s1.temp_norm_allan_ppm;
        let ratio_16_1 = s16.temp_norm_allan_ppm / s1.temp_norm_allan_ppm;
        assert!(
            (0.35..=0.68).contains(&ratio_4_1),
            "Expected m=4/m=1 Allan ratio ~0.50 on white noise, got {ratio_4_1:.3}"
        );
        assert!(
            (0.14..=0.40).contains(&ratio_16_1),
            "Expected m=16/m=1 Allan ratio ~0.25 on white noise, got {ratio_16_1:.3}"
        );
        // Verify 95% chi-squared bounds bracket the point estimate
        assert!(s4.norm_ci_low_ppm < s4.temp_norm_allan_ppm);
        assert!(s4.norm_ci_high_ppm > s4.temp_norm_allan_ppm);
        // Verify the 48-hour gap was skipped (`pair_count < n - 2*m + 1`)
        assert!(s1.pair_count < 255);
    }

    #[test]
    fn step_detector_ignores_logging_gaps_and_single_point_glitches_but_catches_persistent_steps() {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let c0 = 1.0_f64;
        let alpha = 0.55_f64; // +0.55 ppm/day steady drift -> 3-day gap accumulates +1.65 ppm!
        let mut samples = Vec::new();
        let mut h = 0.0_f64;

        for i in 0..40 {
            if i == 15 {
                // 3-day logging outage (+72 h -> +1.65 ppm raw jump across 1 index!)
                h += 72.0;
            } else if i > 0 {
                h += 4.0;
            }
            let glitch = if i == 25 { 2.4 } else { 0.0 }; // 1-cycle transient spike (returns immediately at i=26!)
            let persistent_step = if i >= 32 { -1.8 } else { 0.0 }; // True persistent Heaviside step at i=32!
            let jitter = if i % 2 == 0 { 0.015 } else { -0.015 };
            let ppm = alpha * (h / 24.0) + glitch + persistent_step + jitter;
            samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::minutes((h * 60.0) as i64),
                elapsed_hours: h,
                slot_id: "slot_step".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c: 36.0,
                temp_imputed: false,
                cal72: c0 * (1.0 + ppm * 1e-6),
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(1),
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: "1140:NON_A3_INFO".into(), // Must NOT false-match A3 fault 114!
                extra_constants: BTreeMap::new(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
            });
        }
        renormalize_samples(&mut samples);
        let deep = analyze_slot_deep("slot_step", &samples, &AnalysisWindowSpec::default());

        assert_ne!(
            deep.drift.window_verdict,
            U180HealthVerdict::CriticalHardwareFault,
            "`1140` must not false-trigger tokenized A3 `114` hardware fault"
        );
        // Must detect ONLY the persistent step at `i = 32` (neither the 72 h gap at `i = 15` nor the 1-point glitch at `i = 25`!)
        assert_eq!(
            deep.stability.step_jumps.len(),
            1,
            "Unexpected step jumps: {:?}",
            deep.stability.step_jumps
        );
        assert_eq!(deep.stability.step_jumps[0].original_index, 32);
        // Even with constant `TEMP? = 36.0 °C` (bivariate OLS disabled), fallback `recommended_ci95_ppm_per_day` MUST be populated!
        assert!(deep.drift.recommended_ci95_ppm_per_day.unwrap_or(0.0) > 0.0);
    }

    #[test]
    fn wingpib_imported_session_analyzes_iso_thermal_and_projections() {
        let wingpib_csv = "\
SerialNumber,TESTUNIT01,,,,,,,,,
,,,,,,,,,
Day,Date,Time,Temp,CAL? 72,CAL? 1,1 40k,CAL? 2,1 Vref,CAL? 1,1 Dev,CAL? 2,1 Dev,Days From Day 1,Days From Last,Drift ppm Day 1,Avg ppm/day,Drift ppm Last,Notes
1,11/25/26,8:00,39.6,1.00168400,39.9994224E+03,7.19786417E+00,0,0,0,0,0,0,0,[AUTO] ACAL DCV,,
2,11/26/26,8:00,40.2,1.00168150,39.9994224E+03,7.19786417E+00,0,0,1.0,1.0,-2.50,2.50,-2.50,[AUTO] ACAL DCV,,
3,11/27/26,8:00,39.6,1.00168000,39.9994224E+03,7.19786417E+00,0,0,2.0,1.0,-3.99,2.00,-1.50,[AUTO] ACAL DCV,,
4,11/28/26,8:00,39.0,1.00167850,39.9994224E+03,7.19786417E+00,0,0,3.0,1.0,-5.49,1.83,-1.50,[AUTO] ACAL DCV,,
5,11/29/26,8:00,39.6,1.00167600,39.9994224E+03,7.19786417E+00,0,0,0,0,0,0,0,[AUTO] ACAL DCV,,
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

    #[test]
    fn ar1_hac_ci_coverage_step_decontamination_and_ci_aware_verdicts_hold() {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        let c0 = 0.997_500_00_f64;

        // 1. Monte Carlo coverage check on correlated AR(1) noise (`rho = 0.65`, `n = 48`, 200 trials):
        //    HAC + Satterthwaite 95% CI must cover `true_alpha` far better than naive OLS (~60% -> >= 88%)!
        let mut state: u64 = 0x5EED_CAFE_1234_5678;
        let mut next_norm = || -> f64 {
            let mut sum = 0.0;
            for _ in 0..12 {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                sum += ((state >> 11) as f64) / ((1u64 << 53) as f64);
            }
            sum - 6.0
        };

        let true_a = 0.18_f64;
        let true_b = -0.35_f64;
        let rho = 0.65_f64;
        let mut covered = 0usize;
        let trials = 200usize;
        for _ in 0..trials {
            let mut t_d = Vec::with_capacity(48);
            let mut temps = Vec::with_capacity(48);
            let mut ys = Vec::with_capacity(48);
            let mut ar_e = 0.0;
            for k in 0..48 {
                let d = (k as f64) * 0.25;
                let tc = 36.0 + 1.2 * (2.0 * std::f64::consts::PI * d).sin() + 0.15 * next_norm();
                ar_e = rho * ar_e + 0.05 * next_norm();
                t_d.push(d);
                temps.push(tc);
                ys.push(true_a * d + true_b * (tc - 36.0) + ar_e);
            }
            let fit = fit_bivariate_time_temp_full(&t_d, &temps, &ys, 36.0).unwrap();
            let ci = fit.ci95_alpha.unwrap();
            if (fit.alpha_ppm_per_day - true_a).abs() <= ci {
                covered += 1;
            }
        }
        let cov_rate = (covered as f64) / (trials as f64);
        assert!(
            cov_rate >= 0.87,
            "AR(1) HAC 95% CI empirical coverage too low: {cov_rate:.3}"
        );

        // 2. Step-jump decontamination: `+0.68 ppm/d` U180 drift + `-1.50 ppm` step jump at day 7:
        //    `recommended_ppm_per_day` must recover `+0.68 ppm/d` (not `+0.49 ppm/d` net!) and match `analyze_slot`!
        let mut step_samples = Vec::new();
        for k in 0..=40 {
            let h = (k as f64) * 6.0;
            let d = h / 24.0;
            let tc = 38.0 + 1.1 * (2.0 * std::f64::consts::PI * d).sin();
            let step = if k >= 28 { -1.50 } else { 0.0 };
            let ppm = 0.68 * d - 0.30 * (tc - 38.0) + step;
            step_samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::hours(k * 6),
                elapsed_hours: h,
                slot_id: "u180_step".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c: tc,
                temp_imputed: false,
                cal72: c0 * (1.0 + ppm * 1e-6),
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(1),
                dcv_mean_v: None,
                rms_noise_ppm: Some(0.012),
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: BTreeMap::new(),
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
                env_rh_pct: None,
                env_temp_c: None,
            });
        }
        renormalize_samples(&mut step_samples);
        let mon = crate::cal72_monitor::analyze_slot("u180_step", &step_samples);
        let deep = analyze_slot_deep("u180_step", &step_samples, &AnalysisWindowSpec::default());
        assert!((deep.drift.recommended_ppm_per_day.unwrap() - 0.68).abs() < 0.02);
        assert_eq!(mon.verdict, U180HealthVerdict::Sn18aDriftFail);
        assert_eq!(deep.drift.window_verdict, U180HealthVerdict::Sn18aDriftFail);

        // 3. Borderline noisy rate `+0.46 ± 0.12 ppm/d` (`|rate| - ci <= 0.43`) MUST be `MarginalWatch`, NOT `Sn18aDriftFail`!
        let borderline = classify_u180_verdict(
            20,
            180.0,
            false,
            Some(0.46),
            Some(0.12),
            Some(-0.25),
            Some(0.010),
            None,
        );
        assert_eq!(borderline, U180HealthVerdict::MarginalWatch);

        // 4. Minimal 2-point dataset (`ci = None`) MUST NOT receive `ReferenceGrade` or `HealthyPass`!
        let two_pt = classify_u180_verdict(2, 180.0, false, Some(0.01), None, None, None, None);
        assert_eq!(two_pt, U180HealthVerdict::MarginalWatch);

        // 5. Sub-7-day dataset (`< 168 h`) stays `WarmingUpNominal` per Agilent Service Note 3458A-18A!
        let sub_7d = classify_u180_verdict(
            20,
            48.0,
            false,
            Some(0.02),
            Some(0.01),
            Some(-0.25),
            Some(0.008),
            None,
        );
        assert_eq!(sub_7d, U180HealthVerdict::WarmingUpNominal);
    }

    #[test]
    fn initial_acal_baseline_starts_at_exact_zero_ppm_for_both_raw_and_temp_normalized_traces() {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 5, 0, 0, 0).unwrap();
        let c0 = 0.997_711_00_f64;
        // Initial ACAL at 37.2 °C, while modal temperature across the run is 35.0 °C!
        let temps = [37.2, 35.0, 35.1, 34.9, 35.0, 35.2, 35.0, 34.8];
        let mut samples = Vec::new();
        for (i, &tc) in temps.iter().enumerate() {
            let h = (i as f64) * 6.0;
            let ppm = -0.04 * (h / 24.0) - 0.35 * (tc - 37.2);
            samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::hours((i as i64) * 6),
                elapsed_hours: h,
                slot_id: "slot_zero".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c: tc,
                temp_imputed: false,
                cal72: c0 * (1.0 + ppm * 1e-6),
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(1),
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: BTreeMap::from([("CAL78_R10k".to_string(), 1.003_345)]),
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
                env_rh_pct: None,
                env_temp_c: None,
            });
        }
        renormalize_samples(&mut samples);
        let deep = analyze_slot_deep("slot_zero", &samples, &AnalysisWindowSpec::default());
        assert_eq!(deep.kpi_stability_title(), "1. CAL? 72 10V Gain Stability");
        assert!((deep.points[0].hours - 0.0).abs() < 1e-12);
        assert!((deep.points[0].raw_ppm - 0.0).abs() < 1e-12);
        assert!((deep.points[0].temp_normalized_ppm - 0.0).abs() < 1e-12);

        let spec_78 = AnalysisWindowSpec {
            constant_key: "CAL78_R10k".to_string(),
            ..Default::default()
        };
        let deep_78 = analyze_slot_deep("slot_zero", &samples, &spec_78);
        assert_eq!(
            deep_78.kpi_stability_title(),
            "1. CAL? 78 10kΩ 2W Gain Stability"
        );
    }

    #[test]
    fn deep_analyzer_nvram_114_not_a3_fault_while_rundown_114_is() {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 10, 0, 0, 0).unwrap();
        let c0 = 0.997_700_0_f64;
        let make_samples = |err_idx: usize, err_str: &str| {
            let mut samples = Vec::new();
            for i in 0..20usize {
                let h = (i as f64) * 6.0;
                let tc = 36.0 + 0.3 * ((i as f64) * 0.5).sin();
                let ppm = 0.015 * (h / 24.0) - 0.1 * (tc - 36.0);
                samples.push(Cal72Sample {
                    timestamp_utc: t0 + chrono::Duration::hours((i as i64) * 6),
                    elapsed_hours: h,
                    slot_id: "slot_114".into(),
                    meter_id: "HP3458A REV 9,2".into(),
                    event_kind: "ACAL_DCV".into(),
                    temp_c: tc,
                    temp_imputed: false,
                    cal72: c0 * (1.0 + ppm * 1e-6),
                    cal72_ppm: 0.0,
                    cal73: None,
                    cal_40k_ohm: None,
                    cal_7v_ref: None,
                    calnum: Some(12),
                    dcv_mean_v: None,
                    rms_noise_ppm: None,
                    allan_dev_ppm: None,
                    nplc1_vs_100_ppm: None,
                    err_codes: if i == err_idx {
                        err_str.to_string()
                    } else {
                        String::new()
                    },
                    extra_constants: BTreeMap::new(),
                    env_temp_c: None,
                    env_rh_pct: None,
                    env_pressure_hpa: None,
                    calstr: String::new(),
                    annotation: None,
                });
            }
            renormalize_samples(&mut samples);
            samples
        };

        // 114 Nonvolatile ram checksum must NOT trigger CriticalHardwareFault.
        let nvram_samples = make_samples(
            3,
            "103:SYNTAX -- ADDRESS ;   Expected: a number,-,+,( | 114:SYSTEM ERROR -- Nonvolatile ram checksum",
        );
        let deep_nvram =
            analyze_slot_deep("slot_114", &nvram_samples, &AnalysisWindowSpec::default());
        assert_ne!(
            deep_nvram.drift.window_verdict,
            U180HealthVerdict::CriticalHardwareFault
        );
        assert!(
            deep_nvram
                .expert_notes
                .iter()
                .any(|n| n.contains("A5 NVRAM / battery warning")
                    && n.contains("Nonvolatile ram checksum")),
            "expected A5 NVRAM warning in expert_notes: {:?}",
            deep_nvram.expert_notes
        );

        // Real A3 multislope rundown convergence on latest cycle MUST trigger CriticalHardwareFault.
        let a3_samples = make_samples(19, "114:SYSTEM ERROR -- multislope rundown convergence");
        let deep_a3 = analyze_slot_deep("slot_114", &a3_samples, &AnalysisWindowSpec::default());
        assert_eq!(
            deep_a3.drift.window_verdict,
            U180HealthVerdict::CriticalHardwareFault
        );
        assert!(
            deep_a3
                .expert_notes
                .iter()
                .any(|n| n.contains("A3 / ADC hardware fault")
                    && n.contains("multislope rundown convergence")),
            "expected A3 fault note in expert_notes: {:?}",
            deep_a3.expert_notes
        );
    }

    #[test]
    fn allan_ci95_uses_exact_chi2_and_identifies_random_walk_fm_edf() {
        // Exact chi-squared CI bounds at small EDF (N=10 m=4 -> edf=1.6464, N=130 m=64 -> edf=1.0539)
        let edf_small = allan_overlapping_edf(130.0, 64, 3, AllanNoiseType::White);
        let (lo, hi) = allan_ci95_bounds(1.0, edf_small);
        assert!(
            (hi - 26.924_9).abs() / 26.924_9 < 0.01,
            "expected exact chi2 upper multiplier ~26.92 for edf={edf_small}, got {hi}"
        );
        assert!(lo > 0.0 && lo < 1.0);

        // Pure Random Walk FM synthetic series (y[k] = y[k-1] + w[k], slope ~ +0.5)
        let t0 = Utc.with_ymd_and_hms(2026, 8, 1, 0, 0, 0).unwrap();
        let c0 = 1.000_000_f64;
        let mut state: u64 = 0x5EED_CAFE_BABE_1234;
        let mut rw = 0.0_f64;
        let mut samples = Vec::with_capacity(200);
        for i in 0..200usize {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let u = ((state >> 11) as f64) / ((1u64 << 53) as f64);
            let step = (u - 0.5) * 0.2;
            rw += step;
            samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::hours(i as i64),
                elapsed_hours: i as f64,
                slot_id: "slot_rw".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c: 35.0,
                temp_imputed: false,
                cal72: c0 * (1.0 + rw * 1e-6),
                cal72_ppm: rw,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(1),
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: BTreeMap::new(),
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
                env_rh_pct: None,
                env_temp_c: None,
            });
        }
        let deep = analyze_slot_deep("slot_rw", &samples, &AnalysisWindowSpec::default());
        let s64 = deep
            .stability
            .allan_strides
            .iter()
            .find(|s| s.stride_m == 64)
            .expect("m=64 stride");
        assert_eq!(s64.noise_type, "Random Walk FM");
        // RWFM EDF at N=200, m=64 is ~1.43 (far below White FM ~2.68)
        assert!(
            s64.edf < 2.0,
            "expected RWFM EDF < 2.0 at N=200 m=64, got {}",
            s64.edf
        );
    }

    #[test]
    fn allan_shortest_interval_edf_for_10_independent_values_is_exact_6_23() {
        let t0 = Utc.with_ymd_and_hms(2026, 8, 1, 0, 0, 0).unwrap();
        let c0 = 1.000_000_f64;
        // 10 independent values whose 3-stride slope could otherwise trip Flicker FM (7.07 EDF).
        let vals = [0.0, 0.4, -0.2, 0.5, -0.4, 0.3, -0.1, 0.6, -0.5, 0.2];
        let samples: Vec<Cal72Sample> = vals
            .iter()
            .enumerate()
            .map(|(i, &ppm)| Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::hours(i as i64),
                elapsed_hours: i as f64,
                slot_id: "slot_10".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c: 35.0,
                temp_imputed: false,
                cal72: c0 * (1.0 + ppm * 1e-6),
                cal72_ppm: ppm,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(1),
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: BTreeMap::new(),
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
                env_rh_pct: None,
                env_temp_c: None,
            })
            .collect();
        let deep = analyze_slot_deep("slot_10", &samples, &AnalysisWindowSpec::default());
        let s1 = deep
            .stability
            .allan_strides
            .iter()
            .find(|s| s.stride_m == 1)
            .expect("m=1 stride");
        let exact = 2.0 * 9.0 * 9.0 / (3.0 * 9.0 - 1.0); // 162/26 = 6.230769...
        assert!(
            (s1.edf - exact).abs() < 1e-6,
            "expected exact White FM EDF {exact:.6} for 10 independent values, got {:.6}",
            s1.edf
        );
    }

    #[test]
    fn forecast_trend_defaults_to_polynomial2_and_fits_all_four_models() {
        let default_spec = AnalysisWindowSpec::default();
        assert_eq!(default_spec.forecast_model, ForecastTrendModel::Polynomial2);

        let t0 = chrono::DateTime::parse_from_rfc3339("2026-06-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let c0 = 1.000_000_0_f64;

        // Synthetic 15-day quadratic drift: y(t) = 0.05*t + 0.01*t^2 ppm at constant TEMP? = 35.0 C
        let quad_samples: Vec<Cal72Sample> = (0..=15)
            .map(|day| {
                let d = day as f64;
                let ppm = 0.05 * d + 0.01 * d * d;
                Cal72Sample {
                    timestamp_utc: t0 + chrono::Duration::days(day),
                    elapsed_hours: d * 24.0,
                    slot_id: "slot_q".into(),
                    meter_id: "HP3458A".into(),
                    event_kind: "ACAL_DCV".into(),
                    temp_c: 35.0,
                    temp_imputed: false,
                    cal72: c0 * (1.0 + ppm * 1e-6),
                    cal72_ppm: ppm,
                    cal73: None,
                    cal_40k_ohm: None,
                    cal_7v_ref: None,
                    calnum: Some(1),
                    dcv_mean_v: None,
                    rms_noise_ppm: None,
                    allan_dev_ppm: None,
                    nplc1_vs_100_ppm: None,
                    err_codes: String::new(),
                    extra_constants: BTreeMap::new(),
                    env_pressure_hpa: None,
                    calstr: String::new(),
                    annotation: None,
                    env_rh_pct: None,
                    env_temp_c: None,
                }
            })
            .collect();

        // 1. Default (Polynomial 2nd order) recovers exact +10d delta:
        //    y(25) - y(15) = (0.05*25 + 0.01*625) - (0.05*15 + 0.01*225) = 7.5 - 3.0 = 4.5 ppm
        let deep_poly = analyze_slot_deep("slot_q", &quad_samples, &default_spec);
        assert_eq!(
            deep_poly.projections.forecast_model,
            ForecastTrendModel::Polynomial2
        );
        assert_eq!(
            deep_poly.projections.effective_model,
            ForecastTrendModel::Polynomial2
        );
        assert_eq!(deep_poly.projections.curve_30d.len(), 21);
        let h10_poly = deep_poly
            .projections
            .horizons
            .iter()
            .find(|h| (h.horizon_days - 10.0).abs() < 1e-6)
            .unwrap();
        assert!(
            (h10_poly.delta_from_now_ppm - 4.5).abs() < 1e-3,
            "expected poly2 +10d delta ~4.5 ppm, got {}",
            h10_poly.delta_from_now_ppm
        );
        assert!(deep_poly.projections.model_r2.unwrap_or(0.0) > 0.999);

        // 2. Linear, Logarithmic, and Exponential all run cleanly and produce finite 21-pt curves
        for model in [
            ForecastTrendModel::Linear,
            ForecastTrendModel::Logarithmic,
            ForecastTrendModel::Exponential,
        ] {
            let spec = AnalysisWindowSpec {
                forecast_model: model,
                ..AnalysisWindowSpec::default()
            };
            let deep = analyze_slot_deep("slot_q", &quad_samples, &spec);
            assert_eq!(deep.projections.forecast_model, model);
            assert_eq!(deep.projections.effective_model, model);
            assert_eq!(deep.projections.curve_30d.len(), 21);
            assert!(deep
                .projections
                .curve_30d
                .iter()
                .all(|p| p.predicted_ppm.is_finite() && p.stat_ci95_ppm.is_finite()));
        }

        // 3. Fallback to Linear when fewer than 4 points exist for Polynomial2
        let short_deep = analyze_slot_deep("slot_q", &quad_samples[..3], &default_spec);
        assert_eq!(
            short_deep.projections.forecast_model,
            ForecastTrendModel::Polynomial2
        );
        assert_eq!(
            short_deep.projections.effective_model,
            ForecastTrendModel::Linear
        );
    }
}
