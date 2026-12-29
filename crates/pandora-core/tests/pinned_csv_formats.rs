//! Delimited-text and VI files: the Cal72 slot log that is read back, and the CSV/DSV exports that
//! are only written. Each header line is pinned in full, because spreadsheets, scripts and the
//! loaders downstream find columns by position and by name.
//!
//! If one of these tests fails, a column was renamed, moved or removed. Restore it rather than
//! editing the expectation; a column ADDED at the end is expected to require updating the expected
//! text on purpose.

mod common;

use common::{fixed_time, fixture_path, read_lf, sample_result, scratch_dir, sorted_keys};
use pandora_core::protocol::{
    export_ac_flatness_records, export_linearity_records, AcFlatnessPointRecord,
    LinearityPointRecord,
};
use pandora_core::report::export_results_csv;
use pandora_core::vi_tracer::{
    export_family_csv, ViCurveFamily, ViCurveTrace, ViExtractedParams, ViSamplePoint,
    ViTestTopology,
};
use pandora_core::{
    append_sample_csv, export_datalog_csv, load_slot_csv, DatalogMeterConfig, DatalogSample,
    CAL72_CSV_HEADER,
};
use pandora_instruments::smu::SmuFamily;
use pandora_transport::EndpointConfig;

/// Counts the fields of one CSV line, honouring double-quoted fields.
fn field_count(line: &str, sep: char) -> usize {
    let mut n = 1;
    let mut quoted = false;
    for c in line.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if c == sep && !quoted {
            n += 1;
        }
    }
    n
}

// ---------------------------------------------------------------------------------------------
// Cal72 slot CSV (read back by the app)
// ---------------------------------------------------------------------------------------------

const CAL72_HEADER_LINE: &str = "timestamp_utc|elapsed_hours|slot_id|meter_id|event_kind|temp_c|cal72|cal72_ppm|cal73|cal_40k_ohm|cal_7v_ref|calnum|dcv_mean_v|rms_noise_ppm|allan_dev_ppm|nplc1_vs_100_ppm|err_codes|extra_constants|env_temp_c|env_rh_pct|env_pressure_hpa|calstr|annotation|temp_imputed";

#[test]
fn cal72_csv_header_is_pinned() {
    assert_eq!(CAL72_CSV_HEADER, CAL72_HEADER_LINE);
    assert_eq!(CAL72_CSV_HEADER.split('|').count(), 24);
}

#[test]
fn cal72_fixture_still_loads() {
    let samples =
        load_slot_csv(&fixture_path("slot_samples_example.csv"), "fallback_slot").unwrap();
    assert_eq!(samples.len(), 3);

    let s0 = &samples[0];
    assert_eq!(s0.timestamp_utc, fixed_time(8, 0, 0));
    assert_eq!(s0.slot_id, "slot_1");
    assert_eq!(s0.meter_id, "0000000");
    assert_eq!(s0.event_kind, "PASSIVE");
    assert_eq!(s0.temp_c, 38.25);
    assert_eq!(s0.cal72, 0.9977);
    assert_eq!(s0.elapsed_hours, 0.0);
    assert_eq!(s0.cal72_ppm, 0.0);
    assert_eq!(s0.cal73, Some(1.000123));
    assert_eq!(s0.cal_40k_ohm, Some(40_000.5));
    assert_eq!(s0.cal_7v_ref, Some(7.1234));
    assert_eq!(s0.calnum, Some(12));
    assert_eq!(s0.dcv_mean_v, Some(10.000_001));
    assert_eq!(s0.rms_noise_ppm, Some(0.012));
    assert_eq!(s0.allan_dev_ppm, Some(0.008));
    assert_eq!(s0.nplc1_vs_100_ppm, Some(0.4));
    assert_eq!(s0.err_codes, "");
    assert!(s0.extra_constants.is_empty());
    assert_eq!(s0.env_temp_c, Some(23.1));
    assert_eq!(s0.env_rh_pct, Some(45.5));
    assert_eq!(s0.env_pressure_hpa, Some(1013.2));
    assert_eq!(s0.calstr, "");
    assert_eq!(s0.annotation, None);

    let s1 = &samples[1];
    assert_eq!(s1.event_kind, "ACAL_DCV");
    assert_eq!(s1.elapsed_hours, 1.0);
    assert!((s1.cal72_ppm - 2.0046).abs() < 1e-3);
    assert_eq!(s1.extra_constants.len(), 2);
    assert_eq!(s1.extra_constants["CAL78_R10k"], 1.00005);
    assert_eq!(s1.extra_constants["CAL71_DCV1V"], 0.99998);
    assert_eq!(s1.calstr, "EXAMPLE CALSTR");
    assert_eq!(s1.annotation.as_deref(), Some("after acal"));

    let s2 = &samples[2];
    assert_eq!(s2.event_kind, "FAULT");
    assert_eq!(s2.err_codes, "114;205");
    assert_eq!(s2.elapsed_hours, 2.0);
    assert_eq!(s2.cal73, None);
    assert_eq!(s2.cal_40k_ohm, None);
    assert_eq!(s2.cal_7v_ref, None);
    assert_eq!(s2.calnum, None);
    assert_eq!(s2.dcv_mean_v, None);
    assert_eq!(s2.env_temp_c, None);
    assert_eq!(s2.annotation, None);

    // The fixture predates the `temp_imputed` column: every flag defaults to false.
    assert!(samples.iter().all(|s| !s.temp_imputed));
}

