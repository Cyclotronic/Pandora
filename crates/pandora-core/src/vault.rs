//! Calibration Data Vault: SHA-256-verified backups, constant diffs, and guarded `SETCCO` restore.

use crate::protocol::{ConstantCategory, ConstantDiffRow, RestoreSummary, VaultComparison};
use crate::CalibratorBackupManifest;
use chrono::Utc;
use hex;
use pandora_instruments::fluke5700::{Fluke5700Driver, FlukeError};
use pandora_instruments::hp3458a::{Hp3458ADriver, Meter3458ABackup, MeterError};
use pandora_transport::WriteGateMode;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("Fluke driver error: {0}")]
    Fluke(#[from] FlukeError),
    #[error("3458A meter error: {0}")]
    Meter(#[from] MeterError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Backup integrity check failed: expected SHA-256 {expected}, computed {actual}")]
    IntegrityMismatch { expected: String, actual: String },
    #[error("{0}")]
    Schema(String),
    #[error("Safety policy refused restore: {0}")]
    RestoreRefused(String),
}

pub fn classify_constant_name(name: &str) -> ConstantCategory {
    let up = name.to_uppercase();
    if matches!(up.as_str(), "A6FJ" | "A6FK" | "A6FL") {
        ConstantCategory::ExternalArtifactRef
    } else if pandora_instruments::rom_tables::is_range_tweak_constant(&up) {
        ConstantCategory::RangeTweakTw
    } else if up.starts_with("WB") {
        ConstantCategory::Wideband
    } else if up.contains("5725") || up.starts_with("AB") {
        ConstantCategory::Boost5725A
    } else {
        ConstantCategory::Mainframe
    }
}

/// Computes an unkeyed SHA-256 digest of the manifest payload for accidental corruption/truncation
/// detection (not cryptographic tamper-resistance against an adversary with write access to the
/// backup file).
pub fn compute_manifest_sha256(manifest: &CalibratorBackupManifest) -> String {
    let norm_f64 = |v: f64| -> String {
        let clean = if v == 0.0 || !v.is_finite() { 0.0 } else { v };
        format!("{clean:+.13e}")
    };

    let mut hasher = Sha256::new();
    hasher.update(format!("schema={}\n", manifest.schema_version).as_bytes());
    hasher.update(format!("captured_at={}\n", manifest.captured_at.timestamp_millis()).as_bytes());
    hasher.update(format!("model={:?}\n", manifest.model).as_bytes());
    hasher.update(format!("serial={}\n", manifest.serial).as_bytes());
    hasher.update(format!("firmware={}\n", manifest.firmware).as_bytes());
    for opt in &manifest.options {
        hasher.update(format!("opt={opt}\n").as_bytes());
    }
    for (k, v) in &manifest.cal_dates {
        hasher.update(format!("date:{k}={v}\n").as_bytes());
    }
    for (k, &v) in &manifest.cal_temps_c {
        hasher.update(format!("temp:{k}={}\n", norm_f64(v)).as_bytes());
    }
    hasher.update(format!("interval={}\n", manifest.cal_interval_days).as_bytes());
    for (k, &v) in &manifest.active_constants {
        hasher.update(format!("active:{k}={}\n", norm_f64(v)).as_bytes());
    }
    for (k, &v) in &manifest.previous_constants {
        hasher.update(format!("prev:{k}={}\n", norm_f64(v)).as_bytes());
    }
    for (k, v) in &manifest.setup_parameters {
        hasher.update(format!("setup:{k}={v}\n").as_bytes());
    }
    if let Some(ref raw_sha) = manifest.raw_eeprom_bin_sha256 {
        hasher.update(format!("raw_eeprom={raw_sha}\n").as_bytes());
    }
    hex::encode(hasher.finalize())
}

pub fn capture_calibrator_backup(
    fluke: &mut Fluke5700Driver,
    output_dir: &Path,
) -> Result<(PathBuf, CalibratorBackupManifest), VaultError> {
    std::fs::create_dir_all(output_dir)?;
    let id_state = fluke.identify()?;
    let options = fluke.query_options()?;
    let meta = fluke.snapshot_metadata()?;
    let active_constants = fluke.read_constant_list("CAL")?;
    let previous_constants = fluke.read_constant_list("PREV")?;

    // Populate setup metadata directly from verified `snapshot_metadata()` queries rather than
    // calling `CAL_SLST? CAL` (which is Calibration Shift List, not setup parameters, and hangs
    // until timeout on real 5720A V1.8 hardware when no shift list is active).
    let mut setup_parameters = BTreeMap::new();
    setup_parameters.insert(
        "CAL_INTERVAL".to_string(),
        meta.cal_interval_days.to_string(),
    );
    setup_parameters.insert("SPEC_CONF".to_string(), meta.cal_confidence.clone());
    setup_parameters.insert("CUR_POST".to_string(), meta.cur_post.clone());
    setup_parameters.insert("EXTSENSE".to_string(), meta.ext_sense.to_string());
    setup_parameters.insert("EXTGUARD".to_string(), meta.ext_guard.to_string());
    setup_parameters.insert("ALL_DATE".to_string(), meta.cal_date_cal.clone());
    setup_parameters.insert("ZERO_DATE".to_string(), meta.cal_date_zero.clone());

    let mut cal_dates = BTreeMap::new();
    cal_dates.insert("CAL".to_string(), meta.cal_date_cal);
    cal_dates.insert("ZERO".to_string(), meta.cal_date_zero);

    let mut cal_temps_c = BTreeMap::new();
    if let Some(t) = meta.cal_temp_cal_c {
        cal_temps_c.insert("CAL".to_string(), t);
    }
    if let Some(t) = meta.cal_temp_zero_c {
        cal_temps_c.insert("ZERO".to_string(), t);
    }

    let mut manifest = CalibratorBackupManifest {
        schema_version: crate::record_upgrade::VAULT_SCHEMA_VERSION,
        captured_at: Utc::now(),
        model: id_state.model,
        serial: id_state.serial.clone(),
        firmware: id_state.firmware,
        options,
        cal_dates,
        cal_temps_c,
        cal_interval_days: meta.cal_interval_days,
        active_constants,
        previous_constants,
        setup_parameters,
        raw_eeprom_bin_sha256: None,
        payload_sha256: String::new(),
    };
    manifest.payload_sha256 = compute_manifest_sha256(&manifest);

    let sanitized_serial = id_state
        .serial
        .trim()
        .replace(|c: char| !c.is_alphanumeric(), "_");
    let timestamp_utc_compact = manifest.captured_at.format("%Y%m%dT%H%M%SZ").to_string();
    let filename = format!(
        "{}_{}.cal5700.json",
        sanitized_serial, timestamp_utc_compact
    );
    let path = output_dir.join(filename);

    let json_str = serde_json::to_string_pretty(&manifest)?;
    std::fs::write(&path, json_str)?;

    Ok((path, manifest))
}

pub fn load_calibrator_backup(path: &Path) -> Result<CalibratorBackupManifest, VaultError> {
    let json_str = std::fs::read_to_string(path)?;
    let raw: serde_json::Value = serde_json::from_str(&json_str)?;
    // A backup from a newer release is refused before anything else is checked. The digest below
    // covers the schema version, so a future step that changes a hashed field must also reseal
    // `payload_sha256` (see docs/RECORD-FORMATS.md).
    let (upgraded, _) = crate::record_upgrade::upgrade_vault_value(raw)
        .map_err(|e| VaultError::Schema(e.to_string()))?;
    let manifest: CalibratorBackupManifest = serde_json::from_value(upgraded)?;
    let actual = compute_manifest_sha256(&manifest);
    if !actual.eq_ignore_ascii_case(&manifest.payload_sha256) {
        return Err(VaultError::IntegrityMismatch {
            expected: manifest.payload_sha256,
            actual,
        });
    }
    Ok(manifest)
}

pub fn diff_constant_maps(
    left_label: &str,
    left: &BTreeMap<String, f64>,
    right_label: &str,
    right: &BTreeMap<String, f64>,
) -> VaultComparison {
    let mut names = BTreeSet::new();
    for k in left.keys() {
        names.insert(k.clone());
    }
    for k in right.keys() {
        names.insert(k.clone());
    }

    let mut rows = Vec::new();
    let mut changed_count = 0;

    for name in names {
        let id = pandora_instruments::rom_tables::lookup_object_by_name(&name).map(|d| d.id);
        let category = classify_constant_name(&name);

        let l = left.get(&name).copied();
        let r = right.get(&name).copied();

        let abs_delta = match (l, r) {
            (Some(lv), Some(rv)) => Some(lv - rv),
            _ => None,
        };

        let ppm_delta = match (l, r) {
            (Some(lv), Some(rv)) if rv.abs() > 1e-18 => Some(((lv - rv) / rv.abs()) * 1e6),
            _ => None,
        };

        let changed = match (l, r) {
            (Some(lv), Some(rv)) => (lv - rv).abs() > 1e-12 * rv.abs().max(1.0),
            _ => true,
        };

        if changed {
            changed_count += 1;
        }

        rows.push(ConstantDiffRow {
            id,
            name,
            category,
            left_value: l,
            right_value: r,
            abs_delta,
            ppm_delta,
            changed,
        });
    }

    rows.sort_by(|a, b| {
        a.id.unwrap_or(u16::MAX)
            .cmp(&b.id.unwrap_or(u16::MAX))
            .then_with(|| a.name.cmp(&b.name))
    });

    VaultComparison {
        left_label: left_label.to_string(),
        right_label: right_label.to_string(),
        total_compared: rows.len(),
        changed_count,
        rows,
    }
}

pub fn diff_manifest_active_vs_prev(manifest: &CalibratorBackupManifest) -> VaultComparison {
    diff_constant_maps(
        "Active EEPROM",
        &manifest.active_constants,
        "PREVIOUS Bank",
        &manifest.previous_constants,
    )
}

pub fn diff_manifest_active_vs_rom_defaults(
    manifest: &CalibratorBackupManifest,
) -> VaultComparison {
    let mut rom_defaults = BTreeMap::new();
    for desc in pandora_instruments::rom_tables::OBJECT_DESCRIPTORS {
        if pandora_instruments::rom_tables::is_cal_constant_id(desc.id) {
            if let Ok(v) = desc.rom_default.parse::<f64>() {
                rom_defaults.insert(desc.name.to_string(), v);
            }
        }
    }

    diff_constant_maps(
        "Active EEPROM",
        &manifest.active_constants,
        "ROM Defaults",
        &rom_defaults,
    )
}

pub fn restore_calibrator_backup_guarded<F>(
    fluke: &mut Fluke5700Driver,
    manifest: &CalibratorBackupManifest,
    output_dir: &Path,
    is_simulated_endpoint: bool,
    range_tweaks_only: bool,
    force_cross_serial: bool,
    mut on_progress: F,
) -> Result<RestoreSummary, VaultError>
where
    F: FnMut(usize, usize, &str),
{
    let actual_sha = compute_manifest_sha256(manifest);
    if !actual_sha.eq_ignore_ascii_case(&manifest.payload_sha256) {
        return Err(VaultError::IntegrityMismatch {
            expected: manifest.payload_sha256.clone(),
            actual: actual_sha,
        });
    }

    let serial = manifest.serial.trim();
    if !is_simulated_endpoint
        && (serial.is_empty() || serial == "0" || serial.to_ascii_uppercase().starts_with("SIM"))
    {
        return Err(VaultError::RestoreRefused(
            "Refusing to restore simulator/zero-serial constants onto a physical instrument".into(),
        ));
    }

    fluke.standby()?;
    let live_id = fluke.identify()?;

    if live_id.model != manifest.model {
        return Err(VaultError::RestoreRefused(format!(
            "Model mismatch: live {:?} vs backup {:?}",
            live_id.model, manifest.model
        )));
    }

    if live_id.serial.trim() != serial && !force_cross_serial {
        return Err(VaultError::RestoreRefused(format!(
            "Serial mismatch: live {} vs backup {}",
            live_id.serial.trim(),
            serial
        )));
    }

    let old_gate = fluke.session().gate_mode();
    fluke
        .session_mut()
        .set_gate_mode(WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: false,
            allow_wizard_cco: true,
        });

    let res = (|| -> Result<RestoreSummary, VaultError> {
        let safe_live_serial: String = live_id
            .serial
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let safe_live_serial = if safe_live_serial.is_empty() {
            "unknown".to_string()
        } else {
            safe_live_serial
        };
        let pre_restore_filename = format!(
            "pre_restore_{}_{}.cal5700.json",
            safe_live_serial,
            Utc::now().format("%Y%m%dT%H%M%SZ")
        );
        let pre_restore_backup_path = output_dir.join(pre_restore_filename);
        let current_manifest = match capture_calibrator_backup(fluke, output_dir) {
            Ok((p, m)) => {
                std::fs::rename(&p, &pre_restore_backup_path)?;
                m
            }
            Err(e) => return Err(e),
        };

        fluke.unlock_5730a_if_needed()?;
        let mut constants_inspected = 0;
        let mut constants_written = 0;
        let mut constants_verified = 0;

        let to_inspect: Vec<(&String, &f64)> = manifest
            .active_constants
            .iter()
            .filter(|(name, _)| {
                if range_tweaks_only {
                    pandora_instruments::rom_tables::is_range_tweak_constant(name)
                } else {
                    true
                }
            })
            .collect();

        let total_to_inspect = to_inspect.len();
        for (name, &target_val) in &to_inspect {
            let Some(desc) = pandora_instruments::rom_tables::lookup_object_by_name(name) else {
                return Err(VaultError::RestoreRefused(format!(
                    "Constant name `{name}` is invalid or unknown"
                )));
            };
            if !target_val.is_finite() {
                return Err(VaultError::RestoreRefused(format!(
                    "Constant `{name}` has non-finite value `{target_val}`"
                )));
            }
            if pandora_instruments::rom_tables::is_range_tweak_constant(name) {
                if !(0.95..=1.05).contains(&target_val) {
                    return Err(VaultError::RestoreRefused(format!(
                        "Range tweak constant `{name}` = {target_val} is outside safe multiplier bounds [0.95, 1.05]"
                    )));
                }
            } else {
                // Guard non-range-tweak constants against extreme corruption or wrong-sign writes
                // during a full EEPROM restore.
                if target_val.abs() > 1e12 {
                    return Err(VaultError::RestoreRefused(format!(
                        "Constant `{name}` = {target_val} exceeds safe absolute magnitude ceiling (1e12)"
                    )));
                }
                if let Ok(rom_def) = desc.rom_default.trim().parse::<f64>() {
                    if rom_def.is_finite() && rom_def.abs() > 1e-12 {
                        if rom_def > 0.0 && target_val <= 0.0 {
                            return Err(VaultError::RestoreRefused(format!(
                                "Constant `{name}` = {target_val} has non-positive value opposite to positive ROM default {rom_def}"
                            )));
                        }
                        let ratio = (target_val / rom_def).abs();
                        if !(0.01..=100.0).contains(&ratio) {
                            return Err(VaultError::RestoreRefused(format!(
                                "Constant `{name}` = {target_val} deviates outside [0.01x, 100x] of ROM default {rom_def}"
                            )));
                        }
                    }
                }
            }
        }

        let mut applied_constants = Vec::new();
        let wizard_relocked = {
            let mut wiz = match pandora_instruments::fluke5700::WizardSession::enter(fluke) {
                Ok(w) => w,
                Err(e) => return Err(VaultError::Fluke(e)),
            };
            for (idx, (name, target_val)) in to_inspect.into_iter().enumerate() {
                on_progress(idx + 1, total_to_inspect, name);
                constants_inspected += 1;

                let skip = if let Some(&cur_val) = current_manifest.active_constants.get(name) {
                    (cur_val - *target_val).abs() <= 1e-12 * target_val.abs().max(1.0)
                } else {
                    false
                };

                if !skip {
                    if let Err(e) = wiz.set_cco_verified(name, *target_val) {
                        let relocked = wiz.relock_verified().is_ok();
                        return Err(VaultError::RestoreRefused(format!(
                            "SETCCO failed on `{name}` ({e}); WIZARD relocked={relocked}, pre-restore backup saved at {}, already applied {} constant(s): {:?}",
                            pre_restore_backup_path.display(),
                            applied_constants.len(),
                            applied_constants
                        )));
                    }
                    applied_constants.push(name.to_string());
                    constants_written += 1;
                    constants_verified += 1;
                }
            }
            wiz.relock_verified().map_err(VaultError::Fluke)?;
            true
        };

        Ok(RestoreSummary {
            pre_restore_backup_path,
            constants_inspected,
            constants_written,
            constants_verified,
            applied_constants,
            wizard_relocked,
        })
    })();

    fluke.session_mut().set_gate_mode(old_gate);
    res
}

