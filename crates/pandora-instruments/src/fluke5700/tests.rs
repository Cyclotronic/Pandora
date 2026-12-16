use super::*;
use crate::{CalFunction, CalibratorModel};
use pandora_transport::{EndpointConfig, WriteGateMode};
use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct SharedLog {
    cmds: Arc<Mutex<Vec<String>>>,
    replies: Arc<Mutex<VecDeque<String>>>,
    stb: u8,
}

struct MockSession {
    ep: EndpointConfig,
    log: SharedLog,
}

impl MockSession {
    fn new(replies: Vec<&str>) -> (Self, Arc<Mutex<Vec<String>>>) {
        let cmds = Arc::new(Mutex::new(Vec::new()));
        let q = Arc::new(Mutex::new(replies.into_iter().map(String::from).collect()));
        (
            Self {
                ep: EndpointConfig::default_calibrator_visa(),
                log: SharedLog {
                    cmds: cmds.clone(),
                    replies: q,
                    stb: 0,
                },
            },
            cmds,
        )
    }
}

impl GpibSession for MockSession {
    fn target_name(&self) -> &str {
        "mock5720a"
    }
    fn endpoint(&self) -> &EndpointConfig {
        &self.ep
    }
    fn gate_mode(&self) -> WriteGateMode {
        WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: true,
            allow_wizard_cco: true,
        }
    }
    fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
    fn is_desync_suspected(&self) -> bool {
        false
    }
    fn write(&mut self, cmd: &str, _t: Duration) -> Result<(), TransportError> {
        self.log.cmds.lock().unwrap().push(cmd.to_string());
        Ok(())
    }
    fn read_to_eoi(&mut self, _t: Duration) -> Result<String, TransportError> {
        Ok(self
            .log
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_default())
    }
    fn read_stb(&mut self) -> Result<u8, TransportError> {
        Ok(self.log.stb)
    }
    fn clear(&mut self) -> Result<(), TransportError> {
        Ok(())
    }
}

#[test]
fn program_extsense_clears_off_before_100mohm_and_enables_on_after_1ohm_out() {
    // 1. 100 MOhm: `EXTSENSE OFF` MUST precede `OUT 100000000 OHM` so stepping out of `19 MOhm` 4W
    //    never trips V1.4 Fault 835 (`Can't Use Ext Sense On Selected Range`), and stays OFF after!
    let (mock, cmds) = MockSession::new(vec![
        "0",                    // ISR? inside standby()
        "OHM100M",              // RANGE? immediately after OUT
        "0",                    // FAULT?
        "+1.0000120E+08,OHM,0", // OUT?
        "OHM100M",              // RANGE?
        "6144",                 // ISR? (4096 | 2048, extsense = 0, stby)
        "25.0,PPM,99",          // UNCERT?
    ]);
    let mut drv = Fluke5700Driver::new(Box::new(mock));
    let st = drv
        .program_and_verify_output(CalFunction::Resistance4W, 100e6, 0.0, true, false, false)
        .unwrap();
    assert!(!st.ext_sense);
    assert_eq!(st.active_range, "OHM100M");

    let log = cmds.lock().unwrap().clone();
    let es_off_idx = log
        .iter()
        .position(|c| c.starts_with("EXTSENSE OFF"))
        .unwrap();
    let out_idx = log.iter().position(|c| c.starts_with("OUT ")).unwrap();
    assert!(
        es_off_idx < out_idx,
        "EXTSENSE OFF must precede OUT 100M to prevent V1.4 Fault 835: {log:?}"
    );
    assert!(
        !log.iter().any(|c| c.starts_with("EXTSENSE ON")),
        "100 MOhm must never assert EXTSENSE ON: {log:?}"
    );

    // 2. 1 Ohm 4W: `OUT 1 OHM` MUST precede `EXTSENSE ON` (`#4673`) so stepping from `DC220MV` or
    //    `100 MOhm` into 4W Ohms switches function/range BEFORE enabling external sense!
    let (mock_1r, cmds_1r) = MockSession::new(vec![
        "0",                    // ISR? inside standby()
        "OHM1",                 // RANGE? immediately after OUT
        "0",                    // FAULT?
        "+1.0000150E+00,OHM,0", // OUT?
        "OHM1",                 // RANGE?
        "6148",                 // ISR? (4096 | 2048 | 4 = extsense ON, stby)
        "12.0,PPM,99",          // UNCERT?
    ]);
    let mut drv_1r = Fluke5700Driver::new(Box::new(mock_1r));
    let st_1r = drv_1r
        .program_and_verify_output(CalFunction::Resistance4W, 1.0, 0.0, true, false, false)
        .unwrap();
    assert!(st_1r.ext_sense);
    let log_1r = cmds_1r.lock().unwrap().clone();
    let out_1r_idx = log_1r.iter().position(|c| c.starts_with("OUT ")).unwrap();
    let es_on_idx = log_1r
        .iter()
        .position(|c| c.starts_with("EXTSENSE ON"))
        .unwrap();
    assert!(
        out_1r_idx < es_on_idx,
        "OUT 1 OHM must precede EXTSENSE ON (#4673): {log_1r:?}"
    );
}

