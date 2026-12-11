use crate::protocol::{LinearityPointRecord, RangePointResult};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Output files produced by invoking an installed Sandia PSL `suncal` package on the host.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SuncalHostArtifacts {
    pub yaml_path: PathBuf,
    pub pdf_path: PathBuf,
    pub html_path: Option<PathBuf>,
    pub backend_used: String,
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
    let sym = cal5700_instruments::units::display_unit_symbol(raw_unit);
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

/// Two-sided coverage factor $t_{p}(\nu)$ for confidence $p \in (0, 1)$ and effective DOF $\nu$,
/// solved by bisection on dense Simpson quadrature of the Student-$t$ PDF.
fn student_t_two_sided_k(confidence: f64, eff_df: f64) -> f64 {
    let p = confidence.clamp(0.01, 0.9999);
    let unnorm_t = |z: f64| -> f64 {
        if eff_df >= 200.0 {
            (-0.5 * z * z).exp()
        } else {
            (1.0 + (z * z) / eff_df).powf(-0.5 * (eff_df + 1.0))
        }
    };
    let integrate_0_to = |upper: f64| -> f64 {
        if upper <= 0.0 {
            return 0.0;
        }
        let steps = 240usize;
        let h = upper / (steps as f64);
        let mut s = unnorm_t(0.0) + unnorm_t(upper);
        for i in 1..steps {
            let x = (i as f64) * h;
            s += if i % 2 == 1 { 4.0 } else { 2.0 } * unnorm_t(x);
        }
        s * (h / 3.0)
    };
    let half_total = integrate_0_to(40.0).max(1e-30);
    let target = p * half_total;
    let mut lo = 0.0_f64;
    let mut hi = 40.0_f64;
    for _ in 0..44 {
        let mid = 0.5 * (lo + hi);
        if integrate_0_to(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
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
    let raw_nom = point.nominal_setpoint.unwrap_or(point.nominal);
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
    let n = stats.total_kept_count.max(sample_count) as f64;
    let raw_std_si = raw_sample_std_si(&stats.readings);

    let type_a_raw_si = if n > 1.0 {
        if raw_nom.abs() > 1e-15 && stats.stdev_ppm > 0.0 {
            (stats.stdev_ppm / 1e6) * raw_nom.abs() / n.sqrt()
        } else {
            raw_std_si / n.sqrt()
        }
    } else {
        0.0
    };
    let type_b_raw_si =
        (point.ref_uncert_ppm.unwrap_or(point.spec_ppm).abs() / 1e6 * ref_scale_si) / 2.0;
    let u_c_raw_si = type_a_raw_si.hypot(type_b_raw_si);
    let combined_std_uncert_si_text = format_si_uncertainty_value(u_c_raw_si, &point.unit);
    let combined_std_uncert_ppm =
        (ref_scale_si > 1e-15).then_some((u_c_raw_si / ref_scale_si) * 1e6);

    let use_ppm_axis = in_ppm && (raw_nom.abs() > 1e-15 || stats.zero_ref_scale.is_some());

    let (mean, nominal, uut_abs, type_a, type_b, unit_label, x_axis_exponent, real_samples) =
        if use_ppm_axis {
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
                stats.errors_ppm.clone(),
            )
        } else {
            let abs_ref = ref_scale_si.max(stats.mean.abs()).max(raw_std_si);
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
                    cal5700_instruments::units::display_unit_symbol(&point.unit)
                ),
                exp,
                scaled_readings,
            )
        };

    let df_a = (n - 1.0).max(1.0);
    let u_c = type_a.hypot(type_b).max(1e-12);
    let eff_df = if u_c > 1e-15 && type_a > 1e-15 {
        (u_c.powi(4) / (type_a.powi(4) / df_a)).clamp(1.0, 10_000.0)
    } else {
        100.0
    };

    let k68 = student_t_two_sided_k(0.682_689_49, eff_df);
    let k95 = student_t_two_sided_k(0.95, eff_df);
    let k99 = student_t_two_sided_k(0.99, eff_df);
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
        let norm_hist = (real_samples.len() as f64 * bw).max(1e-30);
        for d in &mut density {
            *d /= norm_hist;
        }
        (centers, bw, density, d_min, d_max)
    };

    // Evaluate analytical GUM Student-t PDF (nu = eff_df) normalized via quadrature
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

    let curve_lo = (mean - 4.2 * u_c).min(interval_99.0).min(data_lo);
    let curve_hi = (mean + 4.2 * u_c).max(interval_99.1).max(data_hi);
    let curve_pts_n = 161usize;
    let mut gum_curve_points = Vec::with_capacity(curve_pts_n);
    for i in 0..curve_pts_n {
        let x = curve_lo + (i as f64 / (curve_pts_n - 1) as f64) * (curve_hi - curve_lo);
        let z = (x - mean) / u_c;
        let y = norm * unnorm_t(z);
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
    let p = cal5700_transport::resolve_app_path(path);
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
    let stage_suffix = match as_returned {
        Some(false) => " [As-Found]",
        Some(true) => " [As-Returned]",
        None => "",
    };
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
    let uut_abs_k2 = (point.spec_ppm.abs() / 1e6) * nom.abs();
    let pint_u = pint_unit_for(&point.unit);
    let title = yaml_escape(&format!(
        "Pt #{}: {} ({}){stage_suffix}",
        point.index + 1,
        point.clean_test_point(false),
        point.human_function_name()
    ));

    let mut x_std_extra = String::new();
    let mut x_std_uncerts = String::new();
    if stats.readings.len() >= 2 {
        let r_list = stats
            .readings
            .iter()
            .map(|v| format!("{v:.12e}"))
            .collect::<Vec<_>>()
            .join(", ");
        x_std_extra.push_str(&format!(
            "      numnewmeas: {}\n      autocorrelate: false\n      typea: [{r_list}]\n",
            stats.readings.len()
        ));
    } else if type_a > 0.0 {
        x_std_uncerts.push_str(&format!(
            "      - name: u_type_a\n        desc: \"Type A Repeatability of Mean\"\n        dist: normal\n        std: {type_a}\n        degf: {df_a}\n        units: {pint_u}\n"
        ));
    }
    let eff_ref_k2 = if type_b_expanded_k2 == 0.0 && type_a == 0.0 && stats.readings.len() < 2 {
        1e-12
    } else {
        type_b_expanded_k2
    };
    x_std_uncerts.push_str(&format!(
        "      - name: u_ref\n        desc: \"Reference Standard Type B Uncertainty (k=2)\"\n        dist: normal\n        unc: {eff_ref_k2}\n        k: 2\n        units: {pint_u}\n"
    ));

    let yaml = format!(
        "- mode: uncertainty\n  name: \"{title}\"\n  desc: \"{title}\"\n  samples: 100000\n  seed: 42\n  functions:\n    - name: err\n      expr: x_std - x_uut\n      units: {pint_u}\n      desc: \"Calibration Deviation (Standard - UUT)\"\n  inputs:\n    - name: x_std\n      mean: {mean}\n      units: {pint_u}\n      desc: \"Reference Standard Reading\"\n{x_std_extra}      uncerts:\n{x_std_uncerts}    - name: x_uut\n      mean: {nom}\n      units: {pint_u}\n      desc: \"UUT Output / Setpoint\"\n      uncerts:\n        - name: u_uut_spec\n          desc: \"UUT Specification Limit (k=2)\"\n          dist: normal\n          unc: {uut_abs_k2}\n          k: 2\n          units: {pint_u}\n"
    );
    std::fs::write(&p, yaml)?;
    Ok(p)
}

