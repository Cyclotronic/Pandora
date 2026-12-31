//! Shared helpers for the on-disk format tests.

#![allow(dead_code)]

use chrono::{DateTime, TimeZone, Utc};
use pandora_core::{CalibrationPhase, RangePointResult, SampleBurstStats, SpecGrade};
use std::path::PathBuf;

/// A fixed instant so that written files can be compared byte for byte.
pub fn fixed_time(hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, 14, hour, minute, second)
        .unwrap()
}

/// A fresh, empty scratch directory unique to this process and test.
pub fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pandora_pinned_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Path of a committed fixture file for the core crate.
pub fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

/// Reads a fixture or generated text file with line endings normalised to LF.
pub fn read_lf(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

/// A small, deterministic point result with a plain 10 V DC point and a post-adjustment burst.
pub fn sample_result() -> RangePointResult {
    let pre = SampleBurstStats::compute_with_discard(
        10.0,
        vec![10.000_030, 10.000_021, 10.000_019, 10.000_024, 10.000_022],
        1,
        Some(1.5),
    );
    let post = SampleBurstStats::compute_with_discard(
        10.0,
        vec![10.000_004, 10.000_002, 10.000_003, 10.000_001, 10.000_003],
        1,
        Some(1.5),
    );
    RangePointResult {
        index: 0,
        completed_at: fixed_time(9, 30, 0),
        phase: CalibrationPhase::PerformanceVerification,
        function: "DCV".to_string(),
        range_token: "R10V".to_string(),
        point_label: "10 V".to_string(),
        nominal_setpoint: Some(10.0),
        nominal: 10.0,
        unit: "V".to_string(),
        freq_hz: 0.0,
        spec_ppm: 5.0,
        ref_uncert_ppm: Some(1.5),
        tur: Some(3.3),
        pre_stats: pre,
        post_stats: Some(post),
        applied_adjustment: Some(-4.5e-5),
        pre_grade: SpecGrade::Pass,
        post_grade: Some(SpecGrade::Good),
        pct_of_spec_pre: 40.0,
        pct_of_spec_post: Some(8.0),
        notes: "example".to_string(),
        spec_source: "example spec".to_string(),
        skipped_reason: None,
        env_temp_c: Some(23.1),
        env_rh_pct: Some(45.5),
        env_pressure_hpa: Some(1013.2),
        env_temp_std_c: Some(0.05),
        env_rh_std_pct: Some(0.2),
        env_pressure_std_hpa: Some(0.1),
        env_sample_count: 3,
        env_temp_samples_c: vec![23.05, 23.1, 23.15],
        env_rh_samples_pct: vec![45.3, 45.5, 45.7],
        env_pressure_samples_hpa: vec![1013.1, 1013.2, 1013.3],
        measured_freq_hz: None,
        annotation: Some("operator note".to_string()),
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
}

/// Sorted top-level object keys of a serialized value.
pub fn sorted_keys(value: &serde_json::Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}
