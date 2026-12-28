use super::*;
use pandora_transport::{
    BusDirection, BusMonitor, EndpointConfig, SimBench, SimSession, TransportError, WriteGateMode,
};
use parking_lot::Mutex;
use std::sync::Arc;

#[test]
fn fips_sha256_vectors_match() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn identify_and_detect_resistance_base_on_4808_and_4708_never_send_idn() {
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let verify = WriteGateMode::VerificationOutput {
        allow_hv_above_100v: false,
    };

    // 1. Test 4808 with standard R2..R9 resistance mapping
    let mut sess4808 = SimSession::with_monitor(
        "datron4808",
        EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        verify,
        bench.clone(),
        16,
        monitor.clone(),
    );
    {
        let mut drv = Datron4708Driver::new(&mut sess4808);
        let id = drv.identify().expect("identify 4808");
        assert_eq!(id.model, DatronModel::Datron4808);
        assert_eq!(id.firmware_v3, "890088 - 06");
        assert_eq!(id.cal_message_x8.len(), 16);
        assert!(!id.status_v2.operate);

        let base_std = drv
            .detect_resistance_range_base()
            .expect("detect R2..R9 base");
        assert_eq!(base_std, DatronResistanceRangeBase::R2ToR9);
        assert_eq!(base_std.range_code_for_nominal_ohms(10_000.0).unwrap(), 5);
    }

    // 2. Flip simulator to alternate R1..R8 mapping + 4708 profile and re-detect
    bench.lock().datron.resistance_uses_r1_to_r8 = true;
    let mut sess4708 = SimSession::with_monitor(
        "datron4708",
        EndpointConfig::Simulated {
            profile: "4708".into(),
            pad: 16,
        },
        verify,
        bench.clone(),
        16,
        monitor.clone(),
    );
    {
        let mut drv = Datron4708Driver::new(&mut sess4708);
        let id = drv.identify().expect("identify 4708");
        assert_eq!(id.model, DatronModel::Datron4708);
        assert_eq!(id.firmware_v3, "890077 - 04");

        let base_alt = drv
            .detect_resistance_range_base()
            .expect("detect R1..R8 base");
        assert_eq!(base_alt, DatronResistanceRangeBase::R1ToR8);
        assert_eq!(base_alt.range_code_for_nominal_ohms(10_000.0).unwrap(), 4);
    }

    // Verify ZERO `*IDN?`, `*RST`, `*CLS`, or `*OPC?` commands ever left the driver!
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            assert!(
                !ev.payload.contains('*'),
                "SCPI command `{}` must never be sent to Datron!",
                ev.payload
            );
        }
    }
}

