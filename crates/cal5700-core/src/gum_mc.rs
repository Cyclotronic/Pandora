use crate::protocol::RangePointResult;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GumMcDistribution {
    pub mean_value: f64,
    pub nominal_value: f64,
    pub uut_spec_limits: (f64, f64),
    pub combined_std_uncert: f64,
    pub effective_dof: f64,
    pub bin_centers: Vec<f64>,
    pub bin_width: f64,
    pub mc_density: Vec<f64>,
    pub gum_curve_points: Vec<[f64; 2]>,
    pub interval_68: (f64, f64),
    pub interval_95: (f64, f64),
    pub interval_99: (f64, f64),
    pub unit_label: String,
    pub x_axis_exponent: i32,
}

// Xoshiro256** PRNG
struct Xoshiro256StarStar {
    s: [u64; 4],
}

impl Xoshiro256StarStar {
    fn new(seed: u64) -> Self {
        let mut splitmix = seed;
        let mut next = || {
            splitmix = splitmix.wrapping_add(0x9e3779b97f4a7c15);
            let mut z = splitmix;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            z ^ (z >> 31)
        };
        Self {
            s: [next(), next(), next(), next()],
        }
    }

    fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    fn next_gaussian(&mut self) -> f64 {
        let u1 = self.next_f64().max(1e-15);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }

    fn next_chi_squared(&mut self, df: f64) -> f64 {
        if df > 40.0 {
            let z = self.next_gaussian();
            return (df * (1.0 - 2.0 / (9.0 * df) + z * (2.0 / (9.0 * df)).sqrt()).powi(3))
                .max(1e-9);
        }
        let mut sum = 0.0;
        for _ in 0..(df as usize) {
            let g = self.next_gaussian();
            sum += g * g;
        }
        sum
    }

    fn next_student_t(&mut self, df: f64) -> f64 {
        if df <= 0.0 {
            return self.next_gaussian();
        }
        let z = self.next_gaussian();
        let v = self.next_chi_squared(df);
        z / (v / df).sqrt()
    }
}

fn raw_sample_std_si(readings: &[f64]) -> f64 {
    let n = readings.len();
    if n < 2 {
        return 0.0;
    }
    let nf = n as f64;
    let mean = readings.iter().sum::<f64>() / nf;
    let var = readings.iter().map(|&x| (x - mean).powi(2)).sum::<f64>() / (nf - 1.0);
    var.max(0.0).sqrt()
}