#[test]
fn cal72_fixture_is_reproduced_by_the_writer_plus_trailing_flag_column() {
    let fixture = fixture_path("slot_samples_example.csv");
    let samples = load_slot_csv(&fixture, "fallback_slot").unwrap();
    let dir = scratch_dir("cal72_roundtrip");
    let out = dir.join("slot.csv");
    for s in &samples {
        append_sample_csv(&out, s).unwrap();
    }
    // The fixture is legacy v1 (comma-delimited, no `temp_imputed`); the v3 writer emits
    // `# pandora_schema_version=3`, the pipe-delimited header, and pipe-delimited rows with `|0`.
    let expected: String = std::iter::once("# pandora_schema_version=3\n".to_string())
        .chain(
            read_lf(&fixture)
                .lines()
                .enumerate()
                .map(|(i, l)| {
                    if i == 0 {
                        format!("{CAL72_CSV_HEADER}\n")
                    } else {
                        let pipe_row = l.replace(',', "|");
                        format!("{pipe_row}|0\n")
                    }
                })
                .collect::<Vec<_>>(),
        )
        .collect();
    assert_eq!(read_lf(&out), expected);
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------
// Results CSV
// ---------------------------------------------------------------------------------------------

const RESULTS_CSV_HEADER: &str = "index,completed_at_utc,phase,function,test_point,cal_range,uut_output,unit,freq_hz,measured_freq_hz,as_found_std_reading,as_found_deviation,as_found_rel_dev_ppm,as_found_median_ppm,as_found_dmm_uncert_ppm,uut_spec_ppm,as_found_total_uncert_ppm,ref_dmm_uncert_ppm,tur,as_found_pct_total_uncert,as_found_grade,applied_adjustment,as_returned_std_reading,as_returned_rel_dev_ppm,as_returned_dmm_uncert_ppm,as_returned_total_uncert_ppm,as_returned_pct_total_uncert,as_returned_grade,as_found_verdict,as_returned_verdict,verdict,spec_source,skipped_reason,kept_samples,discarded_samples,env_temp_c,env_rh_pct,env_pressure_hpa,env_temp_std_c,env_rh_std_pct,env_pressure_std_hpa,notes,annotation,row_kind,point_id,run_id,attempt,readback_at_utc,failed_attempts,source_footprint_id,reference_footprint_id,interconnect_footprint_ids,auxiliary_footprint_ids,evaluation_profile";

#[test]
fn results_csv_header_is_pinned() {
    let dir = scratch_dir("results_csv");
    let path = dir.join("results.csv");
    let with_post = sample_result();
    let mut pre_only = sample_result();
    pre_only.index = 1;
    pre_only.post_stats = None;
    pre_only.post_grade = None;
    pre_only.pct_of_spec_post = None;
    pre_only.applied_adjustment = None;
    export_results_csv(&[with_post, pre_only], &path).unwrap();

    let text = read_lf(&path);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0], RESULTS_CSV_HEADER);
    assert_eq!(RESULTS_CSV_HEADER.split(',').count(), 54);
    // Every data row keeps the same number of columns as the header.
    assert_eq!(field_count(lines[1], ','), 54);
    assert_eq!(field_count(lines[2], ','), 54);

    // Column positions that spreadsheets and scripts rely on.
    let cols: Vec<&str> = RESULTS_CSV_HEADER.split(',').collect();
    let row1: Vec<&str> = lines[1].split(',').collect();
    let at = |name: &str| row1[cols.iter().position(|c| *c == name).unwrap()];
    assert_eq!(at("index"), "1");
    assert_eq!(at("completed_at_utc"), "2026-03-14T09:30:00+00:00");
    assert_eq!(at("phase"), "PerformanceVerification");
    assert_eq!(at("unit"), "V");
    assert_eq!(at("kept_samples"), "4");
    assert_eq!(at("discarded_samples"), "1");
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------
// Linearity and AC flatness CSV / DSV
// ---------------------------------------------------------------------------------------------