/// Exports a captured [`LinearityPointRecord`] from `4. DUT Linearity` to an authentic Sandia PSL
/// `suncal` project `.yaml` file compatible with `suncal.project.Project.from_configfile`.
pub fn export_linearity_suncal_yaml(
    rec: &LinearityPointRecord,
    full_scale: f64,
    ref_uncert_ppm_fs: f64,
    path: &Path,
) -> std::io::Result<PathBuf> {
    let p = cal5700_transport::resolve_app_path(path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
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
        "INL Step #{}: {:+.7} {} ({} {})",
        rec.step_index + 1,
        rec.nominal,
        rec.unit,
        rec.function,
        rec.range_token
    ));

    let mut x_std_uncerts = String::new();
    if type_a_mean_si > 0.0 {
        x_std_uncerts.push_str(&format!(
            "        - name: u_type_a\n          desc: \"DMM Repeatability of Step Mean (s / sqrt(n))\"\n          dist: normal\n          std: {type_a_mean_si}\n          degf: {df_a}\n          units: {pint_u}\n"
        ));
    }
    x_std_uncerts.push_str(&format!(
        "        - name: u_ref\n          desc: \"Reference DMM Linearity / Transfer Uncertainty (k=2)\"\n          dist: normal\n          unc: {ref_k2_si}\n          k: 2\n          units: {pint_u}\n"
    ));

    let yaml = format!(
        "- mode: uncertainty\n  name: \"{title}\"\n  desc: \"{title}\"\n  samples: 100000\n  seed: 42\n  functions:\n    - name: err\n      expr: x_std - x_uut\n      units: {pint_u}\n      desc: \"Step Error (Measured Mean - Programmed Nominal)\"\n  inputs:\n    - name: x_std\n      mean: {}\n      units: {pint_u}\n      desc: \"Reference DMM Step Mean\"\n      uncerts:\n{x_std_uncerts}    - name: x_uut\n      mean: {}\n      units: {pint_u}\n      desc: \"Programmed Calibrator Setpoint\"\n      uncerts:\n        - name: u_src_res\n          desc: \"Programmed Setpoint Quantization\"\n          dist: uniform\n          unc: {}\n          units: {pint_u}\n",
        rec.measured_mean,
        rec.nominal,
        (fs * 1e-8).max(1e-12),
    );
    std::fs::write(&p, yaml)?;
    Ok(p)
}

