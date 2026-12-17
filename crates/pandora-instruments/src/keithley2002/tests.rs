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