#[test]
fn wizard_session_parses_multiline_getcco_and_relocks_on_drop() {
    let cco_reply = concat!(
        "\"RAM\",+1.0000150E+00\n",
        "\"EEPROM\",+1.0000150E+00\n",
        "\"DEFAULT\",+1.0000000E+00\n",
        "\"PREVIOUS\",+1.0000000E+00\n",
        "\"CALCHECK\",+1.0000000E+00\n"
    );
    let (mock, cmds) = MockSession::new(vec![
        "0",       // FAULT? on WIZARD ELBERETH
        "0",       // FAULT? on SETCCO
        cco_reply, // GETCCO TW1
    ]);
    let mut drv = Fluke5700Driver::new(Box::new(mock));
    {
        let mut wiz = WizardSession::enter(&mut drv).unwrap();
        let rb = wiz.set_cco_verified("TW1", 1.000015).unwrap();
        assert!((rb - 1.000015).abs() < 1e-12);
    }
    let log = cmds.lock().unwrap().clone();
    assert_eq!(log.first().unwrap(), "WIZARD ELBERETH");
    assert_eq!(log.last().unwrap(), "WIZARD X");
}

#[test]
fn driver_blocks_unsafe_3458a_voltages_and_aborts_oper_on_unsafe_readback() {
    // 1. Direct requests exceeding 3458A DCV (1000 V) or ACV (700 V RMS / 1000 V pk) are refused before bus I/O
    let (mock, cmds) = MockSession::new(vec![]);
    let mut drv = Fluke5700Driver::new(Box::new(mock));
    assert!(drv
        .program_and_verify_output(CalFunction::AcVolts, 750.0, 1000.0, false, false, false)
        .is_err());
    assert!(drv
        .program_and_verify_output(CalFunction::DcVolts, 1050.0, 0.0, false, false, false)
        .is_err());
    assert!(drv.begin_range_cal("AC1100V", 750.0, "V", false).is_err());
    assert!(
        cmds.lock().unwrap().iter().all(|c| c.starts_with("STBY")),
        "Only STBY may be sent when rejecting unsafe setpoints"
    );

    // 2. If hardware OUT? readback before OPER reports an unsafe AC HV output (1000 V @ 1 kHz),
    //    operate() must refuse to send OPER, command STBY, and return an error.
    let (mock_ro, cmds_ro) = MockSession::new(vec![
        "+1.0000000E+03,V,1000", // OUT? readback inside operate() -> unsafe 1414 V pk!
        "0",                     // ISR? inside standby()
    ]);
    let mut drv_ro = Fluke5700Driver::new(Box::new(mock_ro));
    assert!(drv_ro.operate().is_err());
    let sent = cmds_ro.lock().unwrap().clone();
    assert!(
        !sent.iter().any(|c| c.contains("OPER")),
        "OPER must never be sent when OUT? readback exceeds 3458A specs: {sent:?}"
    );
    assert!(
        sent.iter().any(|c| c.starts_with("STBY")),
        "Driver must force STBY on unsafe OUT? readback: {sent:?}"
    );
}

