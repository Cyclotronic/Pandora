//! JSON files that the apps write and read back, and the names the web page depends on.
//!
//! The fixtures under `tests/fixtures/` stand for files written by an earlier release. They must
//! keep loading, and the files the writers produce today must keep their shape. If one of these
//! tests fails, a stored name was changed or removed: restore it (or add a serde default or alias
//! so old files still load) rather than editing the fixture. Adding a field to a record is
//! expected to require updating the key lists below on purpose.

mod common;

use common::{fixed_time, fixture_path, sample_result, scratch_dir, sorted_keys};
use pandora_core::protocol::{
    load_calibration_results_file, point_id_for, save_calibration_results_file, InstrumentUserTags,
    RunConfiguration,
};
use pandora_core::record_upgrade::{DATASET_SCHEMA_VERSION, JOURNAL_SCHEMA_VERSION};
use pandora_core::report::export_results_json;
use pandora_core::{CalibrationDatasetFile, SpecGrade};

const RANGE_POINT_RESULT_KEYS: &[&str] = &[
    "annotation",
    "applied_adjustment",
    "attempt",
    "capture_stage",
    "completed_at",
    "env_age_secs",
    "env_pressure_hpa",
    "env_pressure_samples_hpa",
    "env_pressure_std_hpa",
    "env_rh_pct",
    "env_rh_samples_pct",
    "env_rh_std_pct",
    "env_sample_count",
    "env_temp_c",
    "env_temp_samples_c",
    "env_temp_std_c",
    "freq_hz",
    "function",
    "index",
    "instrument_roles",
    "measured_freq_hz",
    "nominal",
    "nominal_setpoint",
    "notes",
    "pct_of_spec_post",
    "pct_of_spec_pre",
    "phase",
    "point_id",
    "point_label",
    "post_attempt",
    "post_grade",
    "post_run_id",
    "post_stats",
    "pre_grade",
    "pre_stats",
    "range_token",
    "readback_at",
    "readback_source",
    "ref_uncert_ppm",
    "run_id",
    "skipped_reason",
    "spec_ppm",
    "spec_source",
    "tur",
    "unit",
    "units_basis",
];

const SAMPLE_BURST_STATS_KEYS: &[&str] = &[
    "coverage_k95",
    "discarded_errors_ppm",
    "discarded_readings",
    "errors_ppm",
    "expanded_u_k2_ppm",
    "full_meas_uncert_ppm",
    "is_trending",
    "is_zero_nominal",
    "mean",
    "mean_ppm",
    "median",
    "median_ppm",
    "nominal",
    "outlier_free_mean",
    "outlier_free_stdev_ppm",
    "outlier_indices",
    "readings",
    "sem_ppm",
    "slope_ppm_per_read",
    "slope_t_stat",
    "stdev_ppm",
    "total_discarded_count",
    "total_kept_count",
    "trimmed_mean_ppm",
    "zero_ref_scale",
];

const DATASET_KEYS: &[&str] = &[
    "calibrator_id",
    "lab_env_summary",
    "meter_id",
    "results",
    "saved_at_utc",
    "schema_version",
    "user_tags",
];

const EXPORT_BUNDLE_KEYS: &[&str] = &[
    "config",
    "generated_at_utc",
    "lab_env_summary",
    "results",
    "schema_version",
    "total_points",
];

fn assert_keys(what: &str, actual: Vec<String>, expected: &[&str]) {
    let expected: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        actual, expected,
        "the serialized key names of {what} changed. A renamed or removed key breaks files already \
         on disk and the web page; ADDING a key is expected to require updating this list on purpose."
    );
}