const HOST_SUNCAL_PYTHON_DRIVER: &str = r#"import sys, pathlib

if sys.version_info < (3, 12):
    import importlib.abc, importlib.machinery, importlib.util

    def _fix_pep701_line(line):
        out = []
        i = 0
        n = len(line)
        while i < n:
            if (
                line[i] in ('f', 'F')
                and i + 1 < n
                and line[i + 1] in ("'", '"')
                and (i == 0 or not (line[i - 1].isalnum() or line[i - 1] == '_'))
            ):
                q = line[i + 1]
                alt_q = '"' if q == "'" else "'"
                if i + 3 < n and line[i + 1 : i + 4] == q * 3:
                    out.append(line[i])
                    i += 1
                    continue
                out.append(line[i])
                out.append(q)
                i += 2
                brace_depth = 0
                in_inner_str = None
                while i < n:
                    ch = line[i]
                    if ch == '\\' and i + 1 < n:
                        out.append(ch)
                        out.append(line[i + 1])
                        i += 2
                        continue
                    if brace_depth == 0:
                        if ch == q:
                            out.append(ch)
                            i += 1
                            break
                        if ch == '{':
                            if i + 1 < n and line[i + 1] == '{':
                                out.append('{{')
                                i += 2
                                continue
                            brace_depth = 1
                            out.append(ch)
                            i += 1
                            continue
                        out.append(ch)
                        i += 1
                    else:
                        if in_inner_str is not None:
                            if ch == in_inner_str:
                                out.append(alt_q if ch == q else ch)
                                in_inner_str = None
                            else:
                                out.append(ch)
                            i += 1
                        else:
                            if ch in ("'", '"'):
                                in_inner_str = ch
                                out.append(alt_q if ch == q else ch)
                                i += 1
                            elif ch == '{':
                                brace_depth += 1
                                out.append(ch)
                                i += 1
                            elif ch == '}':
                                brace_depth -= 1
                                out.append(ch)
                                i += 1
                            else:
                                out.append(ch)
                                i += 1
            else:
                out.append(line[i])
                i += 1
        return ''.join(out)

    class _Pep701CompatLoader(importlib.machinery.SourceFileLoader):
        def source_to_code(self, data, path, *, _optimize=-1):
            try:
                return compile(data, path, 'exec', dont_inherit=True, optimize=_optimize)
            except SyntaxError:
                text = data.decode('utf-8', errors='replace') if isinstance(data, (bytes, bytearray)) else str(data)
                fixed = '\n'.join(_fix_pep701_line(ln) for ln in text.splitlines()) + '\n'
                return compile(fixed, path, 'exec', dont_inherit=True, optimize=_optimize)

    class _Pep701CompatFinder(importlib.abc.MetaPathFinder):
        def find_spec(self, fullname, path, target=None):
            if not (fullname == 'suncal' or fullname.startswith('suncal.')):
                return None
            spec = importlib.machinery.PathFinder.find_spec(fullname, path)
            if spec is not None and spec.origin and spec.origin.endswith('.py'):
                spec.loader = _Pep701CompatLoader(fullname, spec.origin)
            return spec

    sys.meta_path.insert(0, _Pep701CompatFinder())

import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
from matplotlib.backends.backend_pdf import PdfPages
import suncal
from suncal.project import Project

yaml_p = pathlib.Path(sys.argv[1])
pdf_p = pathlib.Path(sys.argv[2])
html_p = pathlib.Path(sys.argv[3])

proj = Project.from_configfile(str(yaml_p))
proj.calculate()
rep = proj.report_all()
try:
    rep.save_html(str(html_p))
