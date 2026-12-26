//! Expanded Deep CalCheck / CalReport Historical Analyzer, Per-S/N Dataset Isolation,
//! and Same-Instrument / Cross-Instrument A/B Comparison Studio (`Pandora-Calibration` 0.7.x).

use chrono::{DateTime, Utc};
use pandora_instruments::fluke5700::{append_calcheck_csv, load_calcheck_csv, CalCheckHistoryRow};
use printpdf::{BuiltinFont, Mm, PdfDocument};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// Schema version for `<output_dir>/calibrators/<MODEL>_SN_<SERIAL>/manifest.json`.
pub const CALIBRATOR_SN_STORE_SCHEMA_VERSION: u32 = 1;

/// Metadata manifest persisted inside each isolated calibrator S/N folder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalibratorSnManifest {
    pub schema_version: u32,
    pub model: String,
    pub serial: String,
    pub dir_name: String,
    pub first_seen_utc: String,
    pub last_seen_utc: String,
    pub calcheck_row_count: usize,
    pub cal_shift_row_count: usize,
}

/// Discovered isolated calibrator S/N dataset on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct IsolatedCalibratorStore {
    pub model: String,
    pub serial: String,
    pub dir_path: PathBuf,
    pub calcheck_csv: PathBuf,
    pub cal_shifts_csv: PathBuf,
    pub reports_dir: PathBuf,
    pub manifest: Option<CalibratorSnManifest>,
}

impl IsolatedCalibratorStore {
    pub fn display_label(&self) -> String {
        if self.serial.is_empty() || self.serial.eq_ignore_ascii_case("UNKNOWN") {
            format!("{} (S/N unknown)", self.model)
        } else {
            format!("{} • S/N {}", self.model, self.serial)
        }
    }
}

/// Sanitizes a model or serial-number token into a safe uppercase path component
/// (`[A-Z0-9_-]`, collapsing separators, never empty).
pub fn sanitize_sn_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
            prev_sep = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace() || ch == '/')
            && !prev_sep
            && !out.is_empty()
        {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "UNKNOWN".to_string()
    } else {
        trimmed
    }
}

/// Returns the isolated per-S/N dataset folder:
/// `<output_dir>/calibrators/<MODEL>_SN_<SERIAL>/`.
pub fn calibrator_sn_dir(output_dir: &Path, model: &str, serial: &str) -> PathBuf {
    let m = sanitize_sn_component(model);
    let s = sanitize_sn_component(serial);
    output_dir.join("calibrators").join(format!("{m}_SN_{s}"))
}

/// Enforces strict S/N verification on capture/import so datasets from two different
/// physical calibrators can never be silently mixed.
pub fn verify_serial_match(expected_serial: &str, incoming_serial: &str) -> Result<(), String> {
    let exp = sanitize_sn_component(expected_serial);
    let inc = sanitize_sn_component(incoming_serial);
    if exp != "UNKNOWN" && inc != "UNKNOWN" && exp != inc {
        return Err(format!(
            "Serial number mismatch: active store is S/N '{expected_serial}' ({exp}), but incoming dataset reports S/N '{incoming_serial}' ({inc}). Refusing to mix calibrator datasets."
        ));
    }
    Ok(())
}

/// Appends `CalCheckHistoryRow` entries into the isolated per-S/N store after verifying
/// that every row's serial number matches `(model, serial)` (preventing cross-instrument mixing).
pub fn append_rows_to_isolated_sn_store(
    output_dir: &Path,
    model: &str,
    serial: &str,
    is_cal_shifts: bool,
    rows: &[CalCheckHistoryRow],
) -> Result<PathBuf, String> {
    if rows.is_empty() {
        return Err("No history rows to store".into());
    }
    for r in rows {
        verify_serial_match(serial, &r.serial)?;
    }
    let dir = calibrator_sn_dir(output_dir, model, serial);
    let reports_dir = dir.join("reports");
    std::fs::create_dir_all(&reports_dir)
        .map_err(|e| format!("Failed creating S/N store {}: {e}", dir.display()))?;
    let csv_path = dir.join(if is_cal_shifts {
        "cal_shifts_history.csv"
    } else {
        "calcheck_history.csv"
    });
    // Append using pandora_instruments' CSV writer via CalCheckSummary-free direct append:
    let file_exists = csv_path.exists()
        && std::fs::metadata(&csv_path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&csv_path)
        .map_err(|e| format!("Failed opening {}: {e}", csv_path.display()))?;
    let mut w = BufWriter::new(f);
    if !file_exists {
        writeln!(
            w,
            "captured_at_utc,model,serial,firmware,cal_date,zero_date,cal_days,cal_temp_c,constant_or_range,shift_ppm_or_val,fault_count"
        )
        .map_err(|e| e.to_string())?;
    }
    for r in rows {
        let esc = |s: &str| {
            if s.contains(',') || s.contains('"') || s.contains('\n') {
                format!("\"{}\"", s.replace('"', "\"\""))
            } else {
                s.to_string()
            }
        };
        let row_model = if r.model.trim().is_empty() {
            model
        } else {
            r.model.as_str()
        };
        let row_serial = if r.serial.trim().is_empty() {
            serial
        } else {
            r.serial.as_str()
        };
        writeln!(
            w,
            "{},{},{},{},{},{},{},{:.3},{},{:.6},{}",
            esc(&r.captured_at_utc),
            esc(row_model),
            esc(row_serial),
            esc(&r.firmware),
            esc(&r.cal_date),
            esc(&r.zero_date),
            r.cal_days,
            r.cal_temp_c,
            esc(&r.constant_or_range),
            r.shift_ppm_or_val,
            r.fault_count
        )
        .map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())?;

    update_sn_manifest(&dir, model, serial)?;
    Ok(csv_path)
}

/// Extracts a finite floating-point constant from a raw Datron `X0..X6` calibration store reply.
fn parse_datron_store_numeric(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let start = trimmed.find(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))?;
    let tail = &trimmed[start..];
    let len = tail
        .bytes()
        .take_while(|&b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
        .count();
    if len == 0 {
        return None;
    }
    let v = tail[..len].parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

/// Converts a Datron 4708/4808 `X0..X8` calibration store backup manifest into canonical
/// `CalCheckHistoryRow` entries for the Deep Cal Analyzer (per-range `X0..X6` constants).
pub fn datron_manifest_to_history_rows(
    manifest: &pandora_instruments::datron4708::DatronCalBackupManifest,
    serial_override: Option<&str>,
) -> Vec<CalCheckHistoryRow> {
    let model = manifest.model.display_name().to_string();
    let serial = serial_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            let stamp = manifest.cal_message_x8.trim();
            if stamp.is_empty() {
                "DATRON".to_string()
            } else {
                sanitize_sn_component(stamp)
            }
        });
    let captured_at_utc = manifest.captured_at.to_rfc3339();
    let mut rows = Vec::with_capacity(manifest.entries.len() * 7);
    for entry in &manifest.entries {
        let fn_lbl = match entry.function {
            pandora_instruments::datron4708::DatronFunction::DcVolts => "DCV",
            pandora_instruments::datron4708::DatronFunction::AcVolts => "ACV",
            pandora_instruments::datron4708::DatronFunction::DcCurrent => "DCI",
            pandora_instruments::datron4708::DatronFunction::AcCurrent => "ACI",
            pandora_instruments::datron4708::DatronFunction::Resistance => "OHM",
        };
        let range_lbl = entry
            .function
            .format_range_human(entry.range_code, false, manifest.resistance_base)
            .split('(')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        let stores = [
            ("X0_ZERO", entry.x0_zero_cal.as_str()),
            ("X1_GAIN", entry.x1_gain_cal.as_str()),
            ("X2_STD", entry.x2_std_factor.as_str()),
            ("X3_ZOFF", entry.x3_zero_off.as_str()),
            ("X4_GOFF", entry.x4_gain_off.as_str()),
            ("X5_LIN", entry.x5_linearity.as_str()),
            ("X6_REFDIV", entry.x6_ref_div.as_str()),
        ];
        for (tag, raw) in stores {
            if let Some(val) = parse_datron_store_numeric(raw) {
                rows.push(CalCheckHistoryRow {
                    captured_at_utc: captured_at_utc.clone(),
                    model: model.clone(),
                    serial: serial.clone(),
                    firmware: manifest.firmware_v3.trim().to_string(),
                    cal_date: manifest.cal_message_x8.trim().to_string(),
                    zero_date: String::new(),
                    cal_days: 0,
                    cal_temp_c: 23.0,
                    constant_or_range: format!(
                        "{fn_lbl} R{} ({range_lbl}) {tag}",
                        entry.range_code
                    ),
                    shift_ppm_or_val: val,
                    fault_count: 0,
                });
            }
        }
    }
    rows
}

