use super::*;
use pandora_transport::{EndpointConfig, GpibSession, TransportError, WriteGateMode};
use std::collections::VecDeque;
use std::time::Duration;

struct Mock5450aSession {
    endpoint: EndpointConfig,
    gate_mode: WriteGateMode,
    writes: Vec<String>,
    replies: VecDeque<String>,
}

impl Mock5450aSession {
    fn new(replies: Vec<&str>) -> Self {
        Self {
            endpoint: EndpointConfig::Simulated {
                profile: "Fluke5450A".into(),
                pad: 11,
            },
            gate_mode: WriteGateMode::CalibrationUnlocked {
                allow_hv_above_42v: false,
            },
            writes: Vec::new(),
            replies: replies.into_iter().map(String::from).collect(),
        }
    }
}

impl GpibSession for Mock5450aSession {
    fn target_name(&self) -> &str {
        "Fluke5450A"
    }

    fn endpoint(&self) -> &EndpointConfig {
        &self.endpoint
    }

    fn gate_mode(&self) -> WriteGateMode {
        self.gate_mode
    }

    fn set_gate_mode(&mut self, mode: WriteGateMode) {
        self.gate_mode = mode;
    }

    fn is_desync_suspected(&self) -> bool {
        false
    }

    fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
        self.writes.push(cmd.to_string());
        Ok(())
    }

    fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
        self.replies
            .pop_front()
            .ok_or(TransportError::Timeout(Duration::from_secs(1)))
    }

    fn query(&mut self, cmd: &str, _timeout: Duration) -> Result<String, TransportError> {
        self.writes.push(cmd.to_string());
        self.replies
            .pop_front()
            .ok_or(TransportError::Timeout(Duration::from_secs(1)))
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        Ok(())
    }

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        Ok(0)
    }
}

fn sample_stat(cal_switch: Fluke5450aCalSwitchState, two_wire: bool, err: bool) -> String {
    Fluke5450aStatus {
        raw: String::new(),
        display_value: "10.00012".into(),
        mode: Fluke5450aMode::Output,
        multiplier: Fluke5450aMultiplier::X1,
        error_units: Fluke5450aErrorUnits::Ppm,
        cal_switch,
        ext_guard: false,
        two_wire_comp: two_wire,
        personality: "5450A".into(),
        error_flag: err,
        d1_flag: false,
    }
    .format_50()
}

#[test]
fn stat_50_char_roundtrip_and_fields() {
    let raw = sample_stat(Fluke5450aCalSwitchState::SpCal, true, false);
    assert_eq!(raw.len(), 50);
    let parsed = Fluke5450aStatus::parse(&raw).expect("valid 50-char STAT;");
    assert_eq!(parsed.display_value, "10.00012");
    assert_eq!(parsed.mode, Fluke5450aMode::Output);
    assert_eq!(parsed.multiplier, Fluke5450aMultiplier::X1);
    assert_eq!(parsed.error_units, Fluke5450aErrorUnits::Ppm);
    assert_eq!(parsed.cal_switch, Fluke5450aCalSwitchState::SpCal);
    assert!(parsed.two_wire_comp);
    assert!(!parsed.ext_guard);
    assert_eq!(parsed.personality, "5450A");
    assert!(!parsed.error_flag);
}

#[test]
fn cardinal_points_exclude_190_megohm() {
    assert_eq!(FLUKE_5450A_CARDINAL_OHMS.len(), 17);
    assert_eq!(snap_to_5450a_cardinal(1.0), Some(1.0));
    assert_eq!(snap_to_5450a_cardinal(10_000.0), Some(10_000.0));
    assert_eq!(snap_to_5450a_cardinal(100.0e6), Some(100.0e6));
    assert_eq!(snap_to_5450a_cardinal(190.0e6), None);
    assert_eq!(snap_to_5450a_cardinal(0.0), None);
}

#[test]
fn value_reply_parses_open_and_characterized_ohms() {
    assert_eq!(parse_value_reply(" 1E50\n").unwrap(), None);
    assert_eq!(
        parse_value_reply(" 9.999870E+03\r\n").unwrap(),
        Some(9999.87)
    );
}

#[test]
fn spec_table_4w_and_2w_math() {
    assert_eq!(
        fluke5450a_uncertainty_ppm(10_000.0, Fluke5450aCalWindow::Days90, false, false),
        Some(8.0)
    );
    // 10 kOhm 2-wire adds 200 mOhm = 20 ppm (90d) or 125 mOhm = 12.5 ppm (24h enhanced)
    assert_eq!(
        fluke5450a_uncertainty_ppm(10_000.0, Fluke5450aCalWindow::Days90, true, false),
        Some(28.0)
    );
    assert_eq!(
        fluke5450a_uncertainty_ppm(10_000.0, Fluke5450aCalWindow::Days90, true, true),
        Some(20.5)
    );
    // Above 190 kOhm, 2-wire equals 4-wire
    assert_eq!(
        fluke5450a_uncertainty_ppm(1.0e6, Fluke5450aCalWindow::Year1, true, false),
        Some(19.0)
    );
    // Imax / Vmax safety checks
    assert!(fluke5450a_check_current_voltage_limits(100.0, Some(0.010), Some(1.0)).is_ok());
    assert!(fluke5450a_check_current_voltage_limits(100.0, Some(0.030), None).is_err());
    assert!(fluke5450a_check_current_voltage_limits(10.0e6, None, Some(60.0)).is_err());
}

