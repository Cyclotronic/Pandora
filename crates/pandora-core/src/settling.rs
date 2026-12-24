//! Real-time "Samples to settle" settling detection algorithm.
//!
//! Evaluates incoming kept measurement samples in real time over a sliding trailing window
//! of `window_samples` readings. Once the window reaches a flat response area (low dispersion)
//! with minimized linear drift — bounded by either an operator-configured ppm threshold or,
//! by default, the reference detector's short-term uncertainty — the sampler can stop
//! collecting additional samples early for that test point.

use serde::{Deserialize, Serialize};

/// Default trailing analysis window size for real-time settling detection.
pub const DEFAULT_SAMPLES_TO_SETTLE_WINDOW: usize = 8;

/// Minimum window size required for a statistically meaningful OLS slope + spread check.
pub const MIN_SAMPLES_TO_SETTLE_WINDOW: usize = 3;

/// Maximum configurable window size.
pub const MAX_SAMPLES_TO_SETTLE_WINDOW: usize = 10_000;

/// Default fallback threshold (ppm) when neither an explicit threshold nor a reference
/// detector short-term uncertainty is available.
pub const DEFAULT_FALLBACK_SETTLE_THRESHOLD_PPM: f64 = 1.0;

/// Operator configuration for the real-time "Samples to settle" algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SamplesToSettleConfig {
    /// Enabled/disabled toggle for real-time settling early-stop analysis.
    #[serde(default)]
    pub enabled: bool,
    /// Number of trailing kept samples analyzed for flat response stability and minimized
    /// linear drift (`>= 3`).
    #[serde(default = "default_window_samples")]
    pub window_samples: usize,
    /// Optional explicit stability & drift threshold in ppm (`None` or `<= 0.0` uses the
    /// reference detector's short-term uncertainty as the automatic limiter).
    #[serde(default)]
    pub threshold_ppm: Option<f64>,
}

fn default_window_samples() -> usize {
    DEFAULT_SAMPLES_TO_SETTLE_WINDOW
}

impl Default for SamplesToSettleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            window_samples: DEFAULT_SAMPLES_TO_SETTLE_WINDOW,
            threshold_ppm: None,
        }
    }
}

impl SamplesToSettleConfig {
    /// Clamped analysis window size (`3..=10_000`).
    pub fn effective_window(&self) -> usize {
        self.window_samples
            .clamp(MIN_SAMPLES_TO_SETTLE_WINDOW, MAX_SAMPLES_TO_SETTLE_WINDOW)
    }

    /// Resolves the active ppm limiter threshold:
    /// 1. Explicit positive `threshold_ppm` if configured by the operator.
    /// 2. Reference detector short-term uncertainty (`ref_uncert_ppm`) when available.
    /// 3. [`DEFAULT_FALLBACK_SETTLE_THRESHOLD_PPM`] (`1.0 ppm`).
    pub fn effective_threshold_ppm(&self, ref_uncert_ppm: Option<f64>) -> f64 {
        if let Some(t) = self.threshold_ppm.filter(|v| v.is_finite() && *v > 0.0) {
            return t;
        }
        if let Some(u) = ref_uncert_ppm.filter(|v| v.is_finite() && *v > 0.0) {
            return u;
        }
        DEFAULT_FALLBACK_SETTLE_THRESHOLD_PPM
    }
}

/// Real-time evaluation result returned after each kept sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettlingStatus {
    /// `true` once the trailing window has reached flat stability and minimized linear drift.
    pub settled: bool,
    /// Number of kept samples evaluated so far.
    pub samples_evaluated: usize,
    /// Sample standard deviation ($1\sigma$) of the trailing window in ppm.
    pub window_stdev_ppm: f64,
    /// Total OLS linear drift across the trailing window (`|slope| * (W - 1)`) in ppm.
    pub window_drift_ppm: f64,
    /// Student-$t$ statistic of the OLS slope across the trailing window.
    pub slope_t_stat: f64,
    /// Effective ppm limiter applied to this point.
    pub effective_threshold_ppm: f64,
}