except Exception:
    pass

used = f"suncal-{getattr(suncal, '__version__', 'host')}-pandoc"
native_ok = False
try:
    rep.save_pdf(str(pdf_p))
    if pdf_p.is_file() and pdf_p.stat().st_size > 256:
        native_ok = True
except Exception:
    native_ok = False

if not native_ok:
    used = f"suncal-{getattr(suncal, '__version__', 'host')}-matplotlib"
    txt = rep.get_md(mathfmt='ascii')
    with PdfPages(str(pdf_p)) as pdf:
        header = (
            f"Sandia PSL Suncal {getattr(suncal, '__version__', '')} — GUM & Monte Carlo Report\n"
            f"Project File: {yaml_p.name}\n"
            + ("=" * 82) + "\n\n"
        )
        lines = (header + txt).splitlines()
        chunk_sz = 62
        for ci in range(0, max(1, len(lines)), chunk_sz):
            fig_t = plt.figure(figsize=(8.5, 11.0))
            fig_t.patch.set_facecolor('white')
            ax = fig_t.add_axes([0.06, 0.05, 0.88, 0.90])
            ax.axis('off')
            ax.text(
                0.0,
                1.0,
                "\n".join(lines[ci:ci + chunk_sz]),
                va='top',
                ha='left',
                family='monospace',
                fontsize=8.3,
                transform=ax.transAxes,
            )
            pdf.savefig(fig_t)
            plt.close(fig_t)

        for idx in range(proj.count()):
            item = proj.get_item(idx)
            res = getattr(item, 'result', None)
            if res is not None and hasattr(res, 'report') and hasattr(res.report, 'plot'):
                fig_p = plt.figure(figsize=(10.0, 6.2))
                try:
                    res.report.plot.pdf(fig=fig_p)
                    fig_p.tight_layout()
                    pdf.savefig(fig_p)
                except Exception:
                    pass
                finally:
                    plt.close(fig_p)

print(f"SUNCAL_OK|{used}|{pdf_p}")
"#;

fn configure_headless_cmd(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let _ = cmd;
}

fn discover_pipx_suncal_python() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from)?;
        for cand in [
            home.join(r"pipx\venvs\suncal\Scripts\python.exe"),
            home.join(r".local\pipx\venvs\suncal\Scripts\python.exe"),
            home.join(r"AppData\Local\pipx\pipx\venvs\suncal\Scripts\python.exe"),
        ] {
            if cand.is_file() {
                return Some(cand);
            }
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        for cand in [
            home.join(".local/pipx/venvs/suncal/bin/python"),
            home.join(".local/share/pipx/venvs/suncal/bin/python"),
        ] {
            if cand.is_file() {
                return Some(cand);
            }
        }
        None
    }
}

/// Runs an installed host Sandia `suncal` environment against `yaml_path`, writing `<stem>.pdf`
/// (and `<stem>.html` when supported) next to `yaml_path`.
pub fn run_host_suncal_on_yaml(yaml_path: &Path) -> Result<SuncalHostArtifacts, String> {
    let env_py = std::env::var("CAL5700_SUNCAL_PYTHON")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    run_host_suncal_on_yaml_with_python(yaml_path, env_py.as_deref())
}

