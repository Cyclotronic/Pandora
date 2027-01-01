use pandora_core::protocol::{LinearityPointRecord, LiveSampleEvent, RangePointResult};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Output files produced by invoking the standalone installed Sandia PSL `suncalf` CLI on the host.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SuncalHostArtifacts {
    pub yaml_path: PathBuf,
    /// Primary generated report path (`.pdf` when Pandoc + LaTeX are installed, or `.html` portable fallback).
    pub pdf_path: PathBuf,
    pub html_path: Option<PathBuf>,
    pub backend_used: String,
    #[serde(default)]
    pub format_generated: String,
    #[serde(default)]
    pub suncal_version: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GumMcDistribution {
    pub mean_value: f64,
    pub nominal_value: f64,
    pub uut_spec_limits: (f64, f64),
    pub combined_std_uncert: f64,
    pub combined_std_uncert_si_text: String,
    pub combined_std_uncert_ppm: Option<f64>,
    pub effective_dof: f64,
    pub sample_count: usize,
    pub sufficient_samples: bool,
    pub bin_centers: Vec<f64>,
    pub bin_width: f64,
    pub mc_density: Vec<f64>,
    pub gum_curve_points: Vec<[f64; 2]>,
    pub interval_68: (f64, f64),
    pub interval_95: (f64, f64),
    pub interval_99: (f64, f64),
    pub unit_label: String,
    pub x_axis_exponent: i32,
    /// True when no reference standard uncertainty (`ref_uncert_ppm`) was supplied, so the
    /// distribution reflects Type A repeatability only (never substituting UUT specification).
    #[serde(default)]
    pub ref_uncert_missing: bool,
}

pub const MIN_GUM_HISTOGRAM_SAMPLES: usize = 8;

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

fn format_si_uncertainty_value(val_si: f64, raw_unit: &str) -> String {
    let sym = pandora_instruments::units::display_unit_symbol(raw_unit);
    let a = val_si.abs();
    let (scale, prefix) = if a >= 1e6 {
        (1e-6, "M")
    } else if a >= 1e3 {
        (1e-3, "k")
    } else if a >= 1.0 {
        (1.0, "")
    } else if a >= 1e-3 {
        (1e3, "m")
    } else if a >= 1e-6 {
        (1e6, "µ")
    } else if a >= 1e-9 {
        (1e9, "n")
    } else if a > 0.0 {
        (1e12, "p")
    } else {
        (1.0, "")
    };
    let scaled = val_si.abs() * scale;
    if scaled >= 100.0 {
        format!("{scaled:.2} {prefix}{sym}")
    } else if scaled >= 10.0 {
        format!("{scaled:.3} {prefix}{sym}")
    } else {
        format!("{scaled:.4} {prefix}{sym}")
    }
}

/// Two-sided coverage factor $t_{p}(\nu)$ for confidence $p \in (0, 1)$ and effective DOF $\nu$.
fn student_t_two_sided_k(confidence: f64, eff_df: f64) -> f64 {
    pandora_core::student_t_quantile_two_sided(confidence, eff_df)
}

/// Computes a live streaming `GumMcDistribution` from incoming `LiveSampleEvent` samples
/// while a point burst is actively collecting.
pub fn compute_live_samples_gum_mc(
    samples: &[LiveSampleEvent],
    in_ppm: bool,
    unit_hint: &str,
    zero_ref_scale: Option<f64>,
    ref_uncert_ppm: Option<f64>,
) -> Option<GumMcDistribution> {
    if samples.is_empty() {
        return None;
    }
    let has_post = samples
        .iter()
        .any(|s| s.stage == pandora_core::protocol::SampleStage::Post);
    let has_pre = samples
        .iter()
        .any(|s| s.stage == pandora_core::protocol::SampleStage::Pre);
    let active_samples: Vec<&LiveSampleEvent> = if has_post {
        samples
            .iter()
            .filter(|s| s.stage == pandora_core::protocol::SampleStage::Post)
            .collect()
    } else if has_pre {
        samples
            .iter()
            .filter(|s| s.stage == pandora_core::protocol::SampleStage::Pre)
            .collect()
    } else {
        samples.iter().collect()
    };
    let last = *active_samples.last()?;
    let raw_readings: Vec<f64> = active_samples.iter().map(|s| s.raw_reading).collect();
    if raw_readings.is_empty() {
        return None;
    }

    let unit = if !unit_hint.trim().is_empty() {
        unit_hint.trim().to_string()
    } else {
        match last.function.trim().to_ascii_uppercase().as_str() {
            "OHM" | "OHMF" | "RES4W" | "RES2W" | "OHM2W" => "OHM".to_string(),
            "DCI" | "ACI" => "A".to_string(),
            _ => "V".to_string(),
        }
    };

    let pre_stats = pandora_core::SampleBurstStats::compute_with_discard_and_scale(
        last.nominal,
        zero_ref_scale,
        raw_readings,
        0,
        ref_uncert_ppm,
    );
    let pct_pre = if last.spec_ppm.abs() > 1e-12 {
        (pre_stats.mean_ppm / last.spec_ppm.abs()) * 100.0
    } else {
        0.0
    };
    let tmp_pt = RangePointResult {
        index: 0,
        completed_at: chrono::Utc::now(),
        phase: pandora_core::CalibrationPhase::PerformanceVerification,
        function: last.function.clone(),
        range_token: String::new(),
        point_label: last.point_label.clone(),
        nominal_setpoint: Some(last.nominal),
        nominal: last.nominal,
        unit,
        freq_hz: last.measured_freq_hz.unwrap_or(0.0),
        spec_ppm: last.spec_ppm,
        ref_uncert_ppm,
        tur: last.tur,
        pre_stats,
        post_stats: None,
        applied_adjustment: None,
        pre_grade: pandora_core::SpecGrade::from_pct_of_spec(pct_pre),
        post_grade: None,
        pct_of_spec_pre: pct_pre,
        pct_of_spec_post: None,
        notes: String::new(),
        spec_source: String::new(),
        skipped_reason: None,
        env_temp_c: last.env_temp_c,
        env_rh_pct: last.env_rh_pct,
        env_pressure_hpa: last.env_pressure_hpa,
        env_temp_std_c: None,
        env_rh_std_pct: None,
        env_pressure_std_hpa: None,
        env_sample_count: 0,
        env_temp_samples_c: Vec::new(),
        env_rh_samples_pct: Vec::new(),
        env_pressure_samples_hpa: Vec::new(),
        measured_freq_hz: last.measured_freq_hz,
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
    };

    Some(compute_point_gum_mc(&tmp_pt, false, in_ppm, 0))
}

pub fn compute_point_gum_mc(
    point: &RangePointResult,
    use_post: bool,
    in_ppm: bool,
    _unused_trials: usize,
) -> GumMcDistribution {
    let stats = if use_post {
        point.post_stats.as_ref().unwrap_or(&point.pre_stats)
    } else {
        &point.pre_stats
    };

    let sample_count = stats.readings.len();
    let sufficient_samples = sample_count >= MIN_GUM_HISTOGRAM_SAMPLES;
    let is_resistance = matches!(
        point.function.trim().to_ascii_uppercase().as_str(),
        "OHM" | "OHM2W" | "OHMF" | "RES2W" | "RES4W"
    );
    // For synthesized resistance points on Fluke 57xx / Datron 4708/4808, use the actual
    // calibrator OUT? readback (`point.nominal`) rather than the rounded nominal setpoint
    // so captured points display the exact resistance value in SI mode (matching live charts).
    let raw_nom = if is_resistance && point.nominal.is_finite() && point.nominal > 0.0 {
        point.nominal
    } else {
        point.nominal_setpoint.unwrap_or(point.nominal)
    };
    let ref_scale_si = if raw_nom.abs() > 1e-15 {
        raw_nom.abs()
    } else {
        stats
            .zero_ref_scale
            .unwrap_or(0.0)
            .abs()
            .max(stats.mean.abs())
    };
    let raw_spec_abs = (point.spec_ppm.abs() / 1e6) * ref_scale_si;
    let n_clean_usize = if stats.effective_kept_count() > 0 {
        stats.effective_clean_count()
    } else {
        sample_count
    };
    let n = n_clean_usize as f64;
    let clean_readings_si: Vec<f64> = if !stats.outlier_indices.is_empty()
        && stats.outlier_indices.len() < stats.readings.len()
    {
        stats
            .readings
            .iter()
            .enumerate()
            .filter(|(i, _)| !stats.outlier_indices.contains(i))
            .map(|(_, &v)| v)
            .collect()
    } else {
        stats.readings.clone()
    };
    let raw_std_si = raw_sample_std_si(&clean_readings_si);
    let clean_mean_si = if stats.outlier_free_mean.is_finite()
        && (!stats.outlier_indices.is_empty() || stats.mean == 0.0)
    {
        stats.outlier_free_mean
    } else {
        stats.mean
    };
    let clean_stdev_ppm = if stats.outlier_free_stdev_ppm.is_finite()
        && (stats.outlier_free_stdev_ppm > 0.0 || !stats.outlier_indices.is_empty())
    {
        stats.outlier_free_stdev_ppm
    } else {
        stats.stdev_ppm
    };

    let type_a_raw_si = if n > 1.0 {
        if raw_nom.abs() > 1e-15 && clean_stdev_ppm > 0.0 {
            (clean_stdev_ppm / 1e6) * raw_nom.abs() / n.sqrt()
        } else {
            raw_std_si / n.sqrt()
        }
    } else {
        0.0
    };
    let ref_uncert_opt = point.ref_uncert_ppm.filter(|v| v.is_finite() && *v >= 0.0);
    let ref_uncert_missing = ref_uncert_opt.is_none();
    let type_b_raw_si = ref_uncert_opt
        .map(|u_ref| (u_ref / 1e6 * ref_scale_si) / 2.0)
        .unwrap_or(0.0);
    let u_c_raw_si = type_a_raw_si.hypot(type_b_raw_si);
    let combined_std_uncert_si_text = format_si_uncertainty_value(u_c_raw_si, &point.unit);
    let combined_std_uncert_ppm =
        (ref_scale_si > 1e-15).then_some((u_c_raw_si / ref_scale_si) * 1e6);

    let use_ppm_axis = in_ppm && !point.is_zero_point();

    let (mean, nominal, uut_abs, type_a, type_b, unit_label, x_axis_exponent, real_samples) =
        if use_ppm_axis {
            let type_a_ppm = if n > 1.0 {
                clean_stdev_ppm / n.sqrt()
            } else {
                0.0
            };
            let type_b_ppm = ref_uncert_opt.map(|u_ref| u_ref / 2.0).unwrap_or(0.0);
            (
                stats.effective_mean_ppm(),
                0.0,
                point.spec_ppm.abs(),
                type_a_ppm,
                type_b_ppm,
                "ppm".to_string(),
                0,
                stats.errors_ppm.clone(),
            )
        } else {
            let abs_ref = if point.is_zero_point() {
                raw_spec_abs
                    .max(clean_mean_si.abs())
                    .max(raw_std_si)
                    .max(u_c_raw_si * 3.0)
            } else {
                ref_scale_si.max(clean_mean_si.abs()).max(raw_std_si)
            };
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

            let m = clean_mean_si * scale;
            let type_a_scaled = type_a_raw_si * scale;
            let type_b_scaled = type_b_raw_si * scale;
            let scaled_readings: Vec<f64> = stats.readings.iter().map(|&v| v * scale).collect();

            (
                m,
                raw_nom * scale,
                raw_spec_abs * scale,
                type_a_scaled,
                type_b_scaled,
                format!(
                    "{}{}",
                    prefix,
                    pandora_instruments::units::display_unit_symbol(&point.unit)
                ),
                exp,
                scaled_readings,
            )
        };

    let df_a = (n - 1.0).max(1.0);
    let u_c = type_a.hypot(type_b).max(1e-12);
    let eff_df = if u_c > 1e-15 && type_a > 1e-15 && n > 1.0 {
        (u_c.powi(4) / (type_a.powi(4) / df_a)).clamp(1.0, 1.0e9)
    } else {
        1.0e9
    };

    let k68 = student_t_two_sided_k(0.682_689_49, eff_df);
    let k95 = pandora_core::student_t_crit_95(eff_df).max(2.0);
    let k99 = pandora_core::student_t_crit_99(eff_df);
    let interval_68 = (mean - k68 * u_c, mean + k68 * u_c);
    let interval_95 = (mean - k95 * u_c, mean + k95 * u_c);
    let interval_99 = (mean - k99 * u_c, mean + k99 * u_c);

    // Bin ONLY real captured samples (never synthetic PRNG samples).
    let (bin_centers, bin_width, mc_density, data_lo, data_hi) = if real_samples.is_empty() {
        (Vec::new(), u_c, Vec::new(), mean - u_c, mean + u_c)
    } else {
        let d_min = real_samples.iter().copied().fold(f64::INFINITY, f64::min);
        let d_max = real_samples
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let bins = (real_samples.len() as f64).sqrt().ceil().clamp(5.0, 24.0) as usize;
        let span = d_max - d_min;
        let (hist_lo, hist_hi) = if span > u_c * 1e-4 && span > 0.0 {
            let pad = span * 0.02;
            (d_min - pad, d_max + pad)
        } else {
            let half = (u_c * 1.2).max(1e-12);
            (mean - half, mean + half)
        };
        let bw = ((hist_hi - hist_lo) / (bins as f64)).max(1e-15);
        let mut centers = Vec::with_capacity(bins);
        let mut density = vec![0.0; bins];
        for i in 0..bins {
            centers.push(hist_lo + (i as f64 + 0.5) * bw);
        }
        for &s in &real_samples {
            let idx =
                (((s - hist_lo) / bw).floor() as isize).clamp(0, (bins - 1) as isize) as usize;
            density[idx] += 1.0;
        }
        (centers, bw, density, d_min, d_max)
    };

    // Evaluate analytical GUM Student-t PDF (nu = eff_df) scaled to expected sample count per bin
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
    let eff_bw = if real_samples.is_empty() {
        (0.6 * u_c).max(1e-15)
    } else {
        bin_width
    };
    let count_scale = (real_samples.len().max(1) as f64) * eff_bw;

    let curve_lo = (mean - 4.2 * u_c).min(interval_99.0).min(data_lo);
    let curve_hi = (mean + 4.2 * u_c).max(interval_99.1).max(data_hi);
    let curve_pts_n = 161usize;
    let mut gum_curve_points = Vec::with_capacity(curve_pts_n);
    for i in 0..curve_pts_n {
        let x = curve_lo + (i as f64 / (curve_pts_n - 1) as f64) * (curve_hi - curve_lo);
        let z = (x - mean) / u_c;
        let y = count_scale * norm * unnorm_t(z);
        gum_curve_points.push([x, y]);
    }

    GumMcDistribution {
        mean_value: mean,
        nominal_value: nominal,
        uut_spec_limits: (nominal - uut_abs, nominal + uut_abs),
        combined_std_uncert: u_c,
        combined_std_uncert_si_text,
        combined_std_uncert_ppm,
        effective_dof: eff_df,
        sample_count,
        sufficient_samples,
        bin_centers,
        bin_width,
        mc_density,
        gum_curve_points,
        interval_68,
        interval_95,
        interval_99,
        unit_label,
        x_axis_exponent,
        ref_uncert_missing,
    }
}

fn pint_unit_for(unit_str: &str) -> &'static str {
    match unit_str.trim().to_ascii_uppercase().as_str() {
        "V" | "MV" | "UV" | "KV" | "DCV" | "ACV" => "volt",
        "A" | "MA" | "UA" | "NA" | "DCI" | "ACI" => "ampere",
        "OHM" | "OHMS" | "Ω" | "KOHM" | "MOHM" | "GOHM" | "OHM4W" | "OHM2W" => "ohm",
        "HZ" | "KHZ" | "MHZ" => "hertz",
        _ => "dimensionless",
    }
}

