//! Unit tests for the Datron / Wavetek Model 1281 driver, protocol builders/parsers,
//! High-Res ACV, Rear/Ratio input switching, and printed accuracy specifications.

use super::*;
use pandora_transport::{EndpointConfig, GpibSession, TransportError, WriteGateMode};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

struct MockSession {
    writes: Arc<Mutex<Vec<String>>>,
    replies: Arc<Mutex<VecDeque<String>>>,
    endpoint: EndpointConfig,
}

impl MockSession {
    fn new(replies: Vec<&str>) -> (Self, Arc<Mutex<Vec<String>>>) {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let sess = Self {
            writes: Arc::clone(&writes),
            replies: Arc::new(Mutex::new(replies.into_iter().map(String::from).collect())),
            endpoint: EndpointConfig::Simulated {
                profile: "datron1281".to_string(),
                pad: 16,
            },
        };
        (sess, writes)
    }
}

impl GpibSession for MockSession {
    fn target_name(&self) -> &str {
        "sim_datron1281"
    }

    fn endpoint(&self) -> &EndpointConfig {
        &self.endpoint
    }

    fn gate_mode(&self) -> WriteGateMode {
        WriteGateMode::VerificationOutput {
            allow_hv_above_100v: false,
        }
    }

    fn set_gate_mode(&mut self, _mode: WriteGateMode) {}

    fn is_desync_suspected(&self) -> bool {
        false
    }

    fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
        self.writes.lock().push(cmd.to_string());
        Ok(())
    }

    fn read_to_eoi(&mut self, timeout: Duration) -> Result<String, TransportError> {
        self.replies
            .lock()
            .pop_front()
            .ok_or(TransportError::Timeout(timeout))
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        Ok(())
    }

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        Ok(0)
    }
}

#[test]
fn parses_idn_and_options() {
    let idn = parse_idn_reply("DATRON,1281,SN000123,V3.12").unwrap();
    assert_eq!(idn.manufacturer, "DATRON");
    assert_eq!(idn.model, "1281");
    assert_eq!(idn.serial, "SN000123");
    assert_eq!(idn.firmware, "V3.12");

    assert!(parse_idn_reply("KEITHLEY,MODEL 2002,1,A01").is_err());

    let opts = Datron1281Options::parse("10,20,30,40");
    assert!(opts.opt10_acv && opts.opt20_ohms && opts.opt30_current && opts.rear_inputs_ratio);

    // Real Datron 1281 *OPT? 7-flag positional format: x1=AC, x2=Current, x3=Ohms, x4=Rear/Ratio
    let pos_all = Datron1281Options::parse("1,1,1,1,0,0,0");
    assert!(
        pos_all.opt10_acv
            && pos_all.opt30_current
            && pos_all.opt20_ohms
            && pos_all.rear_inputs_ratio
    );
    let pos_partial = Datron1281Options::parse("1,0,1,0,0,0,0");
    assert!(pos_partial.opt10_acv);
    assert!(!pos_partial.opt30_current);
    assert!(pos_partial.opt20_ohms);
    assert!(!pos_partial.rear_inputs_ratio);

    let bare = Datron1281Options::parse("0");
    assert!(!bare.opt10_acv && !bare.opt20_ohms && !bare.opt30_current && !bare.rear_inputs_ratio);
    let bare_pos = Datron1281Options::parse("0,0,0,0,0,0,0");
    assert!(
        !bare_pos.opt10_acv
            && !bare_pos.opt20_ohms
            && !bare_pos.opt30_current
            && !bare_pos.rear_inputs_ratio
    );
}