pub fn compute_point_gum_mc(
    point: &RangePointResult,
    use_post: bool,
    in_ppm: bool,
    trials: usize,
) -> GumMcDistribution {
    let trials = trials.clamp(4_000, 100_000);
    let mut prng = Xoshiro256StarStar::new(42);

    let stats = if use_post {
        point.post_stats.as_ref().unwrap_or(&point.pre_stats)
    } else {
        &point.pre_stats
    };

    let raw_nom = point.nominal_setpoint.unwrap_or(point.nominal);
    let raw_spec_abs = (point.spec_ppm.abs() / 1e6) * raw_nom.abs();
    let n = stats.total_kept_count.max(stats.readings.len()) as f64;
    let raw_std_si = raw_sample_std_si(&stats.readings);

    let (mean, nominal, uut_abs, type_a, type_b, unit_label, x_axis_exponent) = if in_ppm
        && raw_nom.abs() > 1e-15
    {
        let type_a_ppm = if n > 1.0 {
            stats.stdev_ppm / n.sqrt()
        } else {
            0.0
        };
        let type_b_ppm = point.ref_uncert_ppm.unwrap_or(point.spec_ppm).abs() / 2.0;
        (
            stats.mean_ppm,
            0.0,
            point.spec_ppm.abs(),
            type_a_ppm,
            type_b_ppm,
            "ppm".to_string(),
            0,
        )
    } else {
        let abs_ref = raw_nom.abs().max(stats.mean.abs()).max(raw_std_si);
        let (scale, prefix, exp) = if abs_ref >= 1e6 {
            (1e-6, "M", 6)
        } else if abs_ref >= 1e3 {
            (1e-3, "k", 3)
        } else if abs_ref >= 1.0 {
            (1.0, "", 0)
        } else if abs_ref >= 1e-3 {
            (1e3, "m", -3)
        } else if abs_ref >= 1e-6 {
            (1e6, "µ", -6)
        } else if abs_ref > 0.0 {
            (1e9, "n", -9)
        } else {
            (1.0, "", 0)
        };

        let m = stats.mean * scale;
        let type_a_scaled = if n > 1.0 {
            if raw_nom.abs() > 1e-15 && stats.stdev_ppm > 0.0 {
                (stats.stdev_ppm / 1e6) * (raw_nom.abs() * scale) / n.sqrt()
            } else {
                (raw_std_si * scale) / n.sqrt()
            }
        } else {
            0.0
        };
        let base_si = raw_nom.abs().max(stats.mean.abs());
        let type_b_scaled =
            (point.ref_uncert_ppm.unwrap_or(point.spec_ppm).abs() / 1e6 * (base_si * scale)) / 2.0;

        (
            m,
            raw_nom * scale,
            raw_spec_abs * scale,
            type_a_scaled,
            type_b_scaled,
            format!(
                "{}{}",
                prefix,
                cal5700_instruments::units::display_unit_symbol(&point.unit)
            ),
            exp,
        )
    };

    let df_a = (n - 1.0).max(1.0);
    let u_c = type_a.hypot(type_b).max(1e-12);
    let eff_df = if u_c > 1e-15 && type_a > 1e-15 {
        (u_c.powi(4) / (type_a.powi(4) / df_a)).clamp(1.0, 10_000.0)
    } else {
        100.0
    };

    let mut samples = Vec::with_capacity(trials);
    if type_a > 0.0 || type_b > 0.0 {
        for _ in 0..trials {
            let val = mean + prng.next_student_t(df_a) * type_a + prng.next_gaussian() * type_b;
            samples.push(val);
        }
    } else {
        for _ in 0..trials {
            samples.push(mean + prng.next_gaussian() * u_c);
        }
    }
    samples.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let raw_min = samples.first().copied().unwrap_or(mean - u_c * 3.5);
    let raw_max = samples.last().copied().unwrap_or(mean + u_c * 3.5);
    let (min_s, max_s) = if (raw_max - raw_min).abs() < u_c * 1e-3 {
        (mean - 3.5 * u_c, mean + 3.5 * u_c)
    } else {
        (raw_min, raw_max)
    };

    let bins = 80;
    let bin_width = ((max_s - min_s) / bins as f64).max(1e-15);
    let mut bin_centers = Vec::with_capacity(bins);
    let mut mc_density = vec![0.0; bins];

    for i in 0..bins {
        bin_centers.push(min_s + (i as f64 + 0.5) * bin_width);
    }

    for &s in &samples {
        let mut idx = ((s - min_s) / bin_width).floor() as usize;
        if idx >= bins {
            idx = bins - 1;
        }
        mc_density[idx] += 1.0;
    }

    for d in &mut mc_density {
        *d /= trials as f64 * bin_width;
    }

    let interval_68 = (
        samples[(trials as f64 * 0.16) as usize],
        samples[(trials as f64 * 0.84) as usize],
    );
    let interval_95 = (
        samples[(trials as f64 * 0.025) as usize],
        samples[(trials as f64 * 0.975) as usize],
    );
    let interval_99 = (
        samples[(trials as f64 * 0.005) as usize],
        samples[(trials as f64 * 0.995) as usize],
    );

    // Evaluate Student-t PDF (nu = eff_df) normalized via 401-point quadrature over [-12 u_c, +12 u_c]
    let unnorm_t = |z: f64| -> f64 {
        if eff_df >= 200.0 {
            (-0.5 * z * z).exp()
        } else {
            (1.0 + (z * z) / eff_df).powf(-0.5 * (eff_df + 1.0))
        }
    };
    let q_n = 400usize;
    let z_max = 12.0_f64;
    let dz = (2.0 * z_max) / (q_n as f64);
    let mut area_z = 0.5 * (unnorm_t(-z_max) + unnorm_t(z_max));
    for qi in 1..q_n {
        let zq = -z_max + (qi as f64) * dz;
        area_z += unnorm_t(zq);
    }
    let norm = 1.0 / ((area_z * dz * u_c).max(1e-30));

    let mut gum_curve_points = Vec::with_capacity(100);
    for i in 0..100 {
        let x = min_s + (i as f64 / 99.0) * (max_s - min_s);
        let z = (x - mean) / u_c;
        let y = norm * unnorm_t(z);
        gum_curve_points.push([x, y]);
    }

    GumMcDistribution {
        mean_value: mean,
        nominal_value: nominal,
        uut_spec_limits: (nominal - uut_abs, nominal + uut_abs),
        combined_std_uncert: u_c,
        effective_dof: eff_df,
        bin_centers,
        bin_width,
        mc_density,
        gum_curve_points,
        interval_68,
        interval_95,
        interval_99,
        unit_label,
        x_axis_exponent,
    }
}