#[test]
fn extguard_curpost_calcheck_csv_and_selftest() {
    let rpt = concat!(
        "DC11V, +0.42\n",
        "DC22V, -0.18\n",
        "OHM10K, +0.31\n",
        "AC2_2V, -1.25\n"
    );
    let (mock, cmds) = MockSession::new(vec![
        "0",                       // FAULT? after EXTGUARD ON
        "0",                       // FAULT? after CUR_POST IB5725
        "IB5725",                  // CUR_POST? readback verification
        "0",                       // ISR? inside standby() for execute_cal_check
        "FLUKE,5720A,0000100,1.4", // *IDN?
        "0",                       // ISR? inside snapshot_metadata()
        "0,V,0",                   // OUT?
        "DC11V",                   // RANGE?
        "\"15 MAY 25\"",           // CAL_DATE? CAL
        "\"01 DEC 26\"",           // CAL_DATE? ZERO
        "23.15",                   // CAL_TEMP? CAL
        "365",                     // CAL_INTV?
        "99",                      // CAL_CONF?
        "NORMAL",                  // CUR_POST?
        "1",                       // *OPC?
        "0",                       // FAULT?
        "\"15 MAY 25\"",           // CAL_DATE? CAL
        "\"01 DEC 26\"",           // CAL_DATE? ZERO
        "198",                     // CAL_DAYS? CAL
        "23.15",                   // CAL_TEMP? CAL
        rpt,                       // CAL_RPT? CHECK
        "0",                       // FAULT? cleanup
        "0",                       // ISR? inside standby() for execute_self_test
        "0",                       // *TST?
        "0",                       // FAULT?
    ]);
    let mut drv = Fluke5700Driver::new(Box::new(mock));
    drv.set_ext_guard(true).unwrap();
    drv.set_current_post(CurrentPostSelection::Boost5725A)
        .unwrap();

    let exec = drv.execute_cal_check().unwrap();
    assert_eq!(exec.serial, "0000100");
    assert_eq!(exec.cal_days, 198);
    assert!((exec.cal_temp_c - 23.15).abs() < 1e-6);
    assert_eq!(exec.shifts.len(), 4);
    assert_eq!(exec.shifts[0].constant_or_range, "DC11V");
    assert!((exec.shifts[0].shift_ppm_or_val - 0.42).abs() < 1e-6);

    let tmp = std::env::temp_dir().join("cal5700_calcheck_csv_unit_test");
    let _ = std::fs::remove_dir_all(&tmp);
    let csv_path = append_calcheck_csv(&tmp, &exec).unwrap();
    let loaded = load_calcheck_csv(&csv_path).unwrap();
    assert_eq!(loaded.len(), 4);
    assert_eq!(loaded[2].constant_or_range, "OHM10K");
    let _ = std::fs::remove_dir_all(&tmp);

    let (tst_code, tst_faults) = drv.execute_self_test().unwrap();
    assert_eq!(tst_code, 0);
    assert!(tst_faults.is_empty());

    let sent = cmds.lock().unwrap().clone();
    assert!(sent.contains(&"EXTGUARD ON".to_string()));
    assert!(sent.contains(&"CUR_POST IB5725".to_string()));
    assert!(sent.contains(&"CAL_CHK; *WAI".to_string()));
    assert!(
        !sent.iter().any(|c| c.starts_with("CAL_SHIFT?")),
        "bare CAL_SHIFT? must never be sent: {sent:?}"
    );
}