/// The four points every fixture holds, checked field by field.
fn assert_fixture_points(ds: &CalibrationDatasetFile) {
    assert_eq!(ds.results.len(), 4);

    // Files from before run ids existed carry none of the run-identity members.
    for r in &ds.results {
        assert_eq!(r.run_id, None);
        assert_eq!(r.attempt, None);
        assert_eq!(r.capture_stage, None);
        assert_eq!(r.units_basis, None);
        assert_eq!(r.readback_source, None);
        assert_eq!(r.instrument_roles, None);
        assert_eq!(r.post_run_id, None);
        assert_eq!(r.post_attempt, None);
        assert!(r.superseded_post.is_empty());
        assert_eq!(r.env_age_secs, None);
        // Loading an older file fills the point id from the point itself.
        assert_eq!(
            r.point_id,
            point_id_for(
                &r.function,
                &r.range_token,
                r.nominal_setpoint.unwrap_or(r.nominal),
                r.freq_hz
            )
        );
        assert_eq!(r.readback_at, None);
        assert!(r.failed_attempts.is_empty());
    }

    let r0 = &ds.results[0];
    assert_eq!(r0.index, 0);
    assert_eq!(r0.point_label, "10 V");
    assert_eq!(r0.function, "DCV");
    assert_eq!(r0.range_token, "R10V");
    assert_eq!(r0.unit, "V");
    assert_eq!(r0.completed_at, fixed_time(9, 30, 0));
    assert_eq!(r0.nominal, 10.0);
    assert_eq!(r0.nominal_setpoint, Some(10.0));
    assert!(r0.post_stats.is_none());
    assert!(r0.post_grade.is_none());
    assert_eq!(r0.pre_grade, SpecGrade::Pass);
    assert_eq!(r0.pre_stats.total_kept_count, 4);
    assert_eq!(r0.pre_stats.total_discarded_count, 1);
    assert_eq!(r0.pre_stats.readings.len(), 4);
    assert!((r0.pre_stats.mean_ppm - 2.15).abs() < 1e-6);
    assert_eq!(r0.ref_uncert_ppm, Some(1.5));
    assert_eq!(r0.spec_source, "example spec");

    let r1 = &ds.results[1];
    assert_eq!(r1.index, 1);
    assert_eq!(r1.point_label, "10 V (adjusted)");
    assert_eq!(r1.applied_adjustment, Some(-4.5e-5));
    assert_eq!(r1.pre_grade, SpecGrade::Weak);
    assert_eq!(r1.post_grade, Some(SpecGrade::Good));
    assert_eq!(r1.pct_of_spec_post, Some(8.0));
    assert_eq!(r1.notes, "adjusted after as-found");
    let post = r1.post_stats.as_ref().expect("post_stats present");
    assert!((post.mean_ppm - 0.225).abs() < 1e-6);
    assert!((r1.pre_stats.mean_ppm - 4.85).abs() < 1e-6);
    assert!((r1.effective_ppm() - 0.225).abs() < 1e-6);

    let r2 = &ds.results[2];
    assert_eq!(r2.point_label, "0 V short");
    assert_eq!(r2.nominal, 0.0);
    assert!(r2.pre_stats.is_zero_nominal);
    assert_eq!(r2.pre_stats.zero_ref_scale, Some(0.1));
    assert!((r2.pre_stats.mean_ppm - 1.275).abs() < 1e-6);
    assert!(r2.post_stats.is_none());

    let r3 = &ds.results[3];
    assert_eq!(r3.function, "ACV");
    assert_eq!(r3.freq_hz, 1000.0);
    assert_eq!(r3.measured_freq_hz, Some(1000.02));
    assert_eq!(r3.ref_uncert_ppm, None);
    assert_eq!(r3.tur, None);
    assert_eq!(r3.env_sample_count, 3);
    assert_eq!(r3.env_temp_samples_c, vec![23.05, 23.1, 23.15]);
    assert_eq!(r3.env_rh_samples_pct, vec![45.3, 45.5, 45.7]);
    assert_eq!(r3.env_pressure_samples_hpa, vec![1013.1, 1013.2, 1013.3]);
    assert_eq!(r3.annotation.as_deref(), Some("operator note"));
}

#[test]
fn dataset_form_fixture_still_loads() {
    let ds = load_calibration_results_file(&fixture_path("dataset_v1.json")).unwrap();
    assert_eq!(ds.schema_version, DATASET_SCHEMA_VERSION);
    assert_eq!(ds.saved_at_utc, fixed_time(10, 0, 0));
    assert_eq!(ds.calibrator_id, "CAL-EXAMPLE");
    assert_eq!(ds.meter_id, "0000000");
    assert_eq!(ds.user_tags.calibrator, "CAL-EXAMPLE");
    assert_eq!(ds.user_tags.meter_3458a, "DMM-EXAMPLE");
    let env = ds.lab_env_summary.as_ref().expect("lab env summary");
    assert_eq!(env.sample_count, 3);
    assert!((env.mean_temp_c - 23.1).abs() < 1e-9);
    assert_fixture_points(&ds);
}