#[test]
fn builds_high_res_acv_and_ratio_commands() {
    let acv_cmd = build_measure_command(
        Datron1281Function::AcVolts,
        Some(10.0),
        Datron1281Resolution::Res8_5,
        true,
        Datron1281Coupling::DcCoupled,
        Datron1281AcFilterBand::Auto,
        Some(20.0),
        false,
        true,
        false,
        Datron1281GuardMode::External,
    );
    // ACV does not accept FAST_ON/FAST_OFF or inline guard modifiers on Datron 1281
    assert_eq!(acv_cmd, "ACV 10,RESL6,DCCP,FILT10HZ");

    // ACI clamps to RESL5 and omits FAST_ON/FAST_OFF
    let aci_cmd = build_measure_command(
        Datron1281Function::AcCurrent,
        Some(0.1),
        Datron1281Resolution::Res8_5,
        true,
        Datron1281Coupling::AcCoupled,
        Datron1281AcFilterBand::Band40Hz,
        Some(1000.0),
        false,
        false,
        false,
        Datron1281GuardMode::Internal,
    );
    assert_eq!(aci_cmd, "ACI 0.1,RESL5,ACCP,FILT40HZ");

    // DCI clamps to RESL6
    let dci_cmd = build_measure_command(
        Datron1281Function::DcCurrent,
        Some(0.1),
        Datron1281Resolution::Res8_5,
        false,
        Datron1281Coupling::AcCoupled,
        Datron1281AcFilterBand::Auto,
        None,
        true,
        false,
        false,
        Datron1281GuardMode::Internal,
    );
    assert_eq!(dci_cmd, "DCI 0.1,RESL6,FAST_OFF,FILT_ON");

    // OHMS uses TWR/FWR, TRUE_OHMS is its own root, HI_OHMS is used for > 2 MOhm (max RESL6)
    let ohms_4w = build_measure_command(
        Datron1281Function::Resistance4W,
        Some(1e3),
        Datron1281Resolution::Res8_5,
        false,
        Datron1281Coupling::AcCoupled,
        Datron1281AcFilterBand::Auto,
        None,
        true,
        false,
        true,
        Datron1281GuardMode::Internal,
    );
    assert_eq!(ohms_4w, "OHMS 1000,RESL8,FAST_OFF,FILT_ON,FWR");

    let ohms_2w = build_measure_command(
        Datron1281Function::Resistance2W,
        Some(1e3),
        Datron1281Resolution::Res8_5,
        false,
        Datron1281Coupling::AcCoupled,
        Datron1281AcFilterBand::Auto,
        None,
        true,
        false,
        false,
        Datron1281GuardMode::Internal,
    );
    assert_eq!(ohms_2w, "OHMS 1000,RESL8,FAST_OFF,FILT_ON,TWR");

    let true_ohms = build_measure_command(
        Datron1281Function::TrueOhms,
        Some(10e3),
        Datron1281Resolution::Res8_5,
        false,
        Datron1281Coupling::AcCoupled,
        Datron1281AcFilterBand::Auto,
        None,
        true,
        false,
        true,
        Datron1281GuardMode::Internal,
    );
    assert_eq!(true_ohms, "TRUE_OHMS 10000,RESL8,FAST_OFF,FILT_ON");

    let hi_ohms = build_measure_command(
        Datron1281Function::Resistance4W,
        Some(100e6),
        Datron1281Resolution::Res8_5,
        false,
        Datron1281Coupling::AcCoupled,
        Datron1281AcFilterBand::Auto,
        None,
        true,
        false,
        true,
        Datron1281GuardMode::Internal,
    );
    assert_eq!(hi_ohms, "HI_OHMS 1E8,FILT_ON,RESL6,FWR");

    let ten_meg = build_measure_command(
        Datron1281Function::Resistance4W,
        Some(10e6),
        Datron1281Resolution::Res7_5,
        false,
        Datron1281Coupling::AcCoupled,
        Datron1281AcFilterBand::Auto,
        None,
        true,
        false,
        true,
        Datron1281GuardMode::Internal,
    );
    assert_eq!(ten_meg, "OHMS 1E7,RESL7,FAST_OFF,FILT_ON,FWR");

    assert_eq!(
        format_guard_command(Datron1281GuardMode::Internal),
        "GUARD LCL"
    );
    assert_eq!(
        format_guard_command(Datron1281GuardMode::External),
        "GUARD REM"
    );

    assert_eq!(
        format_input_command(Datron1281InputTerminal::RatioADivB),
        "INPUT DIV_B"
    );
    assert_eq!(
        format_input_command(Datron1281InputTerminal::RearChA),
        "INPUT CH_A"
    );
    assert_eq!(
        format_input_command(Datron1281InputTerminal::RearChB),
        "INPUT CH_B"
    );
    assert_eq!(
        format_input_command(Datron1281InputTerminal::DeviationABDivB),
        "INPUT DEVTN"
    );
}

