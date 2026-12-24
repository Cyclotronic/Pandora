use super::*;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

fn open_sim_2001(profile: &str, mode: WriteGateMode) -> Keithley2001Driver {
    let hub = TransportHub::new();
    let ep = EndpointConfig::Simulated {
        profile: profile.to_string(),
        pad: 16,
    };
    let sess = hub
        .open_session_with_timeout("Keithley 2001 Sim", ep, mode, Duration::from_secs(5))
        .expect("open simulated keithley2001 session");
    Keithley2001Driver::new(sess)
}

#[test]
fn parses_idn_and_gates_1801_preamp_on_b_firmware_only() {
    let b_idn = parse_idn_reply("KEITHLEY INSTRUMENTS INC., MODEL 2001, 0812345, B17/A02").unwrap();
    assert_eq!(b_idn.firmware_main, "B17");
    assert_eq!(b_idn.firmware_display, "A02");
    assert!(b_idn.supports_1801_preamp());

    let b15_idn =
        parse_idn_reply("KEITHLEY INSTRUMENTS INC., MODEL 2001, 0812346, b15/A02").unwrap();
    assert!(b15_idn.supports_1801_preamp());

    let a_idn = parse_idn_reply("KEITHLEY INSTRUMENTS INC., MODEL 2001, 0512345, A08/A02").unwrap();
    assert_eq!(a_idn.firmware_main, "A08");
    assert!(!a_idn.supports_1801_preamp());

    let a10_idn =
        parse_idn_reply("KEITHLEY INSTRUMENTS INC., MODEL 2001, 0512346, A10/A02").unwrap();
    assert!(!a10_idn.supports_1801_preamp());

    assert!(parse_idn_reply("KEITHLEY INSTRUMENTS INC., MODEL 2002, 0812345, A09/A02").is_err());
}

#[test]
fn parses_opt_reply_for_memory_and_1801_preamp() {
    let o1 = Keithley2001Options::parse_opt_reply("MEM2, 1801");
    assert_eq!(o1.memory, Keithley2001MemoryOption::Mem2_128k);
    assert!(o1.has_1801_preamp());

    let o2 = Keithley2001Options::parse_opt_reply("MEM1, 0");
    assert_eq!(o2.memory, Keithley2001MemoryOption::Mem1_32k);
    assert!(!o2.has_1801_preamp());
}

#[test]
fn enforces_input_ceilings_for_base_2001_and_1801_preamp() {
    assert!(validate_input_limits(Keithley2001Function::DcVolts, 1000.0, false).is_ok());
    assert!(validate_input_limits(Keithley2001Function::DcVolts, 1150.0, false).is_err());
    assert!(validate_input_limits(Keithley2001Function::AcVolts, 750.0, false).is_ok());
    assert!(validate_input_limits(Keithley2001Function::AcVolts, 800.0, false).is_err());
    assert!(validate_input_limits(Keithley2001Function::DcCurrent, 2.0, false).is_ok());
    assert!(validate_input_limits(Keithley2001Function::DcCurrent, 2.5, false).is_err());

    // 1801 preamp ceiling is ±2.1 mV DCV
    assert!(validate_input_limits(Keithley2001Function::DcVolts, 2e-3, true).is_ok());
    assert!(validate_input_limits(Keithley2001Function::DcVolts, 10e-3, true).is_err());
}

#[test]
fn computes_printed_2001_and_1801_uncertainties() {
    // 10 V DCV on 20 V range, 24h: 7 ppm rdg + 4 ppm rng -> 7 + 4*(20/10) = 15 ppm
    let u_dcv = keithley2001_uncertainty_for_value(
        Keithley2001Function::DcVolts,
        10.0,
        None,
        Keithley2001CalWindow::Hours24,
        None,
        false,
    )
    .expect("10 V DCV spec");
    assert_eq!(u_dcv.range, 20.0);
    assert!((u_dcv.ppm_uncertainty.unwrap() - 15.0).abs() < 1e-9);

    // 1801 preamp: 20 µV full scale, 90d: 450 + 60 = 510 ppm
    let u_1801_20u = keithley2001_uncertainty_for_value(
        Keithley2001Function::DcVolts,
        20e-6,
        None,
        Keithley2001CalWindow::Days90,
        None,
        true,
    )
    .expect("20 uV 1801 spec");
    assert!(u_1801_20u.preamp_1801);
    assert!((u_1801_20u.ppm_uncertainty.unwrap() - 510.0).abs() < 1e-9);

    // 1801 preamp: 2 mV full scale, 1y: 260 + 6 = 266 ppm
    let u_1801_2m = keithley2001_uncertainty_for_value(
        Keithley2001Function::DcVolts,
        2e-3,
        None,
        Keithley2001CalWindow::Year1,
        None,
        true,
    )
    .expect("2 mV 1801 spec");
    assert!((u_1801_2m.ppm_uncertainty.unwrap() - 266.0).abs() < 1e-9);
}