#[test]
fn driver_drops_to_open_when_engaged() {
    let mut sess = Mock5450aSession::new(vec![
        &sample_stat(Fluke5450aCalSwitchState::Disabled, false, false),
        " 1.000012E+04",
    ]);
    {
        let mut drv = Fluke5450aDriver::new(&mut sess);
        let r = drv.select_resistance(10_000.0).expect("select 10k");
        assert!((r - 10_000.12).abs() < 1e-6);
    }
    assert_eq!(sess.writes.last().map(String::as_str), Some("OPEN;"));
}

#[test]
fn two_wire_enhancement_refuses_cal_enabled_switch() {
    let mut sess = Mock5450aSession::new(vec![&sample_stat(
        Fluke5450aCalSwitchState::SpCal,
        false,
        false,
    )]);
    let mut drv = Fluke5450aDriver::new(&mut sess);
    let err = drv
        .run_two_wire_enhancement(0.025)
        .expect_err("must refuse when cal switch is enabled");
    assert!(matches!(
        err,
        Fluke5450aError::CalSwitchStateMismatch { .. }
    ));
}

#[test]
fn build_entry_cmd_never_emits_negative_exponent() {
    assert_eq!(build_entry_cmd(0.0).unwrap(), "ENTRY 0;");
    assert_eq!(build_entry_cmd(0.00005).unwrap(), "ENTRY 0.00005000;");
    assert!(!build_entry_cmd(0.00005).unwrap().contains('-'));
    assert_eq!(build_entry_cmd(10_000.05).unwrap(), "ENTRY 10000.05000000;");
    assert!(build_entry_cmd(100.0e6).unwrap().starts_with("ENTRY 1."));
    assert!(!build_entry_cmd(100.0e6).unwrap().contains('-'));
}

#[test]
fn two_wire_enhancement_runs_exact_sequence_when_disabled() {
    let stat_dis = sample_stat(Fluke5450aCalSwitchState::Disabled, true, false);
    let mut sess = Mock5450aSession::new(vec![&stat_dis, &stat_dis, &stat_dis, " 2.500000E-02"]);
    let res = {
        let mut drv = Fluke5450aDriver::new(&mut sess);
        drv.run_two_wire_enhancement(0.025).expect("2W enhancement")
    };
    assert_eq!(res.verified_short_ohms, Some(0.025));
    assert!(sess.writes.contains(&"SHORT;".to_string()));
    assert!(sess.writes.contains(&"2 WIRE COMP ON;".to_string()));
    assert!(sess.writes.iter().any(|w| w.starts_with("ENTRY 0.025")));
    // Per OEM Table 2-7 & §2-20 step 7: ENTRY <num>; already enters ERROR mode, followed by
    // one ENTRY MODE; + ENTER; pair to commit the volatile 2W offset.
    assert_eq!(
        sess.writes.iter().filter(|w| *w == "ENTRY MODE;").count(),
        1
    );
    assert_eq!(sess.writes.iter().filter(|w| *w == "ENTER;").count(), 1);
}

#[test]
fn spcal_refuses_disabled_and_normal_cal_and_4w_short() {
    let stat_dis = sample_stat(Fluke5450aCalSwitchState::Disabled, false, false);
    let mut sess_dis = Mock5450aSession::new(vec![&stat_dis]);
    let mut drv_dis = Fluke5450aDriver::new(&mut sess_dis);
    assert!(matches!(
        drv_dis.spcal_adjust_point(10_000.0, 10_000.05, false),
        Err(Fluke5450aError::CalSwitchStateMismatch { .. })
    ));

    // Standard NORMAL CAL (`CAL  `) reconfigures internal resistors as ratio dividers; reject for SPCAL.
    let stat_cal = sample_stat(Fluke5450aCalSwitchState::Cal, false, false);
    let mut sess_cal = Mock5450aSession::new(vec![&stat_cal]);
    let mut drv_cal = Fluke5450aDriver::new(&mut sess_cal);
    assert!(matches!(
        drv_cal.spcal_adjust_point(10_000.0, 10_000.05, false),
        Err(Fluke5450aError::CalSwitchStateMismatch { .. })
    ));

    // 4-wire SHORT is not calibrated per §4-27; must require 2-wire comp for SHORT SPCAL.
    let stat_spcal = sample_stat(Fluke5450aCalSwitchState::SpCal, false, false);
    let mut sess_short = Mock5450aSession::new(vec![&stat_spcal]);
    let mut drv_short = Fluke5450aDriver::new(&mut sess_short);
    assert!(matches!(
        drv_short.spcal_adjust_point(0.0, 0.025, false),
        Err(Fluke5450aError::InvalidParameter(_))
    ));

    let mut sess_ok = Mock5450aSession::new(vec![
        &stat_spcal,
        " 9.999950E+03",
        &stat_spcal,
        &stat_spcal,
        " 1.000005E+04",
    ]);
    let res = {
        let mut drv_ok = Fluke5450aDriver::new(&mut sess_ok);
        drv_ok
            .spcal_adjust_point(10_000.0, 10_000.05, false)
            .expect("SPCAL adjust")
    };
    assert_eq!(res.previous_ohms, Some(9999.95));
    assert_eq!(res.verified_ohms, Some(10_000.05));
    // Extended `ENTRY <num>;` writes EAROM directly without redundant ENTRY MODE;/ENTER;.
    assert!(!sess_ok.writes.contains(&"ENTRY MODE;".to_string()));
    assert!(!sess_ok.writes.contains(&"ENTER;".to_string()));
}