#[test]
fn parse_calcheck_shifts_full_5720a_check_and_cal_reports_never_leak_headers() {
    let scrubbed_check_rpt = r#"# Captured UTC: 2026-12-11T06:06:11.705623400+00:00
# Instrument: Fluke5720A SN 0000100 (FW 1.8+B+*)
# CAL_DATE? CAL: 051626 | CAL_DATE? ZERO: 120826 | CAL_DAYS? CAL: 209 | CAL_TEMP? CAL: 26.40 C

"
    ------------------------------------------------------------------------
    FLUKE CORPORATION             S/N 0000100        5720A CALIBRATION CHECK
    PRINTED ON 12/11/26 AT  2:08:52 5720A
    ------------------------------------------------------------------------
    ------------------------------------------------------------------------
                                MODULES PRESENT
    ------------------------------------------------------------------------
    Software Revision 1.8+B+*
    Switching Matrix
    DC Volt Module  
    AC Volt Module  
    220V Module     
    1100V/2A Module 
    Current Module  
    Ohms Module     
    Hires Osc Module
    Rear Panel      
    ------------------------------------------------------------------------
                   ARTIFACT CALIBRATION DATES AND TEMPERATURES
    ------------------------------------------------------------------------
    Specification Interval:     24hour        Confidence:     99%`

    MAIN OUTPUT:   (Most recent)   5/16/26,  26.4 Degrees C
                      (Previous)   4/09/26,  23.8 Degrees C
                      (CalCheck)   5/16/26,  26.4 Degrees C
           (Days since last cal)  209

    ZERO:          (Most recent)  12/08/26
           (Days since last cal)  3

    ------------------------------------------------------------------------
                    EXTERNALLY CALIBRATED INTERNAL REFERENCES
    ------------------------------------------------------------------------

                     USED AS CHECK STANDARDS FOR THIS REPORT

    ------------------------------------------------------------------------
                            DC VOLTAGE OUTPUT SHIFTS
    ------------------------------------------------------------------------
    RANGE Point     Zero Shift       Full Scale Shift          Spec   Shift  
                                                              (+/-) (% spec)

    220 mV +FS     0.00000 mV     0.00000 mV   0.00   ppm   7.27 ppm    0.00
           -FS     0.00000 mV    -0.00000 mV   0.00   ppm   7.27 ppm    0.00

      2.2V +FS   0.0000000  V   0.0000000  V   0.00   ppm   3.86 ppm    0.00
           -FS   0.0000000  V   0.0000000  V   0.00   ppm   3.86 ppm    0.00

       11V +FS    0.000000  V    0.000000  V   0.00   ppm   2.77 ppm    0.00
           -FS    0.000000  V    0.000000  V   0.00   ppm   2.77 ppm    0.00

     1100V +FS      0.0000  V      0.0000  V   0.00   ppm   5.45 ppm    0.00
           -FS      0.0000  V      0.0000  V   0.00   ppm   5.45 ppm    0.00

    ------------------------------------------------------------------------
                            AC VOLTAGE OUTPUT SHIFTS
    ------------------------------------------------------------------------
    RANGE        Point            Full Scale Shift            Spec   Shift  
                                                              (+/-) (% spec)

    2.2 mV      FS           0.000000 mV     0.0000 %       0.24 %      0.00
             20.00  kHz      0.000000 mV     0.0000 %       0.24 %      0.00
            1.1000  MHz      0.000000 mV     0.0000 %    NO SPEC        0.00

     22 mV      FS            0.00000 mV     0.00   ppm   312.27 ppm    0.00
            1.0000  MHz       0.00000 mV     0.0000 %       0.40 %      0.00

    ------------------------------------------------------------------------
                            DC CURRENT OUTPUT SHIFTS
    ------------------------------------------------------------------------
    RANGE Point     Zero Shift       Full Scale Shift          Spec   Shift  
                                                              (+/-) (% spec)

    220 uA +FS      0.0000 uA      0.0000 uA   0.00   ppm  71.82 ppm    0.00
           -FS      0.0000 uA      0.0000 uA   0.00   ppm  71.82 ppm    0.00

      2.2A +FS    0.000000  A    0.000000  A   0.00   ppm 115.22 ppm    0.00
           -FS    0.000000  A    0.000000  A   0.00   ppm 115.22 ppm    0.00

    ------------------------------------------------------------------------
                            AC CURRENT OUTPUT SHIFTS
    ------------------------------------------------------------------------
    RANGE        Point            Full Scale Shift            Spec   Shift  
                                                              (+/-) (% spec)

    220 uA      FS              0.000 uA     0.00   ppm   165.45 ppm    0.00
            10.000  kHz         0.000 uA     0.0000 %       0.14 %      0.00

    ------------------------------------------------------------------------
                            RESISTANCE OUTPUT SHIFTS
    ------------------------------------------------------------------------
            Point             Full Scale Shift                Spec   Shift  
                                                              (+/-) (% spec)

     0.0000000  Ohm      0.0000000  Ohm   0.00   Ohm         0.00 Ohm    0.00
     0.9996935  Ohm      0.0000000  Ohm   0.00   ppm        85.00 ppm    0.00
      9.999636 kOhm       0.000000 kOhm   0.00   ppm         8.00 ppm    0.00
     100.00698 MOhm        0.00000 MOhm   0.00   ppm       100.00 ppm    0.00
"
"#;

    let check_shifts = parse_calcheck_shifts(scrubbed_check_rpt);
    assert!(!check_shifts.is_empty());
    // In this zero-shift check report, EVERY parsed shift value must be 0.0:
    // zero header numbers (100, 209, 26.4, 23.8, 12, 11, 5720) may leak!
    for e in &check_shifts {
        assert_eq!(
            e.shift_ppm_or_val, 0.0,
            "Unexpected non-zero value from header or spec column in {e:?}"
        );
        assert!(!e.constant_or_range.contains("FLUKE"));
        assert!(!e.constant_or_range.contains("PRINTED"));
        assert!(!e.constant_or_range.contains("MAIN OUTPUT"));
        assert!(!e.constant_or_range.contains("Module"));
    }

    let scrubbed_cal_rpt = r#""
    ------------------------------------------------------------------------
    FLUKE CORPORATION             S/N 0000100       5720A OUTPUT CALIBRATION
    PRINTED ON 12/11/26 AT  2:14:00 5720A
    ------------------------------------------------------------------------
    ------------------------------------------------------------------------
                                MODULES PRESENT
    ------------------------------------------------------------------------
    Software Revision 1.8+B+*
    Switching Matrix
    DC Volt Module  
    1100V/2A Module 
    ------------------------------------------------------------------------
                   ARTIFACT CALIBRATION DATES AND TEMPERATURES
    ------------------------------------------------------------------------
    Specification Interval:     24hour        Confidence:     99%`

    MAIN OUTPUT:   (Most recent)   5/16/26,  26.4 Degrees C
                      (Previous)   4/09/26,  23.8 Degrees C
           (Days since last cal)  209

    ZERO:          (Most recent)  12/08/26
           (Days since last cal)  3
    ------------------------------------------------------------------------
                                 STANDARDS USED
    ------------------------------------------------------------------------
    STANDARD         NUMBER             CERT. DATE

    VOLTAGE      ______________       ______________      10.000114 V

    10 kOhm      ______________       ______________      10.000096 kOhm

    1 Ohm        ______________       ______________      1.0000080 Ohm

    OTHER        ______________       ______________      _______________

    ------------------------------------------------------------------------
                    EXTERNALLY CALIBRATED INTERNAL REFERENCES
    ------------------------------------------------------------------------
        REFERENCE            Most Recent          Previous       Shift (ppm)
    6.5 V DC Reference          6.493300          6.493308             -1.33
    13 V  DC Reference         13.017139         13.017146             -0.53
    Resistance Reference       0.9999612         0.9999630             -1.74
    1.0 Ohm Resistor           0.9996935         0.9997692            -75.73
    1.9 Ohm Resistor           1.8996247         1.8997466            -64.17

    ------------------------------------------------------------------------
                            DC VOLTAGE OUTPUT SHIFTS
    ------------------------------------------------------------------------
    RANGE Point     Zero Shift       Full Scale Shift          Spec   Shift  
                                                              (+/-) (% spec)

    220 mV +FS     0.00000 mV     0.00199 mV   9.04   ppm   7.27 ppm  124.33
           -FS    -0.00002 mV    -0.00201 mV  -9.13   ppm   7.27 ppm -125.58

      2.2V +FS  -0.0000001  V  -0.0000018  V  -0.80   ppm   3.86 ppm  -20.66
           -FS  -0.0000003  V   0.0000014  V   0.65   ppm   3.86 ppm   16.70

     1100V +FS      0.0000  V      0.0006  V   0.51   ppm   5.45 ppm    9.40
           -FS     -0.0001  V     -0.0006  V  -0.54   ppm   5.45 ppm   -9.91

    ------------------------------------------------------------------------
                            AC VOLTAGE OUTPUT SHIFTS
    ------------------------------------------------------------------------
    RANGE        Point            Full Scale Shift            Spec   Shift  
                                                              (+/-) (% spec)

    2.2 mV      FS           0.000008 mV     0.0004 %       0.24 %      0.16
            1.0000  MHz     -0.000094 mV    -0.0043 %       1.43 %     -0.30
            1.1000  MHz     -0.000131 mV    -0.0060 %    NO SPEC        0.00

     22 mV      FS            0.00006 mV     2.93   ppm   312.27 ppm    0.94
            1.0000  MHz      -0.00092 mV    -0.0042 %       0.40 %     -1.04

      220V      FS             0.0004  V     1.65   ppm    60.18 ppm    2.74
            0.4000  MHz       -0.0157  V    -0.0071 %       0.52 %     -1.36

    ------------------------------------------------------------------------
                            DC CURRENT OUTPUT SHIFTS
    ------------------------------------------------------------------------
    RANGE Point     Zero Shift       Full Scale Shift          Spec   Shift  
                                                              (+/-) (% spec)

     22 mA +FS    -0.00002 mA     0.00004 mA   1.74   ppm  32.27 ppm    5.39
           -FS    -0.00002 mA    -0.00007 mA  -3.20   ppm  32.27 ppm   -9.92

    ------------------------------------------------------------------------
                            AC CURRENT OUTPUT SHIFTS
    ------------------------------------------------------------------------
    RANGE        Point            Full Scale Shift            Spec   Shift  
                                                              (+/-) (% spec)

    220 uA      FS              0.000 uA     1.07   ppm   165.45 ppm    0.65
             7.000  kHz         0.001 uA     0.0005 %       0.14 %      0.36

    ------------------------------------------------------------------------
                            RESISTANCE OUTPUT SHIFTS
    ------------------------------------------------------------------------
            Point             Full Scale Shift                Spec   Shift  
                                                              (+/-) (% spec)

     0.0000000  Ohm      0.0000000  Ohm   0.00   Ohm         0.00 Ohm    0.00
     0.9997692  Ohm     -0.0000757  Ohm -75.73   ppm        85.00 ppm  -89.10
     1.8997466  Ohm     -0.0001219  Ohm -64.17   ppm        85.00 ppm  -75.49
      9.999650 kOhm      -0.000014 kOhm  -1.41   ppm         8.00 ppm  -17.67
     100.00687 MOhm        0.00011 MOhm   1.11   ppm       100.00 ppm    1.11
""#;

    let cal_shifts = parse_calcheck_shifts(scrubbed_cal_rpt);
    let by_name: BTreeMap<&str, f64> = cal_shifts
        .iter()
        .map(|e| (e.constant_or_range.as_str(), e.shift_ppm_or_val))
        .collect();

    // Verify zero header / date / standard numbers leaked
    for e in &cal_shifts {
        for bad in [
            100.0, 209.0, 26.4, 23.8, 12.0, 11.0, 10.000114, 124.33, -125.58,
        ] {
            assert!(
                (e.shift_ppm_or_val - bad).abs() > 1e-6,
                "Header or %spec number {bad} leaked into parsed entry: {e:?}"
            );
        }
    }

    // Internal references
    assert!((by_name["REF_6.5V"] - (-1.33)).abs() < 1e-9);
    assert!((by_name["REF_13V"] - (-0.53)).abs() < 1e-9);
    assert!((by_name["REF_10K"] - (-1.74)).abs() < 1e-9);
    assert!((by_name["REF_1OHM"] - (-75.73)).abs() < 1e-9);
    assert!((by_name["REF_1.9OHM"] - (-64.17)).abs() < 1e-9);

    // DCV & DCI ppm shifts (never %spec or Spec)
    assert!((by_name["DCV 220 mV (+FS)"] - 9.04).abs() < 1e-9);
    assert!((by_name["DCV 220 mV (-FS)"] - (-9.13)).abs() < 1e-9);
    assert!((by_name["DCV 2.2 V (+FS)"] - (-0.80)).abs() < 1e-9);
    assert!((by_name["DCV 1100 V (-FS)"] - (-0.54)).abs() < 1e-9);
    assert!((by_name["DCI 22 mA (+FS)"] - 1.74).abs() < 1e-9);
    assert!((by_name["DCI 22 mA (-FS)"] - (-3.20)).abs() < 1e-9);

    // ACV & ACI % -> ppm conversion (-0.0043 % -> -43.0 ppm, 0.0005 % -> +5.0 ppm)
    assert!((by_name["ACV 2.2 mV (FS)"] - 4.0).abs() < 1e-9);
    assert!((by_name["ACV 2.2 mV (1.0000 MHz)"] - (-43.0)).abs() < 1e-9);
    assert!((by_name["ACV 2.2 mV (1.1000 MHz)"] - (-60.0)).abs() < 1e-9);
    assert!((by_name["ACV 22 mV (FS)"] - 2.93).abs() < 1e-9);
    assert!((by_name["ACV 22 mV (1.0000 MHz)"] - (-42.0)).abs() < 1e-9);
    assert!((by_name["ACV 220 V (0.4000 MHz)"] - (-71.0)).abs() < 1e-9);
    assert!((by_name["ACI 220 uA (FS)"] - 1.07).abs() < 1e-9);
    assert!((by_name["ACI 220 uA (7.000 kHz)"] - 5.0).abs() < 1e-9);

    // Resistance nominal labels and ppm shifts
    assert!((by_name["OHM 0 Ω"] - 0.0).abs() < 1e-9);
    assert!((by_name["OHM 1 Ω"] - (-75.73)).abs() < 1e-9);
    assert!((by_name["OHM 1.9 Ω"] - (-64.17)).abs() < 1e-9);
    assert!((by_name["OHM 10 kΩ"] - (-1.41)).abs() < 1e-9);
    assert!((by_name["OHM 100 MΩ"] - 1.11).abs() < 1e-9);
}

