//! Unit tests for the standalone Keithley Model 2002 SCPI & options library.

use super::*;
use pandora_transport::{EndpointConfig, GpibSession, TransportError, WriteGateMode};
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

struct MockGpibSession {
    endpoint: EndpointConfig,
    written: Vec<String>,
    responses: VecDeque<String>,
    cleared: usize,
    went_local: bool,
}

impl MockGpibSession {
    fn new(responses: &[&str]) -> Self {
        Self {
            endpoint: EndpointConfig::Simulated {
                profile: "K2002".into(),
                pad: 16,
            },
            written: Vec::new(),
            responses: responses.iter().map(|s| (*s).to_string()).collect(),
            cleared: 0,
            went_local: false,
        }
    }
}

impl GpibSession for MockGpibSession {
    fn target_name(&self) -> &str {
        "keithley2002_mock"
    }

    fn endpoint(&self) -> &EndpointConfig {
        &self.endpoint
    }

    fn gate_mode(&self) -> WriteGateMode {
        WriteGateMode::ReadOnly
    }

    fn set_gate_mode(&mut self, _mode: WriteGateMode) {}

    fn is_desync_suspected(&self) -> bool {
        false
    }

    fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
        self.written.push(cmd.to_string());
        Ok(())
    }

    fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
        self.responses
            .pop_front()
            .ok_or_else(|| TransportError::Timeout(Duration::from_secs(1)))
    }

    fn query(&mut self, cmd: &str, _timeout: Duration) -> Result<String, TransportError> {
        self.written.push(cmd.to_string());
        self.responses
            .pop_front()
            .ok_or_else(|| TransportError::Timeout(Duration::from_secs(1)))
    }

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        Ok(0x10)
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        self.cleared += 1;
        Ok(())
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        self.went_local = true;
        Ok(())
    }
}

#[test]
fn parses_valid_idn_and_rejects_non_2002() {
    let id = parse_idn_reply("KEITHLEY INSTRUMENTS INC., MODEL 2002, 0000001, A09/A02\r\n")
        .expect("valid K2002 IDN");
    assert_eq!(id.manufacturer, "KEITHLEY INSTRUMENTS INC.");
    assert_eq!(id.model, "MODEL 2002");
    assert_eq!(id.serial, "0000001");
    assert_eq!(id.firmware_main, "A09");
    assert_eq!(id.firmware_display, "A02");
    assert_eq!(id.firmware_display_str(), "A09/A02");

    let err = parse_idn_reply("HEWLETT-PACKARD,3458A,0,9,2").unwrap_err();
    assert!(matches!(err, Keithley2002Error::UnexpectedIdentity(_)));
}

#[test]
fn parses_opt_memory_and_scanner_combinations() {
    let std = Keithley2002Options::parse_opt_reply("0, 0");
    assert_eq!(std.memory, Keithley2002MemoryOption::Standard8k);
    assert_eq!(std.scanner, Keithley2002ScannerOption::None);
    assert!(std.supports_save_slot(0));
    assert!(!std.supports_save_slot(1));
    assert!(!std.has_scanner());

    let mem1 = Keithley2002Options::parse_opt_reply("MEM1, 0");
    assert_eq!(mem1.memory, Keithley2002MemoryOption::Mem1_32k);
    assert_eq!(mem1.memory.max_setup_slots(), 5);
    assert!(mem1.supports_save_slot(4));
    assert!(!mem1.supports_save_slot(5));

    let mem2_scan = Keithley2002Options::parse_opt_reply("MEM2, 2001-SCAN");
    assert_eq!(mem2_scan.memory, Keithley2002MemoryOption::Mem2_128k);
    assert_eq!(mem2_scan.scanner, Keithley2002ScannerOption::Model2001Scan);
    assert_eq!(mem2_scan.scanner.channel_count(), 10);
    assert!(mem2_scan.supports_save_slot(9));
    assert!(!mem2_scan.supports_save_slot(10));
    assert!(mem2_scan.has_scanner());

    let tcscan = Keithley2002Options::parse_opt_reply("0, 2001-TCSCAN");
    assert_eq!(tcscan.scanner, Keithley2002ScannerOption::Model2001TcScan);
    assert_eq!(tcscan.scanner.channel_count(), 9);
}