pub fn export_suncal_yaml(point: &RangePointResult, path: &Path) -> std::io::Result<PathBuf> {
    let p = cal5700_transport::resolve_app_path(path);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let stats = point.post_stats.as_ref().unwrap_or(&point.pre_stats);
    let n = stats.total_kept_count.max(stats.readings.len()) as f64;
    let mean = stats.mean;
    let nom = point.nominal_setpoint.unwrap_or(point.nominal);
    let raw_std_si = raw_sample_std_si(&stats.readings);
    let type_a = if n > 1.0 {
        if nom.abs() > 1e-15 && stats.stdev_ppm > 0.0 {
            (stats.stdev_ppm / 1e6) * nom.abs() / n.sqrt()
        } else {
            raw_std_si / n.sqrt()
        }
    } else {
        0.0
    };
    // Expanded k=2 Type B reference standard uncertainty (Suncal divides by k=2 via `k: 2` below)
    let base_si = nom.abs().max(mean.abs());
    let type_b_expanded_k2 = point.ref_uncert_ppm.unwrap_or(point.spec_ppm).abs() / 1e6 * base_si;

    let df_a = (n - 1.0).max(1.0);
    let uut_abs = (point.spec_ppm.abs() / 1e6) * nom.abs();

    let desc = point
        .clean_test_point(false)
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let sym = cal5700_instruments::units::display_unit_symbol(&point.unit);

    let yaml = format!(
        "mode: uncertainty
description: \"{}\"
functions:
  f: x_std - x_uut
inputs:
  x_std:
    value: {}
    components:
      type_a:
        std: {}
        df: {}
      type_b:
        unc: {}
        dist: normal
        k: 2
  x_uut:
    value: {}
    components:
      spec:
        unc: {}
        dist: normal
        k: 2
unit: \"{}\"
",
        desc, mean, type_a, df_a, type_b_expanded_k2, nom, uut_abs, sym
    );
    std::fs::write(&p, yaml)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CalibrationPhase, SampleBurstStats, SpecGrade};
    use chrono::Utc;

    #[test]
    fn jcgm_100_101_monte_carlo_intervals_and_suncal_yaml_export_hold() {
        let readings = vec![
            10_000.012, 10_000.015, 10_000.010, 10_000.014, 10_000.013, 10_000.011,
        ];
        let pre_stats = SampleBurstStats::compute_with_discard(10_000.0, readings, 0, Some(2.4));
        let pt = RangePointResult {
            index: 0,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "OHM".to_string(),
            range_token: "OHM10K".to_string(),
            point_label: "10 kΩ".to_string(),
            nominal_setpoint: Some(10_000.0),
            nominal: 10_000.0,
            unit: "OHM".to_string(),
            freq_hz: 0.0,
            spec_ppm: 8.5,
            ref_uncert_ppm: Some(2.4),
            tur: Some(3.5),
            pre_stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 15.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "Manual".to_string(),
            skipped_reason: None,
            env_temp_c: Some(23.1),
            env_rh_pct: Some(44.0),
            env_pressure_hpa: Some(1013.2),
        };

        let dist_ppm = compute_point_gum_mc(&pt, false, true, 50_000);
        assert!(dist_ppm.combined_std_uncert > 0.0);
        assert_eq!(dist_ppm.bin_centers.len(), dist_ppm.mc_density.len());
        assert!(!dist_ppm.gum_curve_points.is_empty());
        assert!(dist_ppm.interval_99.0 < dist_ppm.interval_95.0);
        assert!(dist_ppm.interval_95.0 < dist_ppm.interval_68.0);
        assert!(dist_ppm.interval_68.1 < dist_ppm.interval_95.1);
        assert!(dist_ppm.interval_95.1 < dist_ppm.interval_99.1);
        assert!((dist_ppm.uut_spec_limits.1 - 8.5).abs() < 1e-6);

        let dist_si = compute_point_gum_mc(&pt, false, false, 20_000);
        assert!(dist_si.unit_label.contains('Ω'));
        assert!(dist_si.interval_95.0 < dist_si.mean_value);
        assert!(dist_si.interval_95.1 > dist_si.mean_value);

        let out_yaml = std::env::temp_dir().join("cal5700_suncal_export_test.yaml");
        let written = export_suncal_yaml(&pt, &out_yaml).unwrap();
        let text = std::fs::read_to_string(&written).unwrap();
        assert!(text.contains("mode: uncertainty"));
        assert!(text.contains("f: x_std - x_uut"));
        assert!(text.contains("unit: \"Ω\""));
        // Verify k=2 expanded Type B uncertainty (2.4 ppm of 10,000 Ohm = 0.024 Ohm) is NOT double-divided by 2!
        assert!(
            text.contains("unc: 0.024"),
            "Expected k=2 unc 0.024 in YAML, got:\n{text}"
        );
        let _ = std::fs::remove_file(&written);

        // Verify 0 V / 0 Ohm nominal points preserve raw SI Type A spread without collapsing to zero
        let zero_rdgs = vec![1.2e-7, -0.8e-7, 0.5e-7, 1.0e-7, -0.4e-7, 0.9e-7];
        let mut zero_pt = pt.clone();
        zero_pt.function = "DCV".to_string();
        zero_pt.range_token = "DC11V".to_string();
        zero_pt.point_label = "0 V".to_string();
        zero_pt.nominal_setpoint = Some(0.0);
        zero_pt.nominal = 0.0;
        zero_pt.unit = "V".to_string();
        zero_pt.pre_stats = SampleBurstStats::compute_with_discard(0.0, zero_rdgs, 0, Some(2.0));
        let zero_dist = compute_point_gum_mc(&zero_pt, false, false, 20_000);
        assert!(zero_dist.combined_std_uncert > 0.0);
        assert!(zero_dist.bin_width > 0.0);
        assert!(
            zero_dist.gum_curve_points.last().unwrap()[0]
                > zero_dist.gum_curve_points.first().unwrap()[0]
        );
    }
}