#[test]
fn program_hv_two_step_cardinal_ohms_backup_and_autocal_against_sim3458a() {
    let t = Duration::from_millis(200);
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let cal_hv = WriteGateMode::CalibrationUnlocked {
        allow_hv_above_100v: true,
    };
    let verify_hv = WriteGateMode::VerificationOutput {
        allow_hv_above_100v: true,
    };

    let mut dat_sess = SimSession::new(
        "datron4808",
        EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        cal_hv,
        bench.clone(),
        16,
    );
    let mut dmm_sess = SimSession::new(
        "hp3458a",
        EndpointConfig::Simulated {
            profile: "3458A".into(),
            pad: 22,
        },
        verify_hv,
        bench.clone(),
        22,
    );

    let mut drv = Datron4708Driver::new(&mut dat_sess);
    let _ = drv.identify().unwrap();

    // 1. Pre-calibration backup manifest with SHA-256 integrity check
    let manifest = drv.backup_calibration_stores().expect("backup cal stores");
    assert_eq!(manifest.model, DatronModel::Datron4808);
    assert!(manifest.entries.len() >= 35);
    assert!(manifest.verify_integrity());

    // 2. Two-step High-Voltage 1000 V DCV output coupled into Sim3458A
    let out_1000v = drv
        .program_and_verify_output(&DatronOutputRequest::dcv(8, 1000.0, true, true))
        .expect("1000 V HV output");
    assert!(out_1000v.used_two_step_hv);
    assert!(out_1000v.stb.high_voltage_active);
    assert!((out_1000v.readback_value - 1000.0).abs() < 1e-6);

    dmm_sess
        .write("DCV 1000; NPLC 10; TARM HOLD; TARM SGL", t)
        .unwrap();
    let dmm_hv: f64 = dmm_sess.read_to_eoi(t).unwrap().parse().unwrap();
    assert!((dmm_hv - 1000.0).abs() < 0.05, "got {dmm_hv}");

    // 3. Cardinal 10 kOhm (`F4` `R5`) returns true calibrated resistance via `V0=`
    let out_10k = drv
        .program_and_verify_output(&DatronOutputRequest::resistance_cardinal(
            5, false, true, true,
        ))
        .expect("10 kOhm cardinal output");
    assert!(!out_10k.used_two_step_hv);
    assert!((out_10k.readback_value - 10_000.018).abs() < 1e-4);
    assert_eq!(out_10k.readback_unit, "R");

    let stby = drv.standby().unwrap();
    assert!(!stby.operate);

    // 4. Section 8 Autocalibration workflow (`W1=`, `C2=`, `C3=`, `C1=`+`C0=`, `I<16char>=`, `W0=`)
    drv.run_autocal_step(&DatronAutocalStepRequest::EnableCalMode)
        .expect("enable W1");
    drv.run_autocal_step(&DatronAutocalStepRequest::MasterStandardTransfer {
        true_10v_reference: Some(10.000_005),
    })
    .expect("STD C2");
    drv.run_autocal_step(&DatronAutocalStepRequest::ZeroPrecal {
        function: DatronFunction::DcVolts,
        range_code: 6,
        remote_sense: true,
    })
    .expect("Zero C3");
    drv.run_autocal_step(&DatronAutocalStepRequest::GainCalibrate {
        function: DatronFunction::DcVolts,
        range_code: 6,
        negative_polarity: false,
        true_standard_value: Some(10.000_000),
        frequency_hz: None,
        remote_sense: true,
    })
    .expect("Gain C0 DCV 10V");
    drv.run_autocal_step(&DatronAutocalStepRequest::GainCalibrate {
        function: DatronFunction::Resistance,
        range_code: 5,
        negative_polarity: false,
        true_standard_value: Some(10_000.042),
        frequency_hz: None,
        remote_sense: true,
    })
    .expect("Gain C0 OHM 10k");

    let stamp_res = drv
        .run_autocal_step(&DatronAutocalStepRequest::StampAideMemoire {
            message_16: "2026-12-07 CAL".to_string(),
        })
        .expect("stamp X8");
    assert_eq!(stamp_res.x8_stamp.as_deref(), Some("2026-12-07 CAL  "));

    drv.run_autocal_step(&DatronAutocalStepRequest::DisableCalMode)
        .expect("disable W0");

    // Verify post-cal 10 V DCV residual < 0.8 ppm and updated 10 kOhm true value = 10000.042 Ohm!
    let _ = drv
        .program_and_verify_output(&DatronOutputRequest::dcv(6, 10.0, true, true))
        .unwrap();
    dmm_sess.write("DCV 10; NPLC 50; TARM SGL", t).unwrap();
    let post_10v: f64 = dmm_sess.read_to_eoi(t).unwrap().parse().unwrap();
    let post_ppm = ((post_10v - 10.0) / 10.0).abs() * 1e6;
    assert!(post_ppm < 0.8, "expected sub-ppm residual, got {post_ppm}");

    let post_10k = drv
        .program_and_verify_output(&DatronOutputRequest::resistance_cardinal(
            5, false, true, false,
        ))
        .unwrap();
    assert!((post_10k.readback_value - 10_000.042).abs() < 1e-4);
}

