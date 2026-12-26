//! Unit tests for the Fluke 8508A driver, protocol builders, option gating,
//! printed specifications, and simulated GPIB round-trips.

use super::*;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[test]
fn idn_and_options_parsing() {
    let idn = parse_idn_reply("FLUKE,8508A,SIM008508,2.04").expect("valid 8508A IDN");
    assert_eq!(idn.manufacturer, "FLUKE");
    assert_eq!(idn.model, "8508A");
    assert_eq!(idn.firmware, "2.04");
    assert!(parse_idn_reply("DATRON,1281,0,V3.12").is_err());

    let opt01 = Fluke8508aOptions::parse("01");
    assert!(opt01.opt01_rear_inputs_ratio);
    let none = Fluke8508aOptions::parse("0");
    assert!(!none.opt01_rear_inputs_ratio);
}

#[test]
fn two_series_range_selection_and_limits() {
    assert_eq!(
        covering_8508a_range(Fluke8508aFunction::DcVolts, 0.19),
        Some(0.2)
    );
    assert_eq!(
        covering_8508a_range(Fluke8508aFunction::DcVolts, 1.5),
        Some(2.0)
    );
    assert_eq!(
        covering_8508a_range(Fluke8508aFunction::DcVolts, 10.0),
        Some(20.0)
    );
    assert_eq!(
        covering_8508a_range(Fluke8508aFunction::DcVolts, 1050.0),
        Some(1000.0)
    );
    assert_eq!(
        covering_8508a_range(Fluke8508aFunction::DcVolts, 1060.0),
        None
    );

    assert_eq!(
        covering_8508a_range(Fluke8508aFunction::DcCurrent, 15.0),
        Some(20.0)
    );
    assert_eq!(
        covering_8508a_range(Fluke8508aFunction::DcCurrent, 21.0),
        None
    );

    assert!(validate_input_limits(Fluke8508aFunction::DcVolts, 1050.0, None).is_ok());
    assert!(validate_input_limits(Fluke8508aFunction::DcVolts, 1100.0, None).is_err());
    assert!(validate_input_limits(Fluke8508aFunction::AcVolts, 1000.0, Some(10e3)).is_ok());
    assert!(validate_input_limits(Fluke8508aFunction::AcVolts, 1000.0, Some(50e3)).is_err());
    assert!(validate_input_limits(Fluke8508aFunction::DcCurrent, 20.0, None).is_ok());
    assert!(validate_input_limits(Fluke8508aFunction::DcCurrent, 25.0, None).is_err());
    assert!(validate_input_limits(Fluke8508aFunction::TrueOhms, 20e3, None).is_ok());
    assert!(validate_input_limits(Fluke8508aFunction::TrueOhms, 50e3, None).is_err());
}

#[test]
fn measure_command_builders() {
    let acv_cmd = build_measure_command(
        Fluke8508aFunction::AcVolts,
        Some(20.0),
        Fluke8508aResolution::Res8_5,
        true,
        Fluke8508aCoupling::AcCoupled,
        Fluke8508aAcFilterBand::Auto,
        Some(50.0),
        false,
        true,
        false,
        Fluke8508aGuardMode::Internal,
    );
    assert_eq!(acv_cmd, "ACV 20,RESL6,FAST_OFF,ACCP,FILT40HZ,INT_GRD");

    let true_ohms_cmd = build_measure_command(
        Fluke8508aFunction::TrueOhms,
        Some(2000.0),
        Fluke8508aResolution::Res8_5,
        false,
        Fluke8508aCoupling::AcCoupled,
        Fluke8508aAcFilterBand::Auto,
        None,
        true,
        false,
        false,
        Fluke8508aGuardMode::External,
    );
    assert_eq!(
        true_ohms_cmd,
        "OHMS 2000,RESL8,FAST_OFF,FILT_ON,FOUR_WR,TRUE_OHMS,EXT_GRD"
    );
}

