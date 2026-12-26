use super::*;
use crate::CalFunction;
use pandora_transport::{EndpointConfig, WriteGateMode};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

struct Mock3458Session {
    ep: EndpointConfig,
    cmds: Arc<Mutex<Vec<String>>>,
    replies: Arc<Mutex<VecDeque<String>>>,
}

impl Mock3458Session {
    fn new(replies: Vec<String>) -> (Self, Arc<Mutex<Vec<String>>>) {
        let cmds = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                ep: EndpointConfig::Simulated {
                    profile: "3458A".to_string(),
                    pad: 22,
                },
                cmds: cmds.clone(),
                replies: Arc::new(Mutex::new(replies.into())),
            },
            cmds,
        )
    }
}

impl GpibSession for Mock3458Session {
    fn target_name(&self) -> &str {
        "mock3458a"
    }
    fn endpoint(&self) -> &EndpointConfig {
        &self.ep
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
    fn write(&mut self, cmd: &str, _t: Duration) -> Result<(), TransportError> {
        self.cmds.lock().unwrap().push(cmd.to_string());
        Ok(())
    }
    fn read_to_eoi(&mut self, _t: Duration) -> Result<String, TransportError> {
        Ok(self.replies.lock().unwrap().pop_front().unwrap_or_default())
    }
    fn read_stb(&mut self) -> Result<u8, TransportError> {
        Ok(0)
    }
    fn clear(&mut self) -> Result<(), TransportError> {
        Ok(())
    }
}

#[test]
fn identify_uses_hpl_id_never_scpi_idn() {
    let (mock, cmds) = Mock3458Session::new(vec!["HP3458A".into(), "9,2".into()]);
    let mut dmm = Hp3458ADriver::new(Box::new(mock));
    let (id, rev) = dmm.identify().unwrap();
    assert_eq!(id, "HP3458A");
    assert_eq!(rev, "9,2");
    let sent = cmds.lock().unwrap().clone();
    assert!(!sent.iter().any(|c| c.contains("*IDN?")));
}

#[test]
fn burst_streaming_retries_transient_overload_and_streams_each_sample() {
    let (mock, _cmds) = Mock3458Session::new(vec![
        "+1.00000000E+38".into(), // transient overload -> retry
        "+1.00000100E+01".into(),
        "+1.00000200E+01".into(),
        "+1.00000300E+01".into(),
    ]);
    let mut dmm = Hp3458ADriver::new(Box::new(mock));
    let mut streamed = Vec::new();
    let rdgs = dmm
        .read_burst_streaming(3, 10.0, |idx, val, st| {
            streamed.push((idx, val, st.rolling_mean.unwrap()));
        })
        .unwrap();
    assert_eq!(rdgs.len(), 3);
    assert_eq!(streamed.len(), 3);
    assert!((dmm.live_state().rolling_mean.unwrap() - 10.00002).abs() < 1e-9);
}

#[test]
fn current_above_1_05a_is_rejected_and_signed_mread_extracts_high_byte() {
    let mread_replies: Vec<String> = (0..2048)
        .map(|i| {
            if i % 2 == 0 {
                // Signed 16-bit 0xA57F (-23169): high byte (D8..D15) = 0xA5, low byte = 0x7F
                ((0xA57Fu16 as i16) as i32).to_string()
            } else {
                // Signed 16-bit 0x42FF (17151): high byte (D8..D15) = 0x42, low byte = 0xFF
                ((0x42FFu16 as i16) as i32).to_string()
            }
        })
        .collect();
    let (mock, _cmds) = Mock3458Session::new(mread_replies);
    let mut dmm = Hp3458ADriver::new(Box::new(mock));
    assert!(matches!(
        dmm.configure_measurement(CalFunction::DcCurrent, 2.0),
        Err(MeterError::CurrentExceedsDirectLimit(_))
    ));
    let dump = dmm.dump_cal_nvram_u132(|_, _| {}).unwrap();
    assert_eq!(dump.len(), 2048);
    assert_eq!(dump[0], 0xA5);
    assert_eq!(dump[1], 0x42);

    // Verify ACAL OHMS timeout comfortably covers ~560-660 s hardware execution
    assert_eq!(AcalKind::DcVolts.timeout_secs(), 360);
    assert_eq!(AcalKind::Ac.timeout_secs(), 360);
    assert_eq!(AcalKind::Ohms.timeout_secs(), 900);
    assert!(AcalKind::Ohms.timeout_secs() > 559);
    assert_eq!(AcalKind::All.timeout_secs(), 1500);
}

#[test]
fn identify_prepares_bus_skips_inflight_readings_and_rejects_wrong_instrument() {
    let (mock, cmds) = Mock3458Session::new(vec![
        "+1.00000120E+01".into(), // in-flight reading completed ahead of ID?
        "-0.00000015E+00".into(), // second queued reading
        "HP3458A".into(),
        "REV 9,2".into(),
        "TEMP 38.45".into(),
    ]);
    let mut dmm = Hp3458ADriver::new(Box::new(mock));
    let (id, rev) = dmm.identify().unwrap();
    assert_eq!(id, "HP3458A");
    assert_eq!(rev, "9,2");
    let temp = dmm.query_temp_c().unwrap();
    assert!((temp - 38.45).abs() < 1e-6);

    let sent = cmds.lock().unwrap().clone();
    let end_idx = sent.iter().position(|c| c == "END ALWAYS").unwrap();
    let hold_idx = sent.iter().position(|c| c == "TARM HOLD").unwrap();
    let id_idx = sent.iter().position(|c| c == "ID?").unwrap();
    assert!(end_idx < id_idx && hold_idx < id_idx);

    // Wrong instrument at the meter's GPIB address fails immediately without hanging
    let (wrong_mock, _) = Mock3458Session::new(vec!["FLUKE,5720A,0000100,1.4".into()]);
    let mut wrong_dmm = Hp3458ADriver::new(Box::new(wrong_mock));
    assert!(matches!(
        wrong_dmm.identify(),
        Err(MeterError::UnexpectedIdentity(_))
    ));
}

#[test]
fn initialize_for_metrology_sets_end_always_and_tarm_hold_after_preset_norm() {
    let (mock, cmds) = Mock3458Session::new(vec![]);
    let mut dmm = Hp3458ADriver::new(Box::new(mock));
    dmm.initialize_for_metrology(10.0).unwrap();

    let sent = cmds.lock().unwrap().clone();
    let preset_idx = sent.iter().position(|c| c == "PRESET NORM").unwrap();
    let end_idx = sent.iter().position(|c| c == "END ALWAYS").unwrap();
    let hold_idx = sent.iter().position(|c| c == "TARM HOLD").unwrap();
    let trig_idx = sent.iter().position(|c| c == "TRIG AUTO").unwrap();
    assert!(preset_idx < end_idx, "END ALWAYS must follow PRESET NORM");
    assert!(preset_idx < hold_idx, "TARM HOLD must follow PRESET NORM");
    assert!(
        hold_idx < trig_idx,
        "TARM HOLD must precede TRIG AUTO to prevent unwanted autonomous readings"
    );
}

#[test]
fn configure_measurement_enforces_3458a_envelopes_and_verifies_func_readback() {
    // 1. Over-spec DCV, ACV, and V*Hz are rejected before touching the bus
    let (mock, cmds) = Mock3458Session::new(vec![]);
    let mut dmm = Hp3458ADriver::new(Box::new(mock));
    assert!(matches!(
        dmm.configure_measurement_with_freq(CalFunction::DcVolts, 1050.0, None),
        Err(MeterError::InputLimitExceeded(_))
    ));
    assert!(matches!(
        dmm.configure_measurement_with_freq(CalFunction::AcVolts, 750.0, Some(1000.0)),
        Err(MeterError::InputLimitExceeded(_))
    ));
    assert!(matches!(
        dmm.configure_measurement_with_freq(CalFunction::AcVolts, 600.0, Some(200_000.0)),
        Err(MeterError::InputLimitExceeded(_))
    ));
    assert!(cmds.lock().unwrap().is_empty());

    // 2. FUNC? mode mismatch (e.g. stuck in OHMF = 5 when DCV = 1 requested) is caught
    let (mock_bad_mode, _) = Mock3458Session::new(vec!["0,\"NO ERROR\"".into(), "5,1000".into()]);
    let mut dmm_bad_mode = Hp3458ADriver::new(Box::new(mock_bad_mode));
    assert!(matches!(
        dmm_bad_mode.configure_measurement_with_freq(CalFunction::DcVolts, 100.0, None),
        Err(MeterError::ConfigurationMismatch { .. })
    ));

    // 3. FUNC? range under-capacity (stuck on 0.1 V range when 100 V requested) is caught
    let (mock_low_rng, _) = Mock3458Session::new(vec!["0,\"NO ERROR\"".into(), "1,0.1".into()]);
    let mut dmm_low_rng = Hp3458ADriver::new(Box::new(mock_low_rng));
    assert!(matches!(
        dmm_low_rng.configure_measurement_with_freq(CalFunction::DcVolts, 100.0, None),
        Err(MeterError::ConfigurationMismatch { .. })
    ));

    // 4. Valid 1000 V DCV and 600 V @ 1 kHz ACV succeed when FUNC? confirms mode & range
    let (mock_ok, _) = Mock3458Session::new(vec![
        "0,\"NO ERROR\"".into(),
        "1,1000".into(),
        "0,\"NO ERROR\"".into(),
        "ACV,1000".into(),
    ]);
    let mut dmm_ok = Hp3458ADriver::new(Box::new(mock_ok));
    dmm_ok
        .configure_measurement_with_freq(CalFunction::DcVolts, 1000.0, None)
        .unwrap();
    dmm_ok
        .configure_measurement_with_freq(CalFunction::AcVolts, 600.0, Some(1000.0))
        .unwrap();
}

#[test]
fn ocomp_policy_applies_on_and_off_cleanly_and_restores_delay_outside() {
    let (mock, cmds) = Mock3458Session::new(vec![
        "0,\"NO ERROR\"".into(),
        "OHMF,100000".into(), // 19 kOhm -> 100 kOhm range (OCOMP ON)
        "0,\"NO ERROR\"".into(),
        "OHMF,10000000".into(), // 10 MOhm 4W -> OHMF 10000000, OCOMP OFF, DELAY -1
        "0,\"NO ERROR\"".into(),
        "OHM,10000000".into(), // 10 MOhm 2W -> OHM 10000000, OCOMP OFF
        "0,\"NO ERROR\"".into(),
        "OHMF,100000".into(), // 100 kOhm -> OCOMP ON, DELAY 0.2
        "0,\"NO ERROR\"".into(),
        "1,10".into(), // 10 V DC directly from 100 kOhm -> restores DELAY -1
    ]);
    let mut dmm = Hp3458ADriver::new(Box::new(mock));
    dmm.set_ocomp_policy(MeterOcompMode::On, 0.2);

    dmm.configure_measurement_with_freq(CalFunction::Resistance4W, 19_000.0, None)
        .unwrap();
    let sent_19k = cmds.lock().unwrap().clone();
    assert!(
        sent_19k.iter().any(|c| c == "OCOMP ON"),
        "19 kOhm with OCOMP ON must assert OCOMP ON: {sent_19k:?}"
    );
    assert!(
        sent_19k.iter().any(|c| c.starts_with("DELAY 0.2")),
        "19 kOhm with OCOMP ON must issue DELAY 0.2: {sent_19k:?}"
    );

    cmds.lock().unwrap().clear();
    dmm.configure_measurement_with_freq(CalFunction::Resistance4W, 10_000_000.0, None)
        .unwrap();
    let sent_10m = cmds.lock().unwrap().clone();
    assert!(
        sent_10m.iter().any(|c| c == "OHMF 10000000"),
        "10 MOhm 4-wire request must send OHMF 10000000 (not 2W OHM): {sent_10m:?}"
    );
    assert!(sent_10m.iter().any(|c| c == "OCOMP OFF"));
    assert!(
        sent_10m.iter().any(|c| c == "DELAY -1"),
        "10 MOhm (>100 kOhm) must restore DELAY -1: {sent_10m:?}"
    );

    cmds.lock().unwrap().clear();
    dmm.configure_measurement_with_freq(CalFunction::Resistance2W, 10_000_000.0, None)
        .unwrap();
    let sent_10m_2w = cmds.lock().unwrap().clone();
    assert!(
        sent_10m_2w.iter().any(|c| c == "OHM 10000000"),
        "10 MOhm 2-wire request must send OHM 10000000: {sent_10m_2w:?}"
    );

    cmds.lock().unwrap().clear();
    dmm.configure_measurement_with_freq(CalFunction::Resistance4W, 100_000.0, None)
        .unwrap();
    let sent_100k = cmds.lock().unwrap().clone();
    assert!(sent_100k.iter().any(|c| c == "OCOMP ON"));
    assert!(sent_100k.iter().any(|c| c.starts_with("DELAY 0.2")));

    cmds.lock().unwrap().clear();
    dmm.configure_measurement_with_freq(CalFunction::DcVolts, 10.0, None)
        .unwrap();
    let sent_dcv = cmds.lock().unwrap().clone();
    assert!(
        sent_dcv.iter().any(|c| c == "DELAY -1"),
        "Leaving OCOMP Ohms to DCV must restore DELAY -1: {sent_dcv:?}"
    );
}

#[test]
fn dump_all_253_cal_constants_and_save_snapshot_plus_history_dsv() {
    let mut replies: Vec<String> = (1..=253)
        .map(|idx| match idx {
            1 => "39999.7232".to_string(),
            2 => "7.18736439".to_string(),
            72 => "0.997711420".to_string(),
            176 => "35.24".to_string(),
            _ => format!("{idx}.0"),
        })
        .collect();
    // Final drain_errors() check after loop
    replies.push("0,\"NO ERROR\"".to_string());

    let (mock, cmds) = Mock3458Session::new(replies);
    let mut dmm = Hp3458ADriver::new(Box::new(mock));
    let dumped = dmm.dump_all_cal_constants_1_to_253().unwrap();
    assert_eq!(dumped.len(), 253);
    assert_eq!(dumped.get(&1).map(String::as_str), Some("39999.7232"));
    assert_eq!(dumped.get(&2).map(String::as_str), Some("7.18736439"));
    assert_eq!(dumped.get(&72).map(String::as_str), Some("0.997711420"));
    assert_eq!(dumped.get(&253).map(String::as_str), Some("253.0"));

    let sent = cmds.lock().unwrap().clone();
    assert!(sent.iter().any(|c| c == "END ALWAYS"));
    assert!(sent.iter().any(|c| c == "TARM HOLD"));
    assert!(sent.iter().any(|c| c == "CAL? 1,1"));
    assert!(sent.iter().any(|c| c == "CAL? 72,1"));
    assert!(sent.iter().any(|c| c == "CAL? 253,1"));

    let dir = std::env::temp_dir().join(format!(
        "cal5700_253_dsv_test_{}",
        Utc::now().timestamp_nanos_opt().unwrap_or(2)
    ));
    let snap_path = save_all_cal_constants_dsv(
        &dir,
        "3458A #1 (Primary)",
        "HP3458A",
        "9,2",
        Some(35.25),
        &dumped,
    )
    .unwrap();
    assert!(snap_path.exists());
    let snap_txt = std::fs::read_to_string(&snap_path).unwrap();
    assert_eq!(snap_txt.lines().next(), Some("# pandora_schema_version=2"));
    assert!(snap_txt.contains("72|CAL? 72,1|0.997711420"));
    assert!(snap_txt.contains("253|CAL? 253,1|253.0"));

    let hist_path = dir.join("3458a_1_primary_cal_constants_history.dsv");
    assert!(hist_path.exists());
    let hist_txt = std::fs::read_to_string(&hist_path).unwrap();
    let lines: Vec<&str> = hist_txt.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0], "# pandora_schema_version=2");
    assert!(lines[1].starts_with("timestamp_utc|temp_c|cal_1|cal_2|"));
    assert!(lines[1].ends_with("|cal_253"));
    assert_eq!(lines[1].split('|').count(), 255);
    assert_eq!(lines[2].split('|').count(), 255);

    // Second cycle must overwrite the single `_latest.dsv` and append to `_history.dsv`
    // without creating unbounded per-cycle snapshot files.
    let snap_path_2 = save_all_cal_constants_dsv(
        &dir,
        "3458A #1 (Primary)",
        "HP3458A",
        "9,2",
        Some(35.30),
        &dumped,
    )
    .unwrap();
    assert_eq!(snap_path, snap_path_2);
    let dsv_files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("dsv"))
        .collect();
    assert_eq!(
        dsv_files.len(),
        2,
        "only _latest.dsv and _history.dsv should exist per meter"
    );
    let hist_lines_after: Vec<String> = std::fs::read_to_string(&hist_path)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(hist_lines_after.len(), 4);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn configure_measurement_with_range_supports_all_dci_100na_to_1a_ranges() {
    use pandora_transport::{SimBench, SimSession};

    assert_eq!(HP3458A_DCI_RANGES_A.len(), 8);
    assert_eq!(HP3458A_ACI_RANGES_A.len(), 5);
    assert_eq!(HP3458A_DCV_RANGES_V.len(), 5);
    assert_eq!(HP3458A_ACV_RANGES_V.len(), 6);
    assert_eq!(HP3458A_OHM_RANGES.len(), 9);

    let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let sess = SimSession::new(
        "hp3458a",
        EndpointConfig::Simulated {
            profile: "3458A".to_string(),
            pad: 22,
        },
        WriteGateMode::VerificationOutput {
            allow_hv_above_100v: true,
        },
        bench,
        22,
    );
    let mut dmm = Hp3458ADriver::new(Box::new(sess));

    for &(fs_a, label) in HP3458A_DCI_RANGES_A {
        assert_eq!(
            format_3458a_range_label(CalFunction::DcCurrent, fs_a),
            label
        );
        let verified = dmm
            .configure_measurement_with_range(
                CalFunction::DcCurrent,
                fs_a * 0.5,
                Some(fs_a),
                Some(0.0),
            )
            .unwrap();
        assert!(
            (verified - fs_a).abs() <= fs_a * 1e-6,
            "expected DCI range {fs_a} ({label}), got {verified}"
        );
    }

    // Over-range nominal vs locked 100 nA range is caught before bus I/O
    assert!(matches!(
        dmm.configure_measurement_with_range(CalFunction::DcCurrent, 1e-3, Some(1e-7), Some(0.0)),
        Err(MeterError::InputLimitExceeded(_))
    ));
}