fn yaml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Formats a floating-point number in YAML 1.1 / 1.2 compliant scientific notation with an explicit
/// exponent sign (`e+01`, `e+00`, `e-07`) so PyYAML / Sandia SunCAL never parses positive exponents as strings.
///
/// Non-finite IEEE-754 values are emitted using YAML 1.1/1.2 canonical literals (`.nan`, `.inf`,
/// `-.inf`) and are never silently replaced with `0.000000000000e+00`.
pub fn format_yaml_sci(v: f64) -> String {
    if v.is_nan() {
        return ".nan".to_string();
    }
    if v.is_infinite() {
        return if v.is_sign_positive() {
            ".inf".to_string()
        } else {
            "-.inf".to_string()
        };
    }
    let raw = format!("{v:.12e}");
    if let Some((mant, exp_s)) = raw.split_once('e') {
        if let Ok(exp) = exp_s.parse::<i32>() {
            return format!("{mant}e{exp:+03}");
        }
    }
    raw
}

/// Exports a captured [`RangePointResult`] to an authentic Sandia PSL `suncal` project `.yaml`
/// file compatible with `suncal.project.Project.from_configfile`, `suncalf`, and `suncalui`.
pub fn export_suncal_yaml(point: &RangePointResult, path: &Path) -> std::io::Result<PathBuf> {
    export_suncal_yaml_stage(point, None, path)
}

