//! Golden-file tests of the record upgrade chains. Every saved record format has one small sample
//! file per old version under `tests/fixtures/records/`; each is loaded through the chain to the
//! current version, and the original is checked to be left byte-identical.

mod common;

use common::scratch_dir;
use pandora_core::protocol::{load_calibration_results_file_upgraded, point_id_for};
use pandora_core::record_upgrade::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn records_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("records")
        .join(name)
}

/// Copies a fixture into a scratch folder under a plain name and returns the new path.
fn copy_fixture(dir: &Path, fixture: &str, as_name: &str) -> PathBuf {
    let to = dir.join(as_name);
    std::fs::copy(records_fixture(fixture), &to).unwrap();
    to
}

#[test]
fn every_old_version_of_every_format_has_a_fixture() {
    // (format, fixture stem + extension, current version). A fixture `<stem>.v<N>.<ext>` is
    // required for every version below the current one (and for version 1 of a format that is
    // still at version 1).
    let formats: [(&str, &str, u32); 7] = [
        ("dataset", "json", DATASET_SCHEMA_VERSION),
        ("journal", "jsonl.txt", JOURNAL_SCHEMA_VERSION),
        ("slot_csv", "csv", SLOT_CSV_SCHEMA_VERSION),
        ("vault", "json", VAULT_SCHEMA_VERSION),
        ("checkpoint", "json", CHECKPOINT_SCHEMA_VERSION),
        ("settings", "json", SETTINGS_SCHEMA_VERSION),
        ("ppa_settings", "json", PPA_SETTINGS_SCHEMA_VERSION),
    ];
    for (stem, ext, current) in formats {
        for n in 1..=current.saturating_sub(1).max(1) {
            let path = records_fixture(&format!("{stem}.v{n}.{ext}"));
            assert!(
                path.is_file(),
                "missing fixture {} (a format version needs one sample file of every old version)",
                path.display()
            );
        }
    }
}