#[test]
fn ocomp_ceiling_enforced_at_100kohm_on_both_2w_and_4w_ohms_against_sim3458a() {
    use pandora_transport::{BusDirection, BusMonitor, SimBench, SimSession};

    let bench = Arc::new(parking_lot::Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let gate = WriteGateMode::VerificationOutput {
        allow_hv_above_100v: false,
    };
    let t = Duration::from_secs(2);

    // 1. Verify Sim3458A rejects raw `OCOMP ON` on `1 MOhm` (`> 105 kOhm`) with HPL error 106
    let mut raw_dmm = SimSession::new(
        "hp3458a",
        EndpointConfig::Simulated {
            profile: "3458A".to_string(),
            pad: 22,
        },
        gate,
        bench.clone(),
        22,
    );
    raw_dmm.write("OHMF 1000000; OCOMP ON", t).unwrap();
    let err = raw_dmm.query("ERRSTR?", t).unwrap();
    assert!(
        err.starts_with("106,"),
        "expected Sim3458A HPL parameter error 106 on 1 MOhm OCOMP ON, got {err}"
    );
    assert_eq!(raw_dmm.query("OCOMP?", t).unwrap(), "0");

    // 2. Verify Hp3458ADriver enables OCOMP ON on <= 100 kOhm for BOTH 2W (OHM) and 4W (OHMF),
    //    and forces OCOMP OFF + DELAY -1 on 190 kOhm (1 MOhm range), 1 MOhm, and 10 MOhm!
    let sess = SimSession::with_monitor(
        "hp3458a",
        EndpointConfig::Simulated {
            profile: "3458A".to_string(),
            pad: 22,
        },
        gate,
        bench.clone(),
        22,
        monitor,
    );
    let mut dmm = Hp3458ADriver::new(Box::new(sess));
    dmm.set_ocomp_policy(MeterOcompMode::On, 0.2);

    for func in [CalFunction::Resistance2W, CalFunction::Resistance4W] {
        for &low_r in &[10.0, 10_000.0, 100_000.0] {
            while rx.try_recv().is_ok() {}
            dmm.configure_measurement_with_freq(func, low_r, None)
                .unwrap_or_else(|e| panic!("{func:?} at {low_r} Ohm failed: {e}"));
            assert!(
                dmm.live_state().ocomp_on,
                "{func:?} at {low_r} Ohm (<= 100 kOhm) must enable OCOMP ON"
            );
            assert!(bench.lock().meter.ocomp);
        }

        for &high_r in &[190_000.0, 1_000_000.0, 10_000_000.0] {
            while rx.try_recv().is_ok() {}
            dmm.configure_measurement_with_freq(func, high_r, None)
                .unwrap_or_else(|e| panic!("{func:?} at {high_r} Ohm failed: {e}"));
            assert!(
                !dmm.live_state().ocomp_on,
                "{func:?} at {high_r} Ohm (> 100 kOhm range) must force OCOMP OFF"
            );
            assert!(!bench.lock().meter.ocomp);
            let mut tx = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                if ev.direction == BusDirection::Tx {
                    tx.push(ev.payload);
                }
            }
            assert!(
                tx.iter().any(|c| c == "OCOMP OFF") && !tx.iter().any(|c| c == "OCOMP ON"),
                "expected OCOMP OFF (never OCOMP ON) at {high_r} Ohm: {tx:?}"
            );
            if (high_r - 190_000.0).abs() < 1.0 {
                assert!(
                    tx.iter().any(|c| c == "DELAY -1"),
                    "transitioning from 100 kOhm OCOMP ON to 190 kOhm (1 MOhm range) must restore DELAY -1: {tx:?}"
                );
            }
        }
    }
}

