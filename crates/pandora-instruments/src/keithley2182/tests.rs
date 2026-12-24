use super::*;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use std::time::Duration;

fn open_sim_2182(mode: WriteGateMode) -> Keithley2182Driver {
    let hub = TransportHub::new();
    let sess = hub
        .open_session_with_timeout(
            "Keithley 2182A Sim",
            EndpointConfig::Simulated {
                pad: 7,
                profile: "Keithley 2182A".to_string(),
            },
            mode,
            Duration::from_secs(2),
        )
        .expect("sim 2182A session");
    Keithley2182Driver::new(sess)
}

#[test]
fn idn_parser_distinguishes_2182_and_2182a() {
    let a = parse_idn_reply("KEITHLEY INSTRUMENTS INC.,MODEL 2182A,0000001,C05 /A02").unwrap();
    assert_eq!(a.variant, Keithley2182Variant::Model2182A);
    assert!(a.variant.supports_delta_mode());

    let orig = parse_idn_reply("KEITHLEY INSTRUMENTS INC.,MODEL 2182,0000002,A09 /A02").unwrap();
    assert_eq!(orig.variant, Keithley2182Variant::Model2182);
    assert!(!orig.variant.supports_delta_mode());

    assert!(parse_idn_reply("HEWLETT-PACKARD,34420A,0,10.0").is_err());
}

#[test]
fn range_and_channel_protection_enforced() {
    // CH1 covers 10 mV .. 100 V up to ±120 V
    assert_eq!(
        validate_2182_range(Keithley2182Function::DcVoltsCh1, 0.01).unwrap(),
        0.01
    );
    assert_eq!(
        validate_2182_range(Keithley2182Function::DcVoltsCh1, 100.0).unwrap(),
        100.0
    );
    assert!(matches!(
        validate_2182_range(Keithley2182Function::DcVoltsCh1, 125.0),
        Err(Keithley2182Error::InputLimitExceeded(_))
    ));

    // CH2 rejects 10 mV and > 12 V
    assert!(matches!(
        validate_2182_range(Keithley2182Function::DcVoltsCh2, 0.01),
        Err(Keithley2182Error::InvalidParameter(_))
    ));
    assert_eq!(
        validate_2182_range(Keithley2182Function::DcVoltsCh2, 0.1).unwrap(),
        0.1
    );
    assert!(matches!(
        validate_2182_range(Keithley2182Function::DcVoltsCh2, 15.0),
        Err(Keithley2182Error::InputLimitExceeded(_))
    ));
}

#[test]
fn delta_mode_rejected_on_original_2182() {
    let cfg = Keithley2182MeasureConfig {
        function: Keithley2182Function::DcVoltsDelta,
        range: 0.01,
        ..Default::default()
    };
    assert!(matches!(
        build_configure_commands(&cfg, Keithley2182Variant::Model2182),
        Err(Keithley2182Error::Requires2182A(_))
    ));
    assert!(build_configure_commands(&cfg, Keithley2182Variant::Model2182A).is_ok());
}

#[test]
fn specs_and_noise_floor_reflect_2182_vs_2182a() {
    let u2182 = keithley2182_uncertainty_for_value(
        Keithley2182Variant::Model2182,
        Keithley2182Function::DcVoltsCh1,
        0.1,
        Keithley2182CalWindow::Year1,
    )
    .unwrap();
    let u2182a = keithley2182_uncertainty_for_value(
        Keithley2182Variant::Model2182A,
        Keithley2182Function::DcVoltsCh1,
        0.1,
        Keithley2182CalWindow::Year1,
    )
    .unwrap();
    assert!(u2182a.total_ppm < u2182.total_ppm);
    assert!(
        keithley2182_noise_floor_nv_pp(Keithley2182Variant::Model2182A, 0.01)
            < keithley2182_noise_floor_nv_pp(Keithley2182Variant::Model2182, 0.01)
    );
}

#[test]
fn thermal_emf_reversal_cancels_offset() {
    let rev = compute_2182_thermal_reversal(1.000_005e-3, -0.999_995e-3).unwrap();
    assert!((rev.v_corrected - 1.0e-3).abs() < 1e-12);
    assert!((rev.v_thermal_emf - 5.0e-9).abs() < 1e-12);
}

#[test]
fn sim_2182a_identify_configure_null_and_read() {
    let mut drv = open_sim_2182(WriteGateMode::VerificationOutput {
        allow_hv_above_100v: false,
    });
    let id = drv.initialize().expect("init 2182A");
    assert_eq!(id.variant, Keithley2182Variant::Model2182A);

    let cfg = Keithley2182MeasureConfig {
        function: Keithley2182Function::DcVoltsCh1,
        range: 0.01,
        nplc: 5.0,
        ..Default::default()
    };
    drv.configure(&cfg).expect("configure 2182A");
    let offset = drv
        .acquire_zero_point_null(Keithley2182Channel::Ch1)
        .expect("acquire null");
    assert!(offset.is_finite());

    let r = drv.read_single().expect("read single");
    assert!(r.value_si.is_finite());
    assert!(r.rel_active);

    drv.safe_park().expect("safe park");
    assert_eq!(drv.live_state().meter_range, 100.0);
}

#[test]
fn adjustment_commands_blocked_outside_cal_unlocked_and_allowed_when_unlocked() {
    let mut locked = open_sim_2182(WriteGateMode::VerificationOutput {
        allow_hv_above_100v: false,
    });
    locked.initialize().expect("init");
    assert!(locked
        .begin_adjustment(KEITHLEY2182_DEFAULT_SECURITY_CODE)
        .is_err());

    let mut unlocked = open_sim_2182(WriteGateMode::CalibrationUnlocked {
        allow_hv_above_100v: false,
    });
    unlocked.initialize().expect("init");
    let backup = unlocked.read_adjustment_data().expect("backup data");
    assert!(!backup.is_empty());

    unlocked
        .begin_adjustment(KEITHLEY2182_DEFAULT_SECURITY_CODE)
        .expect("begin adjustment");
    for step in low_level_pcal_2182_adjustment_steps(10.0, 1.0, -10.0) {
        unlocked
            .execute_adjustment_step(&step)
            .expect("execute PCAL/DC step");
    }
    unlocked
        .finalize_and_save_adjustment((2026, 12, 24), (2027, 12, 24))
        .expect("save and lock");
    let st = unlocked.read_adjustment_status().expect("status");
    assert!(!st.unlocked);
    assert!(st.adjustment_count >= 1);
}