#[test]
fn dcv_linearity_m_bcd_quantization_no_redundant_f0_and_v0_mismatch_guard() {
    // 1. Verify exact range LSB quantization & formatting across functions/ranges
    assert_eq!(
        format_datron_m_for_range(DatronFunction::DcVolts, 6, 6.788),
        "+6.788"
    );
    assert_eq!(
        format_datron_m_for_range(DatronFunction::DcVolts, 6, -9.165),
        "-9.165"
    );
    assert_eq!(
        format_datron_m_for_range(DatronFunction::DcVolts, 6, 10.0),
        "+10.0"
    );
    assert_eq!(
        format_datron_m_for_range(DatronFunction::DcVolts, 8, 1000.0),
        "+1000.0"
    );
    assert_eq!(
        format_datron_m_for_range(DatronFunction::DcVolts, 6, -0.0),
        "+0.0"
    );
    assert_eq!(
        format_datron_m_for_range(DatronFunction::DcVolts, 1, 100.0e-6),
        "+1.0E-04"
    );
    assert_eq!(
        format_datron_m_for_range(DatronFunction::DcVolts, 1, -190.0e-6),
        "-1.9E-04"
    );
    // Sub-LSB fractional digits on R6 (1 uV LSB) are rounded to <= 6 decimal places (<= 19,999,999 counts)
    assert_eq!(
        format_datron_m_for_range(DatronFunction::DcVolts, 6, 6.788_123_49),
        "+6.788123"
    );
    assert_eq!(format_datron_sci(6.788), "+6.788E+00");
    assert_eq!(format_datron_sci(-9.165), "-9.165E+00");

    // 2. Verify SimDatron rejects 8-digit BCD overflow `M6.7880000e+00=` on R6 (keeping +10.0 V),
    //    whereas Datron4708Driver programs +10 V -> +6.788 V -> -9.165 V cleanly without re-sending `F0=`!
    let t = Duration::from_millis(200);
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let gate = WriteGateMode::VerificationOutput {
        allow_hv_above_100v: false,
    };
    let mut sess = SimSession::with_monitor(
        "datron4808",
        EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        gate,
        bench.clone(),
        16,
        monitor,
    );

    // Reproduce legacy hardware bug on raw session: `M6.7880000e+00=` overflows 19,999,999 BCD counts!
    sess.write("K0=; L0=; Q2=; O0=; F0=; R6=; M+10.0=", t)
        .unwrap();
    sess.write("M6.7880000e+00=", t).unwrap();
    assert_eq!(
        sess.read_stb().unwrap() & 0x80,
        0x80,
        "SimDatron must reject 8-digit M6.7880000e+00= with STB bit 7"
    );
    let (stuck_v, _) = parse_datron_value_and_legend(&sess.query("V0=", t).unwrap()).unwrap();
    assert!(
        (stuck_v - 10.0).abs() < 1e-9,
        "4808 output register stays at +10.0 V when M overflows BCD counts"
    );
    sess.clear().unwrap();

    // Now step +10.0 V -> +6.788 V -> -9.165 V through Datron4708Driver
    let mut drv = Datron4708Driver::new(&mut sess);
    let _ = drv.identify().unwrap();
    let r10 = drv
        .program_and_verify_output(&DatronOutputRequest::dcv(6, 10.0, true, true))
        .unwrap();
    assert!((r10.readback_value - 10.0).abs() < 1e-7);

    while rx.try_recv().is_ok() {}
    let r6788 = drv
        .program_and_verify_output(&DatronOutputRequest::dcv(6, 6.788, true, true))
        .unwrap();
    assert!((r6788.readback_value - 6.788).abs() < 1e-7);

    let r_neg = drv
        .program_and_verify_output(&DatronOutputRequest::dcv(6, -9.165, true, true))
        .unwrap();
    assert!((r_neg.readback_value - (-9.165)).abs() < 1e-7);

    let mut sweep_tx = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.direction == BusDirection::Tx {
            sweep_tx.push(ev.payload);
        }
    }
    assert!(
        !sweep_tx.iter().any(|c| c == "F0="),
        "must NOT re-send F0= when already in DcVolts: {sweep_tx:?}"
    );
    assert!(sweep_tx.contains(&"M+6.788=".to_string()));
    assert!(sweep_tx.contains(&"M-9.165=".to_string()));

    // 3. Verify `V0=` readback mismatch guard catches a stuck output register (`+10.0 V` vs `6.788 V`)
    struct StuckV0DatronMock {
        ep: EndpointConfig,
        replies: std::collections::VecDeque<String>,
    }
    impl GpibSession for StuckV0DatronMock {
        fn target_name(&self) -> &str {
            "mock_datron"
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
        fn write(&mut self, _cmd: &str, _t: Duration) -> Result<(), TransportError> {
            Ok(())
        }
        fn read_to_eoi(&mut self, _t: Duration) -> Result<String, TransportError> {
            Ok(self.replies.pop_front().unwrap_or_default())
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(0x01)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }
    let mut stuck_mock = StuckV0DatronMock {
        ep: EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        replies: std::collections::VecDeque::from([
            " R6F0O0G0S1W0Q2D0L0K0\r\n".to_string(), // pre_status V2= in standby()
            " R6F0O1G0S1W0Q2D0L0K0\r\n".to_string(), // post-O1 V2=
            " +1.0000000E+01V \r\n".to_string(),     // V0= stuck at +10.0 V!
            " R6F0O0G0S1W0Q2D0L0K0\r\n".to_string(), // recovery standby() V2=
        ]),
    };
    let mut stuck_drv = Datron4708Driver::new(&mut stuck_mock);
    let mismatch_err = stuck_drv
        .program_and_verify_output(&DatronOutputRequest::dcv(6, 6.788, true, true))
        .expect_err("expected V0= readback mismatch when 4808 stays at +10.0 V");
    assert!(
        mismatch_err
            .to_string()
            .contains("Datron V0= output readback mismatch"),
        "got {mismatch_err}"
    );
}

#[test]
fn hv_acv_100v_1000v_forces_s0_before_r_and_missing_option40_returns_clear_error() {
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let gate = WriteGateMode::VerificationOutput {
        allow_hv_above_100v: true,
    };
    let mut sess = SimSession::with_monitor(
        "datron4808",
        EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        gate,
        bench.clone(),
        16,
        monitor,
    );

    {
        let mut drv = Datron4708Driver::new(&mut sess);
        let _ = drv.identify().unwrap();

        // First arm 10 V ACV (F1 R6) with remote_sense = true -> S1= IS allowed on R5..R6
        let ac10 = drv
            .program_and_verify_output(&DatronOutputRequest::acv(6, 10.0, 1000.0, true, true))
            .unwrap();
        assert_eq!(ac10.status.range_code, 6);
        assert!(ac10.status.remote_sense);

        // Step up to 100 V ACV (F1 R7) with remote_sense = true requested -> driver MUST force S0=
        // BEFORE R7= so 4808 stays on R7 (never forced down to R6!)
        while rx.try_recv().is_ok() {}
        let ac100 = drv
            .program_and_verify_output(&DatronOutputRequest::acv(7, 100.0, 1000.0, true, true))
            .expect("100 V ACV on F1 R7 must keep R7 with S0=");
        assert_eq!(ac100.status.range_code, 7);
        assert!(!ac100.status.remote_sense);
        assert!((ac100.readback_value - 100.0).abs() < 1e-4);

        let mut tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                tx.push(ev.payload);
            }
        }
        let s0_idx = tx.iter().position(|c| c == "S0=").expect("expected S0=");
        let r7_idx = tx
            .iter()
            .position(|c| c == "F1R7=")
            .expect("expected F1R7=");
        assert!(
            s0_idx < r7_idx && !tx.iter().any(|c| c == "S1="),
            "S0= must precede F1R7= on HV ACV: {tx:?}"
        );

        // 700 V ACV on F1 R8 also forces S0= and keeps R8
        let ac700 = drv
            .program_and_verify_output(&DatronOutputRequest::acv(8, 700.0, 1000.0, true, true))
            .expect("700 V ACV on F1 R8 must keep R8 with S0=");
        assert_eq!(ac700.status.range_code, 8);
        assert!(!ac700.status.remote_sense);

        // Switching from F1 R8 (1000 V ACV) to F2 R1 (100 uA DCI) sends combined `F2R1=`
        while rx.try_recv().is_ok() {}
        let dci100u = drv
            .program_and_verify_output(&DatronOutputRequest::dci(1, 100.0e-6, true))
            .expect("100 uA DCI on F2 R1 must switch atomically via F2R1=");
        assert_eq!(dci100u.status.function, DatronFunction::DcCurrent);
        assert_eq!(dci100u.status.range_code, 1);
        let mut dci_tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                dci_tx.push(ev.payload);
            }
        }
        assert!(
            dci_tx.iter().any(|c| c == "F2R1=") && !dci_tx.iter().any(|c| c == "F2="),
            "expected combined F2R1= without bare F2=: {dci_tx:?}"
        );
        let _ = drv.standby().unwrap();
    }

    // Return to F0 DcVolts, remove Option 40 Current Converter, and verify F2R2= DCI returns clear Error 3 diagnostic
    sess.write("O0=; F0R6=", Duration::from_secs(1)).unwrap();
    bench.lock().datron.opt_current_installed = false;
    {
        let mut drv = Datron4708Driver::new(&mut sess);
        let err = drv
            .program_and_verify_output(&DatronOutputRequest::dci(2, 1.0e-3, true))
            .expect_err("expected missing Option 40 error on F2R2=");
        let msg = err.to_string();
        assert!(
            msg.contains("Datron stayed in DcVolts after F2R2=") && msg.contains("Option 40"),
            "expected clear Option 40 diagnostic, got: {msg}"
        );
    }
}