#[test]
fn test_display_blank_query_and_restore_on_disconnect_local() {
    use pandora_transport::{BusDirection, BusMonitor, EndpointConfig, SimBench, SimSession};
    use parking_lot::Mutex;
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let sess = SimSession::with_monitor(
        "hp3458a",
        EndpointConfig::Simulated {
            profile: "3458A".to_string(),
            pad: 22,
        },
        WriteGateMode::ReadOnly,
        bench.clone(),
        22,
        Some(monitor),
    );
    let mut dmm = Hp3458ADriver::new(Box::new(sess));

    // Power-on default is ON (`DISP?` -> 1)
    assert_eq!(
        dmm.query_display_state().unwrap(),
        crate::Hp3458ADisplayState::On
    );
    assert_eq!(
        dmm.live_state().display_state,
        Some(crate::Hp3458ADisplayState::On)
    );

    // Blank VFD (`DISP OFF,' '`)
    assert_eq!(
        dmm.set_display_blank(true).unwrap(),
        crate::Hp3458ADisplayState::Off
    );
    assert_eq!(bench.lock().meter.display_mode, 0);
    assert_eq!(
        dmm.query_display_state().unwrap(),
        crate::Hp3458ADisplayState::Off
    );

    // disconnect_local() must restore `DISP ON` before `TARM AUTO` + `GTL`
    dmm.disconnect_local().unwrap();
    assert_eq!(bench.lock().meter.display_mode, 1);
    assert_eq!(
        dmm.live_state().display_state,
        Some(crate::Hp3458ADisplayState::On)
    );

    let mut tx = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            tx.push(ev.payload);
        }
    }
    assert!(tx.iter().any(|c| c == "DISP OFF,' '"));
    assert!(tx.iter().any(|c| c == "DISP ON"));
}

