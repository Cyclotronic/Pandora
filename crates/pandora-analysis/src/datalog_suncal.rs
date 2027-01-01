//! Multi-Meter HP/Agilent/Keysight 3458A Parallel Datalogger Sandia PSL SunCAL
//! (`.yaml` + optional host `suncalf` CLI + portable HTML fallback) Exporter.

use crate::gum_mc::{run_host_suncal_on_yaml, SuncalHostArtifacts};
use chrono::Utc;
use pandora_core::datalogger::{
    compute_datalog_stats, compute_datalog_tempco, fmt_ppm_bracket, fmt_signed_ppm_bracket,
    sanitize_filename_part, DatalogFunction, DatalogMeterConfig, DatalogSample,
};
use std::path::{Path, PathBuf};

/// Result of exporting Datalogger Suncal reports (individual per meter + combined summary).
#[derive(Debug, Clone)]
pub struct DatalogSuncalExportBundle {
    pub individual_yamls: Vec<(String, PathBuf)>,
    pub combined_yaml: PathBuf,
    pub html_reports: Vec<(String, PathBuf)>,
    pub host_reports: Vec<(String, SuncalHostArtifacts)>,
}

fn fmt_signed_sci(val: f64) -> String {
    if val.is_nan() {
        return ".nan".to_string();
    }
    if val.is_infinite() {
        return if val.is_sign_positive() {
            ".inf".to_string()
        } else {
            "-.inf".to_string()
        };
    }
    let v = if val == 0.0 { 0.0 } else { val };
    let raw = format!("{v:.9e}");
    if let Some((mant, exp)) = raw.split_once('e') {
        if let Ok(e) = exp.parse::<i32>() {
            return format!("{mant}e{e:+03}");
        }
    }
    raw
}