#[test]
fn enforces_input_protection_limits() {
    assert!(validate_input_limits(Datron1281Function::DcVolts, 1000.0, None).is_ok());
    assert!(validate_input_limits(Datron1281Function::DcVolts, 1100.0, None).is_err());
    assert!(validate_input_limits(Datron1281Function::AcVolts, 1000.0, Some(1000.0)).is_ok());
    // 1000 V * 50 kHz = 5e7 V*Hz > 3e7 V*Hz
    assert!(validate_input_limits(Datron1281Function::AcVolts, 1000.0, Some(50e3)).is_err());
    // Datron 1281 supports 199% nominal over-range on the 1 A range (up to 1.99 A)
    assert!(validate_input_limits(Datron1281Function::DcCurrent, 1.9, None).is_ok());
    assert!(validate_input_limits(Datron1281Function::AcCurrent, 1.9, Some(1000.0)).is_ok());
    assert_eq!(
        covering_1281_range(Datron1281Function::DcCurrent, 1.9),
        Some(1.0)
    );
    assert_eq!(
        covering_1281_range(Datron1281Function::AcCurrent, 1.9),
        Some(1.0)
    );
    assert!(datron1281_uncertainty_for_value(
        Datron1281Function::DcCurrent,
        1.9,
        None,
        Datron1281CalWindow::Year1,
        None
    )
    .is_some());
    assert!(datron1281_uncertainty_for_value(
        Datron1281Function::AcCurrent,
        1.9,
        Some(1000.0),
        Datron1281CalWindow::Year1,
        None
    )
    .is_some());
    assert!(validate_input_limits(Datron1281Function::DcCurrent, 2.1, None).is_err());
    assert!(validate_input_limits(Datron1281Function::AcCurrent, 2.1, Some(1000.0)).is_err());
}

#[test]
fn driver_high_res_acv_and_rear_ratio_end_to_end() {
    let (sess, writes) = MockSession::new(vec![
        "DATRON,1281,00042,V3.12",
        "1,1,1,1,0,0,0",
        "+1.0000012E+01",
        "+1.0000005E+00",
    ]);
    let mut drv = Datron1281Driver::new(Box::new(sess));
    let state = drv.sync_live_state().unwrap();
    assert_eq!(state.identity.model, "1281");
    assert!(
        state.options.opt10_acv
            && state.options.opt20_ohms
            && state.options.opt30_current
            && state.options.rear_inputs_ratio
    );
    assert_eq!(state.input_terminal, Datron1281InputTerminal::Front);
    assert!(state.selfcorr_enabled);

    drv.configure_high_res_acv(
        Some(10.0),
        Some(1000.0),
        Datron1281Coupling::AcCoupled,
        Datron1281AcFilterBand::Band40Hz,
        Some(Datron1281InputTerminal::RearChA),
    )
    .unwrap();
    let r1 = drv.trigger_and_read().unwrap();
    assert!((r1.value - 10.000012).abs() < 1e-9);
    assert_eq!(r1.input_terminal, Datron1281InputTerminal::RearChA);

    drv.configure_ratio(
        Datron1281InputTerminal::RatioADivB,
        Datron1281Function::DcVolts,
        Some(10.0),
        Datron1281Resolution::Res8_5,
    )
    .unwrap();
    let cancel = AtomicBool::new(false);
    let readings = drv.read_multiple(1, &cancel).unwrap();
    assert!((readings[0] - 1.0000005).abs() < 1e-9);

    drv.park_safe_1000v().unwrap();
    let log = writes.lock();
    // sync_live_state must never send non-existent INPUT? or SELFCORR? queries
    assert!(!log.iter().any(|c| c == "INPUT?" || c == "SELFCORR?"));
    assert!(log.iter().any(|c| c == "INPUT CH_A"));
    assert!(log.iter().any(|c| c == "ACV 10,RESL6,ACCP,FILT40HZ"));
    assert!(log.iter().any(|c| c == "GUARD LCL"));
    assert!(log.iter().any(|c| c == "INPUT DIV_B"));
    assert!(log.iter().any(|c| c == "DCV 1000,RESL6,FAST_OFF,FILT_OFF"));
}