#[test]
fn fresh_session_display_blank_prepares_before_disp_and_releases_tarm_auto() {
    use pandora_transport::{BusDirection, BusMonitor, EndpointConfig, SimBench, SimSession};
    use parking_lot::Mutex;
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let sess = SimSession::with_monitor(
        "hp3458a",
        EndpointConfig::Simulated {
            profile: "3458A".to_string(),
            pad: 22,
        },
        WriteGateMode::ReadOnly,
        bench.clone(),
        22,
        Some(monitor),
    );
    // Fresh driver (`bus_prepared == false`): must prepare bus BEFORE writing `DISP OFF,' '`
    // so the subsequent `DISP?` does not issue Device Clear on top of `DISP OFF,' '`.
    let mut dmm = Hp3458ADriver::new(Box::new(sess));
    assert_eq!(
        dmm.set_display_blank(true).unwrap(),
        crate::Hp3458ADisplayState::Off
    );
    assert_eq!(
        dmm.query_display_state().unwrap(),
        crate::Hp3458ADisplayState::Off
    );
    dmm.release_to_free_run_keeping_display();
    assert_eq!(bench.lock().meter.display_mode, 0);

    let mut tx = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            tx.push(ev.payload);
        }
    }
    let tarm_hold_pos = tx.iter().position(|c| c == "TARM HOLD").unwrap();
    let disp_off_pos = tx.iter().position(|c| c == "DISP OFF,' '").unwrap();
    let disp_q_pos = tx.iter().position(|c| c == "DISP?").unwrap();
    let tarm_auto_pos = tx.iter().position(|c| c == "TARM AUTO").unwrap();
    assert!(
        tarm_hold_pos < disp_off_pos,
        "prepare_for_queries (TARM HOLD) must precede DISP OFF,' '; tx={tx:?}"
    );
    assert!(
        disp_off_pos < disp_q_pos && disp_q_pos < tarm_auto_pos,
        "expected DISP OFF,' ' -> DISP? -> TARM AUTO; tx={tx:?}"
    );
    // No second TARM HOLD / prepare_for_queries between DISP OFF and DISP?
    assert_eq!(
        tx.iter().filter(|c| c.as_str() == "TARM HOLD").count(),
        1,
        "bus must not be re-cleared between DISP OFF and DISP?; tx={tx:?}"
    );
    assert!(
        !tx.iter().any(|c| c == "DISP ON"),
        "release_to_free_run_keeping_display must not re-enable DISP ON; tx={tx:?}"
    );
}