#[test]
fn export_bundle_form_fixture_still_loads() {
    let ds = load_calibration_results_file(&fixture_path("export_bundle.json")).unwrap();
    // The bundle form carries no ids; the tags come from its embedded configuration.
    assert_eq!(ds.schema_version, DATASET_SCHEMA_VERSION);
    assert_eq!(ds.saved_at_utc, fixed_time(10, 0, 0));
    assert_eq!(ds.calibrator_id, "");
    assert_eq!(ds.meter_id, "");
    assert_eq!(ds.user_tags.calibrator, "CAL-EXAMPLE");
    assert_eq!(ds.user_tags.meter_3458a, "DMM-EXAMPLE");
    let env = ds.lab_env_summary.as_ref().expect("lab env summary");
    assert_eq!(env.sample_count, 3);
    assert_fixture_points(&ds);
}

#[test]
fn bare_array_fixture_still_loads() {
    let ds = load_calibration_results_file(&fixture_path("results_bare_array.json")).unwrap();
    assert_eq!(ds.schema_version, DATASET_SCHEMA_VERSION);
    assert_eq!(ds.calibrator_id, "");
    assert_eq!(ds.meter_id, "");
    assert_eq!(ds.user_tags, InstrumentUserTags::default());
    // The summary is recomputed from the per-point environment samples.
    let env = ds.lab_env_summary.as_ref().expect("lab env summary");
    assert_eq!(env.sample_count, 3);
    assert_fixture_points(&ds);
}

#[test]
fn the_three_fixture_shapes_hold_identical_points() {
    let a = load_calibration_results_file(&fixture_path("dataset_v1.json")).unwrap();
    let b = load_calibration_results_file(&fixture_path("export_bundle.json")).unwrap();
    let c = load_calibration_results_file(&fixture_path("results_bare_array.json")).unwrap();
    let json = |ds: &CalibrationDatasetFile| serde_json::to_value(&ds.results).unwrap();
    assert_eq!(json(&a), json(&b));
    assert_eq!(json(&a), json(&c));
}

