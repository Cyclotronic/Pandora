use super::*;
use pandora_transport::{EndpointConfig, SimBench, SimSession, WriteGateMode};
use std::sync::Arc;

#[test]
fn format_5790a_range_labels_cover_all_13_ranges() {
    let expected = [
        (0.0022, "2.2 mV"),
        (0.007, "7 mV"),
        (0.022, "22 mV"),
        (0.07, "70 mV"),
        (0.22, "220 mV"),
        (0.7, "700 mV"),
        (2.2, "2.2 V"),
        (7.0, "7 V"),
        (22.0, "22 V"),
        (70.0, "70 V"),
        (220.0, "220 V"),
        (700.0, "700 V"),
        (1000.0, "1000 V"),
    ];
    for (r, lbl) in expected {
        assert_eq!(format_5790a_range_label(r), lbl);
    }
}

#[test]
fn dcv_measurement_range_override_cal_spec_fallback_and_600uv_floor_error() {
    let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let gate = WriteGateMode::ExtendedStandardOutput {
        allow_hv_above_42v: true,
    };
    let mut cal = SimSession::new(
        "fluke5720a",
        EndpointConfig::Simulated {
            profile: "5720A".into(),
            pad: 9,
        },
        gate,
        bench.clone(),
        9,
    );
    let sess_5790 = SimSession::new(
        "fluke5790a",
        EndpointConfig::Simulated {
            profile: "5790A".into(),
            pad: 6,
        },
        gate,
        bench.clone(),
        6,
    );
    let mut drv = Fluke5790ADriver::new(Box::new(sess_5790));
    let id = drv.identify().unwrap();
    assert_eq!(id.model, "5790A");
    assert_eq!(id.active_range_v, 1000.0);
    assert!(!id.firmware_display().ends_with('/'));
    assert!(!id.firmware_display().ends_with('+'));

    // Verify 4-field `+` firmware normalization (`FLUKE,5790A,<sn>,1.7+1.2`)
    let mut st_plus = id.clone();
    st_plus.main_fw = "1.7".to_string();
    st_plus.inguard_fw = "1.2".to_string();
    assert_eq!(st_plus.firmware_display(), "1.7+1.2");
    st_plus.inguard_fw.clear();
    assert_eq!(st_plus.firmware_display(), "1.7");

    // WBND on DC (0 Hz) must be rejected before bus I/O
    assert!(drv
        .configure_dc_measurement(Fluke5790AInput::Wbnd, 1.0, None, false, false)
        .is_err());

    // Configure -10 V DC with explicit 70 V range override -> DFILT MEDIUM, CAL_SPEC? fallback
    let t = Duration::from_secs(2);
    cal.write("OUT -10 V, 0 HZ; OPER", t).unwrap();
    let locked_r = drv
        .configure_dc_measurement(Fluke5790AInput::Input2, -10.0, Some(70.0), true, true)
        .unwrap();
    assert!((locked_r - 70.0).abs() < 1e-9);
    assert_eq!(drv.live_state.as_ref().unwrap().filter_mode, "MEDIUM");
    assert!(drv.live_state.as_ref().unwrap().ext_guard);
    assert!(drv.live_state.as_ref().unwrap().hires);

    let rdg = drv.measure_settled(t).unwrap();
    assert!((rdg.volts - (-10.0)).abs() < 1e-2, "got {}", rdg.volts);
    assert_eq!(rdg.freq_hz, 0.0);
    assert_eq!(rdg.status, 0);
    assert!(
        rdg.uncert_ppm.is_some_and(|u| u > 0.0),
        "expected CAL_SPEC? fallback uncert on DC, got {:?}",
        rdg.uncert_ppm
    );

    // Near-zero 0 V DC (< 600 µV floor) returns structured Fluke5790AError::Underrange mentioning 600 µV
    cal.write("OUT 0 V, 0 HZ; OPER", t).unwrap();
    drv.configure_dc_measurement(Fluke5790AInput::Input2, 0.0, None, false, false)
        .unwrap();
    let err = drv.measure_settled(t).unwrap_err();
    assert!(
        matches!(err, Fluke5790AError::Underrange { .. }),
        "expected structured Underrange error, got {err:?}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("600 µV") && msg.contains("status 5"),
        "error message should mention 600 µV floor and status 5: {msg}"
    );
}