const LINEARITY_COLUMNS: &str = "step_index,sweep_order_index,completed_at_utc,function,range_token,pct_full_scale,nominal,unit,freq_hz,measured_mean,measured_median,raw_error_ppm_fs,inl_residual_ppm_fs,stdev_ppm_fs,kept_samples,discarded_samples,meter_temp_c,env_temp_c,env_rh_pct,env_pressure_hpa";

const AC_FLATNESS_COLUMNS: &str = "point_index,amp_index,freq_index,completed_at_utc,function,range_token,programmed_amplitude,unit,programmed_freq_hz,measured_freq_hz,measured_mean,measured_median,abs_error,error_ppm,error_pct,error_db,flatness_vs_ref_ppm,stdev_ppm,ref_uncert_ppm,uut_spec_ppm,pct_of_spec,kept_samples,discarded_samples,meter_temp_c,env_temp_c,env_rh_pct,env_pressure_hpa";

fn linearity_record() -> LinearityPointRecord {
    LinearityPointRecord {
        step_index: 3,
        sweep_order_index: 7,
        completed_at: fixed_time(11, 0, 0),
        function: "DCV".to_string(),
        range_token: "R10V".to_string(),
        pct_full_scale: 50.0,
        nominal: 5.0,
        unit: "V".to_string(),
        freq_hz: 0.0,
        measured_mean: 5.000_002,
        measured_median: 5.000_001,
        raw_error_ppm_fs: 0.2,
        inl_residual_ppm_fs: -0.05,
        stdev_ppm_fs: 0.01,
        kept_samples: 9,
        discarded_samples: 1,
        meter_temp_c: Some(38.5),
        env_temp_c: Some(23.1),
        env_rh_pct: Some(45.5),
        env_pressure_hpa: Some(1013.2),
        aux_readings: vec![],
        raw_readings: vec![],
        discarded_readings: vec![],
        annotation: Some("note".to_string()),
        spec_ppm: None,
        ref_uncert_ppm: None,
        tur: None,
        pct_of_spec: None,
        grade: None,
        spec_source: None,
        capture_context: None,
    }
}