#[test]
fn printed_specs_match_known_points() {
    // 10 V DCV 24h: 0.5 ppmR + 0.1 ppmFS = 0.6 ppm at 10 V
    let dcv = datron1281_uncertainty_for_value(
        Datron1281Function::DcVolts,
        10.0,
        None,
        Datron1281CalWindow::Hours24,
        None,
    )
    .unwrap();
    assert!((dcv.ppm_uncertainty.unwrap() - 0.6).abs() < 1e-9);

    // 10 V ACV @ 1 kHz 1y: 60 ppmR + 10 ppmFS = 70 ppm at 10 V
    let acv = datron1281_uncertainty_for_value(
        Datron1281Function::AcVolts,
        10.0,
        Some(1000.0),
        Datron1281CalWindow::Year1,
        None,
    )
    .unwrap();
    assert!((acv.ppm_uncertainty.unwrap() - 70.0).abs() < 1e-9);

    // 10 kOhm True-Ohms 24h: 3 ppmR + 1 ppmFS = 4 ppm at 10 kOhm
    let ohm = datron1281_uncertainty_for_value(
        Datron1281Function::TrueOhms,
        10e3,
        None,
        Datron1281CalWindow::Hours24,
        None,
    )
    .unwrap();
    assert!((ohm.ppm_uncertainty.unwrap() - 4.0).abs() < 1e-9);
}

#[test]
fn simulated_bench_datron1281_high_res_acv_and_rear_ratio() {
    let hub = pandora_transport::TransportHub::new();
    let ep = EndpointConfig::Simulated {
        profile: "datron1281".to_string(),
        pad: 16,
    };
    let sess = hub
        .open_session(
            "sim_datron1281",
            ep,
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
        )
        .expect("open simulated Datron 1281 session");
    let mut drv = Datron1281Driver::new(sess);
    let st = drv.sync_live_state().expect("sync live state");
    assert_eq!(st.identity.model, "1281");
    assert!(st.options.opt10_acv && st.options.opt20_ohms && st.options.rear_inputs_ratio);
    assert_eq!(st.input_terminal, Datron1281InputTerminal::Front);

    // High-Res ACV on Rear Ch A
    drv.configure_high_res_acv(
        Some(10.0),
        Some(1000.0),
        Datron1281Coupling::DcCoupled,
        Datron1281AcFilterBand::Band40Hz,
        Some(Datron1281InputTerminal::RearChA),
    )
    .expect("configure High-Res ACV");
    assert_eq!(
        drv.live_state().input_terminal,
        Datron1281InputTerminal::RearChA
    );
    let _ = drv.trigger_and_read().expect("read High-Res ACV");

    // Rear dual-channel ratio A/B
    drv.configure_ratio(
        Datron1281InputTerminal::RatioADivB,
        Datron1281Function::DcVolts,
        Some(10.0),
        Datron1281Resolution::Res8_5,
    )
    .expect("configure Ratio A/B");
    let ratio = drv.trigger_and_read().expect("read Ratio A/B");
    assert!((ratio.value - 1.0).abs() < 1e-4);

    // Self-test & safe 1000 V park
    let tst = drv.run_self_test().expect("self-test");
    assert!(tst.passed);
    drv.park_safe_1000v().expect("park 1000 V");
}

