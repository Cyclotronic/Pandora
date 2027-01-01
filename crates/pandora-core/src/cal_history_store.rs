//! Expanded Deep CalCheck / CalReport Historical Analyzer, Per-S/N Dataset Isolation,
//! and Same-Instrument / Cross-Instrument A/B Comparison Studio (`Pandora-Calibration` 0.7.x).

use chrono::Utc;
use pandora_instruments::fluke5700::{load_calcheck_csv, CalCheckHistoryRow};
use serde::{Deserialize, Serialize};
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

pub fn update_sn_manifest(dir: &Path, model: &str, serial: &str) -> Result<(), String> {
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
