use super::*;
use crate::smu::{SmuChannelSetup, SmuSenseMode, SmuSourceMode};

#[test]
fn k237_soa_enforces_1100v_10ma_and_110v_100ma_tiers() {
    assert!(validate_k237_soa(100.0, 0.100).is_ok());
    assert!(validate_k237_soa(1100.0, 0.010).is_ok());
    // Above 110 V, current > 10 mA violates the 1100 V range hardware limit
    assert!(validate_k237_soa(200.0, 0.020).is_err());
    assert!(validate_k237_soa(1200.0, 0.001).is_err());
}

#[test]
fn k237_dc_step_commands_match_oem_ddc_syntax() {
    let cfg = SmuChannelSetup {
        channel_id: 1,
        source_mode: SmuSourceMode::Voltage,
        source_level: 250.0,
        compliance_limit: 0.005,
        sense_mode: SmuSenseMode::FourWireKelvin,
        guard_enabled: true,
        nplc: 1.0,
        pulse_mode: false,
        pulse_width_ms: 1.0,
        line_freq_hz: 60.0,
    };
    let cmds = build_dc_step_commands(&cfg);
    assert_eq!(cmds[0], "F0,0X");
    assert_eq!(cmds[1], "O1X");
    assert_eq!(cmds[2], "S2X");
    assert_eq!(cmds[3], "G5,0,0X");
    assert_eq!(cmds[4], "V1X");
    assert!(cmds[5].starts_with("L5.000000E-3,0X") || cmds[5].starts_with("L5.000000E-03,0X"));
    assert!(
        cmds.last().unwrap().starts_with("B2.500000E2,0,0X")
            || cmds.last().unwrap().starts_with("B2.500000E+02,0,0X")
    );
}

#[test]
fn k237_parses_g5_normal_and_overlimit_replies() {
    let norm = parse_g5_reading(
        "NSDCV+1.2500E+01,NMDCI+2.50000E-03,B0000",
        SmuSourceMode::Voltage,
    )
    .unwrap();
    assert!((norm.voltage_v - 12.5).abs() < 1e-6);
    assert!((norm.current_a - 2.5e-3).abs() < 1e-9);
    assert!(!norm.compliance_hit);

    let comp = parse_g5_reading(
        "OSDCV+5.0000E+02,OMDCI+1.00000E-02,B0000",
        SmuSourceMode::Voltage,
    )
    .unwrap();
    assert!((comp.voltage_v - 500.0).abs() < 1e-6);
    assert!((comp.current_a - 10e-3).abs() < 1e-9);
    assert!(comp.compliance_hit);
    assert!(comp.measure_overflow);

    // Measure-only 'O' prefix (e.g. >112.5% range overflow) must NOT be misclassified as compliance
    let meas_ov = parse_g5_reading(
        "NSDCV+1.0000E+01,OMDCI+1.12500E-02,B0000",
        SmuSourceMode::Voltage,
    )
    .unwrap();
    assert!(!meas_ov.compliance_hit);
    assert!(meas_ov.measure_overflow);
}

#[test]
fn k237_selects_s3x_for_50hz_mains_and_s2x_for_60hz_mains() {
    assert_eq!(
        IntegrationTime::from_nplc_with_line_freq(1.0, 50.0),
        IntegrationTime::LineCycle50Hz
    );
    assert_eq!(
        IntegrationTime::from_nplc_with_line_freq(1.0, 60.0),
        IntegrationTime::LineCycle60Hz
    );
    let cfg_50 = SmuChannelSetup {
        channel_id: 1,
        source_mode: SmuSourceMode::Voltage,
        source_level: 10.0,
        compliance_limit: 0.01,
        sense_mode: SmuSenseMode::TwoWire,
        guard_enabled: false,
        nplc: 1.0,
        pulse_mode: false,
        pulse_width_ms: 1.0,
        line_freq_hz: 50.0,
    };
    let cmds_50 = build_dc_step_commands(&cfg_50);
    assert_eq!(cmds_50[2], "S3X");
}

#[test]
fn k237_parses_u0_idn_and_u1_interlock_error() {
    let (model, rev) = parse_u0_idn("237A10\r\n").unwrap();
    assert_eq!(model, "237");
    assert_eq!(rev, "A10");

    let errs = parse_u1_error_status("ERS00010000000000000000000000");
    assert!(errs.iter().any(|e| e.contains("Interlock")));
}

#[test]
fn parse_g5_reading_rejects_overload_non_finite_and_malformed_tokens() {
    assert!(parse_g5_reading("NSDCV+1.0E+00,NMDCI+9.9E37,B0000", SmuSourceMode::Voltage).is_err());
    assert!(
        parse_g5_reading("NSDCV+9.91E+37,NMDCI+1.0E-03,B0000", SmuSourceMode::Voltage).is_err()
    );
    assert!(parse_g5_reading("NSDCV+1e999,NMDCI+1.0E-03,B0000", SmuSourceMode::Voltage).is_err());
    assert!(parse_g5_reading("NSDCV+1.0E+00,NMDCI-inf,B0000", SmuSourceMode::Voltage).is_err());
    assert!(parse_g5_reading("NSDCV+NaN,NMDCI+1.0E-03,B0000", SmuSourceMode::Voltage).is_err());
    assert!(parse_g5_reading("NSDCV+1.0E,NMDCI+1.0E-03,B0000", SmuSourceMode::Voltage).is_err());
    assert!(parse_g5_reading("\x01\x02,NMDCI+1.0E-03", SmuSourceMode::Voltage).is_err());
}
