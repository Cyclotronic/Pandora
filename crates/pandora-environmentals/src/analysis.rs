//! Environmental drift correlation (T / RH / Barometric Pressure OLS sensitivity)
//! and optional environmental tolerance flagging helpers shared across Pandora apps.

use crate::EnvInclusionPolicy;
use serde::{Deserialize, Serialize};

/// Single paired observation of a measurement deviation (`value_ppm`) and concurrent
/// environmental conditions (each channel optional; `None` = `UNKNOWN`, excluded from fits).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EnvCorrelationPoint {
    pub value_ppm: f64,
    pub temp_c: Option<f64>,
    pub rh_pct: Option<f64>,
    pub pressure_hpa: Option<f64>,
}

/// Summary statistics and OLS linear sensitivity for one environmental channel.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ChannelCorrelation {
    pub sample_count: usize,
    pub mean: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub half_span: Option<f64>,
    /// Linear sensitivity (`ppm / unit`) when `sample_count >= 3` and x has non-zero variance.
    pub slope_ppm_per_unit: Option<f64>,
    /// Coefficient of determination (`R^2`, `0.0..=1.0`).
    pub r2: Option<f64>,
    /// Number of samples outside the configured tolerance envelope (when tolerance flagging is enabled).
    pub out_of_tolerance_count: usize,
}

/// Combined environmental correlation report across Temperature, Humidity, and Pressure.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EnvCorrelationReport {
    pub temperature: ChannelCorrelation,
    pub humidity: ChannelCorrelation,
    pub pressure: ChannelCorrelation,
    pub summary_line: String,
}

impl EnvCorrelationReport {
    pub fn has_any_data(&self) -> bool {
        self.temperature.sample_count > 0
            || self.humidity.sample_count > 0
            || self.pressure.sample_count > 0
    }

    pub fn total_out_of_tolerance(&self) -> usize {
        self.temperature.out_of_tolerance_count
            + self.humidity.out_of_tolerance_count
            + self.pressure.out_of_tolerance_count
    }
}

/// Computes per-channel summary statistics, OLS sensitivity (`ppm/°C`, `ppm/%RH`, `ppm/hPa`),
/// and optional tolerance violations over a sequence of `EnvCorrelationPoint` observations.
pub fn compute_env_correlation(
    points: &[EnvCorrelationPoint],
    policy: &EnvInclusionPolicy,
) -> EnvCorrelationReport {
    let t_pairs: Vec<(f64, f64)> = points
        .iter()
        .filter_map(|p| {
            let t = p.temp_c?;
            if t.is_finite() && p.value_ppm.is_finite() {
                Some((t, p.value_ppm))
            } else {
                None
            }
        })
        .collect();
    let rh_pairs: Vec<(f64, f64)> = points
        .iter()
        .filter_map(|p| {
            let rh = p.rh_pct?;
            if rh.is_finite() && p.value_ppm.is_finite() {
                Some((rh, p.value_ppm))
            } else {
                None
            }
        })
        .collect();
    let p_pairs: Vec<(f64, f64)> = points
        .iter()
        .filter_map(|p| {
            let pr = p.pressure_hpa?;
            if pr.is_finite() && p.value_ppm.is_finite() {
                Some((pr, p.value_ppm))
            } else {
                None
            }
        })
        .collect();

    let t_bounds = if policy.flag_env_tolerances {
        Some((
            policy.temp_nominal_c - policy.temp_tol_c.abs(),
            policy.temp_nominal_c + policy.temp_tol_c.abs(),
        ))
    } else {
        None
    };
    let rh_bounds = if policy.flag_env_tolerances {
        Some((policy.rh_min_pct, policy.rh_max_pct))
    } else {
        None
    };
    let p_bounds = if policy.flag_env_tolerances {
        Some((policy.pressure_min_hpa, policy.pressure_max_hpa))
    } else {
        None
    };

    let temperature = analyze_channel(&t_pairs, t_bounds);
    let humidity = analyze_channel(&rh_pairs, rh_bounds);
    let pressure = analyze_channel(&p_pairs, p_bounds);

    let mut summary_parts = Vec::new();
    if let (Some(slope), Some(r2)) = (temperature.slope_ppm_per_unit, temperature.r2) {
        summary_parts.push(format!("T: {slope:+.3} ppm/°C (R²={r2:.2})"));
    }
    if let (Some(slope), Some(r2)) = (humidity.slope_ppm_per_unit, humidity.r2) {
        summary_parts.push(format!("RH: {slope:+.3} ppm/%RH (R²={r2:.2})"));
    }
    if let (Some(slope), Some(r2)) = (pressure.slope_ppm_per_unit, pressure.r2) {
        summary_parts.push(format!("P: {slope:+.4} ppm/hPa (R²={r2:.2})"));
    }
    let summary_line = if summary_parts.is_empty() {
        "Insufficient environmental variation for OLS correlation".to_string()
    } else {
        summary_parts.join(" | ")
    };

    EnvCorrelationReport {
        temperature,
        humidity,
        pressure,
        summary_line,
    }
}

