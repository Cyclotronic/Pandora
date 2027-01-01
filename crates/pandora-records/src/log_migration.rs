//! Safe, atomic, idempotent automatic startup migration of legacy Pandora logs to the
//! current pipe-delimited (`|`) schema across all four applications (`Pandora-57xx`,
//! `Pandora-Datron`, `Pandora-3458A`, and `Pandora-PPA`).
//!
//! Guarantees:
//! - **Non-destructive backup**: Before replacing any legacy file, its exact original bytes are
//!   copied once to `<filename>.pre-migration` (`create_new(true)`, flushed and `sync_all`). An
//!   existing `.pre-migration` file is never overwritten. If backup creation fails, the original
//!   file is left completely untouched and an error is reported.
//! - **Atomic replacement**: Converted output is written to `<filename>.migrating.tmp`, flushed,
//!   `sync_all`'d, closed, and atomically renamed into place.
//! - **Idempotent**: Files already at their current schema version are skipped with zero writes
//!   and no backup creation.
//! - **Never crashes or blocks startup**: Every failure is collected in [`LogMigrationReport::errors`]
//!   so callers can surface it via the standing storage-fault indicator and Activity Log.

use crate::journal_wire::{parse_journal_line, JOURNAL_FILE_PREFIX};
use crate::record_upgrade::{
    format_journal_v4_text, run_json_chain, slot_csv_version, upgrade_slot_csv_text,
    JOURNAL_SCHEMA_VERSION, JOURNAL_STEPS, SLOT_CSV_SCHEMA_VERSION,
};
use crate::schema_helpers::{
    detect_datalog_log_version, upgrade_datalog_log_text, DATALOG_LOG_SCHEMA_VERSION,
};
use pandora_instruments::hp3458a::{
    detect_cal_constants_dsv_version, upgrade_cal_constants_dsv_text,
    CAL_CONSTANTS_DSV_SCHEMA_VERSION,
};
use pandora_transport::{
    detect_activity_log_version, detect_bus_log_version, parse_schema_version_header,
    upgrade_activity_log_text, upgrade_bus_log_text, ACTIVITY_LOG_SCHEMA_VERSION,
    BUS_LOG_SCHEMA_VERSION,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Record of one file converted by [`migrate_legacy_logs_in_dirs`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigratedLogFile {
    pub path: PathBuf,
    pub kind: &'static str,
    pub from_version: u32,
    pub to_version: u32,
    pub backup_path: PathBuf,
}

/// Summary of an automatic startup log migration pass.
#[derive(Debug, Default, Clone)]
pub struct LogMigrationReport {
    pub migrated: Vec<MigratedLogFile>,
    pub skipped_current: usize,
    pub errors: Vec<(PathBuf, String)>,
}

fn is_upgraded_copy_name(name: &str) -> bool {
    let parts: Vec<&str> = name.rsplitn(3, '.').collect();
    parts.len() == 3
        && parts[1].len() > 1
        && parts[1].starts_with('v')
        && parts[1][1..].chars().all(|c| c.is_ascii_digit())
}

fn backup_path_for(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".pre-migration");
    path.with_file_name(name)
}

fn temp_path_for(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".migrating.tmp");
    path.with_file_name(name)
}

/// Atomically replaces `path` with `new_text` after preserving a byte-identical `.pre-migration`
/// backup of `original_bytes` (never overwriting an existing backup).
fn atomic_migrate_file(
    path: &Path,
    original_bytes: &[u8],
    new_text: &str,
) -> Result<PathBuf, String> {
    let backup = backup_path_for(path);
    if backup.is_dir() {
        return Err(format!(
            "backup path {} is a directory; original file left untouched",
            backup.display()
        ));
    }
    if !backup.exists() {
        let write_backup = (|| -> std::io::Result<()> {
            let mut bf = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&backup)?;
            bf.write_all(original_bytes)?;
            bf.flush()?;
            bf.sync_all()
        })();
        if let Err(e) = write_backup {
            return Err(format!(
                "could not create backup {}: {e}; original file left untouched",
                backup.display()
            ));
        }
    }

    let tmp = temp_path_for(path);
    let write_tmp = (|| -> std::io::Result<()> {
        let mut tf = File::create(&tmp)?;
        tf.write_all(new_text.as_bytes())?;
        tf.flush()?;
        tf.sync_all()
    })();
    if let Err(e) = write_tmp {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "could not write temporary file {}: {e}",
            tmp.display()
        ));
    }

    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "could not replace {} with migrated output: {e}",
            path.display()
        ));
    }
    Ok(backup)
}