#[test]
fn covering_ranges_labels_and_input_limits() {
    assert_eq!(
        covering_2002_range(Keithley2002Function::DcVolts, 0.19),
        0.2
    );
    assert_eq!(
        covering_2002_range(Keithley2002Function::DcVolts, 10.0),
        20.0
    );
    assert_eq!(
        covering_2002_range(Keithley2002Function::DcVolts, 1000.0),
        1000.0
    );
    assert_eq!(
        covering_2002_range(Keithley2002Function::AcVolts, 500.0),
        750.0
    );
    assert_eq!(
        covering_2002_range(Keithley2002Function::DcCurrent, 0.015),
        2e-2
    );
    assert_eq!(
        covering_2002_range(Keithley2002Function::Resistance4W, 10_000.0),
        20e3
    );

    assert_eq!(
        format_2002_range_label(Keithley2002Function::DcVolts, 0.2),
        "200 mV"
    );
    assert_eq!(
        format_2002_range_label(Keithley2002Function::AcVolts, 750.0),
        "750 V"
    );
    assert_eq!(
        format_2002_range_label(Keithley2002Function::Resistance2W, 1e9),
        "1 GΩ"
    );

    assert!(validate_input_limits(Keithley2002Function::DcVolts, 1100.0).is_ok());
    assert!(matches!(
        validate_input_limits(Keithley2002Function::DcVolts, 1101.0),
        Err(Keithley2002Error::InputLimitExceeded(_))
    ));
    assert!(matches!(
        validate_input_limits(Keithley2002Function::AcVolts, 751.0),
        Err(Keithley2002Error::InputLimitExceeded(_))
    ));
    assert!(matches!(
        validate_input_limits(Keithley2002Function::DcCurrent, 2.1),
        Err(Keithley2002Error::InputLimitExceeded(_))
    ));
}

#[test]
fn parses_readings_units_and_overload_sentinel() {
    let v = parse_reading_reply("+1.00000123E+01\r\n").expect("plain float");
    assert!((v - 10.000_012_3).abs() < 1e-12);

    let with_unit =
        parse_reading_reply("-1.9999500E-01VDC,+123.45SECS,+1RDNG#").expect("with unit");
    assert!((with_unit + 0.199_995).abs() < 1e-12);

    let ovl = parse_reading_reply("+9.9E37").unwrap_err();
    assert!(matches!(ovl, Keithley2002Error::Overload));
}

#[test]
fn scpi_command_builders_enforce_bounds_and_idle_autozero() {
    let az = build_autozero_cmd(true, Keithley2002AutozeroType::Synchronous);
    assert!(az.starts_with(":INIT:CONT OFF; :ABOR;"));
    assert!(az.contains(":SYST:AZER:TYPE SYNC"));
    assert!(az.contains(":SYST:AZER:STAT ON"));

    assert!(build_nplc_cmd(Keithley2002Function::DcVolts, 10.0).is_ok());
    assert!(build_nplc_cmd(Keithley2002Function::DcVolts, 0.005).is_err());
    assert!(build_nplc_cmd(Keithley2002Function::DcVolts, 51.0).is_err());
    assert!(build_nplc_cmd(Keithley2002Function::Frequency, 1.0).is_err());

    assert!(build_digits_cmd(Keithley2002Function::DcVolts, 9).is_ok());
    assert!(build_digits_cmd(Keithley2002Function::DcVolts, 3).is_err());
    assert!(build_digits_cmd(Keithley2002Function::DcVolts, 10).is_err());

    assert_eq!(
        build_ocomp_cmd(Keithley2002Function::Resistance4W, true).unwrap(),
        ":SENS:FRES:OCOM ON"
    );
    assert!(build_ocomp_cmd(Keithley2002Function::DcVolts, true).is_err());

    let msg = build_display_text_cmd(1, Some("HELLO 'WORLD' 1234567890")).unwrap();
    assert!(msg.starts_with(":DISP:WIND1:TEXT:DATA 'HELLO WORLD 12345678'"));
    assert!(msg.ends_with(":DISP:WIND1:TEXT:STAT ON"));

    assert_eq!(
        Keithley2002CalStep::V20(20.0).scpi_command().unwrap(),
        ":CAL:PROT:DC:V20 2.000000000E1"
    );
    assert_eq!(
        Keithley2002CalStep::AcSelfCal.scpi_command().unwrap(),
        ":CAL:UNPR:ACC"
    );
    assert!(!Keithley2002CalStep::AcSelfCal.requires_cal_unlock());
    assert!(Keithley2002CalStep::Zero.requires_cal_unlock());
}

