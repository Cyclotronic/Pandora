use chrono::Utc;
use pandora_analysis::uncertainty_budget::{evaluate_plan_uncertainty, ReferenceInstrumentKind};
use pandora_core::datalogger::{DatalogMeterConfig, DatalogSample, DatalogSummaryChartBounds};
use pandora_core::manual_specs::CalInterval;
use pandora_core::protocol::{
    CalibratorFamily, EditableTestPoint, PointDetectorChoice, RunConfiguration, SenseModeChoice,
};
use pandora_core::GraphTimeAxisMode;
use pandora_reporting::{
    export_datalog_pdf_reports, export_datalog_pdf_reports_with_bounds, install_pdf_report_hooks,
    write_uncertainty_budget_pdf_report,
};

#[test]
fn datalogger_pdf_renders_both_timestamp_and_elapsed_modes() {
    let tmp = std::env::temp_dir().join("pandora_reporting_datalog_time_axis_modes_pdf_test");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-18T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let cfg = DatalogMeterConfig::default_for_slot(
        "m1",
        "3458A-1",
        pandora_transport::EndpointConfig::Simulated {
            profile: "hp3458a".to_string(),
            pad: 22,
        },
        true,
    );
    let samples: Vec<DatalogSample> = (0..12)
        .map(|k| DatalogSample {
            timestamp_utc: t0 + chrono::Duration::seconds((k as i64) * 300),
            elapsed_secs: (k as f64) * 300.0,
            slot_id: "m1".to_string(),
            value: 10.000_000 + (k as f64) * 1.0e-7,
            unit: "V".to_string(),
            function_label: "DCV".to_string(),
            env_temp_c: Some(23.1 + (k as f64) * 0.02),
            env_rh_pct: Some(45.0),
            env_pressure_hpa: Some(1013.2),
            resumed_after_acal: false,
            gap_before_s: None,
            failed_reads_before: None,
        })
        .collect();
    let payload = vec![(cfg, samples)];

    let el_dir = tmp.join("elapsed");
    let el_pdfs = export_datalog_pdf_reports(&el_dir, &payload).expect("Elapsed PDF export");
    assert_eq!(el_pdfs.individual_pdfs.len(), 1);
    let el_bytes = std::fs::read(&el_pdfs.combined_pdf).unwrap();
    assert!(el_bytes.starts_with(b"%PDF-"));
    assert!(el_bytes.len() > 4000);

    let ts_dir = tmp.join("timestamp");
    let ts_pdfs = export_datalog_pdf_reports_with_bounds(
        &ts_dir,
        &payload,
        Some(DatalogSummaryChartBounds {
            time_axis_mode: GraphTimeAxisMode::Timestamp,
            ..Default::default()
        }),
    )
    .expect("Timestamp PDF export");
    assert_eq!(ts_pdfs.individual_pdfs.len(), 1);
    let ts_bytes = std::fs::read(&ts_pdfs.combined_pdf).unwrap();
    assert!(ts_bytes.starts_with(b"%PDF-"));
    assert!(ts_bytes.len() > 4000);
    assert_ne!(ts_bytes, el_bytes);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn uncertainty_budget_pdf_and_core_hooks_work() {
    install_pdf_report_hooks();

    let mut cfg = RunConfiguration {
        calibrator_family: CalibratorFamily::Fluke5720A,
        ref_spec_interval: CalInterval::Hours24,
        ..Default::default()
    };
    cfg.uncertainty_budget.reference_instrument = ReferenceInstrumentKind::Hp3458A;

    let pts = vec![EditableTestPoint {
        enabled: true,
        function: "DCV".to_string(),
        range_token: "11V".to_string(),
        value: 10.0,
        unit: "V".to_string(),
        freq_hz: 0.0,
        range_lock_from: None,
        custom_ref_uncert_ppm: None,
        dmm_range_override: None,
        samples_override: None,
        reject_override: None,
        nplc_override: None,
        aper_override: None,
        soak_delay_secs: None,
        detector_override: PointDetectorChoice::Auto,
        max_retries: 2,
        gate_before: None,
        wiring_group: None,
        parallel_triggers: Vec::new(),
        sense_mode: SenseModeChoice::Auto,
        mil6010b_override: None,
        source_footprint_id: None,
        zero_null_action: Default::default(),
    }];
    let rows = evaluate_plan_uncertainty(&cfg, &pts);
    assert_eq!(rows.len(), 1);

    let pdf_path = std::env::temp_dir().join("pandora_reporting_test_uncertainty_budget.pdf");
    write_uncertainty_budget_pdf_report(&pdf_path, &cfg, &rows).expect("write PDF");
    let meta = std::fs::metadata(&pdf_path).expect("PDF metadata");
    assert!(meta.len() > 2000);
    let _ = std::fs::remove_file(&pdf_path);
}