fn ac_flatness_record() -> AcFlatnessPointRecord {
    AcFlatnessPointRecord {
        point_index: 4,
        amp_index: 1,
        freq_index: 2,
        completed_at: fixed_time(12, 0, 0),
        function: "ACV".to_string(),
        range_token: "R1V".to_string(),
        programmed_amplitude: 1.0,
        unit: "V".to_string(),
        programmed_freq_hz: 10_000.0,
        measured_freq_hz: Some(10_000.4),
        measured_mean: 1.000_05,
        measured_median: 1.000_04,
        abs_error: 0.000_05,
        error_ppm: 50.0,
        error_pct: 0.005,
        error_db: 0.000_434,
        flatness_vs_ref_ppm: Some(12.5),
        stdev_ppm: 3.0,
        ref_uncert_ppm: Some(24.0),
        uut_spec_ppm: Some(100.0),
        pct_of_spec: Some(50.0),
        kept_samples: 9,
        discarded_samples: 1,
        meter_temp_c: Some(38.5),
        env_temp_c: Some(23.1),
        env_rh_pct: Some(45.5),
        env_pressure_hpa: Some(1013.2),
        raw_readings: vec![],
        discarded_readings: vec![],
        is_reference_point: false,
        annotation: Some("note".to_string()),
        tur: None,
        grade: None,
        spec_source: None,
        capture_context: None,
    }
}