/// As [`export_suncal_yaml`], for an explicitly chosen stage (`Some(true)` = As-Returned), which
/// is then named in the project title. `None` keeps the latest recorded burst.
pub fn export_suncal_yaml_stage(
    point: &RangePointResult,
    as_returned: Option<bool>,
    path: &Path,
) -> std::io::Result<PathBuf> {
    let p = pandora_transport::resolve_app_path(path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let stats = match as_returned {
        Some(false) => &point.pre_stats,
        Some(true) => point
            .post_stats
            .as_ref()
            .ok_or_else(|| std::io::Error::other("point has no As-Returned readings"))?,
        None => point.post_stats.as_ref().unwrap_or(&point.pre_stats),
    };
    let ref_ppm = point
        .ref_uncert_ppm
        .filter(|u| u.is_finite() && *u >= 0.0)
        .ok_or_else(|| {
            std::io::Error::other(
                "point has no calibrated reference standard uncertainty (ref_uncert_ppm is missing)",
            )
        })?;
    let stage_suffix = match as_returned {
        Some(false) => " [As-Found]",
        Some(true) => " [As-Returned]",
        None => "",
    };
    let n = stats.total_kept_count.max(stats.readings.len()) as f64;
    let mean = stats.mean;
    let nom = point.nominal_setpoint.unwrap_or(point.nominal);
    if !mean.is_finite()
        || !nom.is_finite()
        || !point.spec_ppm.is_finite()
        || !stats.readings.iter().all(|v| v.is_finite())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Cannot export SunCAL YAML: measurement point contains non-finite values (NaN/Inf)",
        ));
    }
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
    // Expanded k=2 Type B reference standard uncertainty (SunCAL divides by k=2 via `k: 2` below).
    // UUT specification tolerance (`spec_ppm`) is a conformance limit, NOT a random measurement input.
    let base_si = if nom.abs() > 1e-15 {
        nom.abs()
    } else if let Some(zs) = stats
        .zero_ref_scale
        .filter(|v| v.is_finite() && v.abs() > 1e-15)
    {
        zs.abs()
    } else {
        mean.abs().max(1.0)
    };
    let type_b_expanded_k2 = (ref_ppm.abs() / 1e6) * base_si;

    let df_a = (n - 1.0).max(1.0);
    let uut_limit_si = (point.spec_ppm.abs() / 1e6) * base_si;
    let pint_u = pint_unit_for(&point.unit);
    let title = yaml_escape(&format!(
        "Pt #{}: {} ({}){stage_suffix}",
        point.index + 1,
        point.clean_test_point(false),
        point.human_function_name()
    ));
    let desc = yaml_escape(&format!(
        "{title} | Kept n={}, Rej={} | Conformance Limit +/-{} {} (+/-{:.2} ppm)",
        stats.readings.len(),
        stats.total_discarded_count,
        format_yaml_sci(uut_limit_si),
        pint_u,
        point.spec_ppm.abs()
    ));

    let mut x_std_extra = String::new();
    let mut x_std_uncerts = String::new();
    if stats.readings.len() >= 2 {
        let r_list = stats
            .readings
            .iter()
            .map(|v| format_yaml_sci(*v))
            .collect::<Vec<_>>()
            .join(", ");
        x_std_extra.push_str(&format!(
            "      numnewmeas: {}\n      autocorrelate: false\n      typea: [{r_list}]\n",
            stats.readings.len()
        ));
    } else if type_a > 0.0 {
        x_std_uncerts.push_str(&format!(
            "      - name: u_type_a\n        desc: \"Type A Repeatability of Mean\"\n        dist: normal\n        std: {}\n        degf: {df_a}\n        units: {pint_u}\n",
            format_yaml_sci(type_a)
        ));
    }
    let eff_ref_k2 = if type_b_expanded_k2 == 0.0 && type_a == 0.0 && stats.readings.len() < 2 {
        1e-12
    } else {
        type_b_expanded_k2
    };
    x_std_uncerts.push_str(&format!(
        "      - name: u_ref\n        desc: \"Reference Standard Type B Uncertainty (k=2)\"\n        dist: normal\n        unc: {}\n        k: 2\n        units: {pint_u}\n",
        format_yaml_sci(eff_ref_k2)
    ));

    let nom_s = format_yaml_sci(nom);
    let yaml = format!(
        "- mode: uncertainty\n  name: \"{title}\"\n  desc: \"{desc}\"\n  samples: 100000\n  seed: 42\n  functions:\n    - name: err\n      expr: x_std - x_setpoint\n      units: {pint_u}\n      desc: \"Signed Measurement Error (Reference Standard - Programmed Nominal)\"\n  inputs:\n    - name: x_std\n      mean: {}\n      units: {pint_u}\n      desc: \"Reference Standard Reading\"\n{x_std_extra}      uncerts:\n{x_std_uncerts}    - name: x_setpoint\n      mean: {nom_s}\n      units: {pint_u}\n      desc: \"Nominal programmed setpoint\"\n      uncerts: []\n",
        format_yaml_sci(mean)
    );
    std::fs::write(&p, yaml)?;
    Ok(p)
}