#[test]
fn service_footprint_selftest_and_calram_write_verify_roundtrip() {
    use pandora_transport::{BusMonitor, EndpointConfig, SimBench, SimSession};
    use parking_lot::Mutex;
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let sess_ro = SimSession::with_monitor(
        "HP3458A",
        EndpointConfig::Simulated {
            profile: "hp3458a".into(),
            pad: 22,
        },
        WriteGateMode::VerificationOutput {
            allow_hv_above_100v: false,
        },
        bench.clone(),
        22,
        Some(monitor.clone()),
    );
    let mut dmm = Hp3458ADriver::new(Box::new(sess_ro));
    let fp = dmm.read_service_footprint().unwrap();
    assert_eq!(fp.id_str, "HP3458A");
    assert_eq!(fp.auxerr_raw, 0);
    assert!(fp.errors.is_empty());
    assert!(!fp.calstr.is_empty());

    let (aux, dec, errs) = dmm.run_self_test_cancellable(|| false, |_, _| {}).unwrap();
    assert_eq!(aux, 0);
    assert!(dec.is_empty());
    assert!(errs.is_empty());

    // Decode AUXERR? bits
    let decoded = decode_auxerr_bits((1 << 4) | (1 << 14));
    assert_eq!(decoded.len(), 2);
    assert!(decoded[0].contains("A/D convergence"));
    assert!(decoded[1].contains("Calibration RAM"));

    // Build a valid 2048-byte CalRAM image with valid 40k & 7V references and CALSTR
    let mut img = vec![0x5Au8; 2048];
    img[0..8].copy_from_slice(&40_000.123_4_f64.to_be_bytes());
    img[8..16].copy_from_slice(&7.148_250_f64.to_be_bytes());
    let stamp = b"20261215~36.2~TESTUNIT\0";
    img[0x5CA..0x5CA + stamp.len()].copy_from_slice(stamp);
    let summary = validate_calram_image(&img).unwrap();
    assert!((summary.ref_40k_ohm - 40_000.123_4).abs() < 1e-6);
    assert!((summary.ref_7v - 7.148_250).abs() < 1e-6);
    assert_eq!(summary.calstr, "20261215~36.2~TESTUNIT");

    // Invalid images rejected
    assert!(validate_calram_image(&[0u8; 1024]).is_err());
    assert!(validate_calram_image(&[0u8; 2048]).is_err());
    assert!(validate_calram_image(&[0xFFu8; 2048]).is_err());

    // Full CalRAM Test Write + 4-phase Write + Verify roundtrip under Meter3458ACalRamWriteUnlocked
    let sess_wr = SimSession::with_monitor(
        "HP3458A",
        EndpointConfig::Simulated {
            profile: "hp3458a".into(),
            pad: 22,
        },
        WriteGateMode::Meter3458ACalRamWriteUnlocked,
        bench,
        22,
        Some(monitor),
    );
    let mut dmm_wr = Hp3458ADriver::new(Box::new(sess_wr));
    let (fw_major, _orig_w) = dmm_wr.test_write_calram_u132().unwrap();
    assert_eq!(fw_major, 9);
    dmm_wr
        .write_calram_u132_cancellable(&img, || false, |_, _| {})
        .unwrap();
    let diffs = dmm_wr
        .verify_calram_u132_cancellable(&img, || false, |_, _| {})
        .unwrap();
    assert!(diffs.is_empty(), "expected 0 byte diffs, got {diffs:?}");
}