#[test]
fn autocal_preselectors_c2_c3_c0_ohms_without_c1_and_standby_self_diagnostics() {
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let rx = monitor.subscribe();
    let cal_hv = WriteGateMode::CalibrationUnlocked {
        allow_hv_above_100v: true,
    };
    let mut sess = SimSession::with_monitor(
        "datron4808",
        EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        cal_hv,
        bench.clone(),
        16,
        monitor,
    );

    {
        let mut drv = Datron4708Driver::new(&mut sess);
        let _ = drv.identify().unwrap();
        drv.run_autocal_step(&DatronAutocalStepRequest::EnableCalMode)
            .unwrap();

        // 1. MasterStandardTransfer MUST execute C2= -> O1= -> C0=
        while rx.try_recv().is_ok() {}
        drv.run_autocal_step(&DatronAutocalStepRequest::MasterStandardTransfer {
            true_10v_reference: Some(10.000_012),
        })
        .unwrap();
        let mut std_tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                std_tx.push(ev.payload);
            }
        }
        let c2_pos = std_tx
            .iter()
            .position(|c| c == "C2=")
            .expect("expected C2=");
        let o1_pos = std_tx
            .iter()
            .position(|c| c == "O1=")
            .expect("expected O1=");
        let c0_pos = std_tx
            .iter()
            .position(|c| c == "C0=")
            .expect("expected C0= after C2=");
        assert!(c2_pos < o1_pos && o1_pos < c0_pos, "got {std_tx:?}");
        let x2_committed = bench.lock().datron.x_stores[&(0, 6, 2)];
        assert!((x2_committed - 1.000_001_2).abs() < 1e-9);

        // 2. Routine low-DCV range zero on R2 (1 mV) uses M+0.0= -> C1= -> O1= -> C0=
        while rx.try_recv().is_ok() {}
        drv.run_autocal_step(&DatronAutocalStepRequest::ZeroPrecal {
            function: DatronFunction::DcVolts,
            range_code: 2,
            remote_sense: false,
        })
        .unwrap();
        let mut z2_tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                z2_tx.push(ev.payload);
            }
        }
        assert!(z2_tx.contains(&"C1=".to_string()) && z2_tx.contains(&"C0=".to_string()));

        // 3. F4 Resistance adjustment MUST send M<measured_ohms>= + C0= WITHOUT C1=!
        while rx.try_recv().is_ok() {}
        drv.run_autocal_step(&DatronAutocalStepRequest::GainCalibrate {
            function: DatronFunction::Resistance,
            range_code: 5,
            negative_polarity: false,
            true_standard_value: Some(10_000.035),
            frequency_hz: None,
            remote_sense: true,
        })
        .unwrap();
        let mut r_tx = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                r_tx.push(ev.payload);
            }
        }
        assert!(
            !r_tx.iter().any(|c| c == "C1="),
            "F4 Resistance cal must NOT send C1=: {r_tx:?}"
        );
        assert!(r_tx.contains(&"C0=".to_string()));

        drv.run_autocal_step(&DatronAutocalStepRequest::DisableCalMode)
            .unwrap();

        let rb_10k = drv
            .program_and_verify_output(&DatronOutputRequest::resistance_cardinal(
                5, false, true, false,
            ))
            .unwrap();
        assert!((rb_10k.readback_value - 10_000.035).abs() < 1e-4);

        // 4. Standby self-diagnostics: clean full-option pass
        let (code_ok, findings_ok) = drv.run_standby_self_diagnostics().unwrap();
        assert_eq!(code_ok, 0);
        assert!(findings_ok.is_empty(), "got {findings_ok:?}");
        let v2_restored = drv.query_status_v2().unwrap();
        assert!(!v2_restored.operate);
        assert_eq!(v2_restored.function, DatronFunction::DcVolts);
        assert_eq!(v2_restored.range_code, 6);
    }

    // Missing Option 40 Current + Option 30 HV reported cleanly with status_code == 0,
    // and simulated FAIL 6 NVM error reported with status_code == 1
    {
        let mut b = bench.lock();
        b.datron.opt_current_installed = false;
        b.datron.opt_hv_installed = false;
    }
    {
        let mut drv = Datron4708Driver::new(&mut sess);
        let (code_opt, findings_opt) = drv.run_standby_self_diagnostics().unwrap();
        assert_eq!(code_opt, 0);
        assert!(
            findings_opt.iter().any(|(_, m)| m.contains("Option 40"))
                && findings_opt.iter().any(|(_, m)| m.contains("Option 30")),
            "expected missing Option 40 & Option 30 findings, got {findings_opt:?}"
        );
    }

    bench.lock().datron.inject_nvm_fail6 = true;
    {
        let mut drv = Datron4708Driver::new(&mut sess);
        let (code_fail6, findings_fail6) = drv.run_standby_self_diagnostics().unwrap();
        assert_eq!(code_fail6, 1);
        assert!(findings_fail6
            .iter()
            .any(|(c, m)| *c == 6 && m.contains("FAIL 6")));
        let v2_end = drv.query_status_v2().unwrap();
        assert!(!v2_end.operate);
        assert_eq!(v2_end.function, DatronFunction::DcVolts);
        assert_eq!(v2_end.range_code, 6);
    }
}

