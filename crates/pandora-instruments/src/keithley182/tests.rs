//! Unit and simulated-transport integration tests for the Keithley Model 182 / 182-M driver.

use super::*;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use std::time::Duration;

#[test]
fn u0_status_and_u1_error_parsing() {
    let id = parse_u0_status_reply("182A020000000000000").expect("valid U0X");
    assert_eq!(id.manufacturer, "KEITHLEY");
    assert_eq!(id.model, "182");

    let id_m = parse_u0_status_reply("182M01000000000000").expect("valid 182-M U0X");
    assert_eq!(id_m.model, "182-M");

    assert!(parse_u0_status_reply("HP3458A").is_err());

    let no_err = parse_u1_error_reply("000000000000").expect("clean U1X");
    assert!(no_err.is_empty());

    let errs = parse_u1_error_reply("100010000000").expect("decoded U1X");
    assert_eq!(errs.len(), 2);
    assert!(errs[0].contains("IDDC"));
    assert!(errs[1].contains("Calibration"));
}

#[test]
fn reading_and_overload_parsing() {
    let v1 = parse_reading_reply("NDCV+1.234567E-03").expect("prefixed reading");
    assert!((v1 - 1.234567e-3).abs() < 1e-12);

    let v2 = parse_reading_reply("-2.500000E-06").expect("bare reading");
    assert!((v2 + 2.5e-6).abs() < 1e-15);

    assert!(matches!(
        parse_reading_reply("ODCV+9.999999E+37"),
        Err(Keithley182Error::Overload)
    ));
    assert!(matches!(
        parse_reading_reply("+9.9E+37"),
        Err(Keithley182Error::Overload)
    ));
}

#[test]
fn ddc_configure_commands_and_40v_protection_ceiling() {
    let cfg = Keithley182MeasureConfig {
        range_v: 3e-3,
        autorange: false,
        resolution: Keithley182Resolution::Digits6_5,
        integration_rate: Keithley182IntegrationRate::Slow100ms,
        analog_filter: true,
        digital_filter: Keithley182DigitalFilter::Slow,
        rel_enabled: true,
        trigger_mode: Keithley182TriggerMode::OneShotOnX,
    };
    let cmds = build_configure_commands(&cfg).expect("valid 3 mV config");
    assert_eq!(cmds[0], "B1G0T4R1S2X");
    assert_eq!(cmds[1], "O1P3Z1X");

    // 50 V exceeds ±40 V HI-LO continuous ceiling and must be rejected.
    let mut bad_cfg = cfg;
    bad_cfg.range_v = 50.0;
    assert!(matches!(
        build_configure_commands(&bad_cfg),
        Err(Keithley182Error::InputLimitExceeded(_))
    ));
    assert!(matches!(
        build_adjustment_value_command(45.0),
        Err(Keithley182Error::InputLimitExceeded(_))
    ));
}

#[test]
fn thermal_emf_reversal_cancels_constant_offset() {
    // True signal = 1.500000 mV, thermal EMF = +0.000120 mV (+120 nV)
    let v_pos = 1.5e-3 + 120e-9;
    let v_neg = -1.5e-3 + 120e-9;
    let rev = compute_182_thermal_reversal(v_pos, v_neg);
    assert!((rev.corrected_value_v - 1.5e-3).abs() < 1e-12);
    assert!((rev.thermal_emf_offset_v - 120e-9).abs() < 1e-12);
}

#[test]
fn published_uncertainty_specs_match_manual_windows() {
    // 3 mV full scale, 1 Year: 60 ppm rdg + 16 ppm rng = 76 ppm total
    let u_3mv =
        keithley182_uncertainty_for_value(3e-3, Keithley182CalWindow::Year1).expect("3 mV spec");
    assert!((u_3mv.total_ppm - 76.0).abs() < 1e-6);

    // 30 V full scale, 24 Hours: 10 ppm rdg + 4 ppm rng = 14 ppm total
    let u_30v =
        keithley182_uncertainty_for_value(30.0, Keithley182CalWindow::Hours24).expect("30 V spec");
    assert!((u_30v.total_ppm - 14.0).abs() < 1e-6);

    // Above 30 V range (e.g. 50 V) has no spec entry
    assert!(keithley182_uncertainty_for_value(50.0, Keithley182CalWindow::Year1).is_none());
}

#[test]
fn adjustment_catalogs_cover_standard_and_low_level_pcal() {
    let std_steps = standard_182_adjustment_steps();
    assert_eq!(std_steps.len(), 5);
    assert_eq!(std_steps.last().unwrap().ddc_command, "L1X");

    let pcal_steps = low_level_pcal_182_adjustment_steps();
    assert_eq!(pcal_steps.len(), 11);
    assert!(pcal_steps.iter().any(|s| s.uses_external_divider));
    assert!(pcal_steps.iter().any(|s| s.supports_polarity_reversal));
    assert_eq!(pcal_steps.last().unwrap().ddc_command, "L1X");
}

#[test]
fn simulated_keithley182_roundtrip_and_readonly_gate() {
    let hub = TransportHub::new();
    let ep = EndpointConfig::Simulated {
        profile: "keithley182".to_string(),
        pad: 12,
    };

    // VerificationOutput allows full measurement & zero-point nulling, but blocks adjustment writes.
    let sess = hub
        .open_session_with_timeout(
            "k182_test",
            ep.clone(),
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(2),
        )
        .expect("open simulated k182");
    let mut drv = Keithley182Driver::new(sess);
    let id = drv.initialize().expect("init k182");
    assert_eq!(id.model, "182");
    assert!(!id.firmware.is_empty());

    let cfg = Keithley182MeasureConfig {
        range_v: 3e-3,
        analog_filter: true,
        digital_filter: Keithley182DigitalFilter::Slow,
        ..Default::default()
    };
    drv.configure(&cfg).expect("configure 3 mV");
    let r = drv.read_single().expect("read single");
    assert!(r.value_v.is_finite());

    let zero = drv.acquire_zero_point_null(3).expect("acquire zero null");
    assert!(zero.is_finite());
    assert!(drv.live_state().rel_enabled);
    drv.disable_zero_null().expect("disable zero null");
    assert!(!drv.live_state().rel_enabled);

    // Read-only adjustment status query works
    let adj_status = drv.query_adjustment_status().expect("query U11X/U14X");
    assert!(!adj_status.cal_constants_raw.is_empty());

    // Adjustment store (L1X) MUST be refused outside CalibrationUnlocked!
    assert!(drv.store_adjustment_constants().is_err());

    // CalibrationUnlocked permits adjustment step + NVRAM store on simulator
    let cal_sess = hub
        .open_session_with_timeout(
            "k182_cal",
            ep,
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(2),
        )
        .expect("open cal session");
    let mut cal_drv = Keithley182Driver::new(cal_sess);
    let steps = standard_182_adjustment_steps();
    cal_drv
        .execute_adjustment_step(&steps[0])
        .expect("zero step allowed in CalibrationUnlocked");
    cal_drv
        .store_adjustment_constants()
        .expect("L1X allowed in CalibrationUnlocked");
}