pub fn run_host_suncal_on_yaml_with_python(
    yaml_path: &Path,
    python_override: Option<&Path>,
) -> Result<SuncalHostArtifacts, String> {
    let yaml_p = cal5700_transport::resolve_app_path(yaml_path);
    if !yaml_p.is_file() {
        return Err(format!("Suncal YAML file not found: {}", yaml_p.display()));
    }
    let pdf_p = yaml_p.with_extension("pdf");
    let html_p = yaml_p.with_extension("html");

    let mut candidates: Vec<(String, Vec<String>)> = Vec::new();
    if let Some(custom) = python_override {
        candidates.push((custom.display().to_string(), Vec::new()));
    } else {
        if let Some(pipx_py) = discover_pipx_suncal_python() {
            candidates.push((pipx_py.display().to_string(), Vec::new()));
        }
        #[cfg(target_os = "windows")]
        {
            for ver in ["-3.14", "-3.13", "-3.12", "-3.11"] {
                candidates.push(("py".to_string(), vec![ver.to_string()]));
            }
            if let Some(local_app) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
                for dir in ["Python314", "Python313", "Python312", "Python311"] {
                    let p = local_app
                        .join("Programs")
                        .join("Python")
                        .join(dir)
                        .join("python.exe");
                    if p.is_file() {
                        candidates.push((p.display().to_string(), Vec::new()));
                    }
                }
            }
            for dir in [
                r"C:\Python314",
                r"C:\Python313",
                r"C:\Python312",
                r"C:\Python311",
            ] {
                let p = PathBuf::from(dir).join("python.exe");
                if p.is_file() {
                    candidates.push((p.display().to_string(), Vec::new()));
                }
            }
        }
        candidates.push(("python3".to_string(), Vec::new()));
        candidates.push(("python".to_string(), Vec::new()));
        #[cfg(target_os = "windows")]
        candidates.push(("py".to_string(), vec!["-3".to_string()]));
    }

    let mut last_err = String::new();
    for (prog, prefix_args) in &candidates {
        let mut cmd = Command::new(prog);
        configure_headless_cmd(&mut cmd);
        for a in prefix_args {
            cmd.arg(a);
        }
        cmd.arg("-c")
            .arg(HOST_SUNCAL_PYTHON_DRIVER)
            .arg(&yaml_p)
            .arg(&pdf_p)
            .arg(&html_p);

        match cmd.output() {
            Ok(out) if out.status.success() && pdf_p.is_file() => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let backend = stdout
                    .lines()
                    .find_map(|l| l.strip_prefix("SUNCAL_OK|"))
                    .and_then(|rest| rest.split('|').next())
                    .unwrap_or("suncal-host")
                    .to_string();
                return Ok(SuncalHostArtifacts {
                    yaml_path: yaml_p,
                    pdf_path: pdf_p,
                    html_path: html_p.is_file().then_some(html_p),
                    backend_used: backend,
                });
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if !stderr.is_empty() && !stderr.contains("No module named 'suncal'") {
                    last_err = format!("{prog}: {stderr}");
                }
            }
            Err(_) => {}
        }
    }

    // Also try standalone `suncalf` CLI on PATH if pythonoverride wasn't forced
    if python_override.is_none() {
        let mut cli = Command::new("suncalf");
        configure_headless_cmd(&mut cli);
        cli.arg(&yaml_p).arg("-vv").arg("-o").arg(&pdf_p);
        if let Ok(out) = cli.output() {
            if out.status.success() && pdf_p.is_file() {
                return Ok(SuncalHostArtifacts {
                    yaml_path: yaml_p,
                    pdf_path: pdf_p,
                    html_path: html_p.is_file().then_some(html_p),
                    backend_used: "suncalf-cli".to_string(),
                });
            }
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if !stderr.is_empty() {
                last_err = format!("suncalf: {stderr}");
            }
        }
    }

    let detail = if last_err.is_empty() {
        "Sandia 'suncal' Python package was not found on host PATH (install with 'pip install suncal' or set CAL5700_SUNCAL_PYTHON).".to_string()
    } else {
        last_err
    };
    Err(format!(
        "Saved Suncal YAML ({}), but PDF generation could not complete: {detail}",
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
        assert!(text.contains("- mode: uncertainty"));
        assert!(text.contains("expr: x_std - x_uut"));
        assert!(text.contains("units: ohm"));
        // The repeat readings belong to the x_std input, so they share its indent.
        assert!(text.contains("\n      numnewmeas: 6\n      autocorrelate: false\n      typea: ["));
        assert!(text.contains("typea: ["));
        // Verify k=2 expanded Type B uncertainty (2.4 ppm of 10,000 Ohm = 0.024 Ohm) is NOT double-divided by 2!
        assert!(
            text.contains("unc: 0.024"),
            "Expected k=2 unc 0.024 in YAML, got:\n{text}"
        );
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
        };
        let lin_yaml = std::env::temp_dir().join("cal5700_suncal_lin_export_test.yaml");
        let lin_written = export_linearity_suncal_yaml(&lin_rec, 10.0, 0.5, &lin_yaml).unwrap();
        let lin_txt = std::fs::read_to_string(&lin_written).unwrap();
        assert!(lin_txt.contains("- mode: uncertainty"));
        assert!(lin_txt.contains("units: volt"));
        assert!(lin_txt.contains("degf: 15"));

        // Verify host runner cleanly handles missing interpreter by preserving YAML and returning clear diagnostic
        let missing_py = std::env::temp_dir().join("nonexistent_suncal_python_bin_xyz");
        let err_msg = run_host_suncal_on_yaml_with_python(&lin_written, Some(&missing_py))
            .expect_err("nonexistent python should report diagnostic");
        assert!(err_msg.contains("Saved Suncal YAML"));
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
}