/// Wraps a simulated 3458A session: records every command, optionally corrupts the `MREAD` reply
/// for one address, and notes whether a backup file already existed when the first write
/// command (`MWRITE`/`JSR`) was sent.
struct CalRamProbeSession {
    inner: pandora_transport::SimSession,
    cmds: Arc<Mutex<Vec<String>>>,
    corrupt_mread_addr: Option<u32>,
    backup_dir: std::path::PathBuf,
    backup_present_at_first_write: Arc<Mutex<Option<bool>>>,
    last_cmd: String,
}

impl GpibSession for CalRamProbeSession {
    fn target_name(&self) -> &str {
        self.inner.target_name()
    }
    fn endpoint(&self) -> &EndpointConfig {
        self.inner.endpoint()
    }
    fn gate_mode(&self) -> WriteGateMode {
        self.inner.gate_mode()
    }
    fn set_gate_mode(&mut self, mode: WriteGateMode) {
        self.inner.set_gate_mode(mode);
    }
    fn is_desync_suspected(&self) -> bool {
        self.inner.is_desync_suspected()
    }
    fn write(
        &mut self,
        cmd: &str,
        timeout: Duration,
    ) -> Result<(), pandora_transport::TransportError> {
        self.cmds.lock().unwrap().push(cmd.to_string());
        if cmd.starts_with("MWRITE") || cmd.starts_with("JSR") {
            let mut slot = self.backup_present_at_first_write.lock().unwrap();
            if slot.is_none() {
                let present = std::fs::read_dir(&self.backup_dir)
                    .map(|d| {
                        d.flatten()
                            .any(|e| e.file_name().to_string_lossy().ends_with(".bin"))
                    })
                    .unwrap_or(false);
                *slot = Some(present);
            }
        }
        self.last_cmd = cmd.to_string();
        self.inner.write(cmd, timeout)
    }
    fn read_to_eoi(
        &mut self,
        timeout: Duration,
    ) -> Result<String, pandora_transport::TransportError> {
        let reply = self.inner.read_to_eoi(timeout)?;
        if let (Some(addr), Some(a)) = (
            self.corrupt_mread_addr,
            self.last_cmd
                .strip_prefix("MREAD ")
                .and_then(|s| s.trim().parse::<u32>().ok()),
        ) {
            if a == addr {
                return Ok("0".to_string());
            }
        }
        Ok(reply)
    }
    fn read_stb(&mut self) -> Result<u8, pandora_transport::TransportError> {
        self.inner.read_stb()
    }
    fn clear(&mut self) -> Result<(), pandora_transport::TransportError> {
        self.inner.clear()
    }
}

type CalRamProbe = (
    Hp3458ADriver,
    Arc<Mutex<Vec<String>>>,
    Arc<Mutex<Option<bool>>>,
);