#[test]
fn non_overload_range_clamping_input_ceilings_and_extguard_hv_transition_refresh() {
    use pandora_transport::{BusDirection, BusMonitor};

    assert_eq!(FLUKE_5790A_VOLTAGE_RANGES_V.len(), 13);
    assert_eq!(covering_5790a_range(0.001), 0.0022);
    assert_eq!(covering_5790a_range(0.0022), 0.0022);
    assert_eq!(covering_5790a_range(0.005), 0.007);
    assert_eq!(covering_5790a_range(0.7), 0.7);
    assert_eq!(covering_5790a_range(10.0), 22.0);
    assert_eq!(covering_5790a_range(700.0), 700.0);
    assert_eq!(covering_5790a_range(700.1), 1000.0);
    assert_eq!(covering_5790a_range(-1000.0), 1000.0);

    let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let gate = WriteGateMode::ExtendedStandardOutput {
        allow_hv_above_42v: true,
    };
    let sess_5790 = SimSession::with_monitor(
        "fluke5790a",
        EndpointConfig::Simulated {
            profile: "5790A".into(),
            pad: 6,
        },
        gate,
        bench.clone(),
        6,
        monitor,
    );
    let mut drv = Fluke5790ADriver::new(Box::new(sess_5790));
    let _ = drv.identify().unwrap();

    // 1. Input ceiling rejection: > 1200 V on INPUT1/2 (1000 V range / 1050 V upper / 1200 V rms max non-destructive,
    //    aligned with gate.rs ExtendedStandardOutput), > 7.0 V on WBND, > 0.70 V on SHUNT
    assert!(drv
        .configure_ac_measurement(Fluke5790AInput::Input2, 1000.0, 1000.0, false, false)
        .is_ok());
    let locked_1200 = drv
        .configure_ac_measurement(Fluke5790AInput::Input2, 1200.0, 1000.0, false, false)
        .expect("1200.0 V rms must be accepted on INPUT2 to match gate.rs");
    assert!((locked_1200 - 1000.0).abs() < 1e-9);
    assert!(drv
        .configure_ac_measurement(Fluke5790AInput::Input2, 1201.0, 1000.0, false, false)
        .is_err());
    assert!(drv
        .configure_ac_measurement(Fluke5790AInput::Wbnd, 7.01, 1000.0, false, false)
        .is_err());
    assert!(drv
        .configure_ac_measurement(Fluke5790AInput::Shunt, 0.71, 1000.0, false, false)
        .is_err());

    // 2. CRITICAL ANTI-OVERLOAD ENFORCEMENT: under-sized `range_override` MUST clamp up to
    //    `covering_5790a_range(expected_volts.abs())` and NEVER send a smaller `RANGE`!
    while rx.try_recv().is_ok() {}
    let clamped_ac = drv
        .configure_measurement_with_range(
            Fluke5790AInput::Input2,
            100.0,
            1000.0,
            Some(2.2),
            true,
            false,
        )
        .expect("undersized AC range_override must clamp upward instead of overloading");
    assert!((clamped_ac - 220.0).abs() < 1e-9);

    let clamped_dc = drv
        .configure_dc_measurement(Fluke5790AInput::Input2, -10.0, Some(0.22), true, false)
        .expect("undersized DC range_override must clamp upward instead of overloading");
    assert!((clamped_dc - 22.0).abs() < 1e-9);

    let mut clamp_tx = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            clamp_tx.push(ev.payload);
        }
    }
    assert!(
        !clamp_tx.iter().any(|c| c.contains("RANGE 2.200000E+00"))
            && !clamp_tx.iter().any(|c| c.contains("RANGE 2.200000E-01")),
        "driver must never emit an overloading smaller RANGE command: {clamp_tx:?}"
    );

    // 3. Operators Manual p. 4-11 EXTGUARD range-transition refresh:
    //    transitioning from <= 220 V (currently 22 V) up into 700 V with ext_guard = true
    //    MUST send `EXTGUARD OFF; EXTGUARD ON` and keep hardware EXTGUARD active!
    while rx.try_recv().is_ok() {}
    let hv_r = drv
        .configure_ac_measurement(Fluke5790AInput::Input2, 500.0, 1000.0, true, true)
        .unwrap();
    assert!((hv_r - 700.0).abs() < 1e-9);
    assert!(
        bench.lock().fluke5790a.extguard,
        "Sim5790A extguard must remain ON after <=220V -> 700V transition refresh"
    );

    let mut hv_tx = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            hv_tx.push(ev.payload);
        }
    }
    assert!(
        hv_tx.contains(&"EXTGUARD OFF; EXTGUARD ON".to_string()),
        "expected mandatory EXTGUARD OFF; EXTGUARD ON refresh on <=220V -> 700V transition: {hv_tx:?}"
    );
}