/// Scans `output_dir` (and `output_dir/vault`) for `datron_*_cal_stores_*.json` backups and
/// imports their `X0..X6` constants into isolated per-S/N stores (deduplicated by timestamp+constant).
pub fn import_datron_cal_backups_to_sn_store(
    output_dir: &Path,
    fallback_serial: &str,
) -> Result<usize, String> {
    let mut json_files = Vec::new();
    for dir in [output_dir.to_path_buf(), output_dir.join("vault")] {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name.starts_with("datron_") && name.ends_with(".json") {
                        json_files.push(p);
                    }
                }
            }
        }
    }
    json_files.sort();
    let mut imported_rows = 0usize;
    for path in json_files {
        let Ok(txt) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(manifest) =
            serde_json::from_str::<pandora_instruments::datron4708::DatronCalBackupManifest>(&txt)
        else {
            continue;
        };
        let serial_opt = (!fallback_serial.trim().is_empty()).then_some(fallback_serial.trim());
        let rows = datron_manifest_to_history_rows(&manifest, serial_opt);
        if rows.is_empty() {
            continue;
        }
        let model = rows[0].model.clone();
        let serial = rows[0].serial.clone();
        let target_csv =
            calibrator_sn_dir(output_dir, &model, &serial).join("calcheck_history.csv");
        let existing: std::collections::HashSet<(String, String)> = load_calcheck_csv(&target_csv)
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r.captured_at_utc, r.constant_or_range))
            .collect();
        let fresh: Vec<CalCheckHistoryRow> = rows
            .into_iter()
            .filter(|r| {
                !existing.contains(&(r.captured_at_utc.clone(), r.constant_or_range.clone()))
            })
            .collect();
        if !fresh.is_empty() {
            imported_rows += fresh.len();
            append_rows_to_isolated_sn_store(output_dir, &model, &serial, false, &fresh)?;
        }
    }
    Ok(imported_rows)
}

fn update_sn_manifest(dir: &Path, model: &str, serial: &str) -> Result<(), String> {
    let calcheck_rows = load_calcheck_csv(&dir.join("calcheck_history.csv")).unwrap_or_default();
    let cal_shift_rows = load_calcheck_csv(&dir.join("cal_shifts_history.csv")).unwrap_or_default();
    let now_str = Utc::now().to_rfc3339();
    let manifest_path = dir.join("manifest.json");
    let first_seen = std::fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|t| serde_json::from_str::<CalibratorSnManifest>(&t).ok())
        .map(|m| m.first_seen_utc)
        .unwrap_or_else(|| now_str.clone());
    let dir_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("UNKNOWN")
        .to_string();
    let manifest = CalibratorSnManifest {
        schema_version: CALIBRATOR_SN_STORE_SCHEMA_VERSION,
        model: model.trim().to_string(),
        serial: serial.trim().to_string(),
        dir_name,
        first_seen_utc: first_seen,
        last_seen_utc: now_str,
        calcheck_row_count: calcheck_rows.len(),
        cal_shift_row_count: cal_shift_rows.len(),
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    std::fs::write(&manifest_path, json)
        .map_err(|e| format!("Failed writing manifest {}: {e}", manifest_path.display()))
}

/// Non-destructively migrates an existing flat `calcheck_history.csv` or `cal_shifts_history.csv`
/// into per-S/N isolated folders under `<output_dir>/calibrators/<MODEL>_SN_<SERIAL>/`.
/// The original flat CSV file is NEVER modified or deleted.
pub fn migrate_flat_calcheck_csv_to_sn_store(
    output_dir: &Path,
    flat_csv: &Path,
    is_cal_shifts: bool,
    fallback_model: &str,
    fallback_serial: &str,
) -> Result<Vec<PathBuf>, String> {
    if !flat_csv.exists() {
        return Ok(Vec::new());
    }
    let rows = load_calcheck_csv(flat_csv)
        .map_err(|e| format!("Failed reading {}: {e}", flat_csv.display()))?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut grouped: BTreeMap<(String, String), Vec<CalCheckHistoryRow>> = BTreeMap::new();
    for mut r in rows {
        let m = if r.model.trim().is_empty() {
            fallback_model.trim().to_string()
        } else {
            r.model.trim().to_string()
        };
        let s = if r.serial.trim().is_empty() {
            fallback_serial.trim().to_string()
        } else {
            r.serial.trim().to_string()
        };
        r.model = m.clone();
        r.serial = s.clone();
        grouped.entry((m, s)).or_default().push(r);
    }
    let mut written = Vec::new();
    for ((m, s), group_rows) in grouped {
        let target_dir = calibrator_sn_dir(output_dir, &m, &s);
        let target_csv = target_dir.join(if is_cal_shifts {
            "cal_shifts_history.csv"
        } else {
            "calcheck_history.csv"
        });
        // Avoid duplicating rows if migration was already run:
        let existing = load_calcheck_csv(&target_csv).unwrap_or_default();
        let new_rows: Vec<CalCheckHistoryRow> = group_rows
            .into_iter()
            .filter(|cand| {
                !existing.iter().any(|e| {
                    e.captured_at_utc == cand.captured_at_utc
                        && e.constant_or_range == cand.constant_or_range
                        && (e.shift_ppm_or_val - cand.shift_ppm_or_val).abs() < 1e-9
                })
            })
            .collect();
        if !new_rows.is_empty() {
            let p = append_rows_to_isolated_sn_store(output_dir, &m, &s, is_cal_shifts, &new_rows)?;
            written.push(p);
        } else if target_csv.exists() {
            written.push(target_csv);
        }
    }
    Ok(written)
}

/// Discovers all per-S/N isolated calibrator dataset folders under `<output_dir>/calibrators/`.
pub fn list_isolated_calibrator_stores(output_dir: &Path) -> Vec<IsolatedCalibratorStore> {
    let root = output_dir.join("calibrators");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let dir_path = entry.path();
        if !dir_path.is_dir() {
            continue;
        }
        let manifest_path = dir_path.join("manifest.json");
        let manifest = std::fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|t| serde_json::from_str::<CalibratorSnManifest>(&t).ok());
        let dir_name = dir_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("UNKNOWN")
            .to_string();
        let (model, serial) = if let Some(ref m) = manifest {
            (m.model.clone(), m.serial.clone())
        } else if let Some((m, s)) = dir_name.split_once("_SN_") {
            (m.replace('_', " "), s.to_string())
        } else {
            (dir_name.clone(), "UNKNOWN".to_string())
        };
        out.push(IsolatedCalibratorStore {
            model,
            serial,
            calcheck_csv: dir_path.join("calcheck_history.csv"),
            cal_shifts_csv: dir_path.join("cal_shifts_history.csv"),
            reports_dir: dir_path.join("reports"),
            dir_path,
            manifest,
        });
    }
    out.sort_by(|a, b| a.model.cmp(&b.model).then_with(|| a.serial.cmp(&b.serial)));
    out
}

/// Helper to append a live `CalCheckSummary` directly into the isolated per-S/N folder.
pub fn store_calcheck_summary_isolated(
    output_dir: &Path,
    summary: &pandora_instruments::fluke5700::CalCheckExecution,
) -> Result<PathBuf, String> {
    let dir = calibrator_sn_dir(output_dir, &summary.model, &summary.serial);
    let reports_dir = dir.join("reports");
    std::fs::create_dir_all(&reports_dir)
        .map_err(|e| format!("Failed creating {}: {e}", reports_dir.display()))?;
    let csv_path = dir.join("calcheck_history.csv");
    append_calcheck_csv(&csv_path, summary).map_err(|e| e.to_string())?;
    update_sn_manifest(&dir, &summary.model, &summary.serial)?;
    Ok(csv_path)
}

// ============================================================================
// Deep Historical Constant & Shift Trend Analytics (OLS, Theil-Sen, Step-Jump, Thermal)
// ============================================================================