fn analyze_channel(pairs: &[(f64, f64)], bounds: Option<(f64, f64)>) -> ChannelCorrelation {
    let n = pairs.len();
    if n == 0 {
        return ChannelCorrelation::default();
    }
    let mut sum_x = 0.0;
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut oot = 0usize;
    for &(x, _) in pairs {
        sum_x += x;
        if x < min_x {
            min_x = x;
        }
        if x > max_x {
            max_x = x;
        }
        if let Some((lo, hi)) = bounds {
            if x < lo || x > hi {
                oot += 1;
            }
        }
    }
    let mean_x = sum_x / (n as f64);
    let half_span = 0.5 * (max_x - min_x);

    let (slope_ppm_per_unit, r2) = if n >= 3 {
        ols_slope_and_r2(pairs)
    } else {
        (None, None)
    };

    ChannelCorrelation {
        sample_count: n,
        mean: Some(mean_x),
        min: Some(min_x),
        max: Some(max_x),
        half_span: Some(half_span),
        slope_ppm_per_unit,
        r2,
        out_of_tolerance_count: oot,
    }
}

fn ols_slope_and_r2(pairs: &[(f64, f64)]) -> (Option<f64>, Option<f64>) {
    let n = pairs.len() as f64;
    if n < 3.0 {
        return (None, None);
    }
    let mean_x = pairs.iter().map(|(x, _)| *x).sum::<f64>() / n;
    let mean_y = pairs.iter().map(|(_, y)| *y).sum::<f64>() / n;

    let mut sxx = 0.0;
    let mut syy = 0.0;
    let mut sxy = 0.0;
    for &(x, y) in pairs {
        let dx = x - mean_x;
        let dy = y - mean_y;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    if sxx <= 1e-15 {
        return (None, None);
    }
    let slope = sxy / sxx;
    let r2 = if syy <= 1e-18 {
        0.0
    } else {
        ((sxy * sxy) / (sxx * syy)).clamp(0.0, 1.0)
    };
    (Some(slope), Some(r2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ols_recovers_tempco_and_counts_tolerance_violations() {
        let pts = vec![
            EnvCorrelationPoint {
                value_ppm: -0.5,
                temp_c: Some(22.0),
                rh_pct: Some(40.0),
                pressure_hpa: Some(1010.0),
            },
            EnvCorrelationPoint {
                value_ppm: 0.0,
                temp_c: Some(23.0),
                rh_pct: Some(45.0),
                pressure_hpa: Some(1012.0),
            },
            EnvCorrelationPoint {
                value_ppm: 0.5,
                temp_c: Some(24.0),
                rh_pct: Some(50.0),
                pressure_hpa: Some(1014.0),
            },
            EnvCorrelationPoint {
                value_ppm: 1.0,
                temp_c: Some(25.0),
                rh_pct: Some(65.0),
                pressure_hpa: Some(1016.0),
            },
        ];
        let policy = EnvInclusionPolicy {
            flag_env_tolerances: true,
            temp_nominal_c: 23.0,
            temp_tol_c: 1.0, // [22, 24] -> 25.0 is out of tolerance
            rh_min_pct: 30.0,
            rh_max_pct: 60.0, // 65.0 is out of tolerance
            ..Default::default()
        };

        let rep = compute_env_correlation(&pts, &policy);
        assert!((rep.temperature.slope_ppm_per_unit.unwrap() - 0.5).abs() < 1e-9);
        assert!((rep.temperature.r2.unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(rep.temperature.out_of_tolerance_count, 1);
        assert_eq!(rep.humidity.out_of_tolerance_count, 1);
        assert_eq!(rep.total_out_of_tolerance(), 2);
    }
}