#[test]
fn force_reset_and_park_1000v_recovers_desync_drains_16_slot_fifo_and_dfilt_2arg_options() {
    use pandora_transport::{BusDirection, BusMonitor};

    let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let gate = WriteGateMode::ExtendedStandardOutput {
        allow_hv_above_42v: true,
    };
    let sess_5790 = SimSession::with_monitor(
        "fluke5790a",
        EndpointConfig::Simulated {
            profile: "5790A".into(),
            pad: 6,
        },
        gate,
        bench.clone(),
        6,
        monitor,
    );
    let max_u32_dur = Duration::from_millis(u32::MAX as u64);
    let mut drv = Fluke5790ADriver::new(Box::new(sess_5790)).with_io_timeout(max_u32_dur);

    // 1. `identify()` MUST send `clear()` as its very first operation before `*IDN?`
    let id = drv.identify().unwrap();
    assert_eq!(id.model, "5790A");
    let mut connect_events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        connect_events.push((ev.direction, ev.payload));
    }
    assert_eq!(
        connect_events.first().map(|(d, _)| *d),
        Some(BusDirection::Clear),
        "identify() must issue clear() before *IDN?: {connect_events:?}"
    );

    // 2. Test 2-parameter `DFILT SLOW,FINE` and `HIRES OFF` via `configure_measurement_with_options`
    while rx.try_recv().is_ok() {}
    let r_opt = drv
        .configure_measurement_with_options(
            Fluke5790AInput::Input1,
            10.0,
            1000.0,
            None,
            true,
            false,
            "SLOW",
            "FINE",
        )
        .unwrap();
    assert!((r_opt - 22.0).abs() < 1e-9);
    {
        let b = bench.lock();
        assert_eq!(b.fluke5790a.input, "INPUT1");
        assert_eq!(b.fluke5790a.dfilt, "SLOW");
        assert_eq!(b.fluke5790a.dfilt_restart, "FINE");
        assert!(!b.fluke5790a.hires);
    }
    let mut opt_tx = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            opt_tx.push(ev.payload);
        }
    }
    assert!(
        opt_tx.contains(&"DFILT SLOW,FINE; HIRES OFF; EXTRIG ON".to_string()),
        "expected 2-arg DFILT SLOW,FINE; HIRES OFF; EXTRIG ON: {opt_tx:?}"
    );

    // 3. Test 16-slot FIFO `drain_errors()` popping multiple queued errors in FIFO order
    {
        let mut b = bench.lock();
        b.fluke5790a.push_error(1308, "488.2 INTERRUPTED Query");
        b.fluke5790a.push_error(1402, "Input Overrange");
        b.fluke5790a.push_error(1203, "Invalid Parameter");
    }
    let drained = drv.drain_errors().unwrap();
    assert_eq!(drained.len(), 3);
    assert_eq!(drained[0].0, 1308);
    assert_eq!(drained[1].0, 1402);
    assert_eq!(drained[2].0, 1203);
    assert!(bench.lock().fluke5790a.errors.is_empty());

    // 4. Simulate a desynced / timed-out 5790A left on a sensitive low range (`SHUNT`, `2.2 mV`)
    //    with multiple queued FIFO errors, and verify `force_reset_and_park_1000v` clears the bus,
    //    switches off SHUNT onto a 1000V-capable input, locks `RANGE 1000` with `EXTGUARD OFF`,
    //    and drains all FIFO errors!
    {
        let mut b = bench.lock();
        b.fluke5790a.input = "SHUNT".to_string();
        b.fluke5790a.range_val = 0.0022;
        b.fluke5790a.locked = true;
        b.fluke5790a.extguard = true;
        b.fluke5790a.push_error(1308, "488.2 INTERRUPTED Query");
        b.fluke5790a.push_error(1309, "488.2 UNTERMINATED");
    }
    // Trigger a real transport read timeout so `desync_suspected = true` on `SimSession`
    let _ = drv.link.read_to_eoi(Duration::from_millis(10));
    assert!(drv.link.is_desync_suspected());
    drv.mark_state_unknown("Simulated MEAS? timeout");

    let parked = drv
        .force_reset_and_park_1000v(Fluke5790AInput::Shunt)
        .expect("force_reset_and_park_1000v must recover desynced session and never select SHUNT");
    assert!(!drv.link.is_desync_suspected());
    // `live_state` previously had `INPUT1` from step 2, so `force_reset_and_park_1000v` preserves `INPUT1`
    assert_eq!(parked.active_input, "INPUT1");
    assert!((parked.active_range_v - 1000.0).abs() < 1e-6);
    assert!(parked.range_locked);
    assert!(!parked.ext_guard);
    assert_eq!(parked.state_certainty, HardwareStateCertainty::Verified);
    {
        let b = bench.lock();
        assert_eq!(b.fluke5790a.input, "INPUT1");
        assert!((b.fluke5790a.range_val - 1000.0).abs() < 1e-6);
        assert!(b.fluke5790a.locked);
        assert!(!b.fluke5790a.extguard);
        assert!(
            b.fluke5790a.errors.is_empty(),
            "force_reset_and_park_1000v must drain all queued FIFO errors"
        );
    }
}