/// Exports a captured [`LinearityPointRecord`] from `4. DUT Linearity` to an authentic Sandia PSL
/// `suncal` project `.yaml` file modeling single-point Step Error (`x_std - x_setpoint`).
pub fn export_linearity_suncal_yaml(
    rec: &LinearityPointRecord,
    full_scale: f64,
    ref_uncert_ppm_fs: f64,
    path: &Path,
) -> std::io::Result<PathBuf> {
    let p = pandora_transport::resolve_app_path(path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    if !rec.measured_mean.is_finite()
        || !rec.nominal.is_finite()
        || !rec.stdev_ppm_fs.is_finite()
        || !full_scale.is_finite()
        || !ref_uncert_ppm_fs.is_finite()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Cannot export linearity SunCAL YAML: record contains non-finite values (NaN/Inf)",
        ));
    }
    let fs = full_scale.abs().max(rec.nominal.abs()).max(1e-9);
    let n = rec.kept_samples.max(1) as f64;
    let df_a = (n - 1.0).max(1.0);
    let sigma_single_si = (rec.stdev_ppm_fs.abs() * 1e-6) * fs;
    let type_a_mean_si = if n > 1.0 {
        sigma_single_si / n.sqrt()
    } else {
        sigma_single_si
    };
    let ref_k2_si = ((ref_uncert_ppm_fs.abs().max(0.05)) * 1e-6) * fs;
    let pint_u = pint_unit_for(&rec.unit);
    let title = yaml_escape(&format!(
        "Sweep Step #{}: {:+.7} {} Step Error ({} {})",
        rec.step_index + 1,
        rec.nominal,
        rec.unit,
        rec.function,
        rec.range_token
    ));

    let mut x_std_uncerts = String::new();
    if type_a_mean_si > 0.0 {
        x_std_uncerts.push_str(&format!(
            "        - name: u_type_a\n          desc: \"DMM Repeatability of Step Mean (s / sqrt(n))\"\n          dist: normal\n          std: {}\n          degf: {df_a}\n          units: {pint_u}\n",
            format_yaml_sci(type_a_mean_si)
        ));
    }
    x_std_uncerts.push_str(&format!(
        "        - name: u_ref\n          desc: \"Reference DMM Transfer Uncertainty (k=2)\"\n          dist: normal\n          unc: {}\n          k: 2\n          units: {pint_u}\n",
        format_yaml_sci(ref_k2_si)
    ));

    // Half-LSD quantization half-width (`a:`) for 6.5-digit (0.5 ppm FS) source resolution
    let half_lsd_si = (fs * 0.5e-6).max(1e-12);
    let yaml = format!(
        "- mode: uncertainty\n  name: \"{title}\"\n  desc: \"{title} (Kept n={}, Rej={}; raw step error, distinct from multi-point best-fit INL residual)\"\n  samples: 100000\n  seed: 42\n  functions:\n    - name: step_err\n      expr: x_std - x_setpoint\n      units: {pint_u}\n      desc: \"Step Error (Measured Mean - Programmed Setpoint)\"\n  inputs:\n    - name: x_std\n      mean: {}\n      units: {pint_u}\n      desc: \"Reference DMM Step Mean\"\n      uncerts:\n{x_std_uncerts}    - name: x_setpoint\n      mean: {}\n      units: {pint_u}\n      desc: \"Programmed Calibrator Setpoint\"\n      uncerts:\n        - name: u_src_lsd\n          desc: \"Source Setpoint Quantization Half-Width\"\n          dist: uniform\n          a: {}\n          units: {pint_u}\n",
        rec.kept_samples,
        rec.discarded_samples,
        format_yaml_sci(rec.measured_mean),
        format_yaml_sci(rec.nominal),
        format_yaml_sci(half_lsd_si),
    );
    std::fs::write(&p, yaml)?;
    Ok(p)
}

fn configure_headless_cmd(cmd: &mut Command) {
    cmd.env("PYTHONUTF8", "1");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
}

fn run_command_bounded(
    mut cmd: Command,
    timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait()? {
            Some(_) => return child.wait_with_output(),
            None => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("suncalf timed out after {} s", timeout.as_secs()),
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
    }
}

