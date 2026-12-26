use super::*;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[test]
fn parses_datron_4950_idn_and_options() {
    let idn = parse_idn_reply("WAVETEK,4950,SIM004950,V1.06").expect("valid 4950 IDN");
    assert_eq!(idn.manufacturer, "WAVETEK");
    assert_eq!(idn.model, "4950");
    assert_eq!(idn.serial, "SIM004950");
    assert_eq!(idn.firmware, "V1.06");

    assert!(parse_idn_reply("DATRON,1281,SIM001281,V3.12").is_err());

    let opts = Datron4950Options::parse("10,20,30,40");
    assert!(opts.opt10_acv);
    assert!(opts.opt20_ohms);
    assert!(opts.opt30_current);
    assert!(opts.opt40_rear_inputs);

    let none = Datron4950Options::parse("0");
    assert!(!none.opt10_acv && !none.opt20_ohms && !none.opt30_current && !none.opt40_rear_inputs);
}

#[test]
fn builds_expected_measure_commands_including_hires_acv_and_true_ohms() {
    let dcv = build_measure_command(
        Datron4950Function::DcVolts,
        Some(10.0),
        Datron4950Resolution::Res8_5,
        false,
        Datron4950Coupling::AcCoupled,
        Datron4950AcFilterBand::Auto,
        None,
        true,
        false,
        true,
        Datron4950GuardMode::Internal,
    );
    assert_eq!(dcv, "DCV 10,RESL8,FAST_OFF,FILT_ON,INT_GRD");

    let acv_hi = build_measure_command(
        Datron4950Function::AcVolts,
        Some(10.0),
        Datron4950Resolution::Res8_5,
        true,
        Datron4950Coupling::DcCoupled,
        Datron4950AcFilterBand::Auto,
        Some(20.0),
        false,
        true,
        false,
        Datron4950GuardMode::External,
    );
    assert_eq!(acv_hi, "ACV 10,RESL6,FAST_OFF,DCCP,FILT10HZ,EXT_GRD");

    let true_ohm = build_measure_command(
        Datron4950Function::TrueOhms,
        Some(10e3),
        Datron4950Resolution::Res8_5,
        false,
        Datron4950Coupling::AcCoupled,
        Datron4950AcFilterBand::Auto,
        None,
        true,
        false,
        false,
        Datron4950GuardMode::Internal,
    );
    assert_eq!(
        true_ohm,
        "OHMS 10000,RESL8,FAST_OFF,FILT_ON,FOUR_WR,TRUE_OHMS,INT_GRD"
    );
}

#[test]
fn enforces_input_protection_ceilings_and_4953_shunt_gating() {
    assert!(validate_input_limits(Datron4950Function::DcVolts, 1000.0, None, false).is_ok());
    assert!(validate_input_limits(Datron4950Function::DcVolts, 1050.0, None, false).is_err());

    // 1000 V * 100 kHz = 1e8 V*Hz > 2e7 V*Hz ceiling
    assert!(
        validate_input_limits(Datron4950Function::AcVolts, 1000.0, Some(100e3), false).is_err()
    );
    assert!(validate_input_limits(Datron4950Function::AcVolts, 100.0, Some(100e3), false).is_ok());

    // Internal shunt limited to 1 A; Model 4953 enables up to 10 A
    assert!(validate_input_limits(Datron4950Function::DcCurrent, 1.0, None, false).is_ok());
    assert!(validate_input_limits(Datron4950Function::DcCurrent, 5.0, None, false).is_err());
    assert!(validate_input_limits(Datron4950Function::DcCurrent, 10.0, None, true).is_ok());
    assert!(validate_input_limits(Datron4950Function::DcCurrent, 11.0, None, true).is_err());
}

#[test]
fn printed_transfer_stability_specs_lookup_matches_expected_terms() {
    // 10 V DCV 30-day transfer stability = 2.0 + 0.1 = 2.1 ppm
    let dcv10_30d = datron4950_uncertainty_for_value(
        Datron4950Function::DcVolts,
        10.0,
        None,
        Datron4950CalWindow::Days30,
        None,
    )
    .expect("10V DCV 30d spec");
    assert!((dcv10_30d.ppm_uncertainty.unwrap() - 2.1).abs() < 1e-9);

    // 10 V ACV @ 1 kHz 30-day transfer stability = 12.0 + 2.0 = 14.0 ppm
    let acv10_1k = datron4950_uncertainty_for_value(
        Datron4950Function::AcVolts,
        10.0,
        Some(1000.0),
        Datron4950CalWindow::Days30,
        None,
    )
    .expect("10V ACV 1kHz 30d spec");
    assert!((acv10_1k.ppm_uncertainty.unwrap() - 14.0).abs() < 1e-9);

    // 10 kOhm 30-day transfer stability = 3.6 + 0.5 = 4.1 ppm
    let ohm10k = datron4950_uncertainty_for_value(
        Datron4950Function::TrueOhms,
        10e3,
        None,
        Datron4950CalWindow::Days30,
        None,
    )
    .expect("10k Ohm 30d spec");
    assert!((ohm10k.ppm_uncertainty.unwrap() - 4.1).abs() < 1e-9);

    // 10 mA DCI 30-day transfer stability = 9.0 + 0.8 = 9.8 ppm
    let dci10m = datron4950_uncertainty_for_value(
        Datron4950Function::DcCurrent,
        10e-3,
        None,
        Datron4950CalWindow::Days30,
        None,
    )
    .expect("10mA DCI 30d spec");
    assert!((dci10m.ppm_uncertainty.unwrap() - 9.8).abs() < 1e-9);

    // 10 mA ACI @ 1 kHz 30-day transfer stability = 48.0 + 8.0 = 56.0 ppm
    let aci10m = datron4950_uncertainty_for_value(
        Datron4950Function::AcCurrent,
        10e-3,
        Some(1000.0),
        Datron4950CalWindow::Days30,
        None,
    )
    .expect("10mA ACI 1kHz 30d spec");
    assert!((aci10m.ppm_uncertainty.unwrap() - 56.0).abs() < 1e-9);
}

#[test]
fn parses_readings_and_detects_overload() {
    assert!((parse_reading_reply("+1.00000012E+01").unwrap() - 10.0000012).abs() < 1e-12);
    assert!(matches!(
        parse_reading_reply("OVLD"),
        Err(Datron4950Error::Overload)
    ));
    assert!(matches!(
        parse_reading_reply("+9.90000000E+37"),
        Err(Datron4950Error::Overload)
    ));
}

#[test]
fn simulator_end_to_end_sync_configure_read_and_self_test() {
    let hub = TransportHub::new();
    let ep = EndpointConfig::Simulated {
        profile: "Datron 4950".to_string(),
        pad: DATRON4950_DEFAULT_GPIB_PAD,
    };
    let sess = hub
        .open_session_with_timeout(
            "Datron 4950",
            ep,
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(5),
        )
        .expect("open simulated Datron 4950");
    let mut drv = Datron4950Driver::new(sess);
    let st = drv.sync_live_state().expect("sync live state");
    assert_eq!(st.identity.model, "4950");
    assert!(st.options.opt10_acv && st.options.opt40_rear_inputs);

    drv.set_input_terminal(Datron4950InputTerminal::Rear)
        .expect("switch to rear");
    assert_eq!(
        drv.query_input_terminal().unwrap(),
        Datron4950InputTerminal::Rear
    );

    drv.configure_high_res_acv(
        Some(10.0),
        Some(1000.0),
        Datron4950Coupling::AcCoupled,
        Datron4950AcFilterBand::Auto,
        Some(Datron4950InputTerminal::Front),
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