/// Migrates a single record journal file or rotated `.partNNNN` segment from legacy JSONL (v1–v3)
/// to schema-v4 pipe-delimited (`|`) text.
/// Returns `Ok(None)` when already at schema v4.
fn upgrade_record_journal_segment_text(text: &str) -> Result<Option<(String, u32)>, String> {
    if let Some(hdr_v) = parse_schema_version_header(text) {
        if hdr_v > JOURNAL_SCHEMA_VERSION {
            return Err(format!(
                "Record journal declares schema version {hdr_v}; this version supports up to {JOURNAL_SCHEMA_VERSION}."
            ));
        }
        if hdr_v == JOURNAL_SCHEMA_VERSION {
            return Ok(None);
        }
    }

    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty() && !l.starts_with('#') && *l != crate::journal_wire::JOURNAL_PIPE_HEADER
        })
        .collect();
    if lines.is_empty() {
        return Ok(None);
    }

    let mut parsed: Vec<Value> = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        match parse_journal_line(line) {
            Ok(Some(v)) => parsed.push(v),
            Ok(None) => {}
            Err(_) if idx + 1 == lines.len() => {
                // Leave out a torn trailing line from an abrupt crash.
            }
            Err(e) => return Err(format!("Unreadable record journal line {}: {e}", idx + 1)),
        }
    }
    if parsed.is_empty() {
        return Ok(None);
    }

    let found = parsed
        .first()
        .and_then(|v| {
            v.get("schema_version")
                .or_else(|| v.get("schema"))
                .and_then(Value::as_u64)
                .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        })
        .unwrap_or(1);

    if found > JOURNAL_SCHEMA_VERSION {
        return Err(format!(
            "Record journal declares schema version {found}; this version supports up to {JOURNAL_SCHEMA_VERSION}."
        ));
    }
    if found == JOURNAL_SCHEMA_VERSION {
        return Ok(None);
    }

    let mut upgraded = Vec::with_capacity(parsed.len());
    for v in parsed {
        let up = run_json_chain(
            "The record journal",
            JOURNAL_STEPS,
            JOURNAL_SCHEMA_VERSION,
            found,
            v,
        )
        .map_err(|e| e.to_string())?;
        upgraded.push(up);
    }
    let out = format_journal_v4_text(&upgraded).map_err(|e| e.to_string())?;
    Ok(Some((out, found)))
}