#[test]
fn b_firmware_sim_supports_1801_preamp_and_adjustment() {
    let mut drv = open_sim_2001(
        "keithley2001",
        WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: false,
        },
    );
    let st = drv.identify().expect("identify B-firmware sim");
    assert!(st.preamp_1801_firmware_supported);
    assert!(st.options.has_1801_preamp());

    let cfg = Keithley2001MeasureConfig {
        function: Keithley2001Function::DcVolts,
        range: Some(200e-6),
        preamp_1801_enabled: true,
        preamp_1801_filter: Keithley1801FilterSpeed::Slow,
        ..Default::default()
    };
    drv.configure_measurement(&cfg)
        .expect("configure 1801 preamp on B-firmware");
    let rdg = drv.read_single().expect("read_single with 1801 preamp");
    assert!(rdg.preamp_1801_active);
    assert!(rdg.value.is_finite());

    // Pre-adjustment backup + adjustment steps on unlocked sim
    let backup = drv.read_adjustment_data().expect("backup adjustment data");
    assert!(!backup.is_empty());
    let errs = drv
        .execute_1801_adjustment_step(Keithley1801AdjustmentStep::ZeroShort)
        .expect("1801 zero adjustment");
    assert!(errs.is_empty());
    let errs = drv
        .execute_1801_adjustment_step(Keithley1801AdjustmentStep::Gain2mV(2.0e-3))
        .expect("1801 2 mV gain adjustment");
    assert!(errs.is_empty());
    let errs = drv
        .execute_1801_adjustment_step(Keithley1801AdjustmentStep::SaveConstants)
        .expect("save adjustment constants");
    assert!(errs.is_empty());

    let cancel = AtomicBool::new(false);
    let tst = drv.run_self_test(&cancel).expect("self test");
    assert!(tst.passed);
}

#[test]
fn a_firmware_sim_blocks_1801_preamp_and_adjustment() {
    let mut drv = open_sim_2001(
        "keithley2001_afw",
        WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: false,
        },
    );
    let st = drv.identify().expect("identify A-firmware sim");
    assert!(!st.preamp_1801_firmware_supported);

    // Base 2001 measurement works cleanly on A-firmware
    let base_cfg = Keithley2001MeasureConfig {
        function: Keithley2001Function::DcVolts,
        range: Some(20.0),
        preamp_1801_enabled: false,
        ..Default::default()
    };
    drv.configure_measurement(&base_cfg)
        .expect("base 2001 measurement on A-firmware");
    let rdg = drv.read_single().expect("base 2001 reading");
    assert!(!rdg.preamp_1801_active);

    // 1801 preamp measurement is rejected on A-firmware
    let preamp_cfg = Keithley2001MeasureConfig {
        function: Keithley2001Function::DcVolts,
        range: Some(200e-6),
        preamp_1801_enabled: true,
        ..Default::default()
    };
    let err = drv
        .configure_measurement(&preamp_cfg)
        .expect_err("A-firmware must reject 1801 preamp");
    assert!(matches!(
        err,
        Keithley2001Error::PreampUnsupportedFirmware { .. }
    ));

    // 1801 adjustment is also rejected on A-firmware
    let adj_err = drv
        .execute_1801_adjustment_step(Keithley1801AdjustmentStep::ZeroShort)
        .expect_err("A-firmware must reject 1801 adjustment");
    assert!(matches!(
        adj_err,
        Keithley2001Error::PreampUnsupportedFirmware { .. }
    ));
}