#[test]
fn parses_datron_199e33_overload_sentinels() {
    assert!(matches!(
        parse_reading_reply("-199.999999E+33"),
        Err(Datron1281Error::Overload)
    ));
    assert!(matches!(
        parse_reading_reply("+199.999999E+33"),
        Err(Datron1281Error::Overload)
    ));
    assert!(matches!(
        parse_reading_reply("+9.90000000E+37"),
        Err(Datron1281Error::Overload)
    ));
    assert!((parse_reading_reply("+1.00000000E+01").unwrap() - 10.0).abs() < 1e-9);
}

#[test]
fn initialize_for_metrology_sends_cls_input_guard_trg_srce_delay_selfcorr() {
    let (sess, writes) = MockSession::new(vec!["DATRON,1281,SN000123,V3.12", "1,1,1,1,0,0,0"]);
    let mut drv = Datron1281Driver::new(Box::new(sess));
    let st = drv
        .initialize_for_metrology(
            Datron1281InputTerminal::RearChA,
            Datron1281GuardMode::Internal,
            true,
        )
        .expect("initialize_for_metrology");
    assert_eq!(st.input_terminal, Datron1281InputTerminal::RearChA);
    assert_eq!(st.guard_mode, Datron1281GuardMode::Internal);
    assert!(st.selfcorr_enabled);
    let sent = writes.lock().clone();
    assert_eq!(
        sent,
        vec![
            "*IDN?",
            "*OPT?",
            "*CLS",
            "INPUT CH_A",
            "GUARD LCL",
            "TRG_SRCE EXT",
            "DELAY 0",
            "SELFCORR ON",
        ]
    );
}

#[test]
fn min_read_timeout_scales_for_true_ohms_filt_on_and_resl8() {
    let (sess, _) = MockSession::new(vec!["DATRON,1281,SN000123,V3.12", "1,1,1,1,0,0,0"]);
    let mut drv = Datron1281Driver::new(Box::new(sess));
    drv.sync_live_state().unwrap();

    // Default DCV 6.5d -> >= 20 s
    drv.configure(&Datron1281MeasureConfig {
        function: Datron1281Function::DcVolts,
        range: Some(10.0),
        resolution: Datron1281Resolution::Res6_5,
        dc_filter_on: false,
        ..Default::default()
    })
    .unwrap();
    assert!(drv.min_read_timeout() >= Duration::from_secs(20));

    // TRUE_OHMS + FILT_OFF + RESL7 -> >= 45 s
    drv.configure(&Datron1281MeasureConfig {
        function: Datron1281Function::TrueOhms,
        range: Some(10_000.0),
        resolution: Datron1281Resolution::Res7_5,
        dc_filter_on: false,
        ..Default::default()
    })
    .unwrap();
    assert!(drv.min_read_timeout() >= Duration::from_secs(45));

    // TRUE_OHMS + FILT_ON + RESL7 -> >= 75 s (prevents ~46.5 s X? timeout on 10 kOhm)
    drv.configure(&Datron1281MeasureConfig {
        function: Datron1281Function::TrueOhms,
        range: Some(10_000.0),
        resolution: Datron1281Resolution::Res7_5,
        dc_filter_on: true,
        ..Default::default()
    })
    .unwrap();
    assert!(drv.min_read_timeout() >= Duration::from_secs(75));
}

