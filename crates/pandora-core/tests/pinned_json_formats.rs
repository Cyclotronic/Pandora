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
    load_calibration_results_file, save_calibration_results_file, InstrumentUserTags,
    RunConfiguration,
};
use pandora_core::report::export_results_json;
use pandora_core::{CalibrationDatasetFile, SpecGrade};

const RANGE_POINT_RESULT_KEYS: &[&str] = &[
    "annotation",
    "applied_adjustment",
    "attempt",
    "capture_stage",
    "completed_at",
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
    "measured_freq_hz",
    "nominal",
    "nominal_setpoint",
    "notes",
    "pct_of_spec_post",
    "pct_of_spec_pre",
    "phase",
    "point_label",
    "post_grade",
    "post_stats",
    "pre_grade",
    "pre_stats",
    "range_token",
    "ref_uncert_ppm",
    "run_id",
    "skipped_reason",
    "spec_ppm",
    "spec_source",
    "tur",
    "unit",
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
    assert_eq!(ds.schema_version, 1);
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
    assert_eq!(ds.schema_version, 1);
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
    assert_eq!(ds.schema_version, 1);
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
    assert_eq!(value["schema_version"], 1);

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
    assert_eq!(ds.schema_version, 1);
    assert_eq!(ds.calibrator_id, "");
    assert_eq!(ds.results.len(), 4);
    assert_eq!(ds.results[0].point_label, "10 V");
    assert_eq!(ds.results[0].spec_source, "");
    assert_eq!(ds.results[0].pre_stats.effective_kept_count(), 4);
    assert!(ds.results[1].post_stats.is_some());
    let _ = std::fs::remove_dir_all(dir);
}