#[test]
fn full_diagnostics_monitored_clean_pass_and_interactive_fault_halt_cont_and_abort() {
    use pandora_transport::{BusDirection, BusMonitor, SimBench, SimSession};

    assert_eq!(
        parse_state_reply("1,\"DC Volt Module\""),
        (1, "DC Volt Module".to_string())
    );
    assert_eq!(parse_state_reply("0,\"Idle\"\n"), (0, "Idle".to_string()));
    assert_eq!(
        parse_state_reply("2,\"AC Volt Module\""),
        (2, "AC Volt Module".to_string())
    );

    let bench = std::sync::Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let ep = EndpointConfig::Simulated {
        profile: "5720A".to_string(),
        pad: 9,
    };
    let gate = WriteGateMode::VerificationOutput {
        allow_hv_above_100v: false,
    };

    // 0. Verify `identify()` sends `clear()` first and supports `u32::MAX` ms `io_timeout` without overflow
    let sess = SimSession::with_monitor(
        "fluke5720a",
        ep.clone(),
        gate,
        bench.clone(),
        9,
        monitor.clone(),
    );
    let max_u32_dur = Duration::from_millis(u32::MAX as u64);
    let mut drv = Fluke5700Driver::new(Box::new(sess)).with_io_timeout(max_u32_dur);
    let id_st = drv.identify().unwrap();
    assert_eq!(id_st.model, CalibratorModel::Fluke5720A);
    let mut id_dirs = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        id_dirs.push(ev.direction);
    }
    assert_eq!(
        id_dirs.first().copied(),
        Some(BusDirection::Clear),
        "identify() must send clear() before *IDN?: {id_dirs:?}"
    );

    // 1. Clean full diagnostics pass (`*ESE 1` + `DIAG D5700; *OPC` + `SPOLL`), preserving prior
    //    `DIAGFLT CONT` and NEVER polling `STATE?` while diagnostics are actively running!
    bench.lock().calibrator.diagflt_mode = "CONT".to_string();
    while rx.try_recv().is_ok() {}
    let mut steps = Vec::new();
    let (code, faults) = drv
        .execute_full_diagnostics_monitored(
            false,
            || false,
            |_el, _tot, desc| steps.push(desc.to_string()),
            |_flt, _step| panic!("unexpected fault halt on clean bench"),
        )
        .unwrap();
    assert_eq!(code, 0);
    assert!(faults.is_empty());
    assert!(steps
        .iter()
        .any(|s| s.contains("Digital CPU/ROM Self-Test (*TST?)")));
    assert!(steps
        .iter()
        .any(|s| s.contains("Starting Analog Module Self-Diagnostics (DIAG D5700)...")));
    assert!(steps
        .iter()
        .any(|s| s.contains("Analog Module Self-Diagnostics (DIAG D5700)")));

    let mut clean_tx = Vec::new();
    let mut clean_spoll_count = 0usize;
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            clean_tx.push(ev.payload);
        } else if ev.direction == BusDirection::Spoll {
            clean_spoll_count += 1;
        }
    }
    assert!(
        clean_tx.contains(&"*ESE 1".to_string())
            && clean_tx.contains(&"DIAG D5700; *OPC".to_string()),
        "expected *ESE 1 and DIAG D5700; *OPC: {clean_tx:?}"
    );
    assert!(
        !clean_tx.iter().any(|c| c == "STATE?"),
        "clean DIAG D5700 run must NOT poll STATE? while message unit is busy: {clean_tx:?}"
    );
    assert!(
        clean_spoll_count >= 5,
        "expected SPOLL iterations driving DIAG completion, got {clean_spoll_count}"
    );
    assert_eq!(bench.lock().calibrator.diagflt_mode, "CONT");
    assert!(!bench.lock().calibrator.operate);

    // 2. Under `DIAGFLT CONT`, an injected mid-run fault (`201`) is captured without halting the
    //    calibrator mid-run, completes remaining `DIAG ALL` steps, restores prior `DIAGFLT`, and returns STBY!
    bench.lock().calibrator.diag_inject_fault_at_step = Some((1, 201));
    while rx.try_recv().is_ok() {}
    let mut halted_calls = Vec::new();
    let mut steps_cont = Vec::new();
    let (code_cont, faults_cont) = drv
        .execute_full_diagnostics_monitored(
            true,
            || false,
            |_el, _tot, desc| steps_cont.push(desc.to_string()),
            |flts, step| {
                halted_calls.push((flts.to_vec(), step.to_string()));
                true
            },
        )
        .unwrap();
    assert_eq!(code_cont, 1);
    assert_eq!(faults_cont.len(), 1);
    assert_eq!(faults_cont[0].0, 201);
    assert!(
        halted_calls.is_empty(),
        "DIAGFLT CONT must continue without halting on fault: {halted_calls:?}"
    );
    let mut cont_tx = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            cont_tx.push(ev.payload);
        }
    }
    assert!(
        cont_tx.contains(&"DIAGFLT CONT".to_string())
            && cont_tx.contains(&"DIAG ALL; *OPC".to_string()),
        "expected DIAGFLT CONT and DIAG ALL; *OPC: {cont_tx:?}"
    );
    assert!(
        steps_cont
            .iter()
            .any(|s| s.contains("Analog & 5725A Module Self-Diagnostics (DIAG ALL)")),
        "DIAG ALL progress label expected: {steps_cont:?}"
    );
    assert_eq!(bench.lock().calibrator.diagflt_mode, "CONT");
    assert!(!bench.lock().calibrator.operate);

    // 3. Dedicated 5725A Voltage (`DIAG DV5725`) and Current (`DIAG DI5725`) scopes execute cleanly
    for (scope, expected_cmd) in [
        (FlukeDiagScope::Amp5725Voltage, "DIAG DV5725; *OPC"),
        (FlukeDiagScope::Amp5725Current, "DIAG DI5725; *OPC"),
    ] {
        while rx.try_recv().is_ok() {}
        let (code_amp, faults_amp) = drv
            .execute_diagnostics_monitored(scope, || false, |_el, _tot, _desc| {}, |_f, _s| true)
            .unwrap();
        assert_eq!(code_amp, 0);
        assert!(faults_amp.is_empty());
        let mut amp_tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                amp_tx.push(ev.payload);
            }
        }
        assert!(
            amp_tx.contains(&expected_cmd.to_string()),
            "expected {expected_cmd} in {amp_tx:?}"
        );
        assert!(!bench.lock().calibrator.operate);
    }
}