/// Records every write; replies are never needed by the drop-parking tests.
struct WriteLogSession {
    ep: EndpointConfig,
    writes: Arc<Mutex<Vec<String>>>,
}

impl GpibSession for WriteLogSession {
    fn target_name(&self) -> &str {
        "write-log"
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
        self.writes.lock().push(cmd.to_string());
        Ok(())
    }
    fn read_to_eoi(&mut self, _t: Duration) -> Result<String, TransportError> {
        Ok(String::new())
    }
    fn read_stb(&mut self) -> Result<u8, TransportError> {
        Ok(0)
    }
    fn clear(&mut self) -> Result<(), TransportError> {
        Ok(())
    }
}

fn write_log_session() -> (WriteLogSession, Arc<Mutex<Vec<String>>>) {
    let writes = Arc::new(Mutex::new(Vec::new()));
    (
        WriteLogSession {
            ep: EndpointConfig::Simulated {
                profile: "4808".into(),
                pad: 16,
            },
            writes: writes.clone(),
        },
        writes,
    )
}

#[test]
fn dropping_driver_with_engaged_output_sends_o0_standby() {
    let (mut sess, writes) = write_log_session();
    {
        let mut drv = Datron4708Driver::new(&mut sess);
        drv.write_single_r2d2("O1=").unwrap();
        assert_eq!(*writes.lock(), vec!["O1=".to_string()]);
    }
    assert_eq!(*writes.lock(), vec!["O1=".to_string(), "O0=".to_string()]);
}

#[test]
fn dropping_driver_that_never_engaged_output_sends_nothing() {
    let (mut sess, writes) = write_log_session();
    {
        let mut drv = Datron4708Driver::new(&mut sess);
        drv.write_single_r2d2("F0R5=").unwrap();
    }
    assert_eq!(*writes.lock(), vec!["F0R5=".to_string()]);
}