fn calram_probe_driver(
    corrupt_mread_addr: Option<u32>,
    backup_dir: &std::path::Path,
) -> CalRamProbe {
    use pandora_transport::SimSession;
    let bench = Arc::new(parking_lot::Mutex::new(pandora_transport::SimBench::new()));
    let inner = SimSession::with_monitor(
        "HP3458A",
        EndpointConfig::Simulated {
            profile: "hp3458a".into(),
            pad: 22,
        },
        WriteGateMode::Meter3458ACalRamWriteUnlocked,
        bench,
        22,
        None,
    );
    let cmds = Arc::new(Mutex::new(Vec::new()));
    let present = Arc::new(Mutex::new(None));
    let probe = CalRamProbeSession {
        inner,
        cmds: cmds.clone(),
        corrupt_mread_addr,
        backup_dir: backup_dir.to_path_buf(),
        backup_present_at_first_write: present.clone(),
        last_cmd: String::new(),
    };
    (Hp3458ADriver::new(Box::new(probe)), cmds, present)
}

fn calram_test_image() -> Vec<u8> {
    let mut img = vec![0x5Au8; 2048];
    img[0..8].copy_from_slice(&40_000.123_4_f64.to_be_bytes());
    img[8..16].copy_from_slice(&7.148_250_f64.to_be_bytes());
    let stamp = b"20261215~36.2~TESTUNIT\0";
    img[0x5CA..0x5CA + stamp.len()].copy_from_slice(stamp);
    img
}