#[test]
fn rcomp_clears_off_before_100kohm_preventing_fault_836_and_restores_idle() {
    use pandora_transport::{BusDirection, BusMonitor, SimBench, SimSession};

    let bench = std::sync::Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let ep = EndpointConfig::Simulated {
        profile: "5720A".to_string(),
        pad: 9,
    };
    let gate = WriteGateMode::VerificationOutput {
        allow_hv_above_100v: false,
    };
    let t = Duration::from_secs(2);

    // 1. Verify Sim5720A enforces V1.4 RCOMP hardware rule:
    //    `RCOMP ON` sets ISR bit 4 (0x0010) on <= 19 kOhm, and raw `OUT 100 KOHM` while
    //    `RCOMP ON` raises Fault 836 ("Can't Use 2 Wire Comp On Selected Range")!
    let mut raw_cal = SimSession::with_monitor(
        "fluke5720a",
        ep.clone(),
        gate,
        bench.clone(),
        9,
        monitor.clone(),
    );
    raw_cal.write("OUT 10 KOHM; RCOMP ON", t).unwrap();
    assert_eq!(raw_cal.query("FAULT?", t).unwrap(), "0");
    assert_eq!(raw_cal.query("RCOMP?", t).unwrap(), "ON");
    let isr_on: u16 = raw_cal.query("ISR?", t).unwrap().parse().unwrap();
    assert_ne!(isr_on & 0x0010, 0, "ISR bit 4 (RCOMP) must be set");

    raw_cal.write("OUT 100 KOHM", t).unwrap();
    assert_eq!(raw_cal.query("FAULT?", t).unwrap(), "836");
    assert_eq!(raw_cal.query("RANGE?", t).unwrap(), "OHM10K");

    // Also sending `RCOMP ON` while already on 100 kOhm raises Fault 836
    raw_cal.write("RCOMP OFF; OUT 100 KOHM", t).unwrap();
    assert_eq!(raw_cal.query("FAULT?", t).unwrap(), "0");
    raw_cal.write("RCOMP ON", t).unwrap();
    assert_eq!(raw_cal.query("FAULT?", t).unwrap(), "836");

    // 2. Re-arm 10 kOhm with `RCOMP ON`, then step to 100 kOhm via Fluke5700Driver:
    //    driver MUST send `RCOMP OFF; *WAI` before `EXTSENSE OFF; *WAI` and `OUT`, avoiding Fault 836!
    raw_cal.write("OUT 10 KOHM; RCOMP ON", t).unwrap();
    assert_eq!(raw_cal.query("FAULT?", t).unwrap(), "0");
    while rx.try_recv().is_ok() {}

    let mut drv = Fluke5700Driver::new(Box::new(raw_cal));
    let st = drv
        .program_and_verify_output(CalFunction::Resistance2W, 100e3, 0.0, false, false, false)
        .expect("step from 10 kOhm RCOMP ON to 100 kOhm 2W without Fault 836");
    assert_eq!(st.active_range, "OHM100K");
    assert!(!bench.lock().calibrator.rcomp);

    let mut tx_cmds = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            tx_cmds.push(ev.payload);
        }
    }
    let rcomp_idx = tx_cmds
        .iter()
        .position(|c| c.starts_with("RCOMP OFF"))
        .expect("expected RCOMP OFF; *WAI");
    let es_idx = tx_cmds
        .iter()
        .position(|c| c.starts_with("EXTSENSE OFF"))
        .expect("expected EXTSENSE OFF; *WAI");
    let out_idx = tx_cmds
        .iter()
        .position(|c| c.starts_with("OUT "))
        .expect("expected OUT command");
    assert!(
        rcomp_idx < es_idx && es_idx < out_idx,
        "RCOMP OFF must precede EXTSENSE OFF and OUT: {tx_cmds:?}"
    );

    // 3. Safe-idle restore & disconnect_local also clear RCOMP OFF
    bench.lock().calibrator.rcomp = true;
    drv.restore_safe_idle_state().unwrap();
    assert!(!bench.lock().calibrator.rcomp);

    bench.lock().calibrator.rcomp = true;
    drv.disconnect_local().unwrap();
    assert!(!bench.lock().calibrator.rcomp);
}