fn migrate_single_file(path: &Path, report: &mut LogMigrationReport) {
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return;
    };
    if file_name.ends_with(".pre-migration")
        || file_name.ends_with(".tmp")
        || file_name.ends_with(".corrupt")
        || is_upgraded_copy_name(file_name)
    {
        return;
    }

    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if !meta.is_file() || meta.len() == 0 {
        return;
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(ext.as_str(), "log" | "jsonl" | "csv" | "dsv") {
        return;
    }

    let original_bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            report
                .errors
                .push((path.to_path_buf(), format!("Could not read file: {e}")));
            return;
        }
    };
    let text = String::from_utf8_lossy(&original_bytes);

    // 1. Per-run record journals (`pandora_records_*.jsonl` / `pandora_records_*.log`, incl. rotated segments)
    if file_name.starts_with(JOURNAL_FILE_PREFIX) && matches!(ext.as_str(), "jsonl" | "log") {
        match upgrade_record_journal_segment_text(&text) {
            Ok(None) => report.skipped_current += 1,
            Ok(Some((upgraded, from_v))) => {
                match atomic_migrate_file(path, &original_bytes, &upgraded) {
                    Ok(backup_path) => report.migrated.push(MigratedLogFile {
                        path: path.to_path_buf(),
                        kind: "record_journal",
                        from_version: from_v,
                        to_version: JOURNAL_SCHEMA_VERSION,
                        backup_path,
                    }),
                    Err(e) => report.errors.push((path.to_path_buf(), e)),
                }
            }
            Err(e) => report.errors.push((path.to_path_buf(), e)),
        }
        return;
    }

    // 2. Activity & Fault Logs (`*_activity_*.log`, incl. rotated segments)
    if file_name.contains("_activity_") && ext == "log" {
        if let Some(found) = detect_activity_log_version(&text) {
            if found == ACTIVITY_LOG_SCHEMA_VERSION {
                report.skipped_current += 1;
            } else if found > ACTIVITY_LOG_SCHEMA_VERSION {
                report.errors.push((
                    path.to_path_buf(),
                    format!(
                        "Activity log declares schema version {found}; supported up to {ACTIVITY_LOG_SCHEMA_VERSION}."
                    ),
                ));
            } else {
                match upgrade_activity_log_text(&text) {
                    Ok((upgraded, from_v)) => {
                        match atomic_migrate_file(path, &original_bytes, &upgraded) {
                            Ok(backup_path) => report.migrated.push(MigratedLogFile {
                                path: path.to_path_buf(),
                                kind: "activity_log",
                                from_version: from_v,
                                to_version: ACTIVITY_LOG_SCHEMA_VERSION,
                                backup_path,
                            }),
                            Err(e) => report.errors.push((path.to_path_buf(), e)),
                        }
                    }
                    Err(e) => report.errors.push((path.to_path_buf(), e)),
                }
            }
        }
        return;
    }

    // 3. Flight Logs & Bus Session Journals (`*_flight_*.jsonl`, `*_flight_*.log`, `*.jsonl`)
    if (file_name.contains("_flight_") || ext == "jsonl") && matches!(ext.as_str(), "jsonl" | "log")
    {
        if let Some(found) = detect_bus_log_version(&text) {
            if found == BUS_LOG_SCHEMA_VERSION {
                report.skipped_current += 1;
            } else if found > BUS_LOG_SCHEMA_VERSION {
                report.errors.push((
                    path.to_path_buf(),
                    format!(
                        "Bus/flight log declares schema version {found}; supported up to {BUS_LOG_SCHEMA_VERSION}."
                    ),
                ));
            } else {
                match upgrade_bus_log_text(&text) {
                    Ok((upgraded, from_v)) => {
                        match atomic_migrate_file(path, &original_bytes, &upgraded) {
                            Ok(backup_path) => report.migrated.push(MigratedLogFile {
                                path: path.to_path_buf(),
                                kind: "bus_log",
                                from_version: from_v,
                                to_version: BUS_LOG_SCHEMA_VERSION,
                                backup_path,
                            }),
                            Err(e) => report.errors.push((path.to_path_buf(), e)),
                        }
                    }
                    Err(e) => report.errors.push((path.to_path_buf(), e)),
                }
            }
        }
        return;
    }

    // 4. 3458A Stability-Monitor Slot Logs (`*.csv`)
    if ext == "csv" {
        if let Some(found) = slot_csv_version(&text) {
            if found == SLOT_CSV_SCHEMA_VERSION {
                report.skipped_current += 1;
            } else if found > SLOT_CSV_SCHEMA_VERSION {
                report.errors.push((
                    path.to_path_buf(),
                    format!(
                        "Slot log declares schema version {found}; supported up to {SLOT_CSV_SCHEMA_VERSION}."
                    ),
                ));
            } else {
                match upgrade_slot_csv_text(&text) {
                    Ok((upgraded, from_v)) => {
                        match atomic_migrate_file(path, &original_bytes, &upgraded) {
                            Ok(backup_path) => report.migrated.push(MigratedLogFile {
                                path: path.to_path_buf(),
                                kind: "slot_log",
                                from_version: from_v,
                                to_version: SLOT_CSV_SCHEMA_VERSION,
                                backup_path,
                            }),
                            Err(e) => report.errors.push((path.to_path_buf(), e)),
                        }
                    }
                    Err(e) => report.errors.push((path.to_path_buf(), e.to_string())),
                }
            }
            return;
        }
    }

    // 5. 3458A 253 Cal Constants DSV Logs (`*_cal_constants_latest.dsv`, `*_cal_constants_history.dsv`)
    if ext == "dsv"
        && (file_name.ends_with("_cal_constants_latest.dsv")
            || file_name.ends_with("_cal_constants_history.dsv"))
    {
        if let Some(found) = detect_cal_constants_dsv_version(&text) {
            if found == CAL_CONSTANTS_DSV_SCHEMA_VERSION {
                report.skipped_current += 1;
            } else if found > CAL_CONSTANTS_DSV_SCHEMA_VERSION {
                report.errors.push((
                    path.to_path_buf(),
                    format!(
                        "Cal constants DSV declares schema version {found}; supported up to {CAL_CONSTANTS_DSV_SCHEMA_VERSION}."
                    ),
                ));
            } else {
                match upgrade_cal_constants_dsv_text(&text) {
                    Ok((upgraded, from_v)) => {
                        match atomic_migrate_file(path, &original_bytes, &upgraded) {
                            Ok(backup_path) => report.migrated.push(MigratedLogFile {
                                path: path.to_path_buf(),
                                kind: "cal_constants_dsv",
                                from_version: from_v,
                                to_version: CAL_CONSTANTS_DSV_SCHEMA_VERSION,
                                backup_path,
                            }),
                            Err(e) => report.errors.push((path.to_path_buf(), e)),
                        }
                    }
                    Err(e) => report.errors.push((path.to_path_buf(), e)),
                }
            }
        }
        return;
    }

    // 6. Continuous Datalogger Logs (`datalog_*.log` / single-meter `datalog_*.csv` excluding combined exports)
    if file_name.starts_with("datalog_")
        && !file_name.starts_with("datalog_combined_")
        && matches!(ext.as_str(), "log" | "csv")
    {
        if let Some(found) = detect_datalog_log_version(&text) {
            if found == DATALOG_LOG_SCHEMA_VERSION {
                report.skipped_current += 1;
            } else if found > DATALOG_LOG_SCHEMA_VERSION {
                report.errors.push((
                    path.to_path_buf(),
                    format!(
                        "Datalogger log declares schema version {found}; supported up to {DATALOG_LOG_SCHEMA_VERSION}."
                    ),
                ));
            } else {
                match upgrade_datalog_log_text(&text) {
                    Ok((upgraded, from_v)) => {
                        match atomic_migrate_file(path, &original_bytes, &upgraded) {
                            Ok(backup_path) => report.migrated.push(MigratedLogFile {
                                path: path.to_path_buf(),
                                kind: "datalog_log",
                                from_version: from_v,
                                to_version: DATALOG_LOG_SCHEMA_VERSION,
                                backup_path,
                            }),
                            Err(e) => report.errors.push((path.to_path_buf(), e)),
                        }
                    }
                    Err(e) => report.errors.push((path.to_path_buf(), e)),
                }
            }
        }
    }
}