#[test]
fn fluke5790a_self_test_and_cal_rpt_active_stored_consts_parse() {
    let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let gate = WriteGateMode::ExtendedStandardOutput {
        allow_hv_above_42v: false,
    };
    let sess = SimSession::new(
        "fluke5790a",
        EndpointConfig::Simulated {
            profile: "5790A".into(),
            pad: 10,
        },
        gate,
        bench,
        10,
    );
    let mut drv = Fluke5790ADriver::new(Box::new(sess));
    let _ = drv.identify().unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);

    let st_quick = drv.run_self_test(false, &cancel).unwrap();
    assert!(st_quick.passed);
    assert_eq!(st_quick.tst_code, 0);
    assert!(
        !st_quick.diag_ran,
        "*TST? only when include_full_diag is false"
    );

    let st = drv.run_self_test(true, &cancel).unwrap();
    assert!(st.passed);
    assert_eq!(st.tst_code, 0);
    assert!(
        st.diag_ran,
        "5790A full diagnostics runs DIAGFLT CONT + DIAG ALL when include_full_diag is true"
    );

    let rpt_active = drv
        .read_calibration_report(Fluke5790ACalReportKind::Active, &cancel)
        .unwrap();
    assert_eq!(rpt_active.kind, Fluke5790ACalReportKind::Active);
    assert_eq!(rpt_active.parsed.shifts.len(), 2);
    assert_eq!(rpt_active.parsed.over_spec_count, 0);

    let rpt_stored = drv
        .read_calibration_report(Fluke5790ACalReportKind::Stored, &cancel)
        .unwrap();
    assert_eq!(rpt_stored.kind, Fluke5790ACalReportKind::Stored);
    assert_eq!(rpt_stored.parsed.shifts.len(), 3);
    assert!((rpt_stored.parsed.max_abs_pct_of_spec.unwrap_or(0.0) - 1.0).abs() < 1e-6);

    let rpt_consts = drv
        .read_calibration_report(Fluke5790ACalReportKind::Consts, &cancel)
        .unwrap();
    assert_eq!(rpt_consts.kind, Fluke5790ACalReportKind::Consts);
    assert_eq!(rpt_consts.parsed.constants.len(), 2);
    assert_eq!(rpt_consts.parsed.constants[0].name, "DAC_G");
    assert_eq!(rpt_consts.parsed.constants[1].name, "DI_2_2MV");
    assert_eq!(rpt_consts.parsed.constants[1].range, "2.2 mV RANGE");
}

#[test]
fn parse_5790a_cal_report_handles_percent_units_and_over_spec() {
    let sample = concat!(
        "    JOHN FLUKE MFG. CO., INC.                    5790 CALIBRATION REPORT\n",
        "    Calibration Shifts -- STORED vs. OLD Constants\n",
        "    Serial Number:      0000001\n",
        "    Software Versions:  Main: 1.7       Inguard: 1.2\n",
        "                      CALIBRATION DATES AND TEMPERATURES\n",
        "    Main Periodic :  12/27/19 13:00:50 @ 21.8 degC     12/27/19  1/23/19\n",
        "------------------------------------------------------------------------\n",
        "                             MEASUREMENT SHIFTS\n",
        "                               7 V WIDEBAND RANGE\n",
        "            FREQUENCY     STORED vs OLD     90 DAY ABS SPEC  % OF SPEC\n",
        "   ***       30.0 MHz         -0.6111 %            0.6571 %     -93.0 %\n",
        "   ***       50.0 MHz         +0.8000 %            0.6571 %    +121.7 %\n",
    );
    let parsed = parse_5790a_cal_report(sample);
    assert_eq!(parsed.dates.len(), 1);
    assert_eq!(parsed.shifts.len(), 2);
    assert!((parsed.shifts[0].shift_ppm - (-6111.0)).abs() < 1e-6);
    assert!((parsed.shifts[0].pct_of_spec.unwrap() - (-93.0)).abs() < 1e-6);
    assert_eq!(parsed.over_spec_count, 1);
    assert!((parsed.max_abs_pct_of_spec.unwrap() - 121.7).abs() < 1e-6);
}