#[test]
fn reading_and_error_parsing() {
    assert!((parse_reading_reply("+1.00000123E+01").unwrap() - 10.0000123).abs() < 1e-9);
    assert!(matches!(
        parse_reading_reply("+9.90000000E+37"),
        Err(Fluke8508aError::Overload)
    ));
    assert!(matches!(
        parse_reading_reply("OVLD"),
        Err(Fluke8508aError::Overload)
    ));
    assert_eq!(
        parse_error_reply("0,\"No error\""),
        Some((0, "No error".to_string()))
    );
}

#[test]
fn printed_specs_lookup() {
    let u_dcv = fluke8508a_uncertainty_for_value(
        Fluke8508aFunction::DcVolts,
        10.0,
        None,
        Fluke8508aCalWindow::Year1,
        None,
    )
    .expect("10 V DCV spec");
    assert_eq!(u_dcv.range, 20.0);
    assert!((u_dcv.term.ppm_reading - 2.7).abs() < 1e-9);
    assert!((u_dcv.term.ppm_range - 0.2).abs() < 1e-9);
    // 2.7 + 0.2 * (20 / 10) = 3.1 ppm
    assert!((u_dcv.ppm_uncertainty.unwrap() - 3.1).abs() < 1e-9);

    let u_acv = fluke8508a_uncertainty_for_value(
        Fluke8508aFunction::AcVolts,
        10.0,
        Some(1000.0),
        Fluke8508aCalWindow::Hours24,
        None,
    )
    .expect("10 V 1 kHz ACV spec");
    assert_eq!(u_acv.range, 20.0);
    assert!((u_acv.term.ppm_reading - 30.0).abs() < 1e-9);
    assert!((u_acv.term.ppm_range - 5.0).abs() < 1e-9);

    let u_dci = fluke8508a_uncertainty_for_value(
        Fluke8508aFunction::DcCurrent,
        10.0,
        None,
        Fluke8508aCalWindow::Days90,
        None,
    )
    .expect("10 A DCI spec");
    assert_eq!(u_dci.range, 20.0);
    assert!((u_dci.term.ppm_reading - 250.0).abs() < 1e-9);
}

#[test]
fn simulated_session_roundtrip() {
    let hub = TransportHub::new();
    let sess = hub
        .open_session_with_timeout(
            "Fluke 8508A",
            EndpointConfig::Simulated {
                profile: "Fluke 8508A".to_string(),
                pad: FLUKE8508A_DEFAULT_GPIB_PAD,
            },
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(5),
        )
        .expect("open simulated Fluke 8508A");
    let mut drv = Fluke8508aDriver::new(sess);
    let st = drv.sync_live_state().expect("sync live state");
    assert_eq!(st.identity.model, "8508A");
    assert!(st.options.opt01_rear_inputs_ratio);

    drv.configure_high_res_acv(
        Some(10.0),
        Some(1000.0),
        Fluke8508aCoupling::AcCoupled,
        Fluke8508aAcFilterBand::Auto,
        Some(Fluke8508aInputTerminal::Rear),
    )
    .expect("configure high-res ACV on rear terminals");
    assert_eq!(
        drv.live_state().input_terminal,
        Fluke8508aInputTerminal::Rear
    );
    assert_eq!(drv.live_state().meter_range, 20.0);

    drv.configure_ratio(
        Fluke8508aFunction::DcVolts,
        Some(10.0),
        Fluke8508aResolution::Res8_5,
    )
    .expect("configure ratio");
    assert_eq!(
        drv.live_state().input_terminal,
        Fluke8508aInputTerminal::Ratio
    );

    let cancel = AtomicBool::new(false);
    let readings = drv.read_multiple(3, &cancel).expect("read 3 samples");
    assert_eq!(readings.len(), 3);

    let tst = drv.run_self_test().expect("self-test");
    assert!(tst.passed);

    drv.park_safe_1000v().expect("park safe 1000V");
    assert_eq!(drv.live_state().meter_range, 1000.0);
}