#[test]
fn datron_acv_r2_1mv_keep_alive_and_freq_only_stay_live_without_o0() {
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let mut sess = SimSession::with_monitor(
        "datron4808",
        EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        WriteGateMode::VerificationOutput {
            allow_hv_above_100v: false,
        },
        bench,
        16,
        monitor,
    );
    let mut drv = Datron4708Driver::new(&mut sess);
    drv.identify().expect("identify 4808");

    // 1. Verify 1 mV ACV (R2) range programs cleanly with 2W local sense (S0=).
    let r2_req = DatronOutputRequest::acv(2, 1.0e-3, 1_000.0, false, true);
    let r2_out = drv
        .program_and_verify_output(&r2_req)
        .expect("program 1 mV ACV R2");
    assert_eq!(r2_out.status.function, DatronFunction::AcVolts);
    assert_eq!(r2_out.status.range_code, 2);
    assert!(!r2_out.status.remote_sense);
    assert!(r2_out.status.operate);

    // 2. Program 1 V ACV (R5) @ 1 kHz, then step frequency live to 20 kHz without dropping to O0=.
    let r5_1k = DatronOutputRequest::acv(5, 1.0, 1_000.0, false, true);
    drv.program_and_verify_output(&r5_1k)
        .expect("program 1 V ACV R5");
    let r5_20k = DatronOutputRequest::acv(5, 1.0, 20_000.0, false, true);
    let v_20k = drv
        .program_and_verify_output_live_if_same_range(&r5_20k)
        .expect("live freq step on R5");
    assert!(v_20k.status.operate);
    assert_eq!(v_20k.status.range_code, 5);
    assert!(!v_20k.status.remote_sense);
    assert!((v_20k.frequency_hz.unwrap_or(0.0) - 20_000.0).abs() < 1.0);

    // 3. Keep-alive reprogram to 1 mV @ 1 kHz stays in O1= on the same range (R5).
    let ka_st = drv
        .keep_alive_1mv_1khz_same_range()
        .expect("keep-alive 1 mV @ 1 kHz on R5");
    assert!(ka_st.operate);
    assert_eq!(ka_st.function, DatronFunction::AcVolts);
    assert_eq!(ka_st.range_code, 5);
    let (v0_val, _) = drv.query_output_v0().expect("V0= readback");
    assert!(
        (v0_val - 0.001).abs() < 1e-5,
        "expected 1 mV keep-alive, got {v0_val}"
    );

    // 4. Reprogramming back up on R5 via live_if_same_range stays in O1=.
    let r5_50k = DatronOutputRequest::acv(5, 1.0, 50_000.0, false, true);
    let v_50k = drv
        .program_and_verify_output_live_if_same_range(&r5_50k)
        .expect("live step back up from 1 mV keep-alive");
    assert!(v_50k.status.operate);
    assert_eq!(v_50k.status.range_code, 5);
    assert!((v_50k.readback_value - 1.0).abs() < 1e-4);
}