/// Single timestamped point in a constant's historical shift trajectory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConstantTrendPoint {
    pub timestamp_utc: String,
    pub epoch_secs: f64,
    pub elapsed_days: f64,
    pub shift_ppm: f64,
    pub cal_temp_c: Option<f64>,
    pub cal_days: u32,
}

/// Detected sudden step-jump event between two consecutive historical captures.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalStepJumpEvent {
    pub point_index: usize,
    pub timestamp_utc: String,
    pub prev_ppm: f64,
    pub new_ppm: f64,
    pub delta_ppm: f64,
    pub threshold_ppm: f64,
}

/// Complete historical drift, robustness, step-jump, forecast, and thermal analysis for one constant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConstantSeriesAnalysis {
    pub constant_name: String,
    pub function_group: String,
    pub points: Vec<ConstantTrendPoint>,
    pub sample_count: usize,
    pub span_days: f64,
    pub latest_shift_ppm: f64,
    pub min_shift_ppm: f64,
    pub max_shift_ppm: f64,
    pub peak_to_peak_ppm: f64,
    pub mean_shift_ppm: f64,
    pub stdev_ppm: f64,
    pub ols_slope_ppm_per_day: Option<f64>,
    pub ols_intercept_ppm: Option<f64>,
    pub ols_r2: Option<f64>,
    pub theil_sen_slope_ppm_per_day: Option<f64>,
    pub step_jumps: Vec<CalStepJumpEvent>,
    pub forecast_30d_ppm: Option<f64>,
    pub forecast_90d_ppm: Option<f64>,
    pub forecast_180d_ppm: Option<f64>,
    pub forecast_365d_ppm: Option<f64>,
    pub tempco_ppm_per_c: Option<f64>,
    pub tempco_r2: Option<f64>,
}

/// Aggregated Deep CalCheck / CalReport historical analysis for one calibrator S/N.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeepCalAnalysisReport {
    pub model: String,
    pub serial: String,
    pub dataset_label: String,
    pub generated_at_utc: String,
    pub total_rows: usize,
    pub snapshot_timestamps: Vec<String>,
    pub series: Vec<ConstantSeriesAnalysis>,
    pub total_step_jumps: usize,
    pub max_abs_drift_ppm_per_day: Option<f64>,
    pub worst_drifting_constant: Option<String>,
}

/// Classifies a constant/range token into its short functional group (`REF`, `DCV`, `DCI`, `ACV`, `ACI`, `OHM`, `WBV`, `OTHER`).
pub fn classify_constant_group(name: &str) -> &'static str {
    let up = name.trim().to_ascii_uppercase();
    if up.starts_with("REF") {
        "REF"
    } else if up.starts_with("WBV")
        || up.starts_with("WB ")
        || up.starts_with("WB_")
        || up.contains("WIDEBAND")
    {
        "WBV"
    } else if up.starts_with("DCV") || (up.starts_with("DC") && up.ends_with('V')) {
        "DCV"
    } else if up.starts_with("DCI") || (up.starts_with("DC") && up.ends_with('A')) {
        "DCI"
    } else if up.starts_with("ACV") || (up.starts_with("AC") && up.ends_with('V')) {
        "ACV"
    } else if up.starts_with("ACI") || (up.starts_with("AC") && up.ends_with('A')) {
        "ACI"
    } else if up.starts_with("OHM") || up.contains('Ω') {
        "OHM"
    } else {
        "OTHER"
    }
}

fn parse_timestamp_secs(s: &str, fallback_idx: usize) -> f64 {
    if let Ok(dt) = DateTime::parse_from_rfc3339(s.trim()) {
        return dt.timestamp() as f64 + (dt.timestamp_subsec_nanos() as f64 * 1e-9);
    }
    if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M:%S") {
        return ndt.and_utc().timestamp() as f64;
    }
    if let Ok(nd) = chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d") {
        return nd
            .and_hms_opt(0, 0, 0)
            .map(|dt| dt.and_utc().timestamp() as f64)
            .unwrap_or(fallback_idx as f64 * 86_400.0);
    }
    fallback_idx as f64 * 86_400.0
}

fn compute_ols(xs: &[f64], ys: &[f64]) -> Option<(f64, f64, f64)> {
    let n = xs.len().min(ys.len());
    if n < 2 {
        return None;
    }
    let nf = n as f64;
    let mx = xs.iter().take(n).sum::<f64>() / nf;
    let my = ys.iter().take(n).sum::<f64>() / nf;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    let mut syy = 0.0;
    for i in 0..n {
        let dx = xs[i] - mx;
        let dy = ys[i] - my;
        sxx += dx * dx;
        sxy += dx * dy;
        syy += dy * dy;
    }
    if sxx <= 1e-18 {
        return None;
    }
    let slope = sxy / sxx;
    let intercept = my - slope * mx;
    let r2 = if syy <= 1e-18 {
        1.0
    } else {
        let r = sxy / (sxx * syy).sqrt();
        (r * r).clamp(0.0, 1.0)
    };
    Some((slope, intercept, r2))
}

fn compute_theil_sen_slope(xs: &[f64], ys: &[f64]) -> Option<f64> {
    let n = xs.len().min(ys.len());
    if n < 2 {
        return None;
    }
    let mut slopes = Vec::with_capacity(n * (n - 1) / 2);
    for i in 0..n {
        for j in (i + 1)..n {
            let dt = xs[j] - xs[i];
            if dt.abs() > 1e-9 {
                slopes.push((ys[j] - ys[i]) / dt);
            }
        }
    }
    if slopes.is_empty() {
        return None;
    }
    slopes.sort_by(|a, b| a.total_cmp(b));
    let mid = slopes.len() / 2;
    if slopes.len() % 2 == 1 {
        Some(slopes[mid])
    } else {
        Some(0.5 * (slopes[mid - 1] + slopes[mid]))
    }
}

fn median_f64(vals: &mut [f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        0.5 * (vals[mid - 1] + vals[mid])
    }
}