#[test]
fn identify_recognizes_5790b_wbex_wbaf_options_and_protects_aux_input() {
    use pandora_transport::{GpibSession, TransportError};
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::Duration;

    struct Scripted5790Session {
        replies: Mutex<VecDeque<String>>,
        writes: Arc<Mutex<Vec<String>>>,
        endpoint: EndpointConfig,
    }
    impl GpibSession for Scripted5790Session {
        fn target_name(&self) -> &str {
            "mock5790b"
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
            self.writes.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
            Ok(self.replies.lock().unwrap().pop_front().unwrap_or_default())
        }
        fn query(&mut self, cmd: &str, timeout: Duration) -> Result<String, TransportError> {
            self.write(cmd, timeout)?;
            self.read_to_eoi(timeout)
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(0)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
        fn go_local(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    for (opt_reply, expect_wbnd) in [("WBND", true), ("WBEX", true), ("WBAF", true), ("0", false)] {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let sess = Scripted5790Session {
            replies: Mutex::new(
                vec![
                    "FLUKE,5790B,0000001,2.0,1.0".to_string(), // *IDN?
                    opt_reply.to_string(),                     // *OPT?
                    "AUX".to_string(),                         // INPUT?
                    "2".to_string(),                           // ISR?
                    "1.000000E+03,0.0,0.0,0".to_string(),      // RANGE?
                    "OFF".to_string(),                         // EXTGUARD?
                    "MEDIUM,MEDIUM".to_string(),               // DFILT?
                    "OFF".to_string(),                         // HIRES?
                ]
                .into_iter()
                .collect(),
            ),
            writes: writes.clone(),
            endpoint: EndpointConfig::Simulated {
                profile: "5790B".into(),
                pad: 6,
            },
        };
        let mut drv = Fluke5790ADriver::new(Box::new(sess));
        let st = drv.identify().expect("5790B identify should succeed");
        assert_eq!(st.has_wbnd, expect_wbnd, "opt_reply={opt_reply}");
        assert_eq!(st.active_input, "INPUT2");
        let log = writes.lock().unwrap().clone();
        assert!(
            log.iter()
                .any(|c| c == "INPUT INPUT2; RANGE 1.000000E+03 V"),
            "AUX input must switch to INPUT2 before RANGE 1.000000E+03 V: {log:?}"
        );
    }
}

#[test]
fn sim_5790a_rejects_bare_cal_date_and_bare_cal_rpt_and_accepts_abort() {
    use pandora_transport::GpibSession;
    use std::time::Duration;

    let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let mut sess = SimSession::new(
        "fluke5790a",
        EndpointConfig::Simulated {
            profile: "5790A".into(),
            pad: 6,
        },
        WriteGateMode::ReadOnly,
        bench,
        6,
    );
    let t = Duration::from_secs(2);
    assert!(sess.query("CAL_DATE?", t).is_err());
    let _ = sess.clear();
    assert!(sess.query("CAL_DATE? MAIN,ACTIVE", t).is_ok());
    assert!(sess.query("CAL_RPT?", t).is_err());
    let _ = sess.clear();
    assert!(sess.query("CAL_RPT? ACTIVE", t).is_ok());
    assert!(sess.write("ABORT", t).is_ok());
}

#[test]
fn measure_settled_respects_io_timeout_for_uncert_and_clear_and_resync_invalidates_cache() {
    use pandora_transport::{EndpointConfig, GpibSession, TransportError, WriteGateMode};
    use std::sync::{Arc, Mutex};

    struct RecordingTimeoutSession {
        ep: EndpointConfig,
        gate: WriteGateMode,
        desync: bool,
        query_timeouts: Arc<Mutex<Vec<(String, Duration)>>>,
        clears: Arc<Mutex<usize>>,
        writes: Arc<Mutex<Vec<String>>>,
        fail_uncert_once: Arc<Mutex<bool>>,
    }

    impl GpibSession for RecordingTimeoutSession {
        fn target_name(&self) -> &str {
            "fluke5790a"
        }
        fn endpoint(&self) -> &EndpointConfig {
            &self.ep
        }
        fn gate_mode(&self) -> WriteGateMode {
            self.gate
        }
        fn set_gate_mode(&mut self, mode: WriteGateMode) {
            self.gate = mode;
        }
        fn is_desync_suspected(&self) -> bool {
            self.desync
        }
        fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
            if self.desync {
                return Err(TransportError::Io(
                    "session desynchronized after prior timeout; call clear() before reading"
                        .into(),
                ));
            }
            self.writes.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
            Ok(String::new())
        }
        fn query(&mut self, cmd: &str, timeout: Duration) -> Result<String, TransportError> {
            if self.desync {
                return Err(TransportError::Io(
                    "session desynchronized after prior timeout; call clear() before reading"
                        .into(),
                ));
            }
            self.query_timeouts
                .lock()
                .unwrap()
                .push((cmd.to_string(), timeout));
            match cmd {
                "MEAS?" => Ok("0.1990476,31600.0,0".to_string()),
                "UNCERT?" => {
                    let mut flag = self.fail_uncert_once.lock().unwrap();
                    if *flag {
                        *flag = false;
                        self.desync = true;
                        return Err(TransportError::Timeout(timeout));
                    }
                    Ok("44.5,PPM,90".to_string())
                }
                "ERR?" => Ok("0,\"No Error\"".to_string()),
                _ => Ok(String::new()),
            }
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(0)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            self.desync = false;
            *self.clears.lock().unwrap() += 1;
            Ok(())
        }
        fn go_local(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    let query_timeouts = Arc::new(Mutex::new(Vec::new()));
    let clears = Arc::new(Mutex::new(0usize));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let fail_uncert_once = Arc::new(Mutex::new(true));

    let sess = RecordingTimeoutSession {
        ep: EndpointConfig::Simulated {
            profile: "5790A".into(),
            pad: 10,
        },
        gate: WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_42v: true,
        },
        desync: false,
        query_timeouts: query_timeouts.clone(),
        clears: clears.clone(),
        writes: writes.clone(),
        fail_uncert_once: fail_uncert_once.clone(),
    };
    let mut drv = Fluke5790ADriver::new(Box::new(sess)).with_io_timeout(Duration::from_secs(257));
    drv.configure_measurement_with_options(
        Fluke5790AInput::Input2,
        0.199,
        31623.0,
        None,
        false,
        true,
        "AUTO",
        "MEDIUM",
    )
    .unwrap();

    // First measure_settled: UNCERT? must receive the 257 s io_timeout (not hardcoded 3 s),
    // and when UNCERT? times out, measure_settled recovers the link via clear_and_resync()
    // so the session is never left desynchronized.
    let rdg1 = drv.measure_settled(Duration::from_secs(12)).unwrap();
    assert!((rdg1.volts - 0.1990476).abs() < 1e-9);
    assert!(rdg1.uncert_ppm.is_none());
    assert_eq!(*clears.lock().unwrap(), 1);
    {
        let log = query_timeouts.lock().unwrap();
        let uncert_t = log
            .iter()
            .find(|(c, _)| c == "UNCERT?")
            .map(|(_, t)| *t)
            .expect("expected UNCERT? query");
        assert_eq!(
            uncert_t,
            Duration::from_secs(257),
            "UNCERT? must honor configured io_timeout instead of hardcoded 3 s"
        );
    }

    // Because clear_and_resync() invalidated state certainty, calling configure_measurement_with_options
    // again with the same parameters must re-write INPUT/RANGE/DFILT instead of skipping.
    writes.lock().unwrap().clear();
    drv.configure_measurement_with_options(
        Fluke5790AInput::Input2,
        0.199,
        31623.0,
        None,
        false,
        true,
        "AUTO",
        "MEDIUM",
    )
    .unwrap();
    let rewrites = writes.lock().unwrap().clone();
    assert!(
        rewrites
            .iter()
            .any(|w| w.starts_with("INPUT INPUT2; RANGE")),
        "expected configure to re-apply RANGE after clear_and_resync(): {rewrites:?}"
    );
}