#[test]
fn datron_enforces_manual_limits_resolution_readback_guards_and_all_34_missing_codes() {
    // 1. ACV R2 (4.5d, 100 nV LSB) and R3 (5.5d, 100 nV LSB) never emit 6.5 digits
    assert_eq!(
        format_datron_m_for_range(DatronFunction::AcVolts, 2, 1.234567e-3),
        "+0.0012346"
    );
    assert_eq!(
        format_datron_m_for_range(DatronFunction::AcVolts, 3, 12.345678e-3),
        "+0.0123457"
    );

    // 2. Impossible numeric replies (`7e+300`) and overload markers (`1e+38`) are rejected
    assert!(parse_datron_value_and_legend(" +7.0000000E+300V \r\n").is_err());
    assert!(parse_datron_value_and_legend(" +1.0000000E+38V \r\n").is_err());
    assert!(parse_datron_value_and_legend(" -1.0000000E+38H \r\n").is_err());
    assert!(parse_datron_value_and_legend(" +1.0000000E+01V \r\n").is_ok());

    // 3. Per-range frequency, amplitude, and V*Hz limits rejected before touching the bus
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4708),
        DatronFunction::AcVolts,
        7,
        Some(100.0),
        Some(1_000_000.0), // 1 MHz on 100 V range
    )
    .is_err());
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4708),
        DatronFunction::AcVolts,
        7,
        Some(101.0),
        Some(200_000.0), // 2.02e7 V*Hz > 2.0e7 V*Hz
    )
    .is_err());
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4708),
        DatronFunction::AcVolts,
        8,
        Some(500.0),
        Some(10.0), // < 45 Hz on 1000 V range
    )
    .is_err());
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4708),
        DatronFunction::AcVolts,
        8,
        Some(500.0),
        Some(200_000.0), // > 100 kHz on 1000 V range
    )
    .is_err());
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4708),
        DatronFunction::AcVolts,
        7,
        Some(100.0),
        Some(200_000.0), // 2.0e7 V*Hz exactly allowed
    )
    .is_ok());

    // 4. WriteGate enforces the same Datron limits outside VerificationOutput (ExtendedStandardOutput)
    let ext_hv = WriteGateMode::ExtendedStandardOutput {
        allow_hv_above_100v: true,
    };
    assert!(pandora_transport::gate::check_gate("O0F1R7M100.0H1000000.0=", ext_hv).is_err());
    assert!(pandora_transport::gate::check_gate("O0F1R7M101.0H200000.0=", ext_hv).is_err());
    assert!(pandora_transport::gate::check_gate("O0F1R8M500.0H10.0=", ext_hv).is_err());
    assert!(pandora_transport::gate::check_gate("O0F1R8M500.0H200000.0=", ext_hv).is_err());
    assert!(pandora_transport::gate::check_gate("O0F1R8M500.0H1000.0=", ext_hv).is_ok());

    // 5. All 34 newly added documented R2D2 codes build and execute cleanly against SimDatronState
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let mut sess = SimSession::with_monitor(
        "datron4808",
        EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: true,
        },
        bench,
        16,
        monitor,
    );
    let mut drv = Datron4708Driver::new(&mut sess);
    drv.identify().unwrap();
    drv.set_boost_control(DatronBoostControl::Off).unwrap();
    drv.set_boost_control(DatronBoostControl::On).unwrap();
    drv.set_hv_delay_mode(DatronHvDelayMode::DelayActive)
        .unwrap();
    drv.set_hv_delay_mode(DatronHvDelayMode::DelayOverride)
        .unwrap();
    drv.set_guard_mode(DatronGuardMode::Remote).unwrap();
    drv.set_guard_mode(DatronGuardMode::Local).unwrap();
    for term in [
        DatronTerminator::CrLf,
        DatronTerminator::CrEoi,
        DatronTerminator::Cr,
        DatronTerminator::LfEoi,
        DatronTerminator::Lf,
        DatronTerminator::EoiOnly,
        DatronTerminator::None,
        DatronTerminator::CrLfEoi,
    ] {
        drv.set_terminator(term).unwrap();
    }
    for notation in [
        DatronNotation::SciNoLegend,
        DatronNotation::EngWithLegend,
        DatronNotation::EngNoLegend,
        DatronNotation::SciWithLegend,
    ] {
        drv.set_notation(notation).unwrap();
    }
    for mask in [
        DatronSrqMask::AllStates,
        DatronSrqMask::OverloadOrFailOnly,
        DatronSrqMask::Disabled,
    ] {
        drv.set_srq_mask(mask).unwrap();
    }
    for spot in [
        DatronSpotFrequency::Spot1,
        DatronSpotFrequency::Spot2,
        DatronSpotFrequency::Spot3,
        DatronSpotFrequency::Spot4,
        DatronSpotFrequency::Spot5,
        DatronSpotFrequency::Cancel,
    ] {
        drv.select_spot_frequency(spot).unwrap();
    }
    for slot in 1..=5 {
        let hz = drv.query_spot_frequency(slot).unwrap();
        assert!(hz > 0.0);
    }
    let _ = drv.query_cal_store(7).unwrap();
    let _ = drv.query_cal_store(9).unwrap();
    drv.select_wideband_ac().unwrap();

    // Calibration triggers C6, C7, C8 work under W1 + CalibrationUnlocked
    drv.run_autocal_step(&DatronAutocalStepRequest::EnableCalMode)
        .unwrap();
    for trig in [
        DatronCalTrigger::Cal6,
        DatronCalTrigger::Cal7,
        DatronCalTrigger::Cal8,
    ] {
        drv.send_cal_trigger(trig).unwrap();
    }
    drv.run_autocal_step(&DatronAutocalStepRequest::DisableCalMode)
        .unwrap();
}

#[test]
fn datron_current_limits_reject_r2_aci_20khz_and_r6_11a() {
    for model in [
        Some(DatronModel::Datron4708),
        Some(DatronModel::Datron4808),
        None,
    ] {
        // R2 (1 mA), R3 (10 mA), and R4 (100 mA) AC current are all capped at 5 kHz, not 20 kHz
        for (rc, amp) in [(2u8, 1.0e-3), (3, 10.0e-3), (4, 100.0e-3)] {
            assert!(validate_datron_output_limits(
                model,
                DatronFunction::AcCurrent,
                rc,
                Some(amp),
                Some(5_000.0),
            )
            .is_ok());
            assert!(validate_datron_output_limits(
                model,
                DatronFunction::AcCurrent,
                rc,
                Some(amp),
                Some(20_000.0),
            )
            .is_err());
        }
    }

    // 4808 R6 (10 A range): 10.99999 A max overrange accepted; 11.0 A refused
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4808),
        DatronFunction::DcCurrent,
        6,
        Some(10.0),
        None,
    )
    .is_ok());
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4808),
        DatronFunction::DcCurrent,
        6,
        Some(10.99999),
        None,
    )
    .is_ok());
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4808),
        DatronFunction::DcCurrent,
        6,
        Some(11.0),
        None,
    )
    .is_err());
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4808),
        DatronFunction::AcCurrent,
        6,
        Some(10.99999),
        Some(1000.0),
    )
    .is_ok());
    assert!(validate_datron_output_limits(
        Some(DatronModel::Datron4808),
        DatronFunction::AcCurrent,
        6,
        Some(11.0),
        Some(1000.0),
    )
    .is_err());
}