/// Runs full historical constant trend, OLS + Theil-Sen drift, step-jump, forecast,
/// and thermal analysis on a slice of `CalCheckHistoryRow` for one calibrator S/N.
pub fn analyze_calcheck_history(
    model: &str,
    serial: &str,
    dataset_label: &str,
    rows: &[CalCheckHistoryRow],
) -> DeepCalAnalysisReport {
    let mut grouped: BTreeMap<String, Vec<(f64, &CalCheckHistoryRow)>> = BTreeMap::new();
    let mut unique_snaps: BTreeMap<String, f64> = BTreeMap::new();

    for (idx, r) in rows.iter().enumerate() {
        if !r.shift_ppm_or_val.is_finite() {
            continue;
        }
        let t_sec = parse_timestamp_secs(&r.captured_at_utc, idx);
        unique_snaps
            .entry(r.captured_at_utc.clone())
            .or_insert(t_sec);
        grouped
            .entry(r.constant_or_range.trim().to_string())
            .or_default()
            .push((t_sec, r));
    }

    let mut snap_vec: Vec<(String, f64)> = unique_snaps.into_iter().collect();
    snap_vec.sort_by(|a, b| a.1.total_cmp(&b.1));
    let snapshot_timestamps: Vec<String> = snap_vec.into_iter().map(|(s, _)| s).collect();

    let mut series = Vec::with_capacity(grouped.len());
    let mut total_step_jumps = 0usize;
    let mut max_abs_drift: Option<f64> = None;
    let mut worst_drifting: Option<String> = None;

    for (const_name, mut pts_raw) in grouped {
        pts_raw.sort_by(|a, b| a.0.total_cmp(&b.0));
        let t0 = pts_raw.first().map(|p| p.0).unwrap_or(0.0);
        let points: Vec<ConstantTrendPoint> = pts_raw
            .iter()
            .map(|(t_sec, r)| ConstantTrendPoint {
                timestamp_utc: r.captured_at_utc.clone(),
                epoch_secs: *t_sec,
                elapsed_days: (*t_sec - t0) / 86_400.0,
                shift_ppm: r.shift_ppm_or_val,
                cal_temp_c: (r.cal_temp_c.is_finite() && r.cal_temp_c > 0.0 && r.cal_temp_c < 80.0)
                    .then_some(r.cal_temp_c),
                cal_days: r.cal_days,
            })
            .collect();

        let n = points.len();
        let ys: Vec<f64> = points.iter().map(|p| p.shift_ppm).collect();
        let xs: Vec<f64> = points.iter().map(|p| p.elapsed_days).collect();
        let min_v = ys.iter().copied().fold(f64::INFINITY, f64::min);
        let max_v = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean_v = ys.iter().sum::<f64>() / (n.max(1) as f64);
        let stdev_v = if n >= 2 {
            let var = ys.iter().map(|y| (y - mean_v).powi(2)).sum::<f64>() / ((n - 1) as f64);
            var.sqrt()
        } else {
            0.0
        };
        let latest_v = ys.last().copied().unwrap_or(0.0);
        let span_days = xs.last().copied().unwrap_or(0.0);

        let (ols_slope, ols_intercept, ols_r2) = match compute_ols(&xs, &ys) {
            Some((s, i, r2)) => (Some(s), Some(i), Some(r2)),
            None => (None, None, None),
        };
        let theil_sen_slope = compute_theil_sen_slope(&xs, &ys);

        // Step-jump detection using robust MAD of first differences (floor 5.0 ppm)
        let mut step_jumps = Vec::new();
        if n >= 3 {
            let diffs: Vec<f64> = ys.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
            let mut abs_diffs = diffs.clone();
            let med = median_f64(&mut abs_diffs);
            let mut mad_vals: Vec<f64> = diffs.iter().map(|d| (d - med).abs()).collect();
            let mad = median_f64(&mut mad_vals) * 1.4826;
            let threshold = (med + 4.0 * mad).max(5.0);
            for (i, w) in ys.windows(2).enumerate() {
                let delta = w[1] - w[0];
                if delta.abs() > threshold {
                    step_jumps.push(CalStepJumpEvent {
                        point_index: i + 1,
                        timestamp_utc: points[i + 1].timestamp_utc.clone(),
                        prev_ppm: w[0],
                        new_ppm: w[1],
                        delta_ppm: delta,
                        threshold_ppm: threshold,
                    });
                }
            }
        }
        total_step_jumps += step_jumps.len();

        // Drift forecasts using Theil-Sen when >= 3 points, else OLS
        let active_slope = if n >= 3 {
            theil_sen_slope.or(ols_slope)
        } else {
            ols_slope
        };
        let (f30, f90, f180, f365) = match active_slope {
            Some(s) if span_days > 0.01 => (
                Some(latest_v + s * 30.0),
                Some(latest_v + s * 90.0),
                Some(latest_v + s * 180.0),
                Some(latest_v + s * 365.0),
            ),
            _ => (None, None, None, None),
        };

        if let Some(s) = active_slope {
            let abs_s = s.abs();
            if max_abs_drift.map_or(true, |cur| abs_s > cur) {
                max_abs_drift = Some(abs_s);
                worst_drifting = Some(const_name.clone());
            }
        }

        // Thermal correlation (shift vs cal_temp_c)
        let temp_pairs: Vec<(f64, f64)> = points
            .iter()
            .filter_map(|p| p.cal_temp_c.map(|t| (t, p.shift_ppm)))
            .collect();
        let (tempco, tempco_r2) = if temp_pairs.len() >= 3 {
            let tmin = temp_pairs.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
            let tmax = temp_pairs
                .iter()
                .map(|p| p.0)
                .fold(f64::NEG_INFINITY, f64::max);
            if tmax - tmin >= 0.2 {
                let tx: Vec<f64> = temp_pairs.iter().map(|p| p.0).collect();
                let ty: Vec<f64> = temp_pairs.iter().map(|p| p.1).collect();
                match compute_ols(&tx, &ty) {
                    Some((sl, _, r2)) => (Some(sl), Some(r2)),
                    None => (None, None),
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        series.push(ConstantSeriesAnalysis {
            function_group: classify_constant_group(&const_name).to_string(),
            constant_name: const_name,
            points,
            sample_count: n,
            span_days,
            latest_shift_ppm: latest_v,
            min_shift_ppm: min_v,
            max_shift_ppm: max_v,
            peak_to_peak_ppm: max_v - min_v,
            mean_shift_ppm: mean_v,
            stdev_ppm: stdev_v,
            ols_slope_ppm_per_day: ols_slope,
            ols_intercept_ppm: ols_intercept,
            ols_r2,
            theil_sen_slope_ppm_per_day: theil_sen_slope,
            step_jumps,
            forecast_30d_ppm: f30,
            forecast_90d_ppm: f90,
            forecast_180d_ppm: f180,
            forecast_365d_ppm: f365,
            tempco_ppm_per_c: tempco,
            tempco_r2,
        });
    }

    DeepCalAnalysisReport {
        model: model.to_string(),
        serial: serial.to_string(),
        dataset_label: dataset_label.to_string(),
        generated_at_utc: Utc::now().to_rfc3339(),
        total_rows: rows.len(),
        snapshot_timestamps,
        series,
        total_step_jumps,
        max_abs_drift_ppm_per_day: max_abs_drift,
        worst_drifting_constant: worst_drifting,
    }
}

// ============================================================================
// A/B Comparison Studio (Same-Instrument Time A/B & Cross-Instrument S/N A/B)
// ============================================================================

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AbComparisonMode {
    SameInstrumentTime,
    CrossInstrumentSerial,
}

impl AbComparisonMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::SameInstrumentTime => "Same-Instrument Time A/B",
            Self::CrossInstrumentSerial => "Cross-Instrument S/N A/B",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AbDeltaStatus {
    Matched,
    Improved,
    Degraded,
    StepAlert,
    OnlyInA,
    OnlyInB,
}

impl AbDeltaStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Matched => "Stable",
            Self::Improved => "Improved",
            Self::Degraded => "Shifted",
            Self::StepAlert => "ALERT (>10 ppm)",
            Self::OnlyInA => "Only in A",
            Self::OnlyInB => "Only in B",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AbConstantDeltaRow {
    pub constant_name: String,
    pub function_group: String,
    pub value_a_ppm: Option<f64>,
    pub value_b_ppm: Option<f64>,
    pub delta_b_minus_a_ppm: Option<f64>,
    pub elapsed_days_a_to_b: Option<f64>,
    pub implied_rate_ppm_per_day: Option<f64>,
    pub status: AbDeltaStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AbComparisonReport {
    pub mode: AbComparisonMode,
    pub label_a: String,
    pub label_b: String,
    pub generated_at_utc: String,
    pub rows: Vec<AbConstantDeltaRow>,
    pub matched_count: usize,
    pub alert_count: usize,
    pub mean_abs_delta_ppm: Option<f64>,
    pub max_abs_delta_ppm: Option<f64>,
    pub worst_constant: Option<String>,
}

/// Computes an A/B comparison between two sets of `CalCheckHistoryRow` (either two
/// timestamps from the same instrument S/N, or latest snapshots from two different S/Ns).
/// If a set contains multiple timestamps per constant, the latest point per constant is used.
pub fn compute_ab_comparison(
    mode: AbComparisonMode,
    label_a: &str,
    rows_a: &[CalCheckHistoryRow],
    label_b: &str,
    rows_b: &[CalCheckHistoryRow],
) -> AbComparisonReport {
    let collapse_latest = |rows: &[CalCheckHistoryRow]| -> BTreeMap<String, (f64, f64)> {
        let mut map: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        for (i, r) in rows.iter().enumerate() {
            if !r.shift_ppm_or_val.is_finite() {
                continue;
            }
            let t = parse_timestamp_secs(&r.captured_at_utc, i);
            let key = r.constant_or_range.trim().to_string();
            match map.get(&key) {
                Some(&(prev_t, _)) if prev_t > t => {}
                _ => {
                    map.insert(key, (t, r.shift_ppm_or_val));
                }
            }
        }
        map
    };

    let map_a = collapse_latest(rows_a);
    let map_b = collapse_latest(rows_b);

    let mut all_keys: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    all_keys.extend(map_a.keys().cloned());
    all_keys.extend(map_b.keys().cloned());

    let mut out_rows = Vec::with_capacity(all_keys.len());
    let mut matched = 0usize;
    let mut alerts = 0usize;
    let mut sum_abs = 0.0;
    let mut max_abs: Option<f64> = None;
    let mut worst_const: Option<String> = None;

    for key in all_keys {
        let a = map_a.get(&key).copied();
        let b = map_b.get(&key).copied();
        let (delta, elapsed_days, rate, status) = match (a, b) {
            (Some((ta, va)), Some((tb, vb))) => {
                let d = vb - va;
                let dt_days = (tb - ta) / 86_400.0;
                let elapsed = (dt_days.abs() > 1e-6).then_some(dt_days);
                let rate = elapsed.map(|dt| d / dt);
                matched += 1;
                sum_abs += d.abs();
                if max_abs.map_or(true, |cur| d.abs() > cur) {
                    max_abs = Some(d.abs());
                    worst_const = Some(key.clone());
                }
                let st = if d.abs() > 10.0 {
                    alerts += 1;
                    AbDeltaStatus::StepAlert
                } else if vb.abs() + 0.5 < va.abs() {
                    AbDeltaStatus::Improved
                } else if d.abs() > 1.0 {
                    AbDeltaStatus::Degraded
                } else {
                    AbDeltaStatus::Matched
                };
                (Some(d), elapsed, rate, st)
            }
            (Some(_), None) => (None, None, None, AbDeltaStatus::OnlyInA),
            (None, Some(_)) => (None, None, None, AbDeltaStatus::OnlyInB),
            (None, None) => continue,
        };
        out_rows.push(AbConstantDeltaRow {
            function_group: classify_constant_group(&key).to_string(),
            constant_name: key,
            value_a_ppm: a.map(|x| x.1),
            value_b_ppm: b.map(|x| x.1),
            delta_b_minus_a_ppm: delta,
            elapsed_days_a_to_b: elapsed_days,
            implied_rate_ppm_per_day: rate,
            status,
        });
    }

    AbComparisonReport {
        mode,
        label_a: label_a.to_string(),
        label_b: label_b.to_string(),
        generated_at_utc: Utc::now().to_rfc3339(),
        rows: out_rows,
        matched_count: matched,
        alert_count: alerts,
        mean_abs_delta_ppm: (matched > 0).then_some(sum_abs / matched as f64),
        max_abs_delta_ppm: max_abs,
        worst_constant: worst_const,
    }
}

// ============================================================================
// CSV & PDF Report Exports
// ============================================================================

/// Exports the Deep CalCheck / CalReport historical trend & drift summary to CSV.
pub fn export_deep_analysis_csv(report: &DeepCalAnalysisReport, path: &Path) -> Result<(), String> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let f = File::create(path).map_err(|e| format!("Failed creating {}: {e}", path.display()))?;
    let mut w = BufWriter::new(f);
    writeln!(
        w,
        "constant,group,samples,span_days,latest_ppm,min_ppm,max_ppm,pk_pk_ppm,ols_ppm_per_day,ols_r2,theil_sen_ppm_per_day,step_jumps,forecast_30d_ppm,forecast_90d_ppm,forecast_180d_ppm,forecast_365d_ppm,tempco_ppm_per_c"
    )
    .map_err(|e| e.to_string())?;
    let fmt_opt = |v: Option<f64>| v.map(|x| format!("{x:.4}")).unwrap_or_default();
    for s in &report.series {
        writeln!(
            w,
            "\"{}\",{},{},{:.2},{:.4},{:.4},{:.4},{:.4},{},{},{},{},{},{},{},{},{}",
            s.constant_name.replace('"', "\"\""),
            s.function_group,
            s.sample_count,
            s.span_days,
            s.latest_shift_ppm,
            s.min_shift_ppm,
            s.max_shift_ppm,
            s.peak_to_peak_ppm,
            fmt_opt(s.ols_slope_ppm_per_day),
            fmt_opt(s.ols_r2),
            fmt_opt(s.theil_sen_slope_ppm_per_day),
            s.step_jumps.len(),
            fmt_opt(s.forecast_30d_ppm),
            fmt_opt(s.forecast_90d_ppm),
            fmt_opt(s.forecast_180d_ppm),
            fmt_opt(s.forecast_365d_ppm),
            fmt_opt(s.tempco_ppm_per_c),
        )
        .map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())
}

/// Exports an A/B Comparison Studio table to CSV.
pub fn export_ab_comparison_csv(ab: &AbComparisonReport, path: &Path) -> Result<(), String> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let f = File::create(path).map_err(|e| format!("Failed creating {}: {e}", path.display()))?;
    let mut w = BufWriter::new(f);
    writeln!(
        w,
        "constant,group,value_a_ppm,value_b_ppm,delta_b_minus_a_ppm,elapsed_days,implied_rate_ppm_per_day,status"
    )
    .map_err(|e| e.to_string())?;
    let fmt_opt = |v: Option<f64>| v.map(|x| format!("{x:.4}")).unwrap_or_default();
    for r in &ab.rows {
        writeln!(
            w,
            "\"{}\",{},{},{},{},{},{},{}",
            r.constant_name.replace('"', "\"\""),
            r.function_group,
            fmt_opt(r.value_a_ppm),
            fmt_opt(r.value_b_ppm),
            fmt_opt(r.delta_b_minus_a_ppm),
            fmt_opt(r.elapsed_days_a_to_b),
            fmt_opt(r.implied_rate_ppm_per_day),
            r.status.label(),
        )
        .map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())
}

/// Generates a full multi-page A4 landscape vector PDF report summarizing the Deep CalCheck /
/// CalReport historical trend analysis (with vector charts and all constants paginated) and
/// optional A/B comparison results (with delta bar chart and all rows paginated).
pub fn write_deep_cal_pdf_report(
    report: &DeepCalAnalysisReport,
    ab_opt: Option<&AbComparisonReport>,
    path: &Path,
) -> Result<(), String> {
    use printpdf::{Color, Line, Point, Rgb};

    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let title = format!(
        "Pandora Deep Cal Analyzer - {} S/N {}",
        report.model, report.serial
    );
    let (doc, page1, layer1) = PdfDocument::new(&title, Mm(297.0), Mm(210.0), "Charts");
    let font = doc
        .add_builtin_font(BuiltinFont::Helvetica)
        .map_err(|e| e.to_string())?;
    let font_bold = doc
        .add_builtin_font(BuiltinFont::HelveticaBold)
        .map_err(|e| e.to_string())?;

    let rgb = |r: f32, g: f32, b: f32| Color::Rgb(Rgb::new(r, g, b, None));
    let draw_seg = |layer: &printpdf::PdfLayerReference,
                    x1: f32,
                    y1: f32,
                    x2: f32,
                    y2: f32,
                    col: Color,
                    thick: f32| {
        layer.set_outline_color(col);
        layer.set_outline_thickness(thick);
        layer.add_line(Line {
            points: vec![
                (Point::new(Mm(x1), Mm(y1)), false),
                (Point::new(Mm(x2), Mm(y2)), false),
            ],
            is_closed: false,
        });
    };
    let draw_rect =
        |layer: &printpdf::PdfLayerReference, x: f32, y: f32, w: f32, h: f32, fill: Color| {
            layer.set_fill_color(fill);
            layer.set_outline_thickness(0.0);
            layer.add_polygon(printpdf::Polygon {
                rings: vec![vec![
                    (Point::new(Mm(x), Mm(y)), false),
                    (Point::new(Mm(x + w), Mm(y)), false),
                    (Point::new(Mm(x + w), Mm(y + h)), false),
                    (Point::new(Mm(x), Mm(y + h)), false),
                ]],
                mode: printpdf::path::PaintMode::Fill,
                winding_order: printpdf::path::WindingOrder::NonZero,
            });
        };

    let palette: [(f32, f32, f32); 10] = [
        (0.12, 0.47, 0.71),
        (0.95, 0.50, 0.05),
        (0.17, 0.63, 0.17),
        (0.84, 0.15, 0.16),
        (0.58, 0.40, 0.74),
        (0.55, 0.34, 0.29),
        (0.89, 0.47, 0.76),
        (0.09, 0.75, 0.81),
        (0.74, 0.74, 0.13),
        (0.35, 0.45, 0.60),
    ];

    let subtitle = format!(
        "Dataset: {} | Snapshots: {} | Constants: {} | Step-Jumps: {} | Generated: {}",
        report.dataset_label,
        report.snapshot_timestamps.len(),
        report.series.len(),
        report.total_step_jumps,
        report.generated_at_utc
    );

    // --- Page 1: Executive Summary & Vector Graphs ---
    let layer = doc.get_page(page1).get_layer(layer1);
    layer.set_fill_color(rgb(0.08, 0.10, 0.14));
    layer.use_text(&title, 14.0, Mm(14.0), Mm(196.0), &font_bold);
    layer.set_fill_color(rgb(0.30, 0.34, 0.40));
    layer.use_text(&subtitle, 8.8, Mm(14.0), Mm(189.0), &font);

    // Chart Box: (x: 24..282 mm, y: 74..176 mm)
    let cx0 = 24.0_f32;
    let cx1 = 282.0_f32;
    let cy0 = 74.0_f32;
    let cy1 = 176.0_f32;
    draw_rect(&layer, cx0, cy0, cx1 - cx0, cy1 - cy0, rgb(0.98, 0.99, 1.0));
    draw_seg(&layer, cx0, cy0, cx1, cy0, rgb(0.55, 0.60, 0.66), 0.7);
    draw_seg(&layer, cx0, cy0, cx0, cy1, rgb(0.55, 0.60, 0.66), 0.7);
    draw_seg(&layer, cx1, cy0, cx1, cy1, rgb(0.82, 0.85, 0.88), 0.4);
    draw_seg(&layer, cx0, cy1, cx1, cy1, rgb(0.82, 0.85, 0.88), 0.4);

    let multi_snap = report.series.iter().any(|s| s.points.len() >= 2);
    if multi_snap {
        layer.set_fill_color(rgb(0.10, 0.14, 0.20));
        layer.use_text(
            "Historical Constant Shift Trends (Top 10 by Peak-to-Peak / |Shift|, ppm vs Elapsed Days)",
            10.0,
            Mm(cx0),
            Mm(cy1 + 3.5),
            &font_bold,
        );
        let mut ranked: Vec<&ConstantSeriesAnalysis> = report.series.iter().collect();
        ranked.sort_by(|a, b| {
            let sa = a.peak_to_peak_ppm.max(a.latest_shift_ppm.abs());
            let sb = b.peak_to_peak_ppm.max(b.latest_shift_ppm.abs());
            sb.total_cmp(&sa)
        });
        let top: Vec<&ConstantSeriesAnalysis> = ranked.into_iter().take(10).collect();

        let mut x_max = 1.0_f64;
        let mut y_min = -1.0_f64;
        let mut y_max = 1.0_f64;
        for s in &top {
            for p in &s.points {
                if p.elapsed_days.is_finite() {
                    x_max = x_max.max(p.elapsed_days);
                }
                if p.shift_ppm.is_finite() {
                    y_min = y_min.min(p.shift_ppm);
                    y_max = y_max.max(p.shift_ppm);
                }
            }
        }
        let y_pad = ((y_max - y_min) * 0.12).max(0.5);
        y_min -= y_pad;
        y_max += y_pad;
        let map_x = |d: f64| cx0 + ((d / x_max.max(1e-6)) as f32).clamp(0.0, 1.0) * (cx1 - cx0);
        let map_y = |v: f64| {
            cy0 + (((v - y_min) / (y_max - y_min).max(1e-9)) as f32).clamp(0.0, 1.0) * (cy1 - cy0)
        };

        let y_tick_step = (y_max - y_min).abs() / 4.0;
        let mut y_dec = if y_tick_step.is_finite() && y_tick_step > 0.0 {
            (-y_tick_step.log10().floor()).clamp(0.0, 5.0) as usize
        } else {
            2
        };
        let y_scale = 10.0_f64.powi(y_dec as i32);
        if ((y_tick_step * y_scale) - (y_tick_step * y_scale).round()).abs() > 0.05 && y_dec < 5 {
            y_dec += 1;
        }
        for tick in 0..=4 {
            let frac = tick as f32 / 4.0;
            let ty = cy0 + frac * (cy1 - cy0);
            let val = y_min + f64::from(frac) * (y_max - y_min);
            draw_seg(&layer, cx0, ty, cx1, ty, rgb(0.88, 0.90, 0.93), 0.35);
            layer.set_fill_color(rgb(0.30, 0.34, 0.40));
            layer.use_text(format!("{val:+.y_dec$}"), 7.0, Mm(6.0), Mm(ty - 1.0), &font);
        }
        if y_min < 0.0 && y_max > 0.0 {
            let y0 = map_y(0.0);
            draw_seg(&layer, cx0, y0, cx1, y0, rgb(0.45, 0.48, 0.52), 0.65);
        }
        for tick in 0..=4 {
            let frac = tick as f32 / 4.0;
            let tx = cx0 + frac * (cx1 - cx0);
            let dval = f64::from(frac) * x_max;
            layer.set_fill_color(rgb(0.30, 0.34, 0.40));
            layer.use_text(
                format!("{dval:.1}d"),
                7.0,
                Mm(tx - 3.0),
                Mm(cy0 - 4.5),
                &font,
            );
        }

        for (idx, s) in top.iter().enumerate() {
            let (cr, cg, cb) = palette[idx % palette.len()];
            let col = rgb(cr, cg, cb);
            for w in s.points.windows(2) {
                let x1 = map_x(w[0].elapsed_days);
                let y1 = map_y(w[0].shift_ppm);
                let x2 = map_x(w[1].elapsed_days);
                let y2 = map_y(w[1].shift_ppm);
                draw_seg(&layer, x1, y1, x2, y2, col.clone(), 1.1);
            }
            for p in &s.points {
                let px = map_x(p.elapsed_days);
                let py = map_y(p.shift_ppm);
                draw_rect(&layer, px - 0.7, py - 0.7, 1.4, 1.4, col.clone());
            }
        }

        // Legend under chart (2 rows x 5 columns)
        layer.set_fill_color(rgb(0.15, 0.18, 0.24));
        layer.use_text("Legend:", 8.0, Mm(14.0), Mm(62.0), &font_bold);
        for (idx, s) in top.iter().enumerate() {
            let (cr, cg, cb) = palette[idx % palette.len()];
            let lx = 28.0 + (idx % 5) as f32 * 52.0;
            let ly = 62.0 - (idx / 5) as f32 * 6.0;
            draw_rect(&layer, lx, ly + 0.5, 4.0, 2.0, rgb(cr, cg, cb));
            let lbl: String = s.constant_name.chars().take(20).collect();
            layer.set_fill_color(rgb(0.12, 0.14, 0.18));
            layer.use_text(&lbl, 7.2, Mm(lx + 5.2), Mm(ly), &font);
        }
    } else {
        // Single-snapshot visual bar chart: Top 20 constants by |Latest Shift| (or first 20 if all 0)
        layer.set_fill_color(rgb(0.10, 0.14, 0.20));
        layer.use_text(
            "Latest Snapshot Shift Overview (Top 20 Constants by |Shift| ppm — Full Table Follows)",
            10.0,
            Mm(cx0),
            Mm(cy1 + 3.5),
            &font_bold,
        );
        let mut ranked: Vec<&ConstantSeriesAnalysis> = report.series.iter().collect();
        ranked.sort_by(|a, b| {
            b.latest_shift_ppm
                .abs()
                .total_cmp(&a.latest_shift_ppm.abs())
                .then_with(|| a.constant_name.cmp(&b.constant_name))
        });
        let top: Vec<&ConstantSeriesAnalysis> = ranked.into_iter().take(20).collect();
        let max_abs = top
            .iter()
            .map(|s| s.latest_shift_ppm.abs())
            .fold(1.0_f64, f64::max)
            * 1.15;
        let map_y =
            |v: f64| cy0 + (((v + max_abs) / (2.0 * max_abs)) as f32).clamp(0.0, 1.0) * (cy1 - cy0);
        let y0 = map_y(0.0);
        let y_tick_step = (2.0 * max_abs).abs() / 4.0;
        let mut y_dec = if y_tick_step.is_finite() && y_tick_step > 0.0 {
            (-y_tick_step.log10().floor()).clamp(0.0, 5.0) as usize
        } else {
            2
        };
        let y_scale = 10.0_f64.powi(y_dec as i32);
        if ((y_tick_step * y_scale) - (y_tick_step * y_scale).round()).abs() > 0.05 && y_dec < 5 {
            y_dec += 1;
        }
        for tick in 0..=4 {
            let frac = tick as f32 / 4.0;
            let ty = cy0 + frac * (cy1 - cy0);
            let val = -max_abs + f64::from(frac) * (2.0 * max_abs);
            draw_seg(&layer, cx0, ty, cx1, ty, rgb(0.88, 0.90, 0.93), 0.35);
            layer.set_fill_color(rgb(0.30, 0.34, 0.40));
            layer.use_text(format!("{val:+.y_dec$}"), 7.0, Mm(6.0), Mm(ty - 1.0), &font);
        }
        draw_seg(&layer, cx0, y0, cx1, y0, rgb(0.40, 0.44, 0.50), 0.7);
        let n = top.len().max(1) as f32;
        let slot_w = (cx1 - cx0) / n;
        let bar_w = (slot_w * 0.62).max(2.0);
        for (i, s) in top.iter().enumerate() {
            let bx = cx0 + i as f32 * slot_w + (slot_w - bar_w) * 0.5;
            let by = map_y(s.latest_shift_ppm);
            let (y_lo, bh) = if by >= y0 {
                (y0, (by - y0).max(0.6))
            } else {
                (by, (y0 - by).max(0.6))
            };
            let col = if s.latest_shift_ppm.abs() > 10.0 {
                rgb(0.84, 0.15, 0.16)
            } else {
                rgb(0.12, 0.47, 0.71)
            };
            draw_rect(&layer, bx, y_lo, bar_w, bh, col);
            let short: String = s.constant_name.chars().take(8).collect();
            layer.set_fill_color(rgb(0.20, 0.24, 0.30));
            layer.use_text(&short, 5.8, Mm(bx), Mm(cy0 - 4.2), &font);
        }
        // Function group summary strip under chart
        let mut group_counts: BTreeMap<&str, usize> = BTreeMap::new();
        for s in &report.series {
            *group_counts.entry(s.function_group.as_str()).or_insert(0) += 1;
        }
        let summary_line: String = group_counts
            .iter()
            .map(|(g, c)| format!("{g}: {c}"))
            .collect::<Vec<_>>()
            .join("   |   ");
        layer.set_fill_color(rgb(0.15, 0.18, 0.24));
        layer.use_text(
            format!(
                "Included Function Groups ({} total): {summary_line}",
                report.series.len()
            ),
            8.0,
            Mm(14.0),
            Mm(60.0),
            &font_bold,
        );
    }

    // --- Paginated Full Constant Table (ALL points, zero truncation) ---
    let fmt_opt = |v: Option<f64>| {
        v.map(|x| format!("{x:+.3}"))
            .unwrap_or_else(|| "   -  ".to_string())
    };
    let rows_per_page = 34usize;
    let total_table_pages = report.series.len().max(1).div_ceil(rows_per_page);
    for p_idx in 0..total_table_pages {
        let (p, l) = doc.add_page(
            Mm(297.0),
            Mm(210.0),
            format!("Constants Page {}", p_idx + 1),
        );
        let t_layer = doc.get_page(p).get_layer(l);
        t_layer.set_fill_color(rgb(0.08, 0.10, 0.14));
        t_layer.use_text(
            format!(
                "{title} — All Constants ({}/{})",
                p_idx + 1,
                total_table_pages
            ),
            11.5,
            Mm(14.0),
            Mm(196.0),
            &font_bold,
        );
        t_layer.set_fill_color(rgb(0.30, 0.34, 0.40));
        t_layer.use_text(&subtitle, 8.2, Mm(14.0), Mm(190.0), &font);

        draw_rect(&t_layer, 12.0, 180.5, 273.0, 5.5, rgb(0.16, 0.21, 0.28));
        t_layer.set_fill_color(rgb(1.0, 1.0, 1.0));
        t_layer.use_text(
            "Constant                     Grp     N    Latest(ppm)   Pk-Pk    Theil-Sen(/d)     30d       90d      365d    Jumps",
            8.0,
            Mm(14.0),
            Mm(182.0),
            &font_bold,
        );

        let start = p_idx * rows_per_page;
        let end = (start + rows_per_page).min(report.series.len());
        let mut y = 175.0_f32;
        for (offset, s) in report.series[start..end].iter().enumerate() {
            if offset % 2 == 1 {
                draw_rect(&t_layer, 12.0, y - 1.2, 273.0, 4.8, rgb(0.95, 0.96, 0.98));
            }
            let name_trunc: String = s.constant_name.chars().take(26).collect();
            let line = format!(
                "{:<27} {:<5} {:>4} {:>+11.3} {:>8.3} {:>13} {:>9} {:>9} {:>9} {:>5}",
                name_trunc,
                s.function_group,
                s.sample_count,
                s.latest_shift_ppm,
                s.peak_to_peak_ppm,
                fmt_opt(s.theil_sen_slope_ppm_per_day),
                fmt_opt(s.forecast_30d_ppm),
                fmt_opt(s.forecast_90d_ppm),
                fmt_opt(s.forecast_365d_ppm),
                s.step_jumps.len(),
            );
            t_layer.set_fill_color(rgb(0.10, 0.12, 0.16));
            t_layer.use_text(&line, 7.6, Mm(14.0), Mm(y), &font);
            y -= 4.9;
        }
    }

    // --- Optional A/B Comparison Studio (Delta Bar Chart + Paginated ALL Rows) ---
    if let Some(ab) = ab_opt {
        let ab_rows_per_page = 34usize;
        let total_ab_pages = ab.rows.len().max(1).div_ceil(ab_rows_per_page);

        // Chart page for A/B Deltas
        let (pc, lc) = doc.add_page(Mm(297.0), Mm(210.0), "AB Delta Chart");
        let cl = doc.get_page(pc).get_layer(lc);
        cl.set_fill_color(rgb(0.08, 0.10, 0.14));
        cl.use_text(
            format!(
                "A/B Comparison Studio ({}) — A: {}  vs  B: {}",
                ab.mode.label(),
                ab.label_a,
                ab.label_b
            ),
            11.5,
            Mm(14.0),
            Mm(196.0),
            &font_bold,
        );
        let mut ab_ranked: Vec<&AbConstantDeltaRow> = ab
            .rows
            .iter()
            .filter(|r| r.delta_b_minus_a_ppm.is_some())
            .collect();
        ab_ranked.sort_by(|a, b| {
            b.delta_b_minus_a_ppm
                .unwrap_or(0.0)
                .abs()
                .total_cmp(&a.delta_b_minus_a_ppm.unwrap_or(0.0).abs())
        });
        let ab_top: Vec<&AbConstantDeltaRow> = ab_ranked.into_iter().take(20).collect();
        draw_rect(&cl, cx0, cy0, cx1 - cx0, cy1 - cy0, rgb(0.98, 0.99, 1.0));
        draw_seg(&cl, cx0, cy0, cx1, cy0, rgb(0.55, 0.60, 0.66), 0.7);
        draw_seg(&cl, cx0, cy0, cx0, cy1, rgb(0.55, 0.60, 0.66), 0.7);
        let max_d = ab_top
            .iter()
            .filter_map(|r| r.delta_b_minus_a_ppm.map(f64::abs))
            .fold(1.0_f64, f64::max)
            * 1.15;
        let map_y =
            |v: f64| cy0 + (((v + max_d) / (2.0 * max_d)) as f32).clamp(0.0, 1.0) * (cy1 - cy0);
        let y0 = map_y(0.0);
        draw_seg(&cl, cx0, y0, cx1, y0, rgb(0.40, 0.44, 0.50), 0.7);
        let slot_w = (cx1 - cx0) / (ab_top.len().max(1) as f32);
        let bar_w = (slot_w * 0.62).max(2.0);
        for (i, r) in ab_top.iter().enumerate() {
            let d = r.delta_b_minus_a_ppm.unwrap_or(0.0);
            let bx = cx0 + i as f32 * slot_w + (slot_w - bar_w) * 0.5;
            let by = map_y(d);
            let (y_lo, bh) = if by >= y0 {
                (y0, (by - y0).max(0.6))
            } else {
                (by, (y0 - by).max(0.6))
            };
            let col = match r.status {
                AbDeltaStatus::StepAlert => rgb(0.84, 0.15, 0.16),
                AbDeltaStatus::Improved => rgb(0.17, 0.63, 0.17),
                AbDeltaStatus::Degraded => rgb(0.85, 0.47, 0.02),
                _ => rgb(0.12, 0.47, 0.71),
            };
            draw_rect(&cl, bx, y_lo, bar_w, bh, col);
            let short: String = r.constant_name.chars().take(8).collect();
            cl.set_fill_color(rgb(0.20, 0.24, 0.30));
            cl.use_text(&short, 5.8, Mm(bx), Mm(cy0 - 4.2), &font);
        }

        // Paginated A/B Table
        for p_idx in 0..total_ab_pages {
            let (p2, l2) =
                doc.add_page(Mm(297.0), Mm(210.0), format!("AB Comparison {}", p_idx + 1));
            let layer2 = doc.get_page(p2).get_layer(l2);
            layer2.set_fill_color(rgb(0.08, 0.10, 0.14));
            layer2.use_text(
                format!(
                    "A/B Comparison ({}/{}) — A: {}  vs  B: {}",
                    p_idx + 1,
                    total_ab_pages,
                    ab.label_a,
                    ab.label_b
                ),
                11.0,
                Mm(14.0),
                Mm(196.0),
                &font_bold,
            );
            draw_rect(&layer2, 12.0, 184.5, 273.0, 5.5, rgb(0.16, 0.21, 0.28));
            layer2.set_fill_color(rgb(1.0, 1.0, 1.0));
            layer2.use_text(
                "Constant                     Grp       A (ppm)      B (ppm)    Delta(B-A)    Rate(/d)    Status",
                8.0,
                Mm(14.0),
                Mm(186.0),
                &font_bold,
            );
            let start = p_idx * ab_rows_per_page;
            let end = (start + ab_rows_per_page).min(ab.rows.len());
            let mut y2 = 179.0_f32;
            for (offset, r) in ab.rows[start..end].iter().enumerate() {
                if offset % 2 == 1 {
                    draw_rect(&layer2, 12.0, y2 - 1.2, 273.0, 4.8, rgb(0.95, 0.96, 0.98));
                }
                let name_trunc: String = r.constant_name.chars().take(26).collect();
                let line = format!(
                    "{:<27} {:<5} {:>11} {:>11} {:>12} {:>11}    {}",
                    name_trunc,
                    r.function_group,
                    fmt_opt(r.value_a_ppm),
                    fmt_opt(r.value_b_ppm),
                    fmt_opt(r.delta_b_minus_a_ppm),
                    fmt_opt(r.implied_rate_ppm_per_day),
                    r.status.label(),
                );
                layer2.set_fill_color(rgb(0.10, 0.12, 0.16));
                layer2.use_text(&line, 7.6, Mm(14.0), Mm(y2), &font);
                y2 -= 4.9;
            }
        }
    }

    let file =
        File::create(path).map_err(|e| format!("Failed creating {}: {e}", path.display()))?;
    doc.save(&mut BufWriter::new(file))
        .map_err(|e| format!("PDF save failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_row(ts: &str, model: &str, sn: &str, c: &str, ppm: f64, temp: f64) -> CalCheckHistoryRow {
        CalCheckHistoryRow {
            captured_at_utc: ts.to_string(),
            model: model.to_string(),
            serial: sn.to_string(),
            firmware: "1.3".to_string(),
            cal_date: "2026-01-01".to_string(),
            zero_date: "2026-01-01".to_string(),
            cal_days: 30,
            cal_temp_c: temp,
            constant_or_range: c.to_string(),
            shift_ppm_or_val: ppm,
            fault_count: 0,
        }
    }

    #[test]
    fn sn_isolation_rejects_mismatched_serial_and_migrates_nondestructively() {
        assert!(verify_serial_match("7654321", "7654321").is_ok());
        assert!(verify_serial_match("7654321", "9999999").is_err());

        let tmp = std::env::temp_dir().join(format!(
            "pandora_sn_iso_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let _ = std::fs::create_dir_all(&tmp);
        let flat = tmp.join("calcheck_history.csv");
        let rows = [
            mk_row(
                "2026-01-01T00:00:00Z",
                "Fluke 5720A",
                "1001",
                "DCV 11V",
                1.2,
                23.0,
            ),
            mk_row(
                "2026-01-10T00:00:00Z",
                "Fluke 5720A",
                "2002",
                "DCV 11V",
                -2.5,
                23.2,
            ),
        ];
        // Write flat CSV manually
        std::fs::write(
            &flat,
            "captured_at_utc,model,serial,firmware,cal_date,zero_date,cal_days,cal_temp_c,constant_or_range,shift_ppm_or_val,fault_count\n\
             2026-01-01T00:00:00Z,Fluke 5720A,1001,1.3,2026-01-01,2026-01-01,30,23.0,DCV 11V,1.2,0\n\
             2026-01-10T00:00:00Z,Fluke 5720A,2002,1.3,2026-01-01,2026-01-01,30,23.2,DCV 11V,-2.5,0\n",
        )
        .unwrap();
        let migrated =
            migrate_flat_calcheck_csv_to_sn_store(&tmp, &flat, false, "5720A", "0").unwrap();
        assert_eq!(migrated.len(), 2);
        assert!(flat.exists(), "Original flat CSV must never be deleted");
        let stores = list_isolated_calibrator_stores(&tmp);
        assert_eq!(stores.len(), 2);
        // Attempt to append S/N 2002 row into S/N 1001 store must fail!
        assert!(
            append_rows_to_isolated_sn_store(&tmp, "Fluke 5720A", "1001", false, &rows[1..2])
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn deep_analyzer_computes_ols_theil_sen_step_jump_and_ab_delta() {
        let rows_a = vec![
            mk_row(
                "2026-01-01T00:00:00Z",
                "Fluke 5720A",
                "1001",
                "DCV 11V",
                1.0,
                22.0,
            ),
            mk_row(
                "2026-01-11T00:00:00Z",
                "Fluke 5720A",
                "1001",
                "DCV 11V",
                2.0,
                23.0,
            ),
            mk_row(
                "2026-01-21T00:00:00Z",
                "Fluke 5720A",
                "1001",
                "DCV 11V",
                3.0,
                24.0,
            ),
            mk_row(
                "2026-01-31T00:00:00Z",
                "Fluke 5720A",
                "1001",
                "DCV 11V",
                18.0,
                25.0,
            ),
        ];
        let rep = analyze_calcheck_history("Fluke 5720A", "1001", "CalCheck", &rows_a);
        assert_eq!(rep.series.len(), 1);
        let s = &rep.series[0];
        assert_eq!(s.step_jumps.len(), 1, "Must detect +15 ppm step jump");
        assert!(s.theil_sen_slope_ppm_per_day.unwrap() > 0.05);
        assert!(s.forecast_30d_ppm.is_some());
        assert!(s.tempco_ppm_per_c.is_some());

        let ab = compute_ab_comparison(
            AbComparisonMode::SameInstrumentTime,
            "Jan 01",
            &rows_a[0..1],
            "Jan 31",
            &rows_a[3..4],
        );
        assert_eq!(ab.matched_count, 1);
        assert_eq!(ab.alert_count, 1);
        assert!((ab.rows[0].delta_b_minus_a_ppm.unwrap() - 17.0).abs() < 1e-6);
    }

    #[test]
    fn deep_cal_pdf_export_paginates_all_constants_and_includes_charts() {
        let mut rows = Vec::new();
        for (i, grp) in ["ACI", "ACV", "DCV", "OHM"].iter().enumerate() {
            for j in 0..15 {
                let cname = format!("{grp} Range {j:02}");
                rows.push(mk_row(
                    "2026-01-01T00:00:00Z",
                    "Fluke 5720A",
                    "1002",
                    &cname,
                    (i as f64) * 0.5 + (j as f64) * 0.1,
                    23.0,
                ));
            }
        }
        let rep = analyze_calcheck_history("Fluke 5720A", "1002", "CalCheck", &rows);
        assert_eq!(rep.series.len(), 60);
        let tmp = std::env::temp_dir().join(format!(
            "pandora_deep_cal_pdf_test_{}.pdf",
            std::process::id()
        ));
        write_deep_cal_pdf_report(&rep, None, &tmp).expect("PDF export must succeed");
        let bytes = std::fs::read(&tmp).expect("read generated PDF");
        let text = String::from_utf8_lossy(&bytes);
        // 1 chart page + ceil(60 / 34) = 2 table pages => 3 pages total.
        assert!(
            text.contains("/Count 3"),
            "Expected 3-page PDF (1 chart page + 2 table pages for 60 constants)"
        );
        let _ = std::fs::remove_file(&tmp);
    }
}