fn suncal_pint_unit(func: DatalogFunction) -> &'static str {
    match func {
        DatalogFunction::DcVolts | DatalogFunction::AcVolts => "V",
        DatalogFunction::Ohms2W | DatalogFunction::Ohms4W => "ohm",
        DatalogFunction::DcCurrent | DatalogFunction::AcCurrent => "A",
        DatalogFunction::Frequency => "Hz",
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn build_single_meter_suncal_yaml(cfg: &DatalogMeterConfig, samples: &[DatalogSample]) -> String {
    let st = compute_datalog_stats(samples);
    let unit = suncal_pint_unit(cfg.function);
    let dof = st.count.saturating_sub(1).max(1);
    let u_a = st.std_uncert_type_a.max(1e-12);
    let safe_label = cfg.label.replace('"', "'");
    let safe_slot = sanitize_filename_part(&cfg.slot_id);
    let mean_s = fmt_signed_sci(st.mean);
    let std_s = fmt_signed_sci(st.std_dev);
    let ua_s = fmt_signed_sci(u_a);
    let fn_short = cfg.function.short_label();
    let cfg_sum = cfg.summary_line();
    let n = st.count;
    format!(
        "# Sandia PSL SunCAL Project (Pandora-3458A Datalogger)\n\
# Meter: {safe_label} ({safe_slot})\n\
# Config: {cfg_sum}\n\
# Samples: {n} | Mean: {mean_s} {unit} | s: {std_s} {unit}\n\
- mode: uncertainty\n  name: \"{safe_slot}\"\n  desc: \"{safe_label} ({fn_short})\"\n  samples: 100000\n  seed: 3458\n  functions:\n    - name: y\n      expr: x_meas\n      units: {unit}\n      desc: \"{safe_label} ({fn_short})\"\n  inputs:\n    - name: x_meas\n      mean: {mean_s}\n      units: {unit}\n      desc: \"3458A Datalogger Mean ({n} samples)\"\n      uncerts:\n        - name: u_type_a\n          desc: \"Type A Repeatability (s / sqrt(N))\"\n          dist: normal\n          std: {ua_s}\n          degf: {dof}\n          units: {unit}\n"
    )
}

fn build_combined_suncal_yaml(meters: &[(DatalogMeterConfig, Vec<DatalogSample>)]) -> String {
    let mut out = String::from(
        "# Sandia PSL SunCAL Combined Multi-Meter Project (Pandora-3458A Datalogger)\n- mode: uncertainty\n  name: \"datalog_combined_summary\"\n  desc: \"Pandora-3458A Parallel Multi-Meter Datalogger Summary\"\n  samples: 100000\n  seed: 3458\n  functions:\n",
    );
    for (idx, (cfg, _)) in meters.iter().enumerate() {
        let var = format!("m{}", idx + 1);
        let unit = suncal_pint_unit(cfg.function);
        let safe_label = cfg.label.replace('"', "'");
        let fn_short = cfg.function.short_label();
        out.push_str(&format!(
            "    - name: y_{var}\n      expr: {var}\n      units: {unit}\n      desc: \"{safe_label} ({fn_short})\"\n"
        ));
    }
    out.push_str("  inputs:\n");
    for (idx, (cfg, samples)) in meters.iter().enumerate() {
        let st = compute_datalog_stats(samples);
        let var = format!("m{}", idx + 1);
        let unit = suncal_pint_unit(cfg.function);
        let safe_label = cfg.label.replace('"', "'");
        let dof = st.count.saturating_sub(1).max(1);
        let u_a = st.std_uncert_type_a.max(1e-12);
        let mean_s = fmt_signed_sci(st.mean);
        let ua_s = fmt_signed_sci(u_a);
        let n = st.count;
        out.push_str(&format!(
            "    - name: {var}\n      mean: {mean_s}\n      units: {unit}\n      desc: \"{safe_label} ({n} samples)\"\n      uncerts:\n        - name: u_a_{var}\n          desc: \"Type A Repeatability (s / sqrt(N))\"\n          dist: normal\n          std: {ua_s}\n          degf: {dof}\n          units: {unit}\n"
        ));
    }
    out
}

fn write_fallback_suncal_html(
    html_path: &Path,
    title: &str,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
    yaml_filename: &str,
) -> Result<(), String> {
    let ts_now = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let mut rows = String::new();
    for (cfg, samples) in meters {
        let st = compute_datalog_stats(samples);
        let unit = html_escape(cfg.function.unit());
        let tc_str = match compute_datalog_tempco(samples) {
            Some(tc) => format!(
                "{} (R²={:.4})",
                tc.slope_ppm_per_c
                    .map(|p| format!("{p:+.4} ppm/°C"))
                    .unwrap_or_else(|| "N/A".to_string()),
                tc.r_squared
            ),
            None => "—".to_string(),
        };
        rows.push_str(&format!(
            "<tr>\
<td>{}</td>\
<td>{} {}</td>\
<td>{}</td>\
<td>{:.9} {} {}</td>\
<td>{:.4e} {} {}</td>\
<td>{:.4e} {} {}</td>\
<td>{:.4e} {} {}</td>\
<td>{:.4e} {} {} (k={:.2})</td>\
<td>{}</td>\
</tr>\n",
            html_escape(&cfg.label),
            html_escape(cfg.function.short_label()),
            html_escape(&cfg.function.format_range(cfg.range)),
            st.count,
            st.mean,
            unit,
            html_escape(&fmt_signed_ppm_bracket(st.mean_dev_ppm)),
            st.std_dev,
            unit,
            html_escape(&fmt_ppm_bracket(st.std_dev_ppm)),
            st.std_uncert_type_a,
            unit,
            html_escape(&fmt_ppm_bracket(st.std_uncert_type_a_ppm)),
            st.expanded_u_k2,
            unit,
            html_escape(&fmt_ppm_bracket(st.expanded_u_k2_ppm)),
            st.expanded_u_95,
            unit,
            html_escape(&fmt_ppm_bracket(st.expanded_u_95_ppm)),
            st.coverage_k_95,
            html_escape(&tc_str),
        ));
    }
    let html = format!(
        "<!DOCTYPE html>\n\
<html lang=\"en\">\n\
<head>\n\
<meta charset=\"utf-8\">\n\
<title>{title_esc}</title>\n\
<style>\n\
body {{ font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, monospace; background: #ffffff; color: #0f172a; margin: 24px; }}\n\
h1 {{ color: #0f294a; border-bottom: 2px solid #1e3a5f; padding-bottom: 6px; font-size: 20px; }}\n\
p.meta {{ color: #334155; font-size: 13px; }}\n\
table {{ border-collapse: collapse; width: 100%; margin-top: 14px; font-size: 13px; }}\n\
th, td {{ border: 1px solid #cbd5e1; padding: 7px 9px; text-align: left; font-variant-numeric: tabular-nums; }}\n\
th {{ background: #e2e8f0; color: #0f172a; }}\n\
tr:nth-child(even) {{ background: #f8fafc; }}\n\
</style>\n\
</head>\n\
<body>\n\
<h1>{title_esc}</h1>\n\
<p class=\"meta\">Generated: {ts_now} | SunCAL Project YAML: <code>{yaml_esc}</code> | Relative ppm baseline: median of first 4 captured values.</p>\n\
<table>\n\
<thead><tr><th>Meter</th><th>Function / Range</th><th>N</th><th>Mean [Δppm]</th><th>Std Dev s [ppm]</th><th>GUM u_A [ppm]</th><th>Expanded U (k=2) [ppm]</th><th>Expanded U_95 [ppm]</th><th>Tempco</th></tr></thead>\n\
<tbody>\n{rows}</tbody>\n\
</table>\n\
</body>\n\
</html>\n",
        title_esc = html_escape(title),
        yaml_esc = html_escape(yaml_filename),
    );
    std::fs::write(html_path, html)
        .map_err(|e| format!("Write Suncal HTML {}: {e}", html_path.display()))
}

/// Exports individual per-meter Suncal `.yaml` projects AND a combined multi-meter Suncal `.yaml`
/// project, invokes host `suncalf` (when installed) to generate Sandia HTML/PDF reports, and
/// guarantees an `.html` results file is generated alongside every `.yaml`.
pub fn export_datalog_suncal_reports(
    dir: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
) -> Result<DatalogSuncalExportBundle, String> {
    if meters.is_empty() {
        return Err("No active meters with datalogger data to export.".to_string());
    }
    let resolved = pandora_transport::resolve_app_path(dir);
    std::fs::create_dir_all(&resolved)
        .map_err(|e| format!("Create directory {}: {e}", resolved.display()))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();

    let mut individual_yamls = Vec::with_capacity(meters.len());
    let mut html_reports = Vec::with_capacity(meters.len() + 1);
    let mut host_reports = Vec::new();

    for (cfg, samples) in meters {
        let fname = format!(
            "datalog_{}_{ts}_suncal.yaml",
            sanitize_filename_part(&cfg.slot_id)
        );
        let yaml_path = resolved.join(&fname);
        let yaml = build_single_meter_suncal_yaml(cfg, samples);
        std::fs::write(&yaml_path, yaml)
            .map_err(|e| format!("Write Suncal YAML {}: {e}", yaml_path.display()))?;
        let mut produced_html = None;
        if let Ok(art) = run_host_suncal_on_yaml(&yaml_path) {
            produced_html = art.html_path.clone();
            host_reports.push((cfg.label.clone(), art));
        }
        let html_path = match produced_html {
            Some(p) if p.is_file() => p,
            _ => {
                let fallback = yaml_path.with_extension("html");
                write_fallback_suncal_html(
                    &fallback,
                    &format!("Pandora-3458A SunCAL GUM Results — {}", cfg.label),
                    &[(cfg.clone(), samples.clone())],
                    &fname,
                )?;
                fallback
            }
        };
        html_reports.push((cfg.label.clone(), html_path));
        individual_yamls.push((cfg.label.clone(), yaml_path));
    }

    let comb_fname = format!("datalog_combined_summary_{ts}_suncal.yaml");
    let combined_yaml = resolved.join(&comb_fname);
    std::fs::write(&combined_yaml, build_combined_suncal_yaml(meters)).map_err(|e| {
        format!(
            "Write combined Suncal YAML {}: {e}",
            combined_yaml.display()
        )
    })?;
    let mut comb_html = None;
    if let Ok(art) = run_host_suncal_on_yaml(&combined_yaml) {
        comb_html = art.html_path.clone();
        host_reports.push(("Combined Summary".to_string(), art));
    }
    let comb_html_path = match comb_html {
        Some(p) if p.is_file() => p,
        _ => {
            let fallback = combined_yaml.with_extension("html");
            write_fallback_suncal_html(
                &fallback,
                "Pandora-3458A SunCAL GUM Results — Combined Multi-Meter Summary",
                meters,
                &comb_fname,
            )?;
            fallback
        }
    };
    html_reports.push(("Combined Summary".to_string(), comb_html_path));

    Ok(DatalogSuncalExportBundle {
        individual_yamls,
        combined_yaml,
        html_reports,
        host_reports,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use pandora_transport::EndpointConfig;

    #[test]
    fn datalog_suncal_export_generates_valid_individual_and_combined_yaml_and_html() {
        let base_ts = Utc::now();
        let mut payload = Vec::new();
        for m in 1..=6 {
            let slot_id = format!("slot_{m}");
            let mut cfg = DatalogMeterConfig::default_for_slot(
                &slot_id,
                format!("3458A-{m}"),
                EndpointConfig::Simulated {
                    profile: "hp3458a".to_string(),
                    pad: 20 + m as u8,
                },
                true,
            );
            cfg.function = DatalogFunction::DcVolts;
            cfg.range = Some(10.0);
            let mut samples = Vec::new();
            for i in 0..10 {
                let env_t = 22.0 + 0.5 * i as f64;
                let val = 10.0 + (m as f64) * 1e-6 + 5e-6 * (env_t - 22.0);
                samples.push(DatalogSample {
                    timestamp_utc: base_ts + Duration::seconds(i * 10),
                    elapsed_secs: (i * 10) as f64,
                    slot_id: slot_id.clone(),
                    value: val,
                    unit: "V".to_string(),
                    function_label: "DCV".to_string(),
                    env_temp_c: Some(env_t),
                    env_rh_pct: Some(45.0),
                    env_pressure_hpa: Some(1013.25),
                    resumed_after_acal: false,
                    gap_before_s: None,
                    failed_reads_before: None,
                });
            }
            payload.push((cfg, samples));
        }

        let tmp = std::env::temp_dir().join(format!(
            "pandora_datalog_suncal_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let suncal = export_datalog_suncal_reports(&tmp, &payload).expect("Suncal export");
        assert_eq!(suncal.individual_yamls.len(), 6);
        assert_eq!(suncal.html_reports.len(), 7);
        let single_yaml = std::fs::read_to_string(&suncal.individual_yamls[0].1).unwrap();
        assert!(single_yaml.contains("\n  functions:\n    - name: y\n      expr: x_meas\n"));
        assert!(single_yaml.contains("\n      uncerts:\n        - name: u_type_a\n"));
        let comb_yaml = std::fs::read_to_string(&suncal.combined_yaml).unwrap();
        assert!(comb_yaml.contains("\n  functions:\n    - name: y_m1\n      expr: m1\n"));
        assert!(comb_yaml.contains("y_m6"));
        for (_, html_p) in &suncal.html_reports {
            let html = std::fs::read_to_string(html_p).expect("read Suncal HTML");
            assert!(html.to_ascii_lowercase().contains("<html"));
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