#[test]
fn datron_r8_dcv_blocks_s1_and_arms_4s_delay_only_on_range_or_func_change() {
    let bench = Arc::new(Mutex::new(SimBench::new()));
    let monitor = BusMonitor::new();
    let mut sess = SimSession::with_monitor(
        "datron4808",
        EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 16,
        },
        WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_100v: true,
        },
        bench,
        16,
        monitor,
    );
    let mut drv = Datron4708Driver::new(&mut sess);
    drv.identify().expect("identify 4808");

    // Step to DCV R7 (100 V) with remote sense requested -> S1 allowed on R7, range changed -> 4s delay armed.
    let r7 = DatronOutputRequest::dcv(7, 100.0, true, true);
    let out_r7 = drv.program_and_verify_output(&r7).expect("program R7");
    assert_eq!(out_r7.status.range_code, 7);
    assert!(out_r7.status.remote_sense);
    assert!(drv.last_range_switch_delay_applied());

    // Same-range step on R7 (50 V) -> no range change -> 4s delay NOT armed.
    let r7_50 = DatronOutputRequest::dcv(7, 50.0, true, true);
    let out_r7_50 = drv
        .program_and_verify_output(&r7_50)
        .expect("program R7 50V");
    assert_eq!(out_r7_50.status.range_code, 7);
    assert!(!drv.last_range_switch_delay_applied());

    // Step to DCV R8 (1000 V) even with remote_sense=true -> S1 must be forced OFF, range changed -> 4s delay armed.
    let r8 = DatronOutputRequest::dcv(8, 500.0, true, true);
    let out_r8 = drv.program_and_verify_output(&r8).expect("program R8 500V");
    assert_eq!(out_r8.status.range_code, 8);
    assert!(!out_r8.status.remote_sense);
    assert!(drv.last_range_switch_delay_applied());
}

#[test]
fn datron_standby_restores_q2_after_dcl_and_verify_stb_recovers_0x60() {
    struct Q0MockSession {
        ep: EndpointConfig,
        srq_q: u8,
        stb_queue: std::collections::VecDeque<u8>,
        writes: Vec<String>,
    }
    impl GpibSession for Q0MockSession {
        fn target_name(&self) -> &str {
            "mock-4808"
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
        fn write(
            &mut self,
            cmd: &str,
            _timeout: Duration,
        ) -> Result<(), pandora_transport::TransportError> {
            self.writes.push(cmd.to_string());
            if cmd == "Q2=" {
                self.srq_q = 2;
            }
            Ok(())
        }
        fn read_to_eoi(
            &mut self,
            _timeout: Duration,
        ) -> Result<String, pandora_transport::TransportError> {
            Ok(format!(" R2F4O0G0S1W0Q{}D0L0K0T0\r\n", self.srq_q))
        }
        fn read_stb(&mut self) -> Result<u8, pandora_transport::TransportError> {
            Ok(self.stb_queue.pop_front().unwrap_or(0))
        }
        fn clear(&mut self) -> Result<(), pandora_transport::TransportError> {
            self.srq_q = 0;
            Ok(())
        }
    }

    // 1. After DCL resets framing to Q0, standby() must detect Q0 in V2= and restore K0=/L0=/Q2=.
    let mut sess = Q0MockSession {
        ep: EndpointConfig::Simulated {
            profile: "4808".into(),
            pad: 2,
        },
        srq_q: 0,
        stb_queue: std::collections::VecDeque::from([0x00]),
        writes: Vec::new(),
    };
    {
        let mut drv = Datron4708Driver::new(&mut sess);
        let st = drv.standby().expect("standby restores Q2");
        assert_eq!(st.srq_mask_q, 2);
    }
    assert!(sess.writes.iter().any(|w| w == "Q2="));

    // 2. Spurious STB=0x60 (Q0 SRQ Ready, error_code=0) recovers cleanly by re-sending Q2= and re-polling.
    sess.stb_queue = std::collections::VecDeque::from([0x60, 0x00]);
    sess.writes.clear();
    {
        let mut drv = Datron4708Driver::new(&mut sess);
        let stb = drv.verify_stb_clean("A0=").expect("0x60 recovers via Q2=");
        assert_eq!(stb.raw, 0x00);
    }
    assert!(sess.writes.iter().any(|w| w == "Q2="));

    // 3. Real non-zero hardware fault (STB=0x61, error_code=1) is still rejected!
    sess.stb_queue = std::collections::VecDeque::from([0x61]);
    {
        let mut drv = Datron4708Driver::new(&mut sess);
        let err = drv.verify_stb_clean("A0=").expect_err("0x61 must fault");
        assert!(matches!(err, DatronError::HardwareFaultOrOverload { .. }));
    }
}