pub fn capture_meter_3458a_backup<F>(
    meter: &mut Hp3458ADriver,
    output_dir: &Path,
    include_u132_nvram: bool,
    mut on_progress: F,
) -> Result<(PathBuf, Option<PathBuf>, Meter3458ABackup), VaultError>
where
    F: FnMut(usize, usize),
{
    std::fs::create_dir_all(output_dir)?;

    let indices: Vec<u16> = (1..=75).collect();
    let mut backup = meter.backup_cal_metadata_and_constants(&indices)?;

    let mut nvram_bin_path = None;
    let ts = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();

    if include_u132_nvram {
        let raw_bytes = meter.dump_cal_nvram_u132(&mut on_progress)?;
        let mut hasher = Sha256::new();
        hasher.update(&raw_bytes);
        let bin_sha = hex::encode(hasher.finalize());

        let p = output_dir.join(format!("HP3458A_U132_{ts}.bin"));
        std::fs::write(&p, &raw_bytes)?;

        backup.nvram_u132_sha256 = Some(bin_sha);
        nvram_bin_path = Some(p);
    } else {
        on_progress(75, 75);
    }

    let json_path = output_dir.join(format!("HP3458A_{ts}.cal3458a.json"));
    let json_str = serde_json::to_string_pretty(&backup)?;
    std::fs::write(&json_path, json_str)?;

    Ok((json_path, nvram_bin_path, backup))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};

    fn mk_test_dir(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("cal5700_vault_test_{}", name));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn test_backup_roundtrip_and_tamper_detection() {
        let hub = TransportHub::new();
        let sess = hub
            .open_session(
                "Sim",
                EndpointConfig::Simulated {
                    profile: "default".into(),
                    pad: 9,
                },
                WriteGateMode::CalibrationUnlocked {
                    allow_hv_above_100v: false,
                    allow_wizard_cco: true,
                },
            )
            .unwrap();
        let mut fluke = Fluke5700Driver::new(sess);

        let dir = mk_test_dir("roundtrip");
        let (path, manifest) = capture_calibrator_backup(&mut fluke, &dir).unwrap();

        let loaded = load_calibrator_backup(&path).unwrap();
        assert_eq!(manifest.payload_sha256, loaded.payload_sha256);

        // Tamper
        let mut json = std::fs::read_to_string(&path).unwrap();
        let serial = format!("\"serial\": \"{}\"", manifest.serial);
        assert!(json.contains(&serial));
        json = json.replace(&serial, "\"serial\": \"TAMPERED\"");
        std::fs::write(&path, &json).unwrap();

        let err = load_calibrator_backup(&path).unwrap_err();
        assert!(matches!(err, VaultError::IntegrityMismatch { .. }));

        // A backup from a newer release is refused, not loaded.
        let newer = json.replace("\"schema_version\": 1", "\"schema_version\": 2");
        std::fs::write(&path, newer).unwrap();
        let err = load_calibrator_backup(&path).unwrap_err();
        assert!(matches!(err, VaultError::Schema(_)), "{err}");
        assert!(err.to_string().contains("newer version of Pandora"));
    }

    #[test]
    fn test_diff_active_vs_prev_and_rom_defaults() {
        let hub = TransportHub::new();
        let sess = hub
            .open_session(
                "Sim",
                EndpointConfig::Simulated {
                    profile: "default".into(),
                    pad: 9,
                },
                WriteGateMode::CalibrationUnlocked {
                    allow_hv_above_100v: false,
                    allow_wizard_cco: true,
                },
            )
            .unwrap();
        let mut fluke = Fluke5700Driver::new(sess);
        let dir = mk_test_dir("diff");
        let (_, manifest) = capture_calibrator_backup(&mut fluke, &dir).unwrap();

        let diff_prev = diff_manifest_active_vs_prev(&manifest);
        let diff_rom = diff_manifest_active_vs_rom_defaults(&manifest);

        let tw1_prev = diff_prev.rows.iter().find(|r| r.name == "TW1").unwrap();
        assert_eq!(tw1_prev.category, ConstantCategory::RangeTweakTw);

        let a6fj_rom = diff_rom.rows.iter().find(|r| r.name == "A6FJ").unwrap();
        assert_eq!(a6fj_rom.category, ConstantCategory::ExternalArtifactRef);
    }

    #[test]
    fn test_guarded_restore_safety_policies_and_setcco_roundtrip() {
        let hub = TransportHub::new();
        let sess = hub
            .open_session(
                "Sim",
                EndpointConfig::Simulated {
                    profile: "default".into(),
                    pad: 9,
                },
                WriteGateMode::CalibrationUnlocked {
                    allow_hv_above_100v: false,
                    allow_wizard_cco: true,
                },
            )
            .unwrap();
        let mut fluke = Fluke5700Driver::new(sess);
        let dir = mk_test_dir("guarded");

        // Capture a valid baseline backup
        let (_, mut manifest) = capture_calibrator_backup(&mut fluke, &dir).unwrap();

        // Refuse simulator
        manifest.serial = "0".to_string();
        manifest.payload_sha256 = compute_manifest_sha256(&manifest);
        let err = restore_calibrator_backup_guarded(
            &mut fluke,
            &manifest,
            &dir,
            false,
            false,
            false,
            |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(err, VaultError::RestoreRefused(_)));

        manifest.serial = "SIM-5720A".to_string();
        manifest.payload_sha256 = compute_manifest_sha256(&manifest);
        let err = restore_calibrator_backup_guarded(
            &mut fluke,
            &manifest,
            &dir,
            false,
            false,
            false,
            |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(err, VaultError::RestoreRefused(_)));

        // Restore actual valid simulator serial to manifest
        let live_id = fluke.identify().unwrap();
        manifest.serial = live_id.serial.clone();

        // Test cross-serial refusal
        manifest.serial = "9999999".to_string();
        manifest.payload_sha256 = compute_manifest_sha256(&manifest);
        let err = restore_calibrator_backup_guarded(
            &mut fluke,
            &manifest,
            &dir,
            true,
            false,
            false,
            |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(err, VaultError::RestoreRefused(_)));

        // Set it back correctly, then verify out-of-bounds TW multiplier is refused before WIZARD
        manifest.serial = live_id.serial.clone();
        manifest.active_constants.insert("TW3".to_string(), 1.25);
        manifest.payload_sha256 = compute_manifest_sha256(&manifest);
        let err = restore_calibrator_backup_guarded(
            &mut fluke,
            &manifest,
            &dir,
            true,
            true,
            false,
            |_, _, _| {},
        )
        .unwrap_err();
        assert!(matches!(err, VaultError::RestoreRefused(_)));

        // Valid TW3 within [0.95, 1.05] succeeds
        manifest.active_constants.insert("TW3".to_string(), 1.05);
        manifest.payload_sha256 = compute_manifest_sha256(&manifest);

        let summary = restore_calibrator_backup_guarded(
            &mut fluke,
            &manifest,
            &dir,
            true,
            true,
            false,
            |_, _, _| {},
        )
        .unwrap();

        assert!(summary.pre_restore_backup_path.exists());
        assert!(summary.wizard_relocked);
        assert!(summary.constants_written > 0);

        let is_unlocked = hub.sim_bench.lock().calibrator.wizard_unlocked;
        assert!(!is_unlocked, "Wizard must be locked after restore!");

        // Check if TW3 actually changed to 1.05
        let list = fluke.read_constant_list("CAL").unwrap();
        assert_eq!(list.get("TW3").unwrap(), &1.05);
    }

    #[test]
    fn test_meter_3458a_backup_with_u132_nvram() {
        let hub = TransportHub::new();
        let sess = hub
            .open_session(
                "Sim",
                EndpointConfig::Simulated {
                    profile: "default".into(),
                    pad: 25,
                },
                WriteGateMode::ReadOnly,
            )
            .unwrap();
        let mut meter = Hp3458ADriver::new(sess);
        let dir = mk_test_dir("meter");

        let (json_path, nvram_path, backup) =
            capture_meter_3458a_backup(&mut meter, &dir, true, |_, _| {}).unwrap();

        assert!(json_path.exists());
        assert!(nvram_path.is_some());
        assert!(nvram_path.unwrap().exists());
        assert!(backup.nvram_u132_sha256.is_some());
        assert_eq!(backup.nvram_u132_sha256.unwrap().len(), 64);
    }

    #[test]
    fn test_calibrator_backup_never_sends_cal_slst() {
        let hub = TransportHub::new();
        let sess = hub
            .open_session(
                "Fluke 5720A",
                EndpointConfig::Simulated {
                    profile: "fluke5720a".into(),
                    pad: 4,
                },
                WriteGateMode::ReadOnly,
            )
            .unwrap();
        let mut fluke = Fluke5700Driver::new(sess);
        let dir = mk_test_dir("no_cal_slst");

        let (path, manifest) = capture_calibrator_backup(&mut fluke, &dir).unwrap();
        assert!(path.exists());
        assert!(manifest.setup_parameters.contains_key("CAL_INTERVAL"));
        assert!(manifest.setup_parameters.contains_key("EXTSENSE"));

        let frames = hub.monitor.all_events_chronological();
        assert!(!frames.is_empty());
        for ev in &frames {
            assert!(
                !ev.payload.to_ascii_uppercase().contains("CAL_SLST"),
                "Preflight backup must never send CAL_SLST?: saw `{}`",
                ev.payload
            );
        }
    }
}