#[test]
fn saved_dataset_file_keeps_its_shape_and_round_trips() {
    let dir = scratch_dir("dataset_save");
    let path = dir.join("dataset.json");
    let tags = InstrumentUserTags {
        calibrator: "CAL-EXAMPLE".to_string(),
        ..Default::default()
    };
    let results = vec![sample_result()];
    let written =
        save_calibration_results_file(&results, "CAL-EXAMPLE", "0000000", &tags, &path).unwrap();

    let text = std::fs::read_to_string(&written).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_keys("the saved dataset file", sorted_keys(&value), DATASET_KEYS);
    assert_eq!(value["schema_version"], DATASET_SCHEMA_VERSION);

    let loaded = load_calibration_results_file(&written).unwrap();
    assert_eq!(loaded.calibrator_id, "CAL-EXAMPLE");
    assert_eq!(loaded.meter_id, "0000000");
    assert_eq!(loaded.user_tags, tags);
    // The JSON reader does not round-trip every float to the last digit, so compare with a tolerance.
    assert_eq!(loaded.results.len(), 1);
    let (a, b) = (&loaded.results[0], &results[0]);
    assert_eq!(a.point_label, b.point_label);
    assert_eq!(a.completed_at, b.completed_at);
    assert_eq!(a.annotation, b.annotation);
    assert_eq!(a.pre_stats.readings, b.pre_stats.readings);
    assert!((a.pre_stats.mean_ppm - b.pre_stats.mean_ppm).abs() < 1e-9);
    assert_eq!(a.post_grade, b.post_grade);
    assert_eq!(a.env_temp_samples_c, b.env_temp_samples_c);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn exported_results_bundle_keeps_its_top_level_shape() {
    let dir = scratch_dir("bundle_export");
    let path = dir.join("bundle.json");
    let mut cfg = RunConfiguration::default();
    cfg.artifact_3458a.security_code = "1234".to_string();
    export_results_json(&[sample_result()], &cfg, &path).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("\"1234\""),
        "the 3458A security code must be redacted in exports"
    );
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_keys(
        "the exported results bundle",
        sorted_keys(&value),
        EXPORT_BUNDLE_KEYS,
    );
    assert_eq!(value["total_points"], 1);
    assert_eq!(
        value["config"]["artifact_3458a"]["security_code"],
        "<redacted>"
    );

    // What the app writes must load back through the same reader.
    let loaded = load_calibration_results_file(&path).unwrap();
    assert_eq!(loaded.results.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn web_page_paths_exist_in_serialized_point_result() {
    // web_ui.html reads r.index, r.point_label and r.pre_stats.mean_ppm.
    let value = serde_json::to_value(sample_result()).unwrap();
    assert!(value["index"].is_u64(), "`index` missing or not a number");
    assert_eq!(value["point_label"], "10 V");
    assert!(
        value["pre_stats"]["mean_ppm"].is_f64(),
        "`pre_stats.mean_ppm` missing or not a number"
    );
}

#[test]
fn range_point_result_key_names_are_pinned() {
    let value = serde_json::to_value(sample_result()).unwrap();
    assert_keys(
        "RangePointResult",
        sorted_keys(&value),
        RANGE_POINT_RESULT_KEYS,
    );

    // A point with the optional members absent must still carry every key (as null).
    let mut bare = sample_result();
    bare.post_stats = None;
    bare.post_grade = None;
    bare.annotation = None;
    let value = serde_json::to_value(bare).unwrap();
    assert_keys(
        "RangePointResult (optional members absent)",
        sorted_keys(&value),
        RANGE_POINT_RESULT_KEYS,
    );
    assert!(value["post_stats"].is_null());
}

#[test]
fn run_identity_members_round_trip_through_json() {
    let mut stamped = sample_result();
    stamped.run_id = Some("20261216T153000.123Z-0123abcd".to_string());
    stamped.attempt = Some(2);
    stamped.capture_stage = Some(pandora_core::protocol::CaptureStageMode::AsReturned);
    let value = serde_json::to_value(&stamped).unwrap();
    assert_eq!(value["run_id"], "20261216T153000.123Z-0123abcd");
    assert_eq!(value["attempt"], 2);
    assert_eq!(value["capture_stage"], "as_returned");
    let back: pandora_core::RangePointResult = serde_json::from_value(value).unwrap();
    assert_eq!(back.run_id, stamped.run_id);
    assert_eq!(back.attempt, Some(2));
    assert_eq!(back.capture_stage, stamped.capture_stage);
}

#[test]
fn record_provenance_members_round_trip_through_json() {
    use pandora_core::protocol::{InstrumentRoles, ReadbackSource};
    use pandora_core::UnitsBasis;

    let mut stamped = sample_result();
    stamped.units_basis = Some(UnitsBasis::RelativeToZeroReferenceScale);
    stamped.readback_source = Some(ReadbackSource::Fluke5790A);
    stamped.instrument_roles = Some(InstrumentRoles {
        source: Some("Fluke 5720A".to_string()),
        reference_meter: Some("HP 3458A".to_string()),
        ac_transfer_standard: None,
        environment_sensor: None,
    });
    let value = serde_json::to_value(&stamped).unwrap();
    assert_eq!(value["units_basis"], "relative_to_zero_reference_scale");
    assert_eq!(value["readback_source"], "fluke5790");
    assert_eq!(value["instrument_roles"]["source"], "Fluke 5720A");
    assert!(value["instrument_roles"]["ac_transfer_standard"].is_null());
    let back: pandora_core::RangePointResult = serde_json::from_value(value).unwrap();
    assert_eq!(back.units_basis, stamped.units_basis);
    assert_eq!(back.readback_source, stamped.readback_source);
    assert_eq!(back.instrument_roles, stamped.instrument_roles);
}

/// A row with an As-Found record and no As-Returned data yet.
fn as_found_row() -> pandora_core::RangePointResult {
    let mut r = sample_result();
    r.post_stats = None;
    r.post_grade = None;
    r.pct_of_spec_post = None;
    r.applied_adjustment = None;
    r.run_id = Some("run-found".to_string());
    r.attempt = Some(1);
    r.completed_at = fixed_time(9, 0, 0);
    r
}

/// An As-Returned record of one run: `ppm` above nominal on a 10 V point.
fn as_returned_record(
    run: &str,
    attempt: u32,
    hour: u32,
    ppm: f64,
) -> pandora_core::RangePointResult {
    let mut r = as_found_row();
    r.run_id = Some(run.to_string());
    r.attempt = Some(attempt);
    r.completed_at = fixed_time(hour, 0, 0);
    r.pre_stats = pandora_core::SampleBurstStats::compute(10.0, vec![10.0 * (1.0 + ppm * 1e-6); 4]);
    r.pct_of_spec_pre = ppm * 10.0;
    r.tur = Some(ppm + 3.0);
    r
}

/// Three As-Returned runs merged onto one As-Found row, as the results table does.
fn row_with_two_reruns() -> Vec<pandora_core::RangePointResult> {
    use pandora_core::protocol::{merge_point_result_for_stage, CaptureStageMode};
    let mut rows = Vec::new();
    merge_point_result_for_stage(&mut rows, as_found_row(), CaptureStageMode::AsFound);
    for (run, attempt, hour, ppm) in [
        ("run-ret-1", 1, 10, 1.0),
        ("run-ret-2", 2, 11, 2.0),
        ("run-ret-3", 1, 12, 3.0),
    ] {
        merge_point_result_for_stage(
            &mut rows,
            as_returned_record(run, attempt, hour, ppm),
            CaptureStageMode::AsReturned,
        );
    }
    rows
}

#[test]
fn as_returned_rerun_keeps_the_replaced_result_and_shows_the_latest() {
    use pandora_core::protocol::{merge_point_result_for_stage, CaptureStageMode};
    let mut rows = Vec::new();
    merge_point_result_for_stage(&mut rows, as_found_row(), CaptureStageMode::AsFound);

    // First As-Returned run: pairs onto the row; nothing was replaced.
    merge_point_result_for_stage(
        &mut rows,
        as_returned_record("run-ret-1", 1, 10, 1.0),
        CaptureStageMode::AsReturned,
    );
    assert_eq!(rows.len(), 1);
    assert!(rows[0].superseded_post.is_empty());
    assert_eq!(rows[0].post_run_id.as_deref(), Some("run-ret-1"));
    assert_eq!(rows[0].post_attempt, Some(1));
    assert_eq!(rows[0].completed_at, fixed_time(10, 0, 0));

    // Second run on the same point: still one row, showing the second run.
    merge_point_result_for_stage(
        &mut rows,
        as_returned_record("run-ret-2", 2, 11, 2.0),
        CaptureStageMode::AsReturned,
    );
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert!((row.post_stats.as_ref().unwrap().mean_ppm - 2.0).abs() < 1e-6);
    assert!((row.effective_ppm() - 2.0).abs() < 1e-6);
    assert_eq!(row.pct_of_spec_post, Some(20.0));
    assert_eq!(row.tur, Some(5.0));
    assert_eq!(row.completed_at, fixed_time(11, 0, 0));
    assert_eq!(row.post_run_id.as_deref(), Some("run-ret-2"));
    assert_eq!(row.post_attempt, Some(2));
    // The first As-Returned result is not lost, with its run and the time it was taken.
    assert_eq!(row.superseded_post.len(), 1);
    let first = &row.superseded_post[0];
    assert_eq!(first.run_id.as_deref(), Some("run-ret-1"));
    assert_eq!(first.attempt, Some(1));
    assert_eq!(first.completed_at, fixed_time(10, 0, 0));
    assert!((first.stats.mean_ppm - 1.0).abs() < 1e-6);
    assert_eq!(first.pct_of_spec, 10.0);
    assert_eq!(first.tur, Some(4.0));
    // The As-Found data is untouched by reruns.
    assert_eq!(row.run_id.as_deref(), Some("run-found"));

    // Third run: two entries, oldest first.
    merge_point_result_for_stage(
        &mut rows,
        as_returned_record("run-ret-3", 1, 12, 3.0),
        CaptureStageMode::AsReturned,
    );
    assert_eq!(rows.len(), 1);
    let ids: Vec<_> = rows[0]
        .superseded_post
        .iter()
        .map(|s| s.run_id.as_deref().unwrap())
        .collect();
    assert_eq!(ids, ["run-ret-1", "run-ret-2"]);
    assert_eq!(
        rows[0].superseded_post[1].completed_at,
        fixed_time(11, 0, 0)
    );
    assert_eq!(rows[0].post_run_id.as_deref(), Some("run-ret-3"));
    assert!((rows[0].post_stats.as_ref().unwrap().mean_ppm - 3.0).abs() < 1e-6);
}

#[test]
fn standalone_as_returned_names_its_run_and_has_no_history() {
    use pandora_core::protocol::{merge_point_result_for_stage, CaptureStageMode};
    let mut rows = Vec::new();
    merge_point_result_for_stage(
        &mut rows,
        as_returned_record("run-ret-1", 1, 10, 1.0),
        CaptureStageMode::AsReturned,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].post_run_id.as_deref(), Some("run-ret-1"));
    assert_eq!(rows[0].post_attempt, Some(1));
    assert!(rows[0].superseded_post.is_empty());
}

#[test]
fn superseded_history_is_written_only_when_there_is_some_and_round_trips() {
    // A row that was never rerun has no `superseded_post` key at all.
    let plain = serde_json::to_value(sample_result()).unwrap();
    assert!(plain.get("superseded_post").is_none());
    assert!(plain["post_run_id"].is_null());

    let rows = row_with_two_reruns();
    assert_eq!(rows[0].superseded_post.len(), 2);
    let value = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(value["superseded_post"].as_array().unwrap().len(), 2);
    let mut expected: Vec<&str> = RANGE_POINT_RESULT_KEYS.to_vec();
    expected.push("superseded_post");
    expected.sort_unstable();
    assert_keys(
        "RangePointResult with history",
        sorted_keys(&value),
        &expected,
    );

    // The real dataset save and load keep the history.
    let dir = scratch_dir("history_save");
    let path = dir.join("dataset.json");
    let tags = InstrumentUserTags::default();
    let written =
        save_calibration_results_file(&rows, "CAL-EXAMPLE", "0000000", &tags, &path).unwrap();
    let loaded = load_calibration_results_file(&written).unwrap();
    assert_eq!(loaded.results.len(), 1);
    let (a, b) = (&loaded.results[0], &rows[0]);
    assert_eq!(a.post_run_id, b.post_run_id);
    assert_eq!(a.post_attempt, b.post_attempt);
    assert_eq!(a.superseded_post.len(), 2);
    for (x, y) in a.superseded_post.iter().zip(&b.superseded_post) {
        assert_eq!(x.run_id, y.run_id);
        assert_eq!(x.attempt, y.attempt);
        assert_eq!(x.completed_at, y.completed_at);
        assert_eq!(x.grade, y.grade);
        assert_eq!(x.tur, y.tur);
        assert!((x.stats.mean_ppm - y.stats.mean_ppm).abs() < 1e-9);
    }

    // The exported results bundle carries it too, and loads back.
    let bundle = dir.join("bundle.json");
    export_results_json(&rows, &RunConfiguration::default(), &bundle).unwrap();
    let text = std::fs::read_to_string(&bundle).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value["results"][0]["superseded_post"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let reloaded = load_calibration_results_file(&bundle).unwrap();
    assert_eq!(reloaded.results[0].superseded_post.len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn sample_burst_stats_key_names_are_pinned() {
    let value = serde_json::to_value(&sample_result().pre_stats).unwrap();
    assert_keys(
        "SampleBurstStats",
        sorted_keys(&value),
        SAMPLE_BURST_STATS_KEYS,
    );
}

/// Keys that carry a serde default today, so an older file may legitimately lack them.
const DATASET_DEFAULTED_KEYS: &[&str] = &[
    "schema_version",
    "calibrator_id",
    "meter_id",
    "user_tags",
    "lab_env_summary",
];

const POINT_DEFAULTED_KEYS: &[&str] = &[
    "nominal_setpoint",
    "spec_source",
    "skipped_reason",
    "env_temp_c",
    "env_rh_pct",
    "env_pressure_hpa",
    "env_temp_std_c",
    "env_rh_std_pct",
    "env_pressure_std_hpa",
    "env_sample_count",
    "env_temp_samples_c",
    "env_rh_samples_pct",
    "env_pressure_samples_hpa",
    "measured_freq_hz",
    "annotation",
    "run_id",
    "attempt",
    "capture_stage",
    "units_basis",
    "readback_at",
    "readback_source",
    "instrument_roles",
    "post_run_id",
    "post_attempt",
    "superseded_post",
    "env_age_secs",
    "point_id",
    "readback_at",
    "failed_attempts",
];

const STATS_DEFAULTED_KEYS: &[&str] = &[
    "is_zero_nominal",
    "zero_ref_scale",
    "total_kept_count",
    "total_discarded_count",
    "discarded_readings",
    "discarded_errors_ppm",
    "median",
    "median_ppm",
    "sem_ppm",
    "coverage_k95",
    "expanded_u_k2_ppm",
    "full_meas_uncert_ppm",
    "trimmed_mean_ppm",
    "slope_t_stat",
    "outlier_free_mean",
    "outlier_free_stdev_ppm",
];

fn strip_keys(value: &mut serde_json::Value, keys: &[&str]) {
    let obj = value.as_object_mut().unwrap();
    for key in keys {
        obj.remove(*key);
    }
}

#[test]
fn dataset_still_loads_when_every_defaulted_member_is_absent() {
    // An older file lacks the members added later. Strip every member that is optional today and
    // check the file still loads, so none of those defaults is quietly dropped.
    let text = std::fs::read_to_string(fixture_path("dataset_v1.json")).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    strip_keys(&mut value, DATASET_DEFAULTED_KEYS);
    for point in value["results"].as_array_mut().unwrap() {
        strip_keys(point, POINT_DEFAULTED_KEYS);
        for stats in ["pre_stats", "post_stats"] {
            if point[stats].is_object() {
                strip_keys(&mut point[stats], STATS_DEFAULTED_KEYS);
            }
        }
    }

    let dir = scratch_dir("dataset_stripped");
    let path = dir.join("old.json");
    std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    let ds = load_calibration_results_file(&path).unwrap();
    // Parsed as the dataset form (not by falling through to a later shape).
    assert_eq!(ds.saved_at_utc, fixed_time(10, 0, 0));
    assert_eq!(ds.schema_version, DATASET_SCHEMA_VERSION);
    assert_eq!(ds.calibrator_id, "");
    assert_eq!(ds.results.len(), 4);
    assert_eq!(ds.results[0].point_label, "10 V");
    assert_eq!(ds.results[0].spec_source, "");
    assert_eq!(ds.results[0].pre_stats.effective_kept_count(), 4);
    assert!(ds.results[1].post_stats.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

const JOURNAL_RUN_START_KEYS: &[&str] = &[
    "app_version",
    "capture_stage",
    "instrument_roles",
    "kind",
    "resolved_plan",
    "run_id",
    "schema",
    "schema_version",
    "started_at",
];

const JOURNAL_POINT_KEYS: &[&str] = &["kind", "record", "schema"];

const JOURNAL_RUN_END_KEYS: &[&str] = &[
    "aborted",
    "ended_at",
    "kind",
    "points_written",
    "run_id",
    "schema",
];

#[test]
fn record_journal_line_kinds_keep_their_shape() {
    use pandora_core::protocol::{CaptureStageMode, InstrumentRoles};
    use pandora_core::record_journal::RecordJournal;

    let dir = scratch_dir("journal_shape");
    let mut journal = RecordJournal::open(&dir, "run-example").unwrap();
    assert_eq!(
        journal.path().file_name().unwrap().to_string_lossy(),
        "pandora_records_run-example.log"
    );
    let roles = InstrumentRoles {
        source: Some("Fluke 5720A".to_string()),
        reference_meter: Some("HP 3458A".to_string()),
        ac_transfer_standard: None,
        environment_sensor: None,
    };
    let plan = pandora_core::resolve_test_plan(
        &RunConfiguration::default(),
        &[pandora_core::CalibrationPhase::PerformanceVerification],
        "run-example",
    );
    journal
        .write_run_start(CaptureStageMode::AsFound, &roles, Some(&plan))
        .unwrap();
    let record = sample_result();
    journal.write_point(&record).unwrap();
    journal.write_point(&record).unwrap();
    journal.write_run_end(false).unwrap();
    assert_eq!(journal.points_written(), 2);
    let path = journal.path().to_path_buf();
    drop(journal);

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.ends_with('\n'));
    assert_eq!(text.lines().next(), Some("# pandora_schema_version=4"));
    assert_eq!(
        text.lines().nth(1),
        Some(pandora_core::record_journal::JOURNAL_PIPE_HEADER)
    );
    let lines: Vec<serde_json::Value> = text
        .lines()
        .filter_map(|l| {
            pandora_core::record_journal::parse_journal_line(l)
                .expect("every pipe-delimited journal line parses cleanly")
        })
        .collect();
    assert_eq!(lines.len(), 4);
    for line in &lines {
        assert_eq!(line["schema"], JOURNAL_SCHEMA_VERSION);
    }

    assert_eq!(lines[0]["kind"], "run_start");
    assert_keys(
        "journal run_start line",
        sorted_keys(&lines[0]),
        JOURNAL_RUN_START_KEYS,
    );
    assert_eq!(lines[0]["run_id"], "run-example");
    assert_eq!(lines[0]["capture_stage"], "as_found");
    assert_eq!(lines[0]["instrument_roles"]["source"], "Fluke 5720A");
    assert!(lines[0]["app_version"]
        .as_str()
        .is_some_and(|v| !v.is_empty()));

    assert_eq!(lines[1]["kind"], "point");
    assert_keys(
        "journal point line",
        sorted_keys(&lines[1]),
        JOURNAL_POINT_KEYS,
    );
    // The record is the point result itself. (Compared member by member: the JSON reader does not
    // round-trip every float to the last digit.)
    let back: pandora_core::RangePointResult =
        serde_json::from_value(lines[1]["record"].clone()).unwrap();
    assert_eq!(back.point_label, record.point_label);
    assert_eq!(back.completed_at, record.completed_at);
    assert_eq!(back.pre_stats.readings, record.pre_stats.readings);
    assert_keys(
        "journal point record",
        sorted_keys(&lines[1]["record"]),
        RANGE_POINT_RESULT_KEYS,
    );

    assert_eq!(lines[3]["kind"], "run_end");
    assert_keys(
        "journal run_end line",
        sorted_keys(&lines[3]),
        JOURNAL_RUN_END_KEYS,
    );
    assert_eq!(lines[3]["aborted"], false);
    assert_eq!(lines[3]["points_written"], 2);

    // Nothing that names the machine, the user or the folder is in the start and end lines.
    let folder = dir.to_string_lossy().to_string();
    for text in [lines[0].to_string(), lines[3].to_string()] {
        assert!(!text.contains(&folder), "{text}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn record_journal_rotates_on_line_boundaries_and_replays_cleanly() {
    use pandora_core::protocol::{CaptureStageMode, InstrumentRoles};
    use pandora_core::record_journal::RecordJournal;

    let dir = scratch_dir("journal_rotate");
    let run_id = "20261217T233000.000Z-rot0001";
    let mut journal = RecordJournal::open_with_max_bytes(&dir, run_id, 1024).unwrap();
    let roles = InstrumentRoles {
        source: Some("Fluke 5720A".to_string()),
        reference_meter: Some("HP 3458A".to_string()),
        ac_transfer_standard: None,
        environment_sensor: None,
    };
    journal
        .write_run_start(CaptureStageMode::AsFound, &roles, None)
        .unwrap();

    let total_points = 10usize;
    let base_record = sample_result();
    for idx in 0..total_points {
        let mut rec = base_record.clone();
        rec.index = idx;
        rec.run_id = Some(run_id.to_string());
        rec.point_label = format!("10 V #{idx}");
        journal.write_point(&rec).unwrap();
    }
    journal.write_run_end(false).unwrap();

    let segs = journal.segment_paths();
    assert!(segs.len() >= 4, "expected rotated segments, got {segs:?}");
    for seg in &segs {
        let raw = std::fs::read_to_string(seg).unwrap();
        assert!(raw.ends_with('\n'));
        assert_eq!(raw.lines().next(), Some("# pandora_schema_version=4"));
        assert_eq!(
            raw.lines().nth(1),
            Some(pandora_core::record_journal::JOURNAL_PIPE_HEADER)
        );
        for line in raw.lines() {
            let _ = pandora_core::record_journal::parse_journal_line(line).unwrap();
        }
    }

    let upgraded = pandora_core::record_upgrade::upgrade_journal_path(journal.path()).unwrap();
    assert_eq!(upgraded.lines.len(), total_points + 2);
    assert_eq!(upgraded.lines.first().unwrap()["kind"], "run_start");
    assert_eq!(upgraded.lines.last().unwrap()["kind"], "run_end");
    assert_eq!(
        upgraded.lines.last().unwrap()["points_written"],
        total_points as u64
    );

    let _ = std::fs::remove_dir_all(dir);
}