fn calram_tmp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("pandora_calram_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn calram_write_with_backup_saves_backup_before_first_write_and_verifies() {
    let dir = calram_tmp_dir("ok");
    let (mut dmm, cmds, present) = calram_probe_driver(None, &dir);
    // Capture what the meter holds before the write.
    let before = dmm.dump_cal_nvram_u132(|_, _| {}).unwrap();
    let img = calram_test_image();
    let path = dmm
        .write_calram_u132_with_backup(&img, &dir, "slot1", || false, |_, _| {})
        .unwrap();
    assert_eq!(
        *present.lock().unwrap(),
        Some(true),
        "backup must exist before first write"
    );
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    assert!(
        name.starts_with("slot1_calram_u132_prewrite_") && name.ends_with(".bin"),
        "{name}"
    );
    assert_eq!(path.parent().unwrap(), dir.as_path());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "backup holds the pre-write image"
    );
    // Whole image was read back after the write: 2048 MREADs in the verify pass at minimum.
    let c = cmds.lock().unwrap();
    let last_write = c.iter().rposition(|s| s.starts_with("JSR")).unwrap();
    let after = c[last_write..]
        .iter()
        .filter(|s| s.starts_with("MREAD"))
        .count();
    assert!(
        after >= 2048,
        "readback must cover all 2048 bytes, got {after}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn calram_write_with_backup_refuses_to_write_when_backup_cannot_be_saved() {
    let dir = calram_tmp_dir("fail");
    std::fs::create_dir_all(&dir).unwrap();
    // A plain file where the backup directory should be: create_dir_all cannot succeed.
    let blocker = dir.join("not_a_dir");
    std::fs::write(&blocker, b"x").unwrap();
    let (mut dmm, cmds, _present) = calram_probe_driver(None, &blocker);
    let err = dmm
        .write_calram_u132_with_backup(&calram_test_image(), &blocker, "slot1", || false, |_, _| {})
        .unwrap_err();
    assert!(err.to_string().contains("write not attempted"), "{err}");
    let c = cmds.lock().unwrap();
    assert!(
        !c.iter()
            .any(|s| s.starts_with("MWRITE") || s.starts_with("JSR")),
        "no write command may be sent when the backup fails: {c:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn calram_write_with_backup_reports_first_mismatch_offset_and_backup_path() {
    let dir = calram_tmp_dir("mismatch");
    // Byte offset 100 (image value 0x5A) is read back as 0 by the corrupting session.
    let (mut dmm, _cmds, _present) = calram_probe_driver(Some(0x60000 + 100 * 2), &dir);
    let err = dmm
        .write_calram_u132_with_backup(&calram_test_image(), &dir, "slot1", || false, |_, _| {})
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("readback mismatch"), "{msg}");
    assert!(msg.contains("first at offset 0x0064"), "{msg}");
    assert!(
        msg.contains("_calram_u132_prewrite_"),
        "backup path must be in message: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn artifact_cal_zero_uses_inbuf_on_and_waits_for_stb_ready_before_errstr() {
    use std::collections::VecDeque;
    struct StbPollingSession {
        cmds: Arc<Mutex<Vec<String>>>,
        stb_replies: VecDeque<u8>,
        read_replies: VecDeque<String>,
    }
    impl GpibSession for StbPollingSession {
        fn target_name(&self) -> &str {
            "HP3458A"
        }
        fn endpoint(&self) -> &EndpointConfig {
            static EP: std::sync::OnceLock<EndpointConfig> = std::sync::OnceLock::new();
            EP.get_or_init(|| EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            })
        }
        fn gate_mode(&self) -> WriteGateMode {
            WriteGateMode::Meter3458AArtifactCalUnlocked
        }
        fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
        fn is_desync_suspected(&self) -> bool {
            false
        }
        fn write(
            &mut self,
            cmd: &str,
            _timeout: Duration,
        ) -> Result<(), pandora_transport::TransportError> {
            self.cmds.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(
            &mut self,
            _timeout: Duration,
        ) -> Result<String, pandora_transport::TransportError> {
            Ok(self
                .read_replies
                .pop_front()
                .unwrap_or_else(|| "0,\"NO ERROR\"".into()))
        }
        fn read_stb(&mut self) -> Result<u8, pandora_transport::TransportError> {
            self.cmds.lock().unwrap().push("<STB?>".into());
            Ok(self.stb_replies.pop_front().unwrap_or(0x10))
        }
        fn clear(&mut self) -> Result<(), pandora_transport::TransportError> {
            Ok(())
        }
    }

    let cmds = Arc::new(Mutex::new(Vec::new()));
    let sess = StbPollingSession {
        cmds: cmds.clone(),
        // First two STB polls report busy (bit 4 clear), third reports Ready (0x10).
        stb_replies: VecDeque::from([0x00, 0x00, 0x10]),
        read_replies: VecDeque::from(["0,\"NO ERROR\"".into()]),
    };
    let mut dmm = Hp3458ADriver::new(Box::new(sess));
    dmm.run_artifact_cal_zero(None).unwrap();

    let seq = cmds.lock().unwrap().clone();
    let inbuf_on = seq.iter().position(|c| c == "INBUF ON").unwrap();
    let cal_0 = seq.iter().position(|c| c == "CAL 0").unwrap();
    let first_stb = seq.iter().position(|c| c == "<STB?>").unwrap();
    let last_stb = seq.iter().rposition(|c| c == "<STB?>").unwrap();
    let inbuf_off = seq.iter().position(|c| c == "INBUF OFF").unwrap();
    let errstr = seq.iter().position(|c| c == "ERRSTR?").unwrap();

    assert!(inbuf_on < cal_0, "INBUF ON must precede CAL 0: {seq:?}");
    assert!(
        cal_0 < first_stb,
        "STB polling must start after CAL 0: {seq:?}"
    );
    assert_eq!(
        seq.iter().filter(|c| c.as_str() == "<STB?>").count(),
        3,
        "must poll STB until Ready (0x10) is set: {seq:?}"
    );
    assert!(
        last_stb < inbuf_off && inbuf_off < errstr,
        "INBUF OFF and ERRSTR? must run only after STB Ready: {seq:?}"
    );
}

#[test]
fn acal_supports_security_code_and_reports_immediate_refusal() {
    use std::collections::VecDeque;

    assert_eq!(
        build_acal_command(AcalKind::DcVolts, None).unwrap(),
        "ACAL DCV"
    );
    assert_eq!(
        build_acal_command(AcalKind::All, Some("3458")).unwrap(),
        "ACAL ALL,3458"
    );
    assert!(build_acal_command(AcalKind::Ohms, Some("bad;cmd")).is_err());

    struct AcalMockSession {
        cmds: Arc<Mutex<Vec<String>>>,
        stb_replies: VecDeque<u8>,
        read_replies: VecDeque<String>,
    }
    impl GpibSession for AcalMockSession {
        fn target_name(&self) -> &str {
            "HP3458A"
        }
        fn endpoint(&self) -> &EndpointConfig {
            static EP: std::sync::OnceLock<EndpointConfig> = std::sync::OnceLock::new();
            EP.get_or_init(|| EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            })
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
        fn write(
            &mut self,
            cmd: &str,
            _timeout: Duration,
        ) -> Result<(), pandora_transport::TransportError> {
            self.cmds.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(
            &mut self,
            _timeout: Duration,
        ) -> Result<String, pandora_transport::TransportError> {
            Ok(self
                .read_replies
                .pop_front()
                .unwrap_or_else(|| "0,\"NO ERROR\"".into()))
        }
        fn read_stb(&mut self) -> Result<u8, pandora_transport::TransportError> {
            Ok(self.stb_replies.pop_front().unwrap_or(0x10))
        }
        fn clear(&mut self) -> Result<(), pandora_transport::TransportError> {
            Ok(())
        }
    }

    // 1. Secured ACAL with code succeeds and sends `ACAL DCV,3458`
    let cmds = Arc::new(Mutex::new(Vec::new()));
    let sess = AcalMockSession {
        cmds: cmds.clone(),
        stb_replies: VecDeque::from([0x10, 0x10]),
        read_replies: VecDeque::from(["0,\"NO ERROR\"".into(), "35.4".into()]),
    };
    let mut dmm = Hp3458ADriver::new(Box::new(sess));
    dmm.set_acal_security_code(Some("3458".into()));
    let temp = dmm.run_acal(AcalKind::DcVolts).unwrap();
    assert!((temp - 35.4).abs() < 1e-6);
    assert!(cmds.lock().unwrap().iter().any(|c| c == "ACAL DCV,3458"));

    // 2. Refused ACAL (STB bit 5 = 0x20 Error set) immediately reports MeterError::Errors
    let cmds_ref = Arc::new(Mutex::new(Vec::new()));
    let sess_ref = AcalMockSession {
        cmds: cmds_ref,
        stb_replies: VecDeque::from([0x30]), // Ready (0x10) | Error (0x20)
        read_replies: VecDeque::from([
            "106,\"INVALID SECURITY CODE\"".into(),
            "0,\"NO ERROR\"".into(),
        ]),
    };
    let mut dmm_ref = Hp3458ADriver::new(Box::new(sess_ref));
    let err = dmm_ref
        .start_acal_nonblocking_with_code(AcalKind::All, None, Duration::from_secs(5))
        .unwrap_err();
    assert!(
        matches!(err, MeterError::Errors(ref e) if e.iter().any(|(code, _)| *code == 106)),
        "expected error 106 on refused ACAL, got {err:?}"
    );
}