#[test]
fn dataset_v1_is_upgraded_with_derived_fields_and_the_original_is_untouched() {
    let dir = scratch_dir("upgrade_dataset");
    let src = copy_fixture(&dir, "dataset.v1.json", "results.json");
    let before = std::fs::read(&src).unwrap();

    let (ds, found) = load_calibration_results_file_upgraded(&src).unwrap();
    assert_eq!(found, 1);
    assert_eq!(ds.schema_version, DATASET_SCHEMA_VERSION);
    assert_eq!(ds.results.len(), 2);
    assert_eq!(
        ds.results[0].point_id,
        point_id_for("DCV", "R10V", 10.0, 0.0)
    );
    assert_eq!(ds.results[1].point_id, "ACV_RR1V_1e0_1000.000HZ");
    for r in &ds.results {
        // Not derivable from an old record: stays unknown / none.
        assert_eq!(r.readback_at, None);
        assert!(r.failed_attempts.is_empty());
    }

    // The explicit action writes a copy next to it and leaves the original alone.
    let outcome = upgrade_file(&src);
    let UpgradeOutcome::Upgraded {
        copy,
        from_version,
        to_version,
        ..
    } = outcome
    else {
        panic!("expected an upgraded copy, got {outcome:?}");
    };
    assert_eq!((from_version, to_version), (1, DATASET_SCHEMA_VERSION));
    assert_eq!(
        copy,
        dir.join(format!("results.v{DATASET_SCHEMA_VERSION}.json"))
    );
    assert_eq!(std::fs::read(&src).unwrap(), before);

    let copy_value: Value = serde_json::from_slice(&std::fs::read(&copy).unwrap()).unwrap();
    assert_eq!(copy_value["schema_version"], DATASET_SCHEMA_VERSION);
    assert_eq!(
        copy_value["results"][1]["point_id"],
        "ACV_RR1V_1e0_1000.000HZ"
    );
    assert!(copy_value["results"][0].get("readback_at").is_none());
    // The copy is a current file: loading it needs no upgrade, and it holds the same records.
    let (again, found) = load_calibration_results_file_upgraded(&copy).unwrap();
    assert_eq!(found, DATASET_SCHEMA_VERSION);
    assert_eq!(
        serde_json::to_value(&again.results).unwrap(),
        serde_json::to_value(&ds.results).unwrap()
    );
    assert!(matches!(
        upgrade_file(&copy),
        UpgradeOutcome::AlreadyCurrent { .. }
    ));
    // A second upgrade of the original never overwrites the first copy.
    let second = upgrade_file(&src);
    assert!(
        matches!(&second, UpgradeOutcome::Failed { message, .. } if message.contains("already exists")),
        "{second:?}"
    );
    assert_eq!(std::fs::read(&src).unwrap(), before);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_stored_point_id_is_kept() {
    let dir = scratch_dir("upgrade_dataset_keep_id");
    let text = std::fs::read_to_string(records_fixture("dataset.v1.json")).unwrap();
    let mut v: Value = serde_json::from_str(&text).unwrap();
    v["results"][0]["point_id"] = Value::String("STORED".into());
    let path = dir.join("results.json");
    std::fs::write(&path, serde_json::to_string(&v).unwrap()).unwrap();
    let (ds, _) = load_calibration_results_file_upgraded(&path).unwrap();
    assert_eq!(ds.results[0].point_id, "STORED");
    assert_eq!(ds.results[1].point_id, "ACV_RR1V_1e0_1000.000HZ");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn journal_v1_is_upgraded_on_read_and_a_new_copy_is_written() {
    let dir = scratch_dir("upgrade_journal");
    let src = copy_fixture(&dir, "journal.v1.jsonl.txt", "pandora_records_run.jsonl");
    let before = std::fs::read(&src).unwrap();
    let text = String::from_utf8(before.clone()).unwrap();

    let j = upgrade_journal_text(&text).unwrap();
    assert_eq!(j.found_version, 1);
    assert!(!j.partial_last_line);
    assert_eq!(j.lines.len(), 4);
    for line in &j.lines {
        assert_eq!(line["schema"], JOURNAL_SCHEMA_VERSION);
    }
    assert_eq!(j.lines[0]["schema_version"], JOURNAL_SCHEMA_VERSION);
    assert_eq!(j.lines[1]["record"]["point_id"], "DCV_RR10V_1e1_0.000HZ");
    assert_eq!(j.lines[2]["record"]["point_id"], "ACV_RR1V_1e0_1000.000HZ");
    assert_eq!(j.lines[3]["kind"], "run_end");
    assert_eq!(j.lines[3]["points_written"], 2);

    // A journal that stopped in the middle of its last line is still read.
    let torn = &text[..text.len() - 20];
    let j = upgrade_journal_text(torn).unwrap();
    assert!(j.partial_last_line);
    assert_eq!(j.lines.len(), 3);

    // The journal itself is append-only and never rewritten: the action writes a new file.
    let UpgradeOutcome::Upgraded { copy, .. } = upgrade_file(&src) else {
        panic!("expected a copy");
    };
    assert_eq!(
        copy,
        dir.join(format!(
            "pandora_records_run.v{JOURNAL_SCHEMA_VERSION}.jsonl"
        ))
    );
    assert_eq!(std::fs::read(&src).unwrap(), before);
    let copy_text = std::fs::read_to_string(&copy).unwrap();
    // 2 header lines (# pandora_schema_version=4 + column header) + 4 data lines = 6 lines
    assert_eq!(copy_text.lines().count(), 6);
    assert_eq!(copy_text.lines().next(), Some("# pandora_schema_version=4"));
    assert_eq!(
        upgrade_journal_text(&copy_text).unwrap().found_version,
        JOURNAL_SCHEMA_VERSION
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dataset_v2_and_journal_v2_upgrade_to_v3_without_inventing_resolved_plan() {
    let dir = scratch_dir("upgrade_v2_to_v3");
    let ds_src = copy_fixture(&dir, "dataset.v2.json", "results_v2.json");
    let (ds, found) = load_calibration_results_file_upgraded(&ds_src).unwrap();
    assert_eq!(found, 2);
    assert_eq!(ds.schema_version, DATASET_SCHEMA_VERSION);
    assert!(ds.resolved_plans.is_empty());
    assert_eq!(ds.results.len(), 2);

    let j_src = copy_fixture(&dir, "journal.v2.jsonl.txt", "pandora_records_v2.jsonl");
    let j_text = std::fs::read_to_string(&j_src).unwrap();
    let j = upgrade_journal_text(&j_text).unwrap();
    assert_eq!(j.found_version, 2);
    assert_eq!(j.lines[0]["schema_version"], JOURNAL_SCHEMA_VERSION);
    assert!(j.lines[0].get("resolved_plan").is_none());
    for line in &j.lines {
        assert_eq!(line["schema"], JOURNAL_SCHEMA_VERSION);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn slot_csv_v1_is_upgraded_in_memory_and_as_a_copy() {
    let dir = scratch_dir("upgrade_slot_csv");
    let src = copy_fixture(&dir, "slot_csv.v1.csv", "slot_1_cal72.csv");
    let before = std::fs::read(&src).unwrap();
    let text = String::from_utf8(before.clone()).unwrap();
    assert_eq!(slot_csv_version(&text), Some(1));

    // Reading it works and leaves the file as it is.
    let samples = pandora_core::load_slot_csv(&src, "slot_1").unwrap();
    assert_eq!(samples.len(), 3);
    assert!(samples.iter().all(|s| !s.temp_imputed));
    assert_eq!(std::fs::read(&src).unwrap(), before);

    let UpgradeOutcome::Upgraded { copy, .. } = upgrade_file(&src) else {
        panic!("expected a copy");
    };
    assert_eq!(copy, dir.join("slot_1_cal72.v3.csv"));
    assert_eq!(std::fs::read(&src).unwrap(), before);
    let up = std::fs::read_to_string(&copy).unwrap();
    assert_eq!(up.lines().next(), Some("# pandora_schema_version=3"));
    assert_eq!(slot_csv_version(&up), Some(3));
    let widths: Vec<usize> = up
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| pandora_transport::split_pipe_fields(l).len())
        .collect();
    assert_eq!(widths, vec![24; 4]);
    assert!(up
        .lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("timestamp_utc"))
        .all(|l| l.ends_with("|0")));
    let again = pandora_core::load_slot_csv(&copy, "slot_1").unwrap();
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::to_value(&samples).unwrap()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn journal_v3_and_slot_csv_v2_upgrade_to_pipe_delimited_current_versions() {
    let dir = scratch_dir("upgrade_v3_v2_pipe");
    let j_src = copy_fixture(&dir, "journal.v3.jsonl.txt", "pandora_records_v3.jsonl");
    let j_text = std::fs::read_to_string(&j_src).unwrap();
    let j = upgrade_journal_text(&j_text).unwrap();
    assert_eq!(j.found_version, 3);
    assert_eq!(j.lines[0]["schema_version"], JOURNAL_SCHEMA_VERSION);
    let v4_text = format_journal_v4_text(&j.lines).unwrap();
    assert_eq!(v4_text.lines().next(), Some("# pandora_schema_version=4"));
    let roundtrip = upgrade_journal_text(&v4_text).unwrap();
    assert_eq!(roundtrip.found_version, JOURNAL_SCHEMA_VERSION);
    assert_eq!(
        roundtrip.lines[1]["record"]["notes"],
        "pipe | and \"quotes\""
    );
    assert_eq!(
        roundtrip.lines[1]["record"]["annotation"],
        "=SUM(A1:A2)\nline2"
    );

    let s_src = copy_fixture(&dir, "slot_csv.v2.csv", "slot_v2.csv");
    let s_text = std::fs::read_to_string(&s_src).unwrap();
    assert_eq!(slot_csv_version(&s_text), Some(2));
    let (up, found) = upgrade_slot_csv_text(&s_text).unwrap();
    assert_eq!(found, 2);
    assert_eq!(slot_csv_version(&up), Some(SLOT_CSV_SCHEMA_VERSION));
    let loaded = pandora_core::load_slot_csv(&s_src, "slot_1").unwrap();
    assert_eq!(loaded.len(), 2);
    assert!(loaded[1].temp_imputed);
    assert_eq!(
        loaded[1].annotation.as_deref(),
        Some("after acal | note, with comma")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn formats_still_at_version_one_load_unchanged_and_are_already_current() {
    let dir = scratch_dir("upgrade_v1_current");
    for (fixture, name) in [
        ("vault.v1.json", "backup.json"),
        ("checkpoint.v1.json", "cal72_monitor_checkpoint.json"),
        ("settings.v1.json", "Pandora-57xx.local.json"),
        ("ppa_settings.v1.json", "Pandora-PPA.local.json"),
    ] {
        let src = copy_fixture(&dir, fixture, name);
        let before = std::fs::read(&src).unwrap();
        assert!(
            matches!(
                upgrade_file(&src),
                UpgradeOutcome::AlreadyCurrent { version: 1, .. }
            ),
            "{name}"
        );
        assert_eq!(std::fs::read(&src).unwrap(), before);
    }
    // The vault fixture still verifies; the checkpoint still loads.
    let manifest = pandora_core::vault::load_calibrator_backup(&dir.join("backup.json")).unwrap();
    assert_eq!(manifest.schema_version, 1);
    pandora_core::Cal72SessionCheckpoint::load(&dir)
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_file_from_a_newer_version_is_refused_and_not_loaded() {
    let dir = scratch_dir("upgrade_newer");
    let newer = |v: &Value| serde_json::to_string_pretty(v).unwrap();
    let with_version = |fixture: &str, n: u64| -> Value {
        let mut v: Value =
            serde_json::from_str(&std::fs::read_to_string(records_fixture(fixture)).unwrap())
                .unwrap();
        v["schema_version"] = n.into();
        v
    };

    // Dataset: loader and action both refuse.
    let ds = dir.join("results.json");
    std::fs::write(&ds, newer(&with_version("dataset.v1.json", 99))).unwrap();
    let err = load_calibration_results_file_upgraded(&ds).unwrap_err();
    assert!(err.contains("newer version of Pandora"), "{err}");
    assert!(err.contains("99"), "{err}");
    assert!(matches!(upgrade_file(&ds), UpgradeOutcome::Failed { .. }));

    // Backup and checkpoint.
    let vault = dir.join("backup.json");
    std::fs::write(&vault, newer(&with_version("vault.v1.json", 7))).unwrap();
    let err = pandora_core::vault::load_calibrator_backup(&vault).unwrap_err();
    assert!(
        err.to_string().contains("newer version of Pandora"),
        "{err}"
    );
    let ckdir = scratch_dir("upgrade_newer_ck");
    std::fs::write(
        ckdir.join("cal72_monitor_checkpoint.json"),
        newer(&with_version("checkpoint.v1.json", 7)),
    )
    .unwrap();
    let err = pandora_core::Cal72SessionCheckpoint::load(&ckdir).unwrap_err();
    assert!(
        err.to_string().contains("newer version of Pandora"),
        "{err}"
    );

    // Journal.
    let journal = std::fs::read_to_string(records_fixture("journal.v1.jsonl.txt"))
        .unwrap()
        .replacen("\"schema\":1", "\"schema\":1,\"schema_version\":99", 1);
    let err = upgrade_journal_text(&journal).unwrap_err();
    assert!(
        matches!(err, UpgradeError::Newer { found: 99, .. }),
        "{err}"
    );

    // Slot CSV: read and append both refuse, and nothing is appended.
    let csv = dir.join("slot_1_cal72.csv");
    let text = std::fs::read_to_string(records_fixture("slot_csv.v1.csv")).unwrap();
    std::fs::write(&csv, set_slot_csv_version(&text, 99)).unwrap();
    let before = std::fs::read(&csv).unwrap();
    let err = pandora_core::load_slot_csv(&csv, "slot_1").unwrap_err();
    assert!(
        err.to_string().contains("newer version of Pandora"),
        "{err}"
    );
    let sample = pandora_core::load_slot_csv(&records_fixture("slot_csv.v1.csv"), "slot_1")
        .unwrap()
        .remove(0);
    assert!(pandora_core::append_sample_csv(&csv, &sample).is_err());
    assert_eq!(std::fs::read(&csv).unwrap(), before);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(ckdir);
}

#[test]
fn folder_upgrade_handles_each_format_and_skips_the_rest() {
    let dir = scratch_dir("upgrade_folder");
    copy_fixture(&dir, "dataset.v1.json", "results.json");
    copy_fixture(&dir, "journal.v1.jsonl.txt", "pandora_records_run.jsonl");
    copy_fixture(&dir, "slot_csv.v1.csv", "slot_1_cal72.csv");
    copy_fixture(&dir, "vault.v1.json", "backup.json");
    std::fs::write(dir.join("notes.txt"), "hello").unwrap();
    std::fs::write(dir.join("other.json"), "{\"a\":1}").unwrap();
    std::fs::write(dir.join("slot_1_cal72.csv.pre-migration"), "x").unwrap();

    let outcomes = upgrade_path(&dir);
    let upgraded = outcomes
        .iter()
        .filter(|o| matches!(o, UpgradeOutcome::Upgraded { .. }))
        .count();
    let current = outcomes
        .iter()
        .filter(|o| matches!(o, UpgradeOutcome::AlreadyCurrent { .. }))
        .count();
    let skipped = outcomes
        .iter()
        .filter(|o| matches!(o, UpgradeOutcome::NotARecord { .. }))
        .count();
    assert_eq!((upgraded, current, skipped), (3, 1, 2), "{outcomes:#?}");
    assert!(outcomes.iter().all(|o| !o.is_failure()));
    // Running again does not process the copies it made, and refuses to overwrite them.
    let again = upgrade_path(&dir);
    assert_eq!(
        again.iter().filter(|o| o.is_failure()).count(),
        3,
        "{again:#?}"
    );
    assert_eq!(run_upgrade_records_cli(&dir.join("nothing-here")), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn json_float_roundtrip_is_bit_for_bit_exact() {
    // Regression test: serde_json with `float_roundtrip` must preserve every stored IEEE-754
    // f64 bit-for-bit when records are deserialized and re-serialized (e.g. `--upgrade-records`).
    let samples = [
        10.000021499999999_f64,
        1.8999999999991246_f64,
        -0.0000012345678901234567_f64,
        999.9999999999999_f64,
        1.0000000000000002_f64,
    ];
    for &orig in &samples {
        let json = serde_json::to_string(&orig).unwrap();
        let parsed: f64 = serde_json::from_str(&json).unwrap();
        assert_eq!(
            parsed.to_bits(),
            orig.to_bits(),
            "f64 {orig:?} (json={json}) drifted on roundtrip to {parsed:?}"
        );
    }

    // Also verify upgrading the v1 dataset preserves all numeric fields bit-for-bit.
    let dir = scratch_dir("upgrade_float_roundtrip");
    let src = copy_fixture(&dir, "dataset.v1.json", "results.json");
    let orig_val: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&src).unwrap()).unwrap();
    let outcomes = upgrade_path(&src);
    let dest = match &outcomes[0] {
        UpgradeOutcome::Upgraded { copy, .. } => copy.clone(),
        other => panic!("expected Upgraded, got {other:?}"),
    };
    let upg_val: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&dest).unwrap()).unwrap();

    // Recursively compare every numeric leaf present in the original v1 dataset by exact f64 bits.
    fn assert_numbers_exact(orig: &Value, upg: &Value, path: &str, checked: &mut usize) {
        match (orig, upg) {
            (Value::Number(on), Value::Number(un)) => {
                if let (Some(of), Some(uf)) = (on.as_f64(), un.as_f64()) {
                    assert_eq!(
                        of.to_bits(),
                        uf.to_bits(),
                        "number at `{path}` changed bits on upgrade: {of:?} -> {uf:?}"
                    );
                    *checked += 1;
                }
            }
            (Value::Object(om), Value::Object(um)) => {
                for (k, ov) in om {
                    if k == "schema_version" {
                        continue;
                    }
                    if let Some(uv) = um.get(k) {
                        assert_numbers_exact(ov, uv, &format!("{path}.{k}"), checked);
                    }
                }
            }
            (Value::Array(oa), Value::Array(ua)) => {
                assert_eq!(oa.len(), ua.len(), "array length mismatch at `{path}`");
                for (idx, (ov, uv)) in oa.iter().zip(ua.iter()).enumerate() {
                    assert_numbers_exact(ov, uv, &format!("{path}[{idx}]"), checked);
                }
            }
            _ => {}
        }
    }
    let mut checked = 0usize;
    assert_numbers_exact(&orig_val, &upg_val, "$", &mut checked);
    assert!(
        checked >= 20,
        "expected to check >= 20 numeric fields in dataset.v1.json, checked {checked}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dataset_v3_upgrades_to_v4_and_derives_honest_capture_context() {
    let dir = scratch_dir("upgrade_dataset_v3_v4");
    let src = copy_fixture(&dir, "dataset.v3.json", "results_v3.json");
    let mut v: Value = serde_json::from_slice(&std::fs::read(&src).unwrap()).unwrap();
    // Add instrument_roles to row 0 to verify honest derivation of capture_context.
    v["results"][0]["instrument_roles"] = serde_json::json!({
        "source": "Datron 4808",
        "reference_meter": "Datron 1281",
        "ac_transfer_standard": null,
        "environment_sensor": null
    });
    std::fs::write(&src, serde_json::to_vec_pretty(&v).unwrap()).unwrap();

    let (ds, found) = load_calibration_results_file_upgraded(&src).unwrap();
    assert_eq!(found, 3);
    assert_eq!(ds.schema_version, DATASET_SCHEMA_VERSION);
    let ctx0 = ds.results[0]
        .capture_context
        .as_ref()
        .expect("row 0 should derive partial capture_context from instrument_roles");
    assert_eq!(ctx0.source_driver_id.as_deref(), Some("datron_4808"));
    assert_eq!(ctx0.reference_driver_id.as_deref(), Some("datron_1281"));
    assert_eq!(ctx0.source_range_si, None); // unavailable -> stays absent
    assert_eq!(ds.results[1].capture_context, None); // no roles -> stays absent
    let _ = std::fs::remove_dir_all(dir);
}