fn discover_suncalf_candidates(cli_override: Option<&Path>) -> Vec<PathBuf> {
    if let Some(custom) = cli_override {
        return vec![custom.to_path_buf()];
    }
    let mut out = Vec::new();
    for env_key in [
        "PANDORA_SUNCAL_BIN",
        "CAL5700_SUNCAL_BIN",
        "PANDORA_SUNCAL_PYTHON",
        "CAL5700_SUNCAL_PYTHON",
    ] {
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_ascii_lowercase().starts_with("python"))
                {
                    if let Some(dir) = p.parent() {
                        #[cfg(target_os = "windows")]
                        {
                            let s1 = dir.join("Scripts").join("suncalf.exe");
                            let s2 = dir.join("suncalf.exe");
                            if s1.is_file() {
                                out.push(s1);
                            } else if s2.is_file() {
                                out.push(s2);
                            }
                        }
                        #[cfg(not(target_os = "windows"))]
                        {
                            let s = dir.join("suncalf");
                            if s.is_file() {
                                out.push(s);
                            }
                        }
                    }
                } else {
                    out.push(p);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            for cand in [
                home.join(r".local\bin\suncalf.exe"),
                home.join(r"pipx\venvs\suncal\Scripts\suncalf.exe"),
                home.join(r".local\pipx\venvs\suncal\Scripts\suncalf.exe"),
                home.join(r"AppData\Local\pipx\pipx\venvs\suncal\Scripts\suncalf.exe"),
            ] {
                if cand.is_file() {
                    out.push(cand);
                }
            }
        }
        if let Some(local_app) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            for dir in ["Python314", "Python313", "Python312", "Python311"] {
                let c = local_app
                    .join("Programs")
                    .join("Python")
                    .join(dir)
                    .join("Scripts")
                    .join("suncalf.exe");
                if c.is_file() {
                    out.push(c);
                }
            }
        }
        for dir in [
            r"C:\Python314",
            r"C:\Python313",
            r"C:\Python312",
            r"C:\Python311",
        ] {
            let c = PathBuf::from(dir).join("Scripts").join("suncalf.exe");
            if c.is_file() {
                out.push(c);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            for cand in [
                home.join(".local/bin/suncalf"),
                home.join(".local/pipx/venvs/suncal/bin/suncalf"),
                home.join(".local/share/pipx/venvs/suncal/bin/suncalf"),
            ] {
                if cand.is_file() {
                    out.push(cand);
                }
            }
        }
    }
    out.push(PathBuf::from("suncalf"));
    out
}

fn verify_pdf_file(p: &Path) -> bool {
    std::fs::read(p)
        .map(|b| b.len() > 64 && b.starts_with(b"%PDF-"))
        .unwrap_or(false)
}

fn verify_html_file(p: &Path) -> bool {
    std::fs::read_to_string(p)
        .map(|s| {
            let head = s.trim_start();
            let low = head
                .get(..head.len().min(512))
                .unwrap_or(head)
                .to_ascii_lowercase();
            s.len() > 64
                && (low.contains("<!doctype html")
                    || low.contains("<html")
                    || low.contains("<div")
                    || low.contains("<h1"))
        })
        .unwrap_or(false)
}

/// Runs the unmodified external Sandia `suncalf` CLI against `yaml_path` (strict GPLv3 process
/// boundary: zero upstream Python imports or source modifications). Produces `<stem>.pdf` when
/// Pandoc + LaTeX are installed, or `<stem>.html` as the portable fallback report.
pub fn run_host_suncal_on_yaml(yaml_path: &Path) -> Result<SuncalHostArtifacts, String> {
    run_host_suncal_on_yaml_with_python(yaml_path, None)
}