#[test]
fn linearity_csv_and_dsv_are_pinned() {
    let dir = scratch_dir("linearity");
    let csv = dir.join("lin.csv");
    let dsv = dir.join("lin.dsv");
    let rec = linearity_record();
    export_linearity_records(std::slice::from_ref(&rec), &csv, false).unwrap();
    export_linearity_records(std::slice::from_ref(&rec), &dsv, true).unwrap();

    let csv_text = read_lf(&csv);
    let csv_lines: Vec<&str> = csv_text.lines().collect();
    assert_eq!(csv_lines.len(), 2);
    assert_eq!(csv_lines[0], LINEARITY_COLUMNS);
    assert_eq!(field_count(csv_lines[1], ','), 20);
    assert_eq!(csv_lines[1], "3,7,2026-03-14T11:00:00+00:00,DCV,R10V,50.0000,5.000000000e0,V,0.000,5.0000020000e0,5.0000010000e0,+0.2000,-0.0500,0.0100,9,1,38.500,23.100,45.50,1013.20");

    let dsv_text = read_lf(&dsv);
    let dsv_lines: Vec<&str> = dsv_text.lines().collect();
    assert_eq!(dsv_lines.len(), 2);
    assert_eq!(dsv_lines[0], LINEARITY_COLUMNS.replace(',', ";"));
    assert_eq!(dsv_lines[1], csv_lines[1].replace(',', ";"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ac_flatness_csv_and_dsv_are_pinned() {
    let dir = scratch_dir("ac_flatness");
    let csv = dir.join("acf.csv");
    let dsv = dir.join("acf.dsv");
    let rec = ac_flatness_record();
    export_ac_flatness_records(std::slice::from_ref(&rec), &csv, false).unwrap();
    export_ac_flatness_records(std::slice::from_ref(&rec), &dsv, true).unwrap();

    let csv_text = read_lf(&csv);
    let csv_lines: Vec<&str> = csv_text.lines().collect();
    assert_eq!(csv_lines.len(), 2);
    assert_eq!(csv_lines[0], AC_FLATNESS_COLUMNS);
    assert_eq!(field_count(csv_lines[1], ','), 27);
    assert_eq!(csv_lines[1], "4,1,2,2026-03-14T12:00:00+00:00,ACV,R1V,1.000000000e0,V,10000.000,10000.400,1.0000500000e0,1.0000400000e0,+5.0000000000e-5,+50.0000,+0.005000,+0.000434,+12.5000,3.0000,24.0000,100.0000,+50.000,9,1,38.500,23.100,45.50,1013.20");

    let dsv_text = read_lf(&dsv);
    let dsv_lines: Vec<&str> = dsv_text.lines().collect();
    assert_eq!(dsv_lines.len(), 2);
    assert_eq!(dsv_lines[0], AC_FLATNESS_COLUMNS.replace(',', ";"));
    assert_eq!(dsv_lines[1], csv_lines[1].replace(',', ";"));
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------
// Datalog CSV
// ---------------------------------------------------------------------------------------------

const DATALOG_METER_HEADER: &str = "timestamp_utc,elapsed_secs,slot_id,function,value,unit,env_temp_c,env_rh_pct,env_pressure_hpa,resumed_after_acal,gap_before_s";

const DATALOG_COMBINED_HEADER_AB: &str = "timestamp_utc,elapsed_secs,3458A A (DCV V),3458A-B (DCV V),env_temp_c,env_rh_pct,env_pressure_hpa,resumed_after_acal,gap_before_s";

fn datalog_sample(slot: &str, secs: f64, value: f64, with_env: bool) -> DatalogSample {
    DatalogSample {
        timestamp_utc: fixed_time(13, 0, secs as u32),
        elapsed_secs: secs,
        slot_id: slot.to_string(),
        value,
        unit: "V".to_string(),
        function_label: "DCV".to_string(),
        env_temp_c: with_env.then_some(23.15),
        env_rh_pct: with_env.then_some(45.2),
        env_pressure_hpa: with_env.then_some(1013.2),
        resumed_after_acal: !with_env,
        gap_before_s: None,
        failed_reads_before: None,
    }
}

#[test]
fn datalog_csv_per_meter_and_combined_are_pinned() {
    let dir = scratch_dir("datalog");
    let endpoint = |pad| EndpointConfig::Simulated {
        profile: "hp3458a".to_string(),
        pad,
    };
    let cfg_a = DatalogMeterConfig::default_for_slot("slot_a", "3458A,A", endpoint(22), true);
    let cfg_b = DatalogMeterConfig::default_for_slot("slot_b", "3458A-B", endpoint(23), true);
    let meters = vec![
        (
            cfg_a,
            vec![
                datalog_sample("slot_a", 0.0, 10.000_001, true),
                datalog_sample("slot_a", 2.0, 10.000_002, false),
            ],
        ),
        (cfg_b, vec![datalog_sample("slot_b", 0.0, 9.999_999, true)]),
    ];
    let files = export_datalog_csv(&dir, &meters).unwrap();
    assert_eq!(files.len(), 3, "one file per meter plus the combined file");

    let name = |p: &std::path::PathBuf| p.file_name().unwrap().to_string_lossy().to_string();
    assert!(name(&files[0]).starts_with("datalog_slot_a_") && name(&files[0]).ends_with(".csv"));
    assert!(name(&files[1]).starts_with("datalog_slot_b_") && name(&files[1]).ends_with(".csv"));
    assert!(name(&files[2]).starts_with("datalog_combined_") && name(&files[2]).ends_with(".csv"));

    let a = read_lf(&files[0]);
    let a_lines: Vec<&str> = a.lines().collect();
    assert_eq!(a_lines.len(), 3);
    assert_eq!(a_lines[0], DATALOG_METER_HEADER);
    assert_eq!(
        a_lines[1],
        "2026-03-14T13:00:00+00:00,0.000,slot_a,DCV,10.0000010000,V,23.150,45.20,1013.20,false,"
    );
    assert_eq!(
        a_lines[2],
        "2026-03-14T13:00:02+00:00,2.000,slot_a,DCV,10.0000020000,V,,,,true,"
    );

    let combined = read_lf(&files[2]);
    let c_lines: Vec<&str> = combined.lines().collect();
    assert_eq!(c_lines.len(), 3);
    assert_eq!(c_lines[0], DATALOG_COMBINED_HEADER_AB);
    assert_eq!(
        c_lines[1],
        "2026-03-14T13:00:00+00:00,0.000,10.0000010000,9.9999990000,23.150,45.20,1013.20,false,"
    );
    assert_eq!(
        c_lines[2],
        "2026-03-14T13:00:02+00:00,2.000,10.0000020000,,,,,true,"
    );
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------
// VI tracer CSV and JSON
// ---------------------------------------------------------------------------------------------

fn vi_family() -> ViCurveFamily {
    let point = |point_idx: usize, v: f64, i: f64, hit: bool, note: Option<&str>| ViSamplePoint {
        run_id: 7,
        trace_idx: 0,
        point_idx,
        timestamp: fixed_time(14, 0, point_idx as u32),
        step_value: 0.0,
        v_forced: v,
        v_measured: v,
        i_measured: i,
        power_w: v * i,
        compliance_hit: hit,
        annotation: note.map(str::to_string),
    };
    ViCurveFamily {
        run_id: 7,
        started_at: fixed_time(14, 0, 0),
        completed_at: Some(fixed_time(14, 0, 5)),
        family: SmuFamily::Keithley2400,
        topology: ViTestTopology::TwoTerminalDiode,
        simulated: true,
        traces: vec![ViCurveTrace {
            trace_idx: 0,
            step_value: 0.0,
            label: "Id \"diode\"".to_string(),
            points: vec![
                point(0, 0.5, 0.001, false, None),
                point(1, 0.6, 0.01, true, Some("knee, \"hot\"")),
            ],
        }],
        extracted: ViExtractedParams {
            summary_items: vec![("Vf".to_string(), "0.6 V".to_string())],
            max_power_w: 0.006,
            compliance_hits: 1,
            total_points: 2,
        },
    }
}

const VI_CSV_HEADER: &str = "run_id,trace_idx,point_idx,timestamp_utc,step_label,step_value,v_forced_v,v_measured_v,i_measured_a,power_w,compliance_hit,annotation";

#[test]
fn vi_csv_is_pinned() {
    let text = export_family_csv(&vi_family());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0], VI_CSV_HEADER);
    assert_eq!(lines[1], "7,0,0,2026-03-14T14:00:00+00:00,\"Id \"\"diode\"\"\",0.000000000E0,5.000000000E-1,5.000000000E-1,1.000000000E-3,5.000000000E-4,false,\"\"");
    assert_eq!(lines[2], "7,0,1,2026-03-14T14:00:01+00:00,\"Id \"\"diode\"\"\",0.000000000E0,6.000000000E-1,6.000000000E-1,1.000000000E-2,6.000000000E-3,true,\"knee, \"\"hot\"\"\"");
    assert!(text.ends_with('\n'));
}

#[test]
fn vi_json_key_names_are_pinned() {
    let value = serde_json::to_value(vi_family()).unwrap();
    let keys = |v: &serde_json::Value| sorted_keys(v);
    let expect = |names: &[&str]| -> Vec<String> { names.iter().map(|s| s.to_string()).collect() };
    let note = "the serialized key names of the VI curve family changed. A renamed or removed key \
                breaks saved files; ADDING a key is expected to require updating this list on purpose.";

    assert_eq!(
        keys(&value),
        expect(&[
            "completed_at",
            "extracted",
            "family",
            "run_id",
            "simulated",
            "started_at",
            "topology",
            "traces"
        ]),
        "{note}"
    );
    assert_eq!(
        keys(&value["extracted"]),
        expect(&[
            "compliance_hits",
            "max_power_w",
            "summary_items",
            "total_points"
        ]),
        "{note}"
    );
    let trace = &value["traces"][0];
    assert_eq!(
        keys(trace),
        expect(&["label", "points", "step_value", "trace_idx"]),
        "{note}"
    );
    assert_eq!(
        keys(&trace["points"][0]),
        expect(&[
            "annotation",
            "compliance_hit",
            "i_measured",
            "point_idx",
            "power_w",
            "run_id",
            "step_value",
            "timestamp",
            "trace_idx",
            "v_forced",
            "v_measured"
        ]),
        "{note}"
    );
    // Enumerations are stored by name.
    assert_eq!(value["family"], "keithley2400");
    assert_eq!(value["topology"], "two_terminal_diode");
}

#[test]
fn vi_json_written_without_annotations_still_loads() {
    let mut value = serde_json::to_value(vi_family()).unwrap();
    for point in value["traces"][0]["points"].as_array_mut().unwrap() {
        point.as_object_mut().unwrap().remove("annotation");
    }
    let loaded: ViCurveFamily = serde_json::from_value(value).unwrap();
    assert_eq!(loaded.traces[0].points.len(), 2);
    assert_eq!(loaded.traces[0].points[0].annotation, None);
}
