use super::*;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};

#[test]
fn parses_hp_agilent_keysight_34420a_idn_and_rejects_others() {
    let id1 = parse_idn_reply("HEWLETT-PACKARD,34420A,US00000001,10-5-2").unwrap();
    assert_eq!(id1.model, "34420A");
    assert_eq!(id1.serial, "US00000001");

    let id2 = parse_idn_reply("AGILENT TECHNOLOGIES,34420A,MY00000002,11-5-2").unwrap();
    assert_eq!(id2.manufacturer, "AGILENT TECHNOLOGIES");

    assert!(parse_idn_reply("HEWLETT-PACKARD,34401A,US00000001,10-5-2").is_err());
    assert!(parse_idn_reply("KEITHLEY INSTRUMENTS INC.,MODEL 2182A,0000001,C01").is_err());
}

#[test]
fn enforces_ch1_and_ch2_range_and_input_protection_ceilings() {
    assert_eq!(
        validate_34420a_range(Hp34420aFunction::DcVoltsCh1, 1e-3).unwrap(),
        1e-3
    );
    assert_eq!(
        validate_34420a_range(Hp34420aFunction::DcVoltsCh1, 100.0).unwrap(),
        100.0
    );
    assert!(validate_34420a_range(Hp34420aFunction::DcVoltsCh1, 200.0).is_err());

    // CH2 does NOT support 1 mV or >12 V peak
    assert!(validate_34420a_range(Hp34420aFunction::DcVoltsCh2, 1e-3).is_err());
    assert_eq!(
        validate_34420a_range(Hp34420aFunction::DcVoltsCh2, 10e-3).unwrap(),
        10e-3
    );
    assert_eq!(
        validate_34420a_range(Hp34420aFunction::DcVoltsCh2, 10.0).unwrap(),
        10.0
    );
    assert!(validate_34420a_range(Hp34420aFunction::DcVoltsCh2, 100.0).is_err());
}

#[test]
fn detects_overload_sentinel_and_computes_thermal_emf_reversal() {
    assert!(matches!(
        parse_reading_reply("+9.90000000E+37"),
        Err(Hp34420aError::Overload)
    ));
    assert!(matches!(
        parse_reading_reply("-9.9E37"),
        Err(Hp34420aError::Overload)
    ));
    let v = parse_reading_reply("+1.0000025E-03").unwrap();
    assert!((v - 1.0000025e-3).abs() < 1e-12);

    // True +10.000000 mV signal with +1.2 uV constant thermal EMF
    let rev = compute_thermal_reversal(10.0012e-3, -9.9988e-3);
    assert!((rev.corrected_value_si - 10.0e-3).abs() < 1e-12);
    assert!((rev.thermal_emf_offset_si - 1.2e-6).abs() < 1e-12);
}

#[test]
fn builds_scpi_for_ch1_dcv_dry_circuit_ohms_and_null() {
    let cfg = Hp34420aMeasureConfig {
        function: Hp34420aFunction::DryCircuitOhms4W,
        range: 100.0,
        autorange: false,
        nplc: 10.0,
        autozero: true,
        filter_enabled: true,
        filter_type: Hp34420aFilterType::Both,
        digital_filter_response: Hp34420aDigitalFilterResponse::Slow,
        ocomp: true,
        voltage_limit: Hp34420aVoltageLimit::Mv20,
        null_enabled: true,
        null_offset_si: Some(1.5e-6),
    };
    let cmds = build_configure_commands(&cfg).unwrap();
    assert!(cmds.iter().any(|c| c.starts_with("CONF:FRES 1.000000E2")));
    assert!(cmds.iter().any(|c| c == "SENS:FRES:VLIM:STAT ON"));
    assert!(cmds.iter().any(|c| c == "SENS:FRES:VLIM:VAL 0.020"));
    assert!(cmds.iter().any(|c| c == "SENS:FRES:OCOMP ON"));
    assert!(cmds.iter().any(|c| c == "INP:FILT:DIG:RESP SLOW"));
    assert!(cmds.iter().any(|c| c == "CALC:FUNC NULL"));
    assert!(cmds.iter().any(|c| c == "CALC:STAT ON"));
}

#[test]
fn published_34420a_specs_cover_nanovolt_and_ohms_ranges() {
    let u_1mv = hp34420a_uncertainty_for_value(
        Hp34420aFunction::DcVoltsCh1,
        1e-3,
        Hp34420aCalWindow::Year1,
    )
    .unwrap();
    assert_eq!(u_1mv.range, 1e-3);
    assert!((u_1mv.total_ppm - 70.0).abs() < 1e-9);

    let u_10v = hp34420a_uncertainty_for_value(
        Hp34420aFunction::DcVoltsCh1,
        10.0,
        Hp34420aCalWindow::Hours24,
    )
    .unwrap();
    assert!((u_10v.total_ppm - 6.5).abs() < 1e-9);

    let u_dry = hp34420a_uncertainty_for_value(
        Hp34420aFunction::DryCircuitOhms4W,
        100.0,
        Hp34420aCalWindow::Days90,
    )
    .unwrap();
    assert_eq!(u_dry.range, 100.0);
    assert!((u_dry.total_ppm - 57.0).abs() < 1e-9);
}

#[test]
fn simulated_34420a_roundtrip_nulling_and_write_gated_adjustment() {
    let hub = TransportHub::new();
    let ep = EndpointConfig::Simulated {
        pad: 23,
        profile: "hp34420a".to_string(),
    };

    // Read-only session blocks adjustment unlock
    let ro_sess = hub
        .open_session("hp34420a_ro", ep.clone(), WriteGateMode::ReadOnly)
        .unwrap();
    let mut ro_drv = Hp34420aDriver::new(ro_sess);
    let id = ro_drv.identify().unwrap();
    assert_eq!(id.model, "34420A");
    assert!(ro_drv
        .unlock_adjustment(HP34420A_DEFAULT_SECURITY_CODE)
        .is_err());

    // CalibrationUnlocked session supports full configuration, zero-point nulling, self-test, and adjustment
    let armed_sess = hub
        .open_session(
            "hp34420a_armed",
            ep,
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_100v: false,
            },
        )
        .unwrap();
    let mut drv = Hp34420aDriver::new(armed_sess);
    drv.initialize().unwrap();
    drv.configure(&Hp34420aMeasureConfig {
        function: Hp34420aFunction::DcVoltsCh1,
        range: 10e-3,
        nplc: 10.0,
        ..Hp34420aMeasureConfig::default()
    })
    .unwrap();

    let offset = drv.acquire_zero_point_null(3).unwrap();
    assert!(offset.is_finite());
    assert!(drv.live_state().null_enabled);

    let rdg = drv.read_single().unwrap();
    assert!(rdg.value_si.is_finite());

    let tst = drv.self_test().unwrap();
    assert!(tst.passed);

    let st_before = drv.read_adjustment_status().unwrap();
    assert!(st_before.secured);
    drv.unlock_adjustment(HP34420A_DEFAULT_SECURITY_CODE)
        .unwrap();
    let step = &low_level_pcal_34420a_adjustment_steps()[0];
    drv.execute_adjustment_step(step).unwrap();
    drv.set_adjustment_string("2026-12-24 VERIFIED").unwrap();
    drv.lock_adjustment(HP34420A_DEFAULT_SECURITY_CODE).unwrap();
    let st_after = drv.read_adjustment_status().unwrap();
    assert!(st_after.secured);
    assert!(st_after.adjustment_count > st_before.adjustment_count);
}