#[test]
fn datron1281_selfcal_zero_and_external_standard_cal_sequence() {
    let (sess, writes) = MockSession::new(vec![
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors (EXQ? + DDQ?) after ENBCAL SELF,1281
        "0",              // *CAL?
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors after *CAL?
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors after ENBCAL EXTNL,1281
        "0",              // CAL? (zero)
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors after CAL? zero
        "0",              // CAL? +10V
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors after CAL? +10V
        "0",              // CAL? -10V
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors after CAL? -10V
        "0",              // SRCE_CAL?
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors after SRCE_CAL?
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors after ENBCAL SPECIAL
        "0,\"No error\"",
        "0,\"No error\"", // drain_errors after CLRMEM SELF
    ]);
    let mut drv = Datron1281Driver::new(Box::new(sess));

    drv.enable_calibration(Datron1281CalScope::SelfCal, "1281")
        .unwrap();
    let sc = drv.run_selfcal().unwrap();
    assert!(sc.passed);

    drv.enable_calibration(Datron1281CalScope::External, "1281")
        .unwrap();
    let zr = drv
        .run_external_zero(Datron1281InputTerminal::Front)
        .unwrap();
    assert!(zr.passed);

    let ext_pos = drv
        .run_external_standard_cal("DCV 10,RESL7,FAST_OFF,FILT_ON", 10.000_012)
        .unwrap();
    assert!(ext_pos.passed);

    let ext_neg = drv
        .run_external_standard_cal("DCV 10,RESL7,FAST_OFF,FILT_ON", -10.000_012)
        .unwrap();
    assert!(ext_neg.passed);

    let srce = drv.run_source_cal().unwrap();
    assert!(srce.passed);

    drv.enable_calibration(Datron1281CalScope::Special, "")
        .unwrap();
    drv.clear_selfcal_memory().unwrap();

    drv.exit_calibration(Some("122827")).unwrap();

    let sent = writes.lock().clone();
    assert!(sent.iter().any(|c| c == "ENBCAL SELF,1281"));
    assert!(sent.iter().any(|c| c == "*CAL?"));
    assert!(sent.iter().any(|c| c == "ENBCAL EXTNL,1281"));
    assert!(sent.iter().any(|c| c == "INPUT FRONT"));
    assert!(sent.iter().any(|c| c == "CAL?"));
    assert!(sent.iter().any(|c| c == "DCV 10,RESL7,FAST_OFF,FILT_ON"));
    assert!(sent.iter().any(|c| c.starts_with("CAL? 1.000001200E1")));
    assert!(sent.iter().any(|c| c.starts_with("CAL? -1.000001200E1")));
    assert!(sent.iter().any(|c| c == "SRCE_CAL?"));
    assert!(sent.iter().any(|c| c == "ENBCAL SPECIAL"));
    assert!(sent.iter().any(|c| c == "CLRMEM SELF"));
    assert!(sent.iter().any(|c| c == "EXITCAL \"122827\""));

    // Invalid passnumber is rejected before bus I/O (empty is allowed when LOCK NUM_OFF)
    assert!(drv
        .enable_calibration(Datron1281CalScope::SelfCal, "1281;BAD")
        .is_err());
    assert!(drv
        .enable_calibration(Datron1281CalScope::SelfCal, "1234567")
        .is_err());
}

#[test]
fn simulator_confidence_test_and_full_self_test_pass() {
    use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    let hub = TransportHub::new();
    let ep = EndpointConfig::Simulated {
        profile: "Datron 1281".to_string(),
        pad: 16,
    };
    let sess = hub
        .open_session_with_timeout(
            "Datron 1281",
            ep,
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(5),
        )
        .unwrap();
    let mut drv = Datron1281Driver::new(sess);
    let cancel = AtomicBool::new(false);
    let cnf = drv.run_confidence_test(&cancel).unwrap();
    assert!(cnf.passed && cnf.code == 0 && cnf.errors.is_empty());
    let full = drv.run_self_test_cancellable(&cancel).unwrap();
    assert!(full.passed && full.code == 0 && full.errors.is_empty());
}