/// Scans each directory in `dirs` (one level deep, deduplicated) and safely migrates any
/// legacy/pre-pipe Pandora log files (including rotated `.partNNNN` segments) to the current
/// pipe-delimited (`|`) schema.
pub fn migrate_legacy_logs_in_dirs(dirs: &[PathBuf]) -> LogMigrationReport {
    let mut report = LogMigrationReport::default();
    let mut seen_dirs = BTreeSet::new();
    for raw_dir in dirs {
        let dir = pandora_transport::resolve_app_path(raw_dir);
        if !dir.is_dir() || !seen_dirs.insert(dir.clone()) {
            continue;
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                report
                    .errors
                    .push((dir, format!("Could not scan log directory: {e}")));
                continue;
            }
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for file in files {
            migrate_single_file(&file, &mut report);
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use pandora_transport::{BusDirection, BusEvent};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pandora_log_migration_{name}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn startup_migration_converts_all_legacy_log_types_including_rotated_segments_and_is_idempotent(
    ) {
        let dir = scratch("all_types");

        // 1. Legacy v1 activity log + rotated segment
        let act1 = dir.join("Pandora-57xx_activity_20261217T100000Z.log");
        let act2 = dir.join("Pandora-57xx_activity_20261217T100000Z.part0002.log");
        let act1_orig = "2026-12-17T10:00:00Z [Info] Started | bench\\nline2\n";
        let act2_orig = "2026-12-17T10:05:00Z [Warn] Timeout on =CMD\n";
        std::fs::write(&act1, act1_orig).unwrap();
        std::fs::write(&act2, act2_orig).unwrap();

        // 2. Legacy v1 JSONL flight log + rotated segment
        let fl1 = dir.join("Pandora-57xx_flight_20261217T100000Z.jsonl");
        let fl2 = dir.join("Pandora-57xx_flight_20261217T100000Z.part0002.jsonl");
        let ev1 = BusEvent {
            seq: 1,
            timestamp: Utc::now(),
            backend: "sim".into(),
            target: "3458A [192.0.2.10|gpib0|22]".into(),
            direction: BusDirection::Tx,
            payload: "ID?\n".into(),
            eoi: true,
            stb: None,
            elapsed_us: 15,
        };
        let ev2 = BusEvent {
            seq: 2,
            timestamp: Utc::now(),
            backend: "sim".into(),
            target: "3458A [192.0.2.10|gpib0|22]".into(),
            direction: BusDirection::Rx,
            payload: "HP3458A|REV9".into(),
            eoi: true,
            stb: Some(0x10),
            elapsed_us: 25,
        };
        std::fs::write(&fl1, format!("{}\n", serde_json::to_string(&ev1).unwrap())).unwrap();
        std::fs::write(&fl2, format!("{}\n", serde_json::to_string(&ev2).unwrap())).unwrap();

        // 3. Legacy v3 JSONL record journal + rotated segment
        let rj1 = dir.join("pandora_records_run1.jsonl");
        let rj2 = dir.join("pandora_records_run1.part0002.jsonl");
        std::fs::write(
            &rj1,
            "{\"schema\":3,\"schema_version\":3,\"kind\":\"run_start\",\"run_id\":\"run1\",\"started_at\":\"2026-12-17T10:00:00Z\",\"app_version\":\"0.6.53\",\"capture_stage\":\"as_found\",\"instrument_roles\":{\"source\":\"Fluke 5720A\",\"reference_meter\":\"HP 3458A\"}}\n",
        )
        .unwrap();
        std::fs::write(
            &rj2,
            "{\"schema\":3,\"kind\":\"run_end\",\"run_id\":\"run1\",\"ended_at\":\"2026-12-17T10:10:00Z\",\"aborted\":false,\"points_written\":0}\n",
        )
        .unwrap();

        // 4. Legacy v2 comma-delimited slot CSV
        let slot = dir.join("slot_1_cal72.csv");
        std::fs::write(
            &slot,
            format!(
                "# pandora_schema_version=2\n{}\n2026-12-17T10:00:00Z,0.000000,slot_1,HP3458A,ACAL_DCV,35.100,+1.000000000E+00,+0.0000,,,,,,,,,,,23.100,44.20,1013.20,LAB CAL,\"note | with, comma\",0\n",
                crate::schema_helpers::CAL72_CSV_V2_HEADER
            ),
        )
        .unwrap();

        // 5. Legacy v1 semicolon-delimited cal constants DSV
        let dsv = dir.join("slot_1_cal_constants_latest.dsv");
        std::fs::write(
            &dsv,
            "# timestamp_utc;2026-12-17T10:00:00Z\ncal_index;hpl_query;value\n72;CAL? 72,1;0.997711420\n",
        )
        .unwrap();

        // 6. Legacy v1 comma-delimited datalogger file
        let dl = dir.join("datalog_slot1_20261217.log");
        std::fs::write(
            &dl,
            format!(
                "{}\n2026-12-17T10:00:00Z,0.000,slot_1,DCV,10.0000001000,V,23.100,45.00,1013.20,false,\n",
                crate::schema_helpers::DATALOG_CSV_V1_HEADER
            ),
        )
        .unwrap();

        // First startup pass: migrates all 9 files with zero errors.
        let r1 = migrate_legacy_logs_in_dirs(std::slice::from_ref(&dir));
        assert!(r1.errors.is_empty(), "unexpected errors: {:?}", r1.errors);
        assert_eq!(r1.migrated.len(), 9, "migrated: {:?}", r1.migrated);
        for m in &r1.migrated {
            assert!(
                m.backup_path.is_file(),
                "missing backup {}",
                m.backup_path.display()
            );
        }
        assert_eq!(
            std::fs::read_to_string(backup_path_for(&act1)).unwrap(),
            act1_orig
        );

        // Verify readers load migrated multi-segment files losslessly.
        let act_lines = pandora_transport::load_activity_log_lines(&act1).unwrap();
        assert_eq!(act_lines.len(), 2);
        let (_, _, msg0) = pandora_transport::parse_activity_log_line(&act_lines[0]).unwrap();
        assert_eq!(msg0, "Started | bench\nline2");

        let events = pandora_transport::BusMonitor::load_recorded_events(&fl1).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].target, "3458A [192.0.2.10|gpib0|22]");
        assert_eq!(events[1].payload, "HP3458A|REV9");

        let j = crate::record_upgrade::upgrade_journal_path(&rj1).unwrap();
        assert_eq!(j.found_version, JOURNAL_SCHEMA_VERSION);
        assert_eq!(j.lines.len(), 2);

        let slot_text = std::fs::read_to_string(&slot).unwrap();
        assert!(slot_text.contains(crate::schema_helpers::CAL72_CSV_HEADER));
        let slot_lines: Vec<&str> = slot_text
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .collect();
        assert_eq!(slot_lines.len(), 2);
        let slot_fields = pandora_transport::split_pipe_fields(slot_lines[1]);
        assert_eq!(
            slot_fields.get(22).map(String::as_str),
            Some("note | with, comma")
        );

        // Second startup pass: 100% idempotent — zero files migrated, all 9 skipped as current.
        let r2 = migrate_legacy_logs_in_dirs(std::slice::from_ref(&dir));
        assert!(r2.errors.is_empty(), "{:?}", r2.errors);
        assert!(r2.migrated.is_empty(), "{:?}", r2.migrated);
        assert_eq!(r2.skipped_current, 9);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_migration_surfaces_backup_failure_without_modifying_original() {
        let dir = scratch("backup_fail");
        let act = dir.join("Pandora-57xx_activity_20261217T100000Z.log");
        let orig = "2026-12-17T10:00:00Z [Info] Keep me safe\n";
        std::fs::write(&act, orig).unwrap();
        // Block backup creation with a directory at the `.pre-migration` path.
        std::fs::create_dir(backup_path_for(&act)).unwrap();

        let report = migrate_legacy_logs_in_dirs(std::slice::from_ref(&dir));
        assert!(report.migrated.is_empty());
        assert_eq!(report.errors.len(), 1);
        assert_eq!(std::fs::read_to_string(&act).unwrap(), orig);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