/// Stateful real-time evaluator for the "Samples to settle" algorithm.
#[derive(Debug, Clone)]
pub struct SamplesToSettleEvaluator {
    config: SamplesToSettleConfig,
    ref_denom: Option<f64>,
    threshold_ppm: f64,
    kept_samples: Vec<f64>,
    last_status: SettlingStatus,
}

impl SamplesToSettleEvaluator {
    /// Creates a new real-time evaluator for one test point.
    ///
    /// - `ref_denom`: reference denominator in SI units (`|nominal|`, `|zero_ref_scale|`, or `None`
    ///   to normalize relative to the trailing window's own mean magnitude).
    /// - `ref_uncert_ppm`: short-term uncertainty of the active reference detector in ppm.
    pub fn new(
        config: SamplesToSettleConfig,
        ref_denom: Option<f64>,
        ref_uncert_ppm: Option<f64>,
    ) -> Self {
        let threshold_ppm = config.effective_threshold_ppm(ref_uncert_ppm);
        Self {
            config,
            ref_denom: ref_denom
                .filter(|v| v.is_finite() && v.abs() > 1e-15)
                .map(f64::abs),
            threshold_ppm,
            kept_samples: Vec::new(),
            last_status: SettlingStatus {
                settled: false,
                samples_evaluated: 0,
                window_stdev_ppm: f64::INFINITY,
                window_drift_ppm: f64::INFINITY,
                slope_t_stat: 0.0,
                effective_threshold_ppm: threshold_ppm,
            },
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn last_status(&self) -> SettlingStatus {
        self.last_status
    }

    /// Pushes one newly captured **kept** reading (after any initial `discard_first_n` discards)
    /// and returns the updated [`SettlingStatus`].
    pub fn push_sample(&mut self, value: f64) -> SettlingStatus {
        if value.is_finite() {
            self.kept_samples.push(value);
        }
        let n = self.kept_samples.len();
        let w = self.config.effective_window();
        if !self.config.enabled || n < w {
            self.last_status = SettlingStatus {
                settled: false,
                samples_evaluated: n,
                window_stdev_ppm: f64::INFINITY,
                window_drift_ppm: f64::INFINITY,
                slope_t_stat: 0.0,
                effective_threshold_ppm: self.threshold_ppm,
            };
            return self.last_status;
        }

        let slice = &self.kept_samples[n - w..];
        let wf = w as f64;
        let mean_raw = slice.iter().sum::<f64>() / wf;
        let denom = self.ref_denom.unwrap_or_else(|| mean_raw.abs().max(1e-12));

        // Convert trailing window to ppm deviations around the window mean (numerically stable).
        let mut y_ppm = Vec::with_capacity(w);
        for &v in slice {
            y_ppm.push(((v - mean_raw) / denom) * 1e6);
        }

        // Sample standard deviation of the trailing window (ppm).
        let ss_tot: f64 = y_ppm.iter().map(|y| y * y).sum();
        let window_stdev_ppm = if w >= 2 {
            (ss_tot / (wf - 1.0)).sqrt()
        } else {
            0.0
        };

        // OLS linear slope over k = 0..(w-1), x_mean = (w - 1) / 2, y_mean = 0.
        let x_mean = 0.5 * (wf - 1.0);
        let sxx: f64 = (0..w).map(|k| (k as f64 - x_mean).powi(2)).sum();
        let sxy: f64 = (0..w).map(|k| (k as f64 - x_mean) * y_ppm[k]).sum();
        let slope_ppm_per_sample = if sxx > 0.0 { sxy / sxx } else { 0.0 };
        let window_drift_ppm = slope_ppm_per_sample.abs() * (wf - 1.0);

        // Residual standard error & slope t-statistic (df = w - 2).
        let slope_t_stat = if w >= 3 && sxx > 0.0 {
            let ss_res: f64 = (0..w)
                .map(|k| {
                    let fit = slope_ppm_per_sample * (k as f64 - x_mean);
                    (y_ppm[k] - fit).powi(2)
                })
                .sum();
            let s_res = (ss_res / (wf - 2.0)).sqrt();
            let se_slope = s_res / sxx.sqrt();
            if se_slope > 1e-15 {
                slope_ppm_per_sample.abs() / se_slope
            } else if slope_ppm_per_sample.abs() > 1e-12 {
                f64::INFINITY
            } else {
                0.0
            }
        } else {
            0.0
        };

        let limit = self.threshold_ppm;
        // Flat response area + minimized linear drift:
        // 1. Trailing window spread (1σ) is within the limiter threshold.
        // 2. Total linear drift across the window is within the limiter threshold.
        // 3. No statistically significant monotonic trend (t < 2.0) unless the total drift
        //    is already well below the limiter (<= 25% of threshold, e.g. quantization floor).
        let flat_ok = window_stdev_ppm <= limit;
        let drift_mag_ok = window_drift_ppm <= limit;
        let drift_trend_ok = slope_t_stat < 2.0 || window_drift_ppm <= 0.25 * limit;
        let settled = flat_ok && drift_mag_ok && drift_trend_ok;

        self.last_status = SettlingStatus {
            settled,
            samples_evaluated: n,
            window_stdev_ppm,
            window_drift_ppm,
            slope_t_stat,
            effective_threshold_ppm: limit,
        };
        self.last_status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_never_triggers_early_stop() {
        let cfg = SamplesToSettleConfig {
            enabled: false,
            window_samples: 5,
            threshold_ppm: Some(10.0),
        };
        let mut ev = SamplesToSettleEvaluator::new(cfg, Some(10.0), Some(1.0));
        for _ in 0..20 {
            assert!(!ev.push_sample(10.0).settled);
        }
    }

    #[test]
    fn flat_signal_settles_at_exact_window_length() {
        let cfg = SamplesToSettleConfig {
            enabled: true,
            window_samples: 6,
            threshold_ppm: None, // auto -> ref_uncert_ppm = 1.5 ppm
        };
        let mut ev = SamplesToSettleEvaluator::new(cfg, Some(10.0), Some(1.5));
        // Small alternating noise (~0.1 ppm)
        for i in 0..5 {
            let v = 10.0 + if i % 2 == 0 { 1e-6 } else { -1e-6 };
            assert!(!ev.push_sample(v).settled);
        }
        let st = ev.push_sample(10.0);
        assert!(
            st.settled,
            "Expected flat signal to settle at sample 6: {st:?}"
        );
        assert!((st.effective_threshold_ppm - 1.5).abs() < 1e-12);
    }

    #[test]
    fn linear_drift_ramp_is_rejected_until_flat_plateau() {
        let cfg = SamplesToSettleConfig {
            enabled: true,
            window_samples: 6,
            threshold_ppm: Some(1.0),
        };
        let mut ev = SamplesToSettleEvaluator::new(cfg, Some(10.0), Some(1.0));
        // Strong linear ramp: +1 ppm per sample -> 5 ppm drift across 6-sample window
        for i in 0..15 {
            let v = 10.0 * (1.0 + (i as f64) * 1e-6);
            assert!(
                !ev.push_sample(v).settled,
                "Ramp sample {i} must not settle"
            );
        }
        // Now enter flat plateau at 10.00015 V
        let mut settled_at = None;
        for j in 0..10 {
            let v = 10.00015 + if j % 2 == 0 { 0.5e-6 } else { -0.5e-6 };
            if ev.push_sample(v).settled {
                settled_at = Some(j);
                break;
            }
        }
        assert!(
            settled_at.is_some(),
            "Expected plateau after ramp to settle within window"
        );
    }

    #[test]
    fn exponential_settling_transient_stops_once_asymptote_reached() {
        let cfg = SamplesToSettleConfig {
            enabled: true,
            window_samples: 8,
            threshold_ppm: Some(0.5),
        };
        let mut ev = SamplesToSettleEvaluator::new(cfg, Some(10.0), Some(0.5));
        let mut settled_idx = None;
        for k in 0..60 {
            // 50 ppm initial step decaying with tau = 4 samples
            let transient_ppm = 50.0 * (-(k as f64) / 4.0).exp();
            let v = 10.0 * (1.0 + transient_ppm * 1e-6);
            let st = ev.push_sample(v);
            if st.settled {
                settled_idx = Some(k);
                break;
            }
        }
        let idx = settled_idx.expect("exponential transient should eventually settle");
        assert!(
            (18..45).contains(&idx),
            "Expected settling after transient decay (got idx={idx})"
        );
    }
}