#[test]
fn ocomp_limit_is_20k_and_disables_before_high_range_switch() {
    use std::sync::{Arc, Mutex};
    struct SharedLogSession {
        endpoint: EndpointConfig,
        log: Arc<Mutex<Vec<String>>>,
    }
    impl GpibSession for SharedLogSession {
        fn target_name(&self) -> &str {
            "k2002_ocomp_mock"
        }
        fn endpoint(&self) -> &EndpointConfig {
            &self.endpoint
        }
        fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
            self.log.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn query(&mut self, cmd: &str, _timeout: Duration) -> Result<String, TransportError> {
            self.log.lock().unwrap().push(cmd.to_string());
            Ok("0".to_string())
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(0x10)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
        fn go_local(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
        fn gate_mode(&self) -> WriteGateMode {
            WriteGateMode::ReadOnly
        }
        fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
        fn is_desync_suspected(&self) -> bool {
            false
        }
        fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
            Ok("0".to_string())
        }
    }

    assert_eq!(KEITHLEY2002_MAX_OCOMP_OHMS, 20e3);
    let log = Arc::new(Mutex::new(Vec::new()));
    let sess = SharedLogSession {
        endpoint: EndpointConfig::Simulated {
            profile: "K2002".into(),
            pad: 16,
        },
        log: log.clone(),
    };
    let mut drv = Keithley2002Driver::new(Box::new(sess));
    // Requesting OCOMP ON on 200 kOhm must be rejected.
    let bad = Keithley2002MeasureConfig {
        function: Keithley2002Function::Resistance4W,
        range: Some(200e3),
        ocomp: true,
        ..Keithley2002MeasureConfig::default()
    };
    assert!(drv.configure_measurement(&bad).is_err());

    // Requesting 200 kOhm with OCOMP OFF must send :SENS:FRES:OCOM OFF BEFORE :SENS:FRES:RANG 200000.
    let ok_200k = Keithley2002MeasureConfig {
        function: Keithley2002Function::Resistance4W,
        range: Some(200e3),
        ocomp: false,
        ..Keithley2002MeasureConfig::default()
    };
    drv.configure_measurement(&ok_200k).unwrap();
    let tx = log.lock().unwrap().clone();
    let pos_ocom = tx
        .iter()
        .position(|c| c.contains(":SENS:FRES:OCOM OFF"))
        .expect("OCOM OFF sent");
    let pos_rang = tx
        .iter()
        .position(|c| c.contains(":SENS:FRES:RANG 200000"))
        .expect("RANG 200000 sent");
    assert!(
        pos_ocom < pos_rang,
        "OCOM OFF must precede RANG 200000 to avoid 20 kOhm clamping; tx={tx:?}"
    );
}

#[test]
fn driver_identify_configure_read_scanner_and_service_flow() {
    let mock = MockGpibSession::new(&[
        // identify()
        "KEITHLEY INSTRUMENTS INC., MODEL 2002, 0000042, A10/A02",
        "MEM2, 2001-SCAN",
        "1",
        "60",
        "\"VOLT:DC\"",
        "0",
        "0",
        // read_single()
        "+1.00000012E+01",
        // run_self_test() -> drain_errors() + *TST? + drain_errors()
        "0,\"No error\"",
        "0",
        "0,\"No error\"",
        // query_cal_status()
        "0",
        "0",
        "2026,12,01",
        "2027,12,01",
        "12",
        // read_cal_data()
        "1.000001,2.000002",
    ]);

    let mut drv = Keithley2002Driver::new(Box::new(mock));
    let st = drv.identify().expect("identify");
    assert_eq!(st.identity.serial, "0000042");
    assert_eq!(st.options.memory, Keithley2002MemoryOption::Mem2_128k);
    assert!(st.options.has_scanner());
    assert_eq!(st.front_inputs, Some(true));
    assert_eq!(st.line_freq_hz, Some(60.0));
    assert_eq!(st.cal_unlocked, Some(false));

    let cfg = Keithley2002MeasureConfig {
        function: Keithley2002Function::DcVolts,
        range: Some(10.0),
        nplc: 10.0,
        digits: 9,
        autozero_enabled: true,
        autozero_type: Keithley2002AutozeroType::Synchronous,
        line_sync: true,
        ocomp: false,
        filter_enabled: true,
        filter_type: Keithley2002FilterType::Repeat,
        filter_count: 10,
        expected_freq_hz: None,
    };
    drv.configure_measurement(&cfg).expect("configure DCV");
    assert_eq!(drv.live_state().meter_range, 20.0);

    let r = drv.read_single().expect("read_single");
    assert!((r.value - 10.000_001_2).abs() < 1e-12);
    assert_eq!(r.unit, "V");

    // Scanner routing and MEM2 setup slot bounds
    drv.route_close_channel(5).expect("close ch 5");
    assert!(drv.route_close_channel(11).is_err());
    drv.route_open_all().expect("open all");
    drv.save_setup(9).expect("MEM2 supports slot 9");
    assert!(matches!(
        drv.save_setup(10),
        Err(Keithley2002Error::OptionRequired(_))
    ));

    // Service operations
    let cancel = AtomicBool::new(false);
    let tst = drv.run_self_test(&cancel).expect("self test");
    assert!(tst.passed);
    assert_eq!(tst.tst_code, 0);

    let cal = drv.query_cal_status().expect("cal status");
    assert!(!cal.comprehensive_unlocked);
    assert_eq!(cal.cal_date, "2026,12,01");

    let cal_data = drv.read_cal_data().expect("cal data");
    assert_eq!(cal_data, "1.000001,2.000002");

    drv.emergency_reset_all().expect("emergency reset");
    drv.disconnect_local().expect("disconnect local");
}

#[test]
fn reference_docs_are_populated_and_titled() {
    assert_eq!(REFERENCE_DOCS.family, "Keithley 2002");
    assert!(REFERENCE_DOCS.operation_md.starts_with("# "));
    assert!(REFERENCE_DOCS.communication_md.starts_with("# "));
    assert!(REFERENCE_DOCS.service_md.starts_with("# "));
}

#[test]
fn keithley2002_specs_cover_all_functions_and_compute_uncertainty() {
    let approx = |a: f64, b: f64| (a - b).abs() < 1e-9;

    // 1. Table completeness vs capabilities.rs range tables
    assert_eq!(
        KEITHLEY2002_DCV_SPECS.len(),
        KEITHLEY2002_DCV_RANGES_V.len()
    );
    assert_eq!(
        KEITHLEY2002_ACV_SPECS.len(),
        KEITHLEY2002_ACV_RANGES_V.len()
    );
    assert_eq!(
        KEITHLEY2002_DCI_SPECS.len(),
        KEITHLEY2002_DCI_RANGES_A.len()
    );
    assert_eq!(
        KEITHLEY2002_ACI_SPECS.len(),
        KEITHLEY2002_ACI_RANGES_A.len()
    );
    assert_eq!(
        KEITHLEY2002_OHM4W_SPECS.len(),
        KEITHLEY2002_OHM4W_RANGES.len()
    );
    assert_eq!(
        KEITHLEY2002_OHM2W_SPECS.len(),
        KEITHLEY2002_OHM2W_RANGES.len()
    );

    // 2. DCV exact lookups across windows + 10 V on 20 V 1y = 10.3 ppm
    let dcv_10v_1y = keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        20.0,
        10.0,
        None,
        Keithley2002CalWindow::Year1,
    )
    .expect("DCV 10V on 20V 1y");
    assert_eq!(dcv_10v_1y.term, Keithley2002AccuracyTerm::new(10.0, 0.15));
    assert!(approx(dcv_10v_1y.abs_uncertainty, 103e-6));
    assert!(approx(dcv_10v_1y.ppm_uncertainty.unwrap(), 10.3));

    // Bipolar negative DCV reading and zero reading
    let dcv_neg = keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        20.0,
        -10.0,
        Some(0.0),
        Keithley2002CalWindow::Year1,
    )
    .expect("negative DCV reading");
    assert!(approx(dcv_neg.ppm_uncertainty.unwrap(), 10.3));

    let dcv_zero = keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        20.0,
        0.0,
        None,
        Keithley2002CalWindow::Year1,
    )
    .expect("DCV zero floor");
    assert!(approx(dcv_zero.abs_uncertainty, 3e-6));
    assert!(dcv_zero.ppm_uncertainty.is_none());

    // DCV 24h / 90d / 2y spot checks and boundaries
    assert_eq!(
        keithley2002_accuracy_term(
            Keithley2002Function::DcVolts,
            0.2,
            None,
            Keithley2002CalWindow::Hours24
        ),
        Some(Keithley2002AccuracyTerm::new(3.5, 3.0))
    );
    assert_eq!(
        keithley2002_accuracy_term(
            Keithley2002Function::DcVolts,
            2.0,
            None,
            Keithley2002CalWindow::Days90
        ),
        Some(Keithley2002AccuracyTerm::new(6.0, 0.8))
    );
    assert_eq!(
        keithley2002_accuracy_term(
            Keithley2002Function::DcVolts,
            1000.0,
            None,
            Keithley2002CalWindow::Year2
        ),
        Some(Keithley2002AccuracyTerm::new(30.0, 0.4))
    );
    assert!(keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        1000.0,
        1100.0,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_some());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        1000.0,
        1100.1,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        20.0,
        21.0,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_some());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        20.0,
        21.1,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_none());
    // Non-canonical range or non-zero frequency on DCV -> None
    assert!(keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        10.0,
        10.0,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::DcVolts,
        20.0,
        10.0,
        Some(1000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());

    // 3. ACV Normal Mode RMS across frequency bands + 2e7 V*Hz limit
    let acv_10v_1k = keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        20.0,
        10.0,
        Some(1_000.0),
        Keithley2002CalWindow::Year1,
    )
    .expect("ACV 10V @ 1kHz on 20V");
    assert_eq!(acv_10v_1k.term, Keithley2002AccuracyTerm::new(300.0, 150.0));
    assert!(approx(acv_10v_1k.abs_uncertainty, 0.006));
    assert!(approx(acv_10v_1k.ppm_uncertainty.unwrap(), 600.0));

    // 20 V @ 2 MHz is allowed (<= 20 V not constrained by 2e7 V*Hz)
    let acv_20v_2m = keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        20.0,
        20.0,
        Some(2_000_000.0),
        Keithley2002CalWindow::Days90,
    )
    .expect("ACV 20V @ 2MHz");
    assert_eq!(
        acv_20v_2m.term,
        Keithley2002AccuracyTerm::new(70000.0, 2000.0)
    );

    // 200 V range up to 1 MHz (respecting 2e7 V*Hz for >20 V), None above 1 MHz
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        200.0,
        20.0,
        Some(1_000_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_some());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        200.0,
        25.0,
        Some(1_000_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        200.0,
        5.0,
        Some(1_500_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());

    // 750 V range up to 100 kHz, respecting 2e7 V*Hz
    let acv_750_20k = keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        750.0,
        750.0,
        Some(20_000.0),
        Keithley2002CalWindow::Year1,
    )
    .expect("750 V @ 20 kHz = 1.5e7 V*Hz");
    assert_eq!(
        acv_750_20k.term,
        Keithley2002AccuracyTerm::new(800.0, 150.0)
    );
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        750.0,
        200.0,
        Some(100_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_some());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        750.0,
        201.0,
        Some(100_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        750.0,
        50.0,
        Some(150_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());
    // Out-of-band / missing frequency / > 750 V / negative ACV -> None
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        2.0,
        1.0,
        Some(19.9),
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        2.0,
        1.0,
        Some(2_000_001.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        2.0,
        1.0,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        750.0,
        751.0,
        Some(1_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcVolts,
        20.0,
        -10.0,
        Some(1_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());

    // 4. 4W and 2W Resistance (including 2W range adders)
    let r4w_20 = keithley2002_uncertainty(
        Keithley2002Function::Resistance4W,
        20.0,
        10.0,
        None,
        Keithley2002CalWindow::Year1,
    )
    .expect("4W 10 Ohm on 20 Ohm 1y");
    assert_eq!(r4w_20.term, Keithley2002AccuracyTerm::new(17.0, 6.0));
    assert!(approx(r4w_20.ppm_uncertainty.unwrap(), 29.0));

    let r2w_20 = keithley2002_uncertainty(
        Keithley2002Function::Resistance2W,
        20.0,
        10.0,
        None,
        Keithley2002CalWindow::Year1,
    )
    .expect("2W 10 Ohm on 20 Ohm 1y (+300 ppm range)");
    assert_eq!(r2w_20.term, Keithley2002AccuracyTerm::new(17.0, 306.0));
    assert!(approx(r2w_20.ppm_uncertainty.unwrap(), 629.0));

    assert_eq!(
        keithley2002_accuracy_term(
            Keithley2002Function::Resistance2W,
            200.0,
            None,
            Keithley2002CalWindow::Hours24
        ),
        Some(Keithley2002AccuracyTerm::new(5.0, 33.0))
    );
    assert_eq!(
        keithley2002_accuracy_term(
            Keithley2002Function::Resistance2W,
            2e3,
            None,
            Keithley2002CalWindow::Days90
        ),
        Some(Keithley2002AccuracyTerm::new(7.0, 3.4))
    );
    // 20 MOhm..1 GOhm are 2W-only
    assert!(keithley2002_accuracy_term(
        Keithley2002Function::Resistance4W,
        20e6,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert_eq!(
        keithley2002_accuracy_term(
            Keithley2002Function::Resistance2W,
            1e9,
            None,
            Keithley2002CalWindow::Year2
        ),
        Some(Keithley2002AccuracyTerm::new(2100.0, 15.0))
    );
    assert!(keithley2002_uncertainty(
        Keithley2002Function::Resistance4W,
        20.0,
        -1.0,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_none());

    // 5. DCI
    let dci_100m = keithley2002_uncertainty(
        Keithley2002Function::DcCurrent,
        2e-1,
        0.1,
        None,
        Keithley2002CalWindow::Year1,
    )
    .expect("DCI 100 mA on 200 mA 1y");
    assert_eq!(dci_100m.term, Keithley2002AccuracyTerm::new(375.0, 20.0));
    assert!(approx(dci_100m.ppm_uncertainty.unwrap(), 415.0));
    assert!(keithley2002_uncertainty(
        Keithley2002Function::DcCurrent,
        2.0,
        2.05,
        None,
        Keithley2002CalWindow::Year1
    )
    .is_none());

    // 6. ACI across frequency bands
    let aci_20m_1k = keithley2002_uncertainty(
        Keithley2002Function::AcCurrent,
        2e-2,
        0.01,
        Some(1_000.0),
        Keithley2002CalWindow::Year1,
    )
    .expect("ACI 10 mA @ 1 kHz on 20 mA");
    assert_eq!(
        aci_20m_1k.term,
        Keithley2002AccuracyTerm::new(1200.0, 150.0)
    );
    assert!(approx(aci_20m_1k.ppm_uncertainty.unwrap(), 1500.0));

    // 200 uA only up to 10 kHz; 2 A only up to 50 kHz
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcCurrent,
        2e-4,
        1e-4,
        Some(10_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_some());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcCurrent,
        2e-4,
        1e-4,
        Some(15_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcCurrent,
        2.0,
        1.0,
        Some(50_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_some());
    assert!(keithley2002_uncertainty(
        Keithley2002Function::AcCurrent,
        2.0,
        1.0,
        Some(60_000.0),
        Keithley2002CalWindow::Year1
    )
    .is_none());

    // 7. Auto-range helper and unsupported functions
    let auto_dcv = keithley2002_uncertainty_for_value(
        Keithley2002Function::DcVolts,
        10.0,
        None,
        Keithley2002CalWindow::Year1,
        None,
    )
    .expect("auto range DCV 10V");
    assert_eq!(auto_dcv.range, 20.0);
    assert!(approx(auto_dcv.ppm_uncertainty.unwrap(), 10.3));
    assert!(keithley2002_uncertainty_for_value(
        Keithley2002Function::DcVolts,
        1200.0,
        None,
        Keithley2002CalWindow::Year1,
        None,
    )
    .is_none());
    assert!(keithley2002_uncertainty_for_value(
        Keithley2002Function::Frequency,
        1000.0,
        None,
        Keithley2002CalWindow::Year1,
        None,
    )
    .is_none());
    assert!(Keithley2002AccuracyTerm::new(10.0, 1.0)
        .uncertainty_ppm(f64::NAN, 20.0)
        .is_none());

    // 8. Printed Normal Mode RMS ACV 200 mV & 2 V range limits (Appendix A, p. A-5)
    for range in [0.2, 2.0] {
        let mid_fs = keithley2002_uncertainty(
            Keithley2002Function::AcVolts,
            range,
            range,
            Some(1_000.0),
            Keithley2002CalWindow::Year1,
        )
        .expect("ACV midband FS");
        assert!(approx(mid_fs.term.ppm_reading, 200.0));
        assert!(approx(mid_fs.term.ppm_range, 100.0));
        assert!(approx(mid_fs.ppm_uncertainty.unwrap(), 300.0));

        let mid_10pct = keithley2002_uncertainty(
            Keithley2002Function::AcVolts,
            range,
            range * 0.1,
            Some(1_000.0),
            Keithley2002CalWindow::Year1,
        )
        .expect("ACV midband 10% FS");
        assert!(approx(mid_10pct.ppm_uncertainty.unwrap(), 1200.0));

        let hi_30k = keithley2002_uncertainty(
            Keithley2002Function::AcVolts,
            range,
            range,
            Some(20_000.0),
            Keithley2002CalWindow::Year1,
        )
        .expect("ACV 10-30 kHz FS");
        assert!(approx(hi_30k.term.ppm_reading, 250.0));
        assert!(approx(hi_30k.term.ppm_range, 100.0));
        assert!(approx(hi_30k.ppm_uncertainty.unwrap(), 350.0));

        let hi_100k = keithley2002_uncertainty(
            Keithley2002Function::AcVolts,
            range,
            range,
            Some(80_000.0),
            Keithley2002CalWindow::Year1,
        )
        .expect("ACV 50-100 kHz FS");
        assert!(approx(hi_100k.term.ppm_reading, 3000.0));
        assert!(approx(hi_100k.term.ppm_range, 100.0));
    }
}

#[test]
fn keithley2002_acv_low_frequency_rms_specs_match_printed_table() {
    let approx = |a: f64, b: f64| (a - b).abs() <= 1e-6;

    // 51 printed cells across 5 ranges (11 + 11 + 11 + 10 + 8 = 51)
    assert_eq!(KEITHLEY2002_ACV_LFRMS_SPECS.len(), 5);
    let total_cells: usize = KEITHLEY2002_ACV_LFRMS_SPECS
        .iter()
        .map(|s| s.bands.len())
        .sum();
    assert_eq!(total_cells, 51);

    // 1-10 Hz & 10-50 Hz bands unavailable in NormalRms, present in LowFrequencyRms
    assert!(keithley2002_acv_accuracy_term_for_mode(
        Keithley2002AcvMode::NormalRms,
        2.0,
        5.0,
        Keithley2002CalWindow::Year1
    )
    .is_none());

    let lf_200mv_5hz = keithley2002_acv_uncertainty_for_mode(
        Keithley2002AcvMode::LowFrequencyRms,
        0.2,
        0.2,
        5.0,
        Keithley2002CalWindow::Year1,
    )
    .expect("200 mV @ 5 Hz LFRMS");
    assert!(approx(lf_200mv_5hz.term.ppm_reading, 900.0));
    assert!(approx(lf_200mv_5hz.term.ppm_range, 150.0));
    assert!(approx(lf_200mv_5hz.ppm_uncertainty.unwrap(), 1050.0));

    let lf_2v_20hz = keithley2002_acv_accuracy_term_for_mode(
        Keithley2002AcvMode::LowFrequencyRms,
        2.0,
        20.0,
        Keithley2002CalWindow::Days90,
    )
    .expect("2 V @ 20 Hz LFRMS");
    assert!(approx(lf_2v_20hz.ppm_reading, 400.0));
    assert!(approx(lf_2v_20hz.ppm_range, 150.0));

    let lf_200mv_1khz = keithley2002_acv_accuracy_term_for_mode(
        Keithley2002AcvMode::LowFrequencyRms,
        0.2,
        1_000.0,
        Keithley2002CalWindow::Year1,
    )
    .expect("200 mV @ 1 kHz LFRMS");
    assert!(approx(lf_200mv_1khz.ppm_reading, 300.0));
    assert!(approx(lf_200mv_1khz.ppm_range, 100.0));

    let lf_750v_5hz = keithley2002_acv_uncertainty_for_mode(
        Keithley2002AcvMode::LowFrequencyRms,
        750.0,
        700.0,
        5.0,
        Keithley2002CalWindow::Year1,
    )
    .expect("750 V @ 5 Hz LFRMS");
    assert!(approx(lf_750v_5hz.term.ppm_reading, 1300.0));
    assert!(approx(lf_750v_5hz.term.ppm_range, 150.0));

    // Boundary rejections: < 1 Hz, > 1 MHz on 200 V, > 100 kHz on 750 V, and V*Hz > 2e7
    assert!(keithley2002_acv_accuracy_term_for_mode(
        Keithley2002AcvMode::LowFrequencyRms,
        2.0,
        0.5,
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_acv_accuracy_term_for_mode(
        Keithley2002AcvMode::LowFrequencyRms,
        200.0,
        1_500_000.0,
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_acv_accuracy_term_for_mode(
        Keithley2002AcvMode::LowFrequencyRms,
        750.0,
        150_000.0,
        Keithley2002CalWindow::Year1
    )
    .is_none());
    assert!(keithley2002_acv_uncertainty_for_mode(
        Keithley2002AcvMode::LowFrequencyRms,
        750.0,
        700.0,
        50_000.0,
        Keithley2002CalWindow::Year1
    )
    .is_none());
}

#[test]
fn simulator_end_to_end_identify_configure_read_and_cal_status_through_write_gate() {
    use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};

    let hub = TransportHub::new();
    let ep = EndpointConfig::Simulated {
        profile: "keithley2002".to_string(),
        pad: KEITHLEY2002_DEFAULT_GPIB_PAD,
    };
    let sess = hub
        .open_session_with_timeout(
            "Keithley 2002",
            ep,
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(5),
        )
        .expect("open simulated Keithley 2002 session");

    let mut drv = Keithley2002Driver::new(sess);
    let st = drv.identify().expect("identify simulated K2002");
    assert_eq!(st.identity.model, "MODEL 2002");
    assert_eq!(st.options.memory, Keithley2002MemoryOption::Mem2_128k);
    assert_eq!(st.front_inputs, Some(true));
    assert_eq!(st.line_freq_hz, Some(60.0));

    let cfg = Keithley2002MeasureConfig {
        function: Keithley2002Function::DcVolts,
        range: Some(10.0),
        nplc: 10.0,
        digits: 9,
        autozero_enabled: true,
        autozero_type: Keithley2002AutozeroType::Synchronous,
        line_sync: true,
        ocomp: false,
        filter_enabled: false,
        filter_type: Keithley2002FilterType::Repeat,
        filter_count: 10,
        expected_freq_hz: None,
    };
    drv.configure_measurement(&cfg)
        .expect("configure simulated K2002 DCV");
    let reading = drv.read_single().expect("read simulated K2002");
    assert!(reading.value.is_finite());

    let cal = drv
        .query_cal_status()
        .expect("query simulated K2002 cal status");
    assert!(!cal.comprehensive_unlocked);
    assert!(!cal.low_level_unlocked);
    assert_eq!(cal.cal_date, "2026,12,01");

    drv.park_safe_1000v().expect("park simulated K2002 safely");
}

#[test]
fn keithley2002_enforces_manual_cal_windows_digits_trace_points_and_ac_detectors() {
    // 1. Calibration step windows (2002-905-01 Table 3-2 p. 3-6 & p. 3-11)
    assert!(Keithley2002CalStep::V2(2.0).scpi_command().is_ok());
    assert!(Keithley2002CalStep::V2(0.5).scpi_command().is_err());
    assert!(Keithley2002CalStep::V2(2.5).scpi_command().is_err());

    assert!(Keithley2002CalStep::V20(20.0).scpi_command().is_ok());
    assert!(Keithley2002CalStep::V20(5.0).scpi_command().is_err());

    assert!(Keithley2002CalStep::Ohm1M(1.0e6).scpi_command().is_ok());
    assert!(Keithley2002CalStep::Ohm1M(1.5e6).scpi_command().is_err());
    assert!(Keithley2002CalStep::Ohm20(10.0).scpi_command().is_ok());
    assert!(Keithley2002CalStep::Ohm20(50.0).scpi_command().is_err());

    assert!(Keithley2002CalStep::A200u(200e-6).scpi_command().is_ok());
    assert!(Keithley2002CalStep::A200u(500e-6).scpi_command().is_err());
    assert!(Keithley2002CalStep::A2(1.0).scpi_command().is_ok());
    assert!(Keithley2002CalStep::A2(0.5).scpi_command().is_err());
    assert!(Keithley2002CalStep::A2(2.5).scpi_command().is_err());

    // 2. Per-function DIGits limits: FREQ 4..=5, TEMP 4..=7, DCV 4..=9
    assert!(build_digits_cmd(Keithley2002Function::Frequency, 5).is_ok());
    assert!(build_digits_cmd(Keithley2002Function::Frequency, 6).is_err());
    assert!(build_digits_cmd(Keithley2002Function::Temperature, 7).is_ok());
    assert!(build_digits_cmd(Keithley2002Function::Temperature, 8).is_err());
    assert!(build_digits_cmd(Keithley2002Function::DcVolts, 9).is_ok());

    // 3. AC detector keywords: PEAK and LFRMS valid for VOLT:AC, rejected for CURR:AC
    assert!(build_ac_detector_func_cmd(
        Keithley2002Function::AcVolts,
        Keithley2002AcDetector::Peak
    )
    .is_ok());
    assert!(build_ac_detector_func_cmd(
        Keithley2002Function::AcVolts,
        Keithley2002AcDetector::Lfrms
    )
    .is_ok());
    assert!(build_ac_detector_func_cmd(
        Keithley2002Function::AcCurrent,
        Keithley2002AcDetector::Rms
    )
    .is_ok());
    assert!(build_ac_detector_func_cmd(
        Keithley2002Function::AcCurrent,
        Keithley2002AcDetector::Average
    )
    .is_ok());
    assert!(build_ac_detector_func_cmd(
        Keithley2002Function::AcCurrent,
        Keithley2002AcDetector::Peak
    )
    .is_err());
    assert!(build_ac_detector_func_cmd(
        Keithley2002Function::AcCurrent,
        Keithley2002AcDetector::Lfrms
    )
    .is_err());

    // 4. Trace buffer point limits by memory option (2..=404 / 2..=1381 / 2..=5980)
    assert_eq!(Keithley2002MemoryOption::Standard8k.max_trace_points(), 404);
    assert_eq!(Keithley2002MemoryOption::Mem1_32k.max_trace_points(), 1381);
    assert_eq!(Keithley2002MemoryOption::Mem2_128k.max_trace_points(), 5980);

    let mock = MockGpibSession::new(&[]);
    let mut drv = Keithley2002Driver::new(Box::new(mock));
    assert!(drv.trace_configure_points(1).is_err());
    assert!(drv.trace_configure_points(405).is_err());
    assert!(drv.trace_configure_points(2).is_ok());
    assert!(drv.trace_configure_points(404).is_ok());
}