#[test]
fn set_personality_requires_cal_enable_switch() {
    let stat_dis = sample_stat(Fluke5450aCalSwitchState::Disabled, false, false);
    let mut sess_dis = Mock5450aSession::new(vec![&stat_dis]);
    let mut drv_dis = Fluke5450aDriver::new(&mut sess_dis);
    assert!(matches!(
        drv_dis.set_personality("LAB5450A"),
        Err(Fluke5450aError::CalSwitchStateMismatch { .. })
    ));

    let stat_cal = sample_stat(Fluke5450aCalSwitchState::Cal, false, false);
    let mut sess_ok = Mock5450aSession::new(vec![&stat_cal, &stat_cal]);
    {
        let mut drv_ok = Fluke5450aDriver::new(&mut sess_ok);
        drv_ok.set_personality("LAB 1").expect("set personality");
    }
    assert!(sess_ok.writes.contains(&"PERSONALITY LAB%1;".to_string()));
}

#[test]
fn sim_bench_end_to_end_resistance_2w_enhance_and_spcal() {
    use pandora_transport::{Sim5450ACalSwitch, SimBench, SimSession};
    use parking_lot::Mutex;
    use std::sync::Arc;

    let bench = Arc::new(Mutex::new(SimBench::new()));
    let ep = EndpointConfig::Simulated {
        profile: "Fluke5450A".into(),
        pad: 11,
    };

    // 1. Standard verification output + characterized VALUE; readback
    {
        let mut sess = SimSession::new(
            "5450A",
            ep.clone(),
            WriteGateMode::VerificationOutput {
                allow_hv_above_42v: false,
            },
            bench.clone(),
            11,
        );
        let mut drv = Fluke5450aDriver::new(&mut sess);
        let r10k = drv.select_resistance(10_000.0).expect("select 10k");
        assert!((r10k - 10_000.0).abs() < 1.0);
        let live = drv.poll_live_state().expect("poll live");
        assert_eq!(live.personality, "5450A");
        assert_eq!(live.cal_switch, Fluke5450aCalSwitchState::Disabled);
        // VerificationOutput must refuse 2-Wire Enhancement ENTRY commands at the write gate
        assert!(drv.run_two_wire_enhancement(0.031).is_err());
    }
    // Drop parked output back to OPEN
    assert_eq!(bench.lock().fluke5450a.terminal_output(), None);

    // 2. Volatile 2-Wire Enhancement in CalibrationUnlocked with rear switch DISABLED
    {
        let mut sess = SimSession::new(
            "5450A",
            ep.clone(),
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_42v: false,
            },
            bench.clone(),
            11,
        );
        let mut drv = Fluke5450aDriver::new(&mut sess);
        let enh = drv
            .run_two_wire_enhancement(0.0315)
            .expect("volatile 2W enhance");
        assert!((enh.verified_short_ohms.unwrap() - 0.0315).abs() < 1e-6);
        // PERSONALITY must fail while rear-panel CALIBRATION switch is DISABLED
        assert!(drv.set_personality("ASSET01").is_err());
    }

    // 3. Non-volatile SPCAL EAROM adjustment & PERSONALITY when rear switch is SPCAL
    bench.lock().fluke5450a.cal_switch = Sim5450ACalSwitch::SpCal;
    {
        let mut sess = SimSession::new(
            "5450A",
            ep,
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_42v: false,
            },
            bench.clone(),
            11,
        );
        let mut drv = Fluke5450aDriver::new(&mut sess);
        let sp = drv
            .spcal_adjust_point(10_000.0, 10_000.123, false)
            .expect("SPCAL EAROM write");
        assert!((sp.verified_ohms.unwrap() - 10_000.123).abs() < 1e-3);
        let st = drv.set_personality("ASSET01").expect("set personality");
        assert_eq!(st.personality, "ASSET01");
    }
}