pub fn run_host_suncal_on_yaml_with_python(
    yaml_path: &Path,
    cli_override: Option<&Path>,
) -> Result<SuncalHostArtifacts, String> {
    let yaml_p = pandora_transport::resolve_app_path(yaml_path);
    if !yaml_p.is_file() {
        return Err(format!("SunCAL YAML file not found: {}", yaml_p.display()));
    }
    let pdf_p = yaml_p.with_extension("pdf");
    let html_p = yaml_p.with_extension("html");
    let timeout = std::time::Duration::from_secs(45);

    let candidates = discover_suncalf_candidates(cli_override);
    let mut last_err = String::new();

    for bin in &candidates {
        let _ = std::fs::remove_file(&pdf_p);
        let _ = std::fs::remove_file(&html_p);

        let version_str = "suncalf CLI".to_string();

        let mut pdf_cmd = Command::new(bin);
        configure_headless_cmd(&mut pdf_cmd);
        pdf_cmd.arg(&yaml_p).arg("-vv").arg("-o").arg(&pdf_p);

        match run_command_bounded(pdf_cmd, timeout) {
            Ok(out) if out.status.success() && verify_pdf_file(&pdf_p) => {
                let mut html_cmd = Command::new(bin);
                configure_headless_cmd(&mut html_cmd);
                html_cmd.arg(&yaml_p).arg("-vv").arg("-o").arg(&html_p);
                let _ = run_command_bounded(html_cmd, timeout);
                let valid_html = verify_html_file(&html_p).then_some(html_p);
                return Ok(SuncalHostArtifacts {
                    yaml_path: yaml_p,
                    pdf_path: pdf_p,
                    html_path: valid_html,
                    backend_used: format!("{version_str} (PDF)"),
                    format_generated: "pdf".to_string(),
                    suncal_version: version_str,
                });
            }
            Ok(out) => {
                let _ = std::fs::remove_file(&pdf_p);
                let pdf_stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let pdf_stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let combined_pdf_msg = if !pdf_stderr.is_empty() {
                    pdf_stderr
                } else {
                    pdf_stdout
                };

                // Portable HTML fallback via unmodified `suncalf` when Pandoc/LaTeX is unavailable
                let mut html_cmd = Command::new(bin);
                configure_headless_cmd(&mut html_cmd);
                html_cmd.arg(&yaml_p).arg("-vv").arg("-o").arg(&html_p);
                if let Ok(h_out) = run_command_bounded(html_cmd, timeout) {
                    if h_out.status.success() && verify_html_file(&html_p) {
                        return Ok(SuncalHostArtifacts {
                            yaml_path: yaml_p,
                            pdf_path: html_p.clone(),
                            html_path: Some(html_p),
                            backend_used: format!(
                                "{version_str} (HTML; install Pandoc+LaTeX for PDF)"
                            ),
                            format_generated: "html".to_string(),
                            suncal_version: version_str,
                        });
                    }
                    let _ = std::fs::remove_file(&html_p);
                }

                if combined_pdf_msg.contains("proj_reverse.py")
                    && combined_pdf_msg.contains("SyntaxError")
                {
                    last_err = format!(
                        "{}: upstream SunCAL 1.7.1 uses Python 3.12+ f-string syntax and requires installing SunCAL under Python >= 3.12 ({combined_pdf_msg})",
                        bin.display()
                    );
                } else if !combined_pdf_msg.is_empty() {
                    last_err = format!("{}: {combined_pdf_msg}", bin.display());
                } else {
                    last_err = format!(
                        "{}: exited with status {} without producing a valid report",
                        bin.display(),
                        out.status
                    );
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                let _ = std::fs::remove_file(&pdf_p);
                last_err = format!("{}: {e}", bin.display());
            }
            Err(_) => {}
        }
    }

    let detail = if last_err.is_empty() {
        "Standalone Sandia 'suncalf' CLI was not found on PATH (install SunCAL separately under Python >= 3.12 or set PANDORA_SUNCAL_BIN).".to_string()
    } else {
        last_err
    };
    Err(format!(
        "Saved Suncal YAML ({}), but report generation could not complete: {detail}",
        yaml_p.display()
    ))
}

/// Saves `<out_dir>/suncal_pt<NN>_<UTC>.yaml` for `point` and runs host Sandia `suncal` to produce the PDF report.
pub fn run_host_suncal_pdf(
    point: &RangePointResult,
    out_dir: &Path,
) -> Result<SuncalHostArtifacts, String> {
    let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
    let yaml_req = out_dir.join(format!("suncal_pt{:02}_{ts}.yaml", point.index + 1));
    let written_yaml = export_suncal_yaml(point, &yaml_req)
        .map_err(|e| format!("Failed writing Suncal YAML {}: {e}", yaml_req.display()))?;
    run_host_suncal_on_yaml(&written_yaml)
}

/// Saves `<out_dir>/suncal_inl_step<NN>_<UTC>.yaml` for `rec` and runs host Sandia `suncal` to produce the PDF report.
pub fn run_host_suncal_linearity_pdf(
    rec: &LinearityPointRecord,
    full_scale: f64,
    ref_uncert_ppm_fs: f64,
    out_dir: &Path,
) -> Result<SuncalHostArtifacts, String> {
    let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
    let yaml_req = out_dir.join(format!(
        "suncal_inl_step{:03}_{ts}.yaml",
        rec.step_index + 1
    ));
    let written_yaml = export_linearity_suncal_yaml(rec, full_scale, ref_uncert_ppm_fs, &yaml_req)
        .map_err(|e| format!("Failed writing Suncal YAML {}: {e}", yaml_req.display()))?;
    run_host_suncal_on_yaml(&written_yaml)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use pandora_core::{CalibrationPhase, SampleBurstStats, SpecGrade};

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
            measured_freq_hz: None,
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
        };

        let dist_ppm = compute_point_gum_mc(&pt, false, true, 50_000);
        assert!(dist_ppm.combined_std_uncert > 0.0);
        assert_eq!(dist_ppm.bin_centers.len(), dist_ppm.mc_density.len());
        let sum_counts: f64 = dist_ppm.mc_density.iter().sum();
        assert!(
            (sum_counts - 6.0).abs() < 1e-9,
            "Histogram bars must report integer sample counts summing to N=6, got {sum_counts}"
        );
        let max_curve_y = dist_ppm
            .gum_curve_points
            .iter()
            .map(|p| p[1])
            .fold(0.0_f64, f64::max);
        assert!(
            max_curve_y > 0.0 && max_curve_y <= 6.5,
            "Analytical Student-t curve must be scaled to expected sample count per bin, got peak {max_curve_y}"
        );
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
        assert!(text.contains("- mode: uncertainty"));
        assert!(text.contains("expr: x_std - x_setpoint"));
        assert!(text.contains("- name: x_setpoint"));
        assert!(text.contains("mean: 1.000000000000e+04"));
        assert!(text.contains("uncerts: []"));
        assert!(!text.contains("u_uut_spec"));
        assert!(text.contains("units: ohm"));
        // Verify explicit exponent signs (`e+04`, `e-02`) so PyYAML / SunCAL never read floats as strings
        assert!(text.contains("1.000001200000e+04"));
        assert!(text.contains("\n      numnewmeas: 6\n      autocorrelate: false\n      typea: ["));
        assert!(
            text.contains("unc: 2.400000000000e-02"),
            "Expected k=2 unc 2.400000000000e-02 in YAML, got:\n{text}"
        );
        // Missing ref_uncert_ppm must fail rather than silently substituting UUT spec_ppm
        let mut missing_ref_pt = pt.clone();
        missing_ref_pt.ref_uncert_ppm = None;
        assert!(export_suncal_yaml(&missing_ref_pt, &out_yaml).is_err());
        let _ = std::fs::remove_file(&written);

        // Verify LinearityPointRecord Suncal YAML export and mock host bridge
        let lin_rec = LinearityPointRecord {
            step_index: 3,
            sweep_order_index: 3,
            completed_at: Utc::now(),
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            pct_full_scale: 50.0,
            nominal: 5.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_mean: 5.000_001_2,
            measured_median: 5.000_001_2,
            raw_error_ppm_fs: 0.12,
            inl_residual_ppm_fs: 0.03,
            stdev_ppm_fs: 0.02,
            kept_samples: 16,
            discarded_samples: 2,
            meter_temp_c: Some(34.5),
            env_temp_c: Some(23.0),
            env_rh_pct: Some(45.0),
            env_pressure_hpa: Some(1013.0),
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
        };
        let lin_yaml = std::env::temp_dir().join("cal5700_suncal_lin_export_test.yaml");
        let lin_written = export_linearity_suncal_yaml(&lin_rec, 10.0, 0.5, &lin_yaml).unwrap();
        let lin_txt = std::fs::read_to_string(&lin_written).unwrap();
        assert!(lin_txt.contains("- mode: uncertainty"));
        assert!(lin_txt.contains("name: step_err"));
        assert!(lin_txt.contains("expr: x_std - x_setpoint"));
        assert!(lin_txt.contains("5.000001200000e+00"));
        assert!(lin_txt.contains("units: volt"));
        assert!(lin_txt.contains("degf: 15"));

        // Verify host runner removes preexisting stale output and cleanly handles missing CLI
        let stale_pdf = lin_written.with_extension("pdf");
        std::fs::write(&stale_pdf, b"%PDF-1.4 stale file that must not be accepted").unwrap();
        let missing_py = std::env::temp_dir().join("nonexistent_suncalf_cli_bin_xyz");
        let err_msg = run_host_suncal_on_yaml_with_python(&lin_written, Some(&missing_py))
            .expect_err("nonexistent suncalf should report diagnostic and remove stale PDF");
        assert!(err_msg.contains("Saved Suncal YAML"));
        assert!(
            !stale_pdf.exists(),
            "Stale preexisting PDF must be cleaned before run"
        );
        let _ = std::fs::remove_file(&lin_written);
        let _ = std::fs::remove_file(lin_written.with_extension("pdf"));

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
        assert!(!zero_dist.sufficient_samples);

        // Verify negative nominal setpoint (-5 V) preserves exact SI spec limits and real samples (>= 8)
        let neg_rdgs = vec![
            -5.000_004_8,
            -5.000_005_1,
            -5.000_004_9,
            -5.000_005_2,
            -5.000_005_0,
            -5.000_004_7,
            -5.000_005_3,
            -5.000_005_0,
        ];
        let mut neg_pt = zero_pt.clone();
        neg_pt.point_label = "-5 V".to_string();
        neg_pt.nominal_setpoint = Some(-5.0);
        neg_pt.nominal = -5.0;
        neg_pt.spec_ppm = 3.5;
        neg_pt.ref_uncert_ppm = Some(1.2);
        neg_pt.pre_stats = SampleBurstStats::compute_with_discard(-5.0, neg_rdgs, 0, Some(1.2));
        let neg_si = compute_point_gum_mc(&neg_pt, false, false, 0);
        assert!(neg_si.sufficient_samples);
        assert_eq!(neg_si.sample_count, 8);
        assert!((neg_si.nominal_value - (-5.0)).abs() < 1e-12);
        assert!((neg_si.uut_spec_limits.0 - (-5.0 - 17.5e-6)).abs() < 1e-12);
        assert!((neg_si.uut_spec_limits.1 - (-5.0 + 17.5e-6)).abs() < 1e-12);
        assert!(neg_si.combined_std_uncert_ppm.unwrap() > 0.0);
        assert!(neg_si.combined_std_uncert_si_text.contains('V'));
    }

    #[test]
    fn live_streaming_gum_and_zero_point_si_and_real_suncalf_execution() {
        use pandora_core::protocol::SampleStage;

        // 1. Live streaming GUM with < 8 samples grows sample-by-sample and returns integer bin counts
        assert!(compute_live_samples_gum_mc(&[], true, "V", None, Some(1.0)).is_none());
        let mut live = Vec::new();
        for (i, &val) in [10.000_002, 10.000_004, 10.000_001, 10.000_003]
            .iter()
            .enumerate()
        {
            live.push(LiveSampleEvent {
                point_label: "10 V".to_string(),
                function: "DCV".to_string(),
                stage: SampleStage::Pre,
                sample_index: i + 1,
                target_samples: 10,
                elapsed_secs: (i + 1) as f64 * 0.2,
                nominal: 10.0,
                raw_reading: val,
                error_ppm: ((val - 10.0) / 10.0) * 1e6,
                spec_ppm: 3.5,
                tur: Some(3.5),
                meter_temp_c: Some(36.0),
                env_temp_c: Some(23.0),
                env_rh_pct: Some(45.0),
                env_pressure_hpa: Some(1013.0),
                measured_freq_hz: None,
            });
            let d = compute_live_samples_gum_mc(&live, true, "V", None, Some(1.0))
                .expect("live distribution must be produced from sample #1 onward");
            assert_eq!(d.sample_count, i + 1);
            assert!(!d.sufficient_samples);
            assert_eq!(d.unit_label, "ppm");
            let total_bar_count: f64 = d.mc_density.iter().sum();
            assert!((total_bar_count - (i + 1) as f64).abs() < 1e-9);
            assert!(!d.gum_curve_points.is_empty());
        }

        // 2. Zero point (`0 V` on `220 mV` range) forces SI physical units (`µV`) even when `in_ppm == true`
        let live_zero = vec![
            LiveSampleEvent {
                point_label: "0 V (Locked DC220MV)".to_string(),
                function: "DCV".to_string(),
                stage: SampleStage::Pre,
                sample_index: 1,
                target_samples: 4,
                elapsed_secs: 0.2,
                nominal: 0.0,
                raw_reading: 0.35e-6,
                error_ppm: 1.59,
                spec_ppm: 15.909,
                tur: Some(4.0),
                meter_temp_c: None,
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                measured_freq_hz: None,
            },
            LiveSampleEvent {
                point_label: "0 V (Locked DC220MV)".to_string(),
                function: "DCV".to_string(),
                stage: SampleStage::Pre,
                sample_index: 2,
                target_samples: 4,
                elapsed_secs: 0.4,
                nominal: 0.0,
                raw_reading: 0.41e-6,
                error_ppm: 1.86,
                spec_ppm: 15.909,
                tur: Some(4.0),
                meter_temp_c: None,
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                measured_freq_hz: None,
            },
        ];
        let z_live = compute_live_samples_gum_mc(&live_zero, true, "V", Some(0.22), Some(1.0))
            .expect("zero live distribution");
        assert_eq!(
            z_live.unit_label, "µV",
            "Zero-amplitude live GUM must use physical SI units (µV), never ppm"
        );

        // 3. Export SunCAL YAML for (a) -19 mV DCV, (b) 0 V DCV zero point, (c) 10 kOhm OHM, (d) linearity YAML
        let dir = std::env::temp_dir().join("pandora_suncalf_real_cli_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let make_pt = |idx: usize,
                       fn_code: &str,
                       range_tok: &str,
                       lbl: &str,
                       nom: f64,
                       unit: &str,
                       zero_scale: Option<f64>,
                       readings: Vec<f64>,
                       spec_ppm: f64,
                       ref_ppm: f64|
         -> RangePointResult {
            let pre_stats = SampleBurstStats::compute_with_discard_and_scale(
                nom,
                zero_scale,
                readings,
                0,
                Some(ref_ppm),
            );
            RangePointResult {
                index: idx,
                completed_at: Utc::now(),
                phase: CalibrationPhase::PerformanceVerification,
                function: fn_code.to_string(),
                range_token: range_tok.to_string(),
                point_label: lbl.to_string(),
                nominal_setpoint: Some(nom),
                nominal: nom,
                unit: unit.to_string(),
                freq_hz: 0.0,
                measured_freq_hz: None,
                spec_ppm,
                ref_uncert_ppm: Some(ref_ppm),
                tur: Some(3.5),
                pre_stats,
                post_stats: None,
                applied_adjustment: None,
                pre_grade: SpecGrade::Good,
                post_grade: None,
                pct_of_spec_pre: 12.0,
                pct_of_spec_post: None,
                notes: String::new(),
                spec_source: "90d".to_string(),
                skipped_reason: None,
                env_temp_c: Some(23.0),
                env_rh_pct: Some(45.0),
                env_pressure_hpa: Some(1013.0),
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
        };

        let pt_neg19mv = make_pt(
            0,
            "DCV",
            "DC220MV",
            "-19 mV",
            -0.019,
            "V",
            None,
            vec![-0.019_000_04, -0.019_000_02, -0.019_000_05, -0.019_000_03],
            25.0,
            4.5,
        );
        let pt_zero = make_pt(
            1,
            "DCV",
            "DC220MV",
            "0 V (Locked DC220MV)",
            0.0,
            "V",
            Some(0.22),
            vec![0.38e-6, 0.42e-6, 0.39e-6, 0.41e-6],
            15.909,
            2.0,
        );
        let pt_10k = make_pt(
            2,
            "OHM",
            "OHM10K",
            "10 kΩ",
            10_000.0,
            "OHM",
            None,
            vec![10_000.011, 10_000.013, 10_000.010, 10_000.012],
            8.5,
            2.4,
        );

        // Zero point through compute_point_gum_mc with in_ppm = true must still be physical SI (µV)
        let z_dist = compute_point_gum_mc(&pt_zero, false, true, 0);
        assert_eq!(z_dist.unit_label, "µV");

        let y_a = export_suncal_yaml_stage(&pt_neg19mv, Some(false), &dir.join("pt_neg19mv.yaml"))
            .unwrap();
        let y_b =
            export_suncal_yaml_stage(&pt_zero, Some(false), &dir.join("pt_zero.yaml")).unwrap();
        let y_c = export_suncal_yaml_stage(&pt_10k, Some(false), &dir.join("pt_10k.yaml")).unwrap();

        let lin_rec = LinearityPointRecord {
            step_index: 2,
            sweep_order_index: 2,
            completed_at: Utc::now(),
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            pct_full_scale: 50.0,
            nominal: 5.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_mean: 5.000_000_8,
            measured_median: 5.000_000_8,
            raw_error_ppm_fs: 0.08,
            inl_residual_ppm_fs: 0.02,
            stdev_ppm_fs: 0.03,
            kept_samples: 12,
            discarded_samples: 2,
            meter_temp_c: Some(35.8),
            env_temp_c: Some(23.1),
            env_rh_pct: Some(44.5),
            env_pressure_hpa: Some(1013.1),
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
        };
        let y_d =
            export_linearity_suncal_yaml(&lin_rec, 10.0, 0.8, &dir.join("lin_step.yaml")).unwrap();

        for yp in [&y_a, &y_b, &y_c] {
            let txt = std::fs::read_to_string(yp).unwrap();
            assert!(txt.contains("expr: x_std - x_setpoint"));
            assert!(txt.contains("- name: x_setpoint"));
            assert!(txt.contains("uncerts: []"));
        }
        let lin_txt = std::fs::read_to_string(&y_d).unwrap();
        assert!(lin_txt.contains("expr: x_std - x_setpoint"));
        assert!(lin_txt.contains("dist: uniform\n          a: "));

        let require_suncal = std::env::var("PANDORA_REQUIRE_SUNCAL")
            .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
            || std::env::var("PANDORA_SUNCAL_BIN").is_ok_and(|v| !v.trim().is_empty());

        if require_suncal {
            for yp in [&y_a, &y_b, &y_c, &y_d] {
                let art = run_host_suncal_on_yaml(yp)
                    .unwrap_or_else(|e| panic!("real suncalf failed on {}: {e}", yp.display()));
                assert!(
                    art.pdf_path.is_file(),
                    "report missing: {}",
                    art.pdf_path.display()
                );
                let sz = std::fs::metadata(&art.pdf_path).unwrap().len();
                assert!(sz > 256, "report unexpectedly small ({sz} B)");
                assert_eq!(art.suncal_version, "suncalf CLI");
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_yaml_sci_and_export_handle_non_finite_values_without_zeroing() {
        assert_eq!(format_yaml_sci(f64::NAN), ".nan");
        assert_eq!(format_yaml_sci(f64::INFINITY), ".inf");
        assert_eq!(format_yaml_sci(f64::NEG_INFINITY), "-.inf");
        assert_ne!(format_yaml_sci(f64::NAN), "0.000000000000e+00");
        assert_ne!(format_yaml_sci(f64::INFINITY), "0.000000000000e+00");
        assert_ne!(format_yaml_sci(f64::NEG_INFINITY), "0.000000000000e+00");

        let dir = std::env::temp_dir().join("pandora_gum_nonfinite_test");
        let _ = std::fs::create_dir_all(&dir);
        let lin_bad = LinearityPointRecord {
            step_index: 0,
            sweep_order_index: 0,
            completed_at: Utc::now(),
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            pct_full_scale: 50.0,
            nominal: 5.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_mean: f64::NAN,
            measured_median: f64::NAN,
            raw_error_ppm_fs: 0.0,
            inl_residual_ppm_fs: 0.0,
            stdev_ppm_fs: 0.0,
            kept_samples: 1,
            discarded_samples: 0,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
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
        };
        assert!(export_linearity_suncal_yaml(&lin_bad, 10.0, 0.5, &dir.join("bad.yaml")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gum_mc_matches_verdict_k_outlier_rejection_and_never_invents_type_b() {
        // 1. 95% interval half-width matches verdict's k = max(t, 2) * u_c and outlier-free centre.
        let mut readings = vec![
            10.000_004_5,
            10.000_004_7,
            10.000_004_6,
            10.000_004_8,
            10.000_004_5,
            10.000_004_7,
            10.000_004_6,
            10.000_004_8,
            10.000_004_6,
            10.000_004_7,
            10.000_004_5,
            10.000_030_0, // glitch outlier (+3.0 ppm vs +0.46 ppm cluster)
        ];
        let stats = pandora_core::SampleBurstStats::compute_with_discard(
            10.0,
            readings.clone(),
            0,
            Some(2.0),
        );
        assert!(!stats.outlier_indices.is_empty());
        let mut pt = RangePointResult {
            index: 0,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "DCV".into(),
            range_token: "DC11V".into(),
            point_label: "10 V".into(),
            nominal_setpoint: Some(10.0),
            nominal: 10.0,
            unit: "V".into(),
            freq_hz: 0.0,
            measured_freq_hz: None,
            spec_ppm: 10.0,
            ref_uncert_ppm: Some(2.0),
            tur: None,
            pre_stats: stats.clone(),
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 5.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "Manual".into(),
            skipped_reason: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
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
        };

        let dist = compute_point_gum_mc(&pt, false, true, 0);
        assert!(!dist.ref_uncert_missing);
        assert!(
            (dist.mean_value - stats.effective_mean_ppm()).abs() < 1.0e-12,
            "chart centre {} must match verdict effective_mean_ppm {}",
            dist.mean_value,
            stats.effective_mean_ppm()
        );
        let half_95 = 0.5 * (dist.interval_95.1 - dist.interval_95.0);
        let verdict_u = stats.full_meas_uncert_ppm.unwrap();
        assert!(
            (half_95 - verdict_u).abs() < 1.0e-9,
            "chart 95% half-width {half_95} must match verdict U {verdict_u}"
        );

        // 2. When ref_uncert_ppm is None, NEVER substitute UUT spec_ppm as Type B.
        readings.pop();
        let stats_no_ref =
            pandora_core::SampleBurstStats::compute_with_discard(10.0, readings, 0, None);
        pt.pre_stats = stats_no_ref.clone();
        pt.ref_uncert_ppm = None;
        let dist_no_ref = compute_point_gum_mc(&pt, false, true, 0);
        assert!(dist_no_ref.ref_uncert_missing);
        let expected_type_a = stats_no_ref.outlier_free_stdev_ppm
            / (stats_no_ref.effective_clean_count() as f64).sqrt();
        assert!(
            (dist_no_ref.combined_std_uncert - expected_type_a).abs() < 1.0e-9,
            "Type A only expected {expected_type_a}, got {} (must not substitute spec_ppm=10.0)",
            dist_no_ref.combined_std_uncert
        );
    }
}
