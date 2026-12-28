use super::*;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[test]
fn parses_datron_1271_idn_and_options() {
    let idn = parse_idn_reply("DATRON,1271,SIM001271,V3.12").expect("valid 1271 IDN");
    assert_eq!(idn.manufacturer, "DATRON");
    assert_eq!(idn.model, "1271");
    assert_eq!(idn.serial, "SIM001271");
    assert_eq!(idn.firmware, "V3.12");

    assert!(parse_idn_reply("DATRON,1281,SIM001281,V3.12").is_err());

    let opts = Datron1271Options::parse("10,20,30,40");
    assert!(opts.opt10_acv);
    assert!(opts.opt20_ohms);
    assert!(opts.opt30_current);
    assert!(opts.opt40_rear_inputs);

    let pos = Datron1271Options::parse("1,1,1,1,0,0,0");
    assert!(pos.opt10_acv && pos.opt30_current && pos.opt20_ohms && pos.opt40_rear_inputs);

    let none = Datron1271Options::parse("0");
    assert!(!none.opt10_acv && !none.opt20_ohms && !none.opt30_current && !none.opt40_rear_inputs);
}

#[test]
fn builds_expected_measure_commands_including_hires_acv_and_true_ohms() {
    let dcv = build_measure_command(
        Datron1271Function::DcVolts,
        Some(10.0),
        Datron1271Resolution::Res8_5,
        false,
        Datron1271Coupling::AcCoupled,
        Datron1271AcFilterBand::Auto,
        None,
        true,
        false,
        true,
        Datron1271GuardMode::Internal,
    );
    assert_eq!(dcv, "DCV 10,RESL8,FAST_OFF,FILT_ON");

    let acv_hi = build_measure_command(
        Datron1271Function::AcVolts,
        Some(10.0),
        Datron1271Resolution::Res8_5,
        true,
        Datron1271Coupling::DcCoupled,
        Datron1271AcFilterBand::Auto,
        Some(20.0),
        false,
        true,
        false,
        Datron1271GuardMode::External,
    );
    assert_eq!(acv_hi, "ACV 10,RESL6,DCCP,FILT10HZ");

    let true_ohm = build_measure_command(
        Datron1271Function::TrueOhms,
        Some(10e3),
        Datron1271Resolution::Res8_5,
        false,
        Datron1271Coupling::AcCoupled,
        Datron1271AcFilterBand::Auto,
        None,
        true,
        false,
        false,
        Datron1271GuardMode::Internal,
    );
    assert_eq!(true_ohm, "TRUE_OHMS 10000,RESL8,FAST_OFF,FILT_ON");
}

#[test]
fn enforces_input_protection_ceilings() {
    assert!(validate_input_limits(Datron1271Function::DcVolts, 1000.0, None).is_ok());
    assert!(validate_input_limits(Datron1271Function::DcVolts, 1050.0, None).is_err());

    // 1000 V * 100 kHz = 1e8 V*Hz > 2e7 V*Hz ceiling
    assert!(validate_input_limits(Datron1271Function::AcVolts, 1000.0, Some(100e3)).is_err());
    assert!(validate_input_limits(Datron1271Function::AcVolts, 100.0, Some(100e3)).is_ok());

    assert!(validate_input_limits(Datron1271Function::DcCurrent, 1.0, None).is_ok());
    assert!(validate_input_limits(Datron1271Function::DcCurrent, 2.0, None).is_err());
}

#[test]
fn printed_specs_lookup_matches_expected_terms() {
    let dcv10_24h = datron1271_uncertainty_for_value(
        Datron1271Function::DcVolts,
        10.0,
        None,
        Datron1271CalWindow::Hours24,
        None,
    )
    .expect("10V DCV 24h spec");
    assert!((dcv10_24h.ppm_uncertainty.unwrap() - 0.9).abs() < 1e-9);

    let acv10_1k = datron1271_uncertainty_for_value(
        Datron1271Function::AcVolts,
        10.0,
        Some(1000.0),
        Datron1271CalWindow::Hours24,
        None,
    )
    .expect("10V ACV 1kHz 24h spec");
    assert!((acv10_1k.ppm_uncertainty.unwrap() - 50.0).abs() < 1e-9);

    let ohm10k = datron1271_uncertainty_for_value(
        Datron1271Function::TrueOhms,
        10e3,
        None,
        Datron1271CalWindow::Hours24,
        None,
    )
    .expect("10k Ohm 24h spec");
    assert!((ohm10k.ppm_uncertainty.unwrap() - 4.5).abs() < 1e-9);
}

#[test]
fn parses_readings_and_detects_overload() {
    assert!((parse_reading_reply("+1.00000012E+01").unwrap() - 10.0000012).abs() < 1e-12);
    assert!(matches!(
        parse_reading_reply("OVLD"),
        Err(Datron1271Error::Overload)
    ));
    assert!(matches!(
        parse_reading_reply("+9.90000000E+37"),
        Err(Datron1271Error::Overload)
    ));
}

#[test]
fn simulator_end_to_end_sync_configure_read_and_self_test() {
    let hub = TransportHub::new();
    let ep = EndpointConfig::Simulated {
        profile: "Datron 1271".to_string(),
        pad: DATRON1271_DEFAULT_GPIB_PAD,
    };
    let sess = hub
        .open_session_with_timeout(
            "Datron 1271",
            ep,
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(5),
        )
        .expect("open simulated Datron 1271");
    let mut drv = Datron1271Driver::new(sess);
    let st = drv.sync_live_state().expect("sync live state");
    assert_eq!(st.identity.model, "1271");
    assert!(st.options.opt10_acv && st.options.opt40_rear_inputs);

    drv.set_input_terminal(Datron1271InputTerminal::Rear)
        .expect("switch to rear");
    assert_eq!(
        drv.live_state().input_terminal,
        Datron1271InputTerminal::Rear
    );

    drv.configure_high_res_acv(
        Some(10.0),
        Some(1000.0),
        Datron1271Coupling::AcCoupled,
        Datron1271AcFilterBand::Auto,
        Some(Datron1271InputTerminal::Front),
    )
    .expect("configure High-Res ACV");

    let cancel = AtomicBool::new(false);
    let vals = drv.read_multiple(3, &cancel).expect("read 3 samples");
    assert_eq!(vals.len(), 3);

    let tst = drv.run_self_test().expect("self-test");
    assert!(tst.passed);

    drv.park_safe_1000v().expect("park safe");
    assert_eq!(drv.live_state().meter_range, 1000.0);
}
