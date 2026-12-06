//! Background calibration, verification, GPIB monitor, and vault worker engine.

use crate::{
    cal72_monitor::{self, Cal72MonitorConfig, Cal72PollMode, Cal72Sample, Cal72SessionCheckpoint},
    manual_specs::{self, ManualVerificationRow},
    protocol::{
        EngineChannels, EngineCommand, EngineEvent, GateDecision, LiveSampleEvent, LogLevel,
        OperatorGate, RangePointResult, RunConfiguration, SampleStage,
    },
    report, vault, CableHarnessMode, CalibrationPhase, SampleBurstStats, SpecGrade, WiringGroup,
};
use cal5700_instruments::{
    fluke5700::Fluke5700Driver,
    hp3458a::{AcalKind, Hp3458ADriver},
    units::format_out,
    CalFunction,
};
use cal5700_transport::{
    gate::{
        HP3458A_HV_AC_MAX_FREQ_HZ, HP3458A_MAX_ACV_RMS_VOLTS, HP3458A_MAX_DCV_VOLTS,
        HP3458A_MAX_DIRECT_AMPS, HP3458A_MAX_PEAK_VOLTS, HP3458A_MAX_VOLT_HZ,
    },
    EndpointConfig, TransportHub, WriteGateMode,
};
use chrono::Utc;
use crossbeam_channel::{Receiver, Sender};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Maximum permissible closed-loop range trim correction (`0.5%` = `5,000 ppm`).
/// Any larger discrepancy indicates open/loose leads, wrong wiring, or gross instrument fault,
/// and aborts to `STBY` before sending `INCR` or `CAL_RNG STORE`.
const MAX_RANGE_TRIM_REL_FRACTION: f64 = 0.005;

/// Maximum permissible voltage drop across an external current shunt fed into HP 3458A `HI/LO`.
const MAX_SHUNT_BURDEN_VOLTS: f64 = 100.0;

/// Maximum peak voltage (`±200 V` peak rated, `±350 V` peak non-destructive) permitted on
/// HP 3458A `SENSE HI/LO` and `LO-to-GUARD` while a 5-wire pentahose or 6-wire hexahose is attached.
const HP3458A_SENSE_MAX_PEAK_VOLTS: f64 = 200.0;

fn required_dmm_wiring_group(
    harness: CableHarnessMode,
    func_code: &str,
    max_mag: f64,
    active_shunt_ohms: Option<f64>,
) -> WiringGroup {
    if (func_code == "DCI" || func_code == "ACI") && active_shunt_ohms.is_some() {
        return WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: active_shunt_ohms,
        };
    }
    let v_peak = match func_code {
        "DCV" => max_mag.abs(),
        "ACV" => max_mag.abs() * std::f64::consts::SQRT_2,
        _ => 0.0,
    };
    if (func_code == "DCV" || func_code == "ACV") && v_peak > HP3458A_SENSE_MAX_PEAK_VOLTS + 1e-6 {
        return WiringGroup::DmmHighVoltage2WireLeads;
    }
    match harness {
        CableHarnessMode::Pentahose5Wire => WiringGroup::DmmPentahose5Wire,
        CableHarnessMode::Hexahose6WireGuard => WiringGroup::DmmHexahose6Wire,
        CableHarnessMode::IndividualLeads => match func_code {
            "DCV" | "ACV" => WiringGroup::DmmVoltageLeads,
            "OHM" => WiringGroup::DmmResistance4WLeads,
            "DCI" | "ACI" => WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            },
            _ => WiringGroup::OpenTerminals,
        },
    }
}

fn validate_point_against_3458a_specs(
    func_code: &str,
    nominal: f64,
    lock_from: Option<f64>,
    freq_hz: f64,
) -> Result<(), String> {
    if !nominal.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
        return Err("non-finite setpoint or frequency".to_string());
    }
    for v in std::iter::once(nominal).chain(lock_from) {
        if !v.is_finite() {
            return Err("non-finite range-lock setpoint".to_string());
        }
        let abs_v = v.abs();
        match func_code {
            "DCV" => {
                if abs_v > HP3458A_MAX_DCV_VOLTS {
                    return Err(format!(
                        "exceeds HP 3458A {HP3458A_MAX_DCV_VOLTS:.0} V DC rated input limit"
                    ));
                }
            }
            "ACV" => {
                let v_pk = abs_v * std::f64::consts::SQRT_2;
                if abs_v > HP3458A_MAX_ACV_RMS_VOLTS || v_pk > HP3458A_MAX_PEAK_VOLTS + 1e-6 {
                    return Err(format!(
                        "exceeds HP 3458A {HP3458A_MAX_ACV_RMS_VOLTS:.0} V RMS / {HP3458A_MAX_PEAK_VOLTS:.0} V peak ACV input specification ({v_pk:.1} V pk; requires external HV AC standard such as Fluke 5790A / 792A)"
                    ));
                }
                if abs_v * freq_hz > HP3458A_MAX_VOLT_HZ {
                    return Err(format!(
                        "exceeds HP 3458A {:.0e} V*Hz input limit ({:.2e} V*Hz)",
                        HP3458A_MAX_VOLT_HZ,
                        abs_v * freq_hz
                    ));
                }
                if abs_v > 120.0 && freq_hz > HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(format!(
                        "exceeds HP 3458A {:.0} kHz high-voltage AC bandwidth limit",
                        HP3458A_HV_AC_MAX_FREQ_HZ / 1000.0
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_current_shunt_for_3458a(
    func_code: &str,
    amps: f64,
    freq_hz: f64,
    shunt_opt: Option<f64>,
) -> Result<Option<f64>, String> {
    if func_code != "DCI" && func_code != "ACI" {
        return Ok(None);
    }
    if !amps.is_finite() {
        return Err("Non-finite current setpoint".to_string());
    }
    if amps.abs() <= HP3458A_MAX_DIRECT_AMPS {
        // Points <= 1.05 A use the HP 3458A direct AMPS (I) terminal, never the external shunt.
        return Ok(None);
    }
    let Some(r) = shunt_opt else {
        return Ok(None);
    };
    if !r.is_finite() || r <= 0.0 {
        return Err(format!(
            "External shunt resistance must be finite and > 0 Ohm (got {r})"
        ));
    }
    let v_burden = amps.abs() * r;
    if v_burden > MAX_SHUNT_BURDEN_VOLTS {
        return Err(format!(
            "External shunt drop ({:.3} A * {r} Ohm = {v_burden:.2} V) exceeds {MAX_SHUNT_BURDEN_VOLTS:.0} V safety ceiling for HP 3458A input",
            amps.abs()
        ));
    }
    if func_code == "ACI" && v_burden * freq_hz > HP3458A_MAX_VOLT_HZ {
        return Err(format!(
            "External AC shunt V*Hz ({:.2e}) exceeds HP 3458A {:.0e} V*Hz limit",
            v_burden * freq_hz,
            HP3458A_MAX_VOLT_HZ
        ));
    }
    Ok(Some(r))
}

pub fn spawn_engine() -> EngineChannels {
    spawn_engine_with_hub(TransportHub::new())
}

pub fn spawn_engine_with_hub(hub: TransportHub) -> EngineChannels {
    let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
    let (ev_tx, event_rx) = crossbeam_channel::unbounded();
    let emergency_stop = Arc::new(AtomicBool::new(false));

    // Forward all live GPIB BusEvents immediately even while the main worker is inside a campaign.
    let bus_rx = hub.monitor.subscribe();
    let ev_tx_bus = ev_tx.clone();
    let _ = thread::Builder::new()
        .name("cal5700-bus-fwd".into())
        .spawn(move || {
            while let Ok(b) = bus_rx.recv() {
                if ev_tx_bus.send(EngineEvent::Bus(b)).is_err() {
                    break;
                }
            }
        });

    let (cal_cmd_tx, cal_cmd_rx) = crossbeam_channel::unbounded();
    let (cal72_cmd_tx, cal72_cmd_rx) = crossbeam_channel::unbounded();
    let cal72_stop_flag = Arc::new(AtomicBool::new(false));
    let leased_campaign_meter: Arc<std::sync::Mutex<Option<EndpointConfig>>> =
        Arc::new(std::sync::Mutex::new(None));

    let cal72_stop_router = cal72_stop_flag.clone();
    let emergency_stop_router = emergency_stop.clone();
    let _ = thread::Builder::new()
        .name("cal5700-cmd-router".into())
        .spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    EngineCommand::Shutdown => {
                        emergency_stop_router.store(true, Ordering::SeqCst);
                        let _ = cal_cmd_tx.send(EngineCommand::Shutdown);
                        let _ = cal72_cmd_tx.send(EngineCommand::Shutdown);
                        break;
                    }
                    EngineCommand::EmergencyStandby => {
                        emergency_stop_router.store(true, Ordering::SeqCst);
                        cal72_stop_router.store(true, Ordering::SeqCst);
                        let _ = cal_cmd_tx.send(EngineCommand::EmergencyStandby);
                    }
                    EngineCommand::StopCal72Monitor => {
                        cal72_stop_router.store(true, Ordering::SeqCst);
                        let _ = cal72_cmd_tx.send(EngineCommand::StopCal72Monitor);
                    }
                    EngineCommand::ArchiveAndResetAllCal72 {
                        config,
                        start_immediately,
                    } => {
                        cal72_stop_router.store(!start_immediately, Ordering::SeqCst);
                        let _ = cal72_cmd_tx.send(EngineCommand::ArchiveAndResetAllCal72 {
                            config,
                            start_immediately,
                        });
                    }
                    EngineCommand::LoadOrResumeCal72Session { .. }
                    | EngineCommand::StartCal72Monitor { .. }
                    | EngineCommand::TriggerCal72PollNow { .. }
                    | EngineCommand::ImportExternalCal72Log { .. }
                    | EngineCommand::ArchiveAndResetCal72Slot { .. } => {
                        cal72_stop_router.store(false, Ordering::SeqCst);
                        let _ = cal72_cmd_tx.send(cmd);
                    }
                    other => {
                        let _ = cal_cmd_tx.send(other);
                    }
                }
            }
        });

    let worker = EngineWorker {
        hub: hub.clone(),
        cmd_rx: cal_cmd_rx,
        ev_tx: ev_tx.clone(),
        emergency_stop: emergency_stop.clone(),
        leased_campaign_meter: leased_campaign_meter.clone(),
        active_wiring: None,
        active_campaign_harness: CableHarnessMode::IndividualLeads,
        last_calibrator_ep: None,
        last_config: RunConfiguration::default(),
    };

    thread::Builder::new()
        .name("cal5700-engine".into())
        .spawn(move || {
            worker.run();
        })
        .expect("failed to spawn cal5700-engine thread");

    let cal72_worker = Cal72MonitorWorker {
        hub,
        cmd_rx: cal72_cmd_rx,
        ev_tx,
        stop_flag: cal72_stop_flag,
        leased_campaign_meter,
        active: false,
        config: Cal72MonitorConfig::default(),
        last_cycle_utc: None,
        next_due_utc: None,
        histories: std::collections::BTreeMap::new(),
    };

    thread::Builder::new()
        .name("cal5700-cal72-mon".into())
        .spawn(move || {
            cal72_worker.run();
        })
        .expect("failed to spawn cal5700-cal72-mon thread");

    EngineChannels {
        cmd_tx,
        event_rx,
        emergency_stop,
    }
}

struct EngineWorker {
    hub: TransportHub,
    cmd_rx: Receiver<EngineCommand>,
    ev_tx: Sender<EngineEvent>,
    emergency_stop: Arc<AtomicBool>,
    leased_campaign_meter: Arc<std::sync::Mutex<Option<EndpointConfig>>>,
    active_wiring: Option<WiringGroup>,
    active_campaign_harness: CableHarnessMode,
    last_calibrator_ep: Option<EndpointConfig>,
    last_config: RunConfiguration,
}

struct Cal72MonitorWorker {
    hub: TransportHub,
    cmd_rx: Receiver<EngineCommand>,
    ev_tx: Sender<EngineEvent>,
    stop_flag: Arc<AtomicBool>,
    leased_campaign_meter: Arc<std::sync::Mutex<Option<EndpointConfig>>>,
    active: bool,
    config: Cal72MonitorConfig,
    last_cycle_utc: Option<chrono::DateTime<Utc>>,
    next_due_utc: Option<chrono::DateTime<Utc>>,
    histories: std::collections::BTreeMap<String, Vec<Cal72Sample>>,
}

#[derive(Debug)]
enum CampaignAbort {
    EmergencyStop,
    GateAborted,
    Error(String),
}

/// Returns the URL fragment anchor (`#section`) in the illustrated HTML Wiring & Procedure Help
/// corresponding to `group`.
pub fn help_anchor_for_wiring_group(group: WiringGroup) -> &'static str {
    match group {
        WiringGroup::OpenTerminals => "#zero",
        WiringGroup::Artifact10V { .. } | WiringGroup::ArtifactResistance4W { .. } => "#artifacts",
        WiringGroup::DmmPentahose5Wire => "#pentahose",
        WiringGroup::DmmHexahose6Wire => "#hexahose",
        WiringGroup::DmmHighVoltage2WireLeads
        | WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: Some(_),
        } => "#hv-shunt",
        WiringGroup::DmmVoltageLeads
        | WiringGroup::DmmResistance4WLeads
        | WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: None,
        } => "#individual",
    }
}

/// Returns the canonical `(title, step_by_step_instructions)` pair for any [`WiringGroup`].
pub fn describe_wiring_group(group: WiringGroup) -> (String, String) {
    match group {
        WiringGroup::OpenTerminals => (
            "Disconnect All Test Leads (Open Terminals)".to_string(),
            "1. Confirm calibrator is in STANDBY.\n2. Disconnect all leads from 5700/5720A OUTPUT HI/LO, SENSE HI/LO, and AUX CURRENT posts.\n3. Allow thermal EMF stabilization before proceeding.".to_string(),
        ),
        WiringGroup::Artifact10V {
            reversed_polarity: false,
        } => (
            "Connect External +10 V DC Reference Standard (Normal Polarity)".to_string(),
            "1. Connect Fluke 732B +10 V output via low-thermal PTFE/tellurium-copper spade leads (5440A-7003).\n2. Connect 732B HI -> 5700/5720A SENSE HI & OUTPUT HI; 732B LO -> SENSE LO & OUTPUT LO.\n3. Connect chassis/guard per SM Rev 2 Fig. 3-2 and allow >= 2 minutes thermal settling.".to_string(),
        ),
        WiringGroup::Artifact10V {
            reversed_polarity: true,
        } => (
            "Connect External -10 V DC Reference Standard (Reversed Polarity)".to_string(),
            "1. Reverse polarity of the 10 V DC artifact at the 732B terminals (-10 V to HI, + to LO).\n2. Allow >= 2 minutes for thermal EMF decay at the tellurium-copper binding posts.".to_string(),
        ),
        WiringGroup::ArtifactResistance4W { nominal_ohms } => (
            format!("Connect External {nominal_ohms} Ohm 4-Wire Resistance Standard"),
            format!(
                "1. Connect Fluke 742A-{nominal_ohms} (or characterized 4-wire standard) to 5700/5720A.\n2. Wire OUTPUT HI/LO to current posts and SENSE HI/LO to potential posts (full Kelvin 4W).\n3. Engage shield/guard per SM Rev 2 §3-7."
            ),
        ),
        WiringGroup::DmmVoltageLeads => (
            "Connect MFC Voltage Output -> HP 3458A Input HI/LO (2-Wire, <= 200 V pk)".to_string(),
            "1. Connect low-thermal copper leads from 5700/5720A OUTPUT HI/LO to HP 3458A Front INPUT HI/LO.\n2. Keep HP 3458A SENSE HI/LO and AMPS (I) open (or switch Harness Mode to 5-Wire Pentahose / 6-Wire Hexahose for hands-free <= 200 V pk runs).\n3. Confirm the HP 3458A Front/Rear terminal switch is set to FRONT.".to_string(),
        ),
        WiringGroup::DmmHighVoltage2WireLeads => (
            "High Voltage (> 200 V pk): Unplug 3458A SENSE HI/LO -> 2-Wire INPUT HI/LO Only".to_string(),
            "1. UNPLUG SENSE HI and SENSE LO at the HP 3458A! When 5700/5720A EXTSENSE is OFF, MFC SENSE HI carries full OUTPUT HI voltage while 3458A SENSE HI/LO is rated <= 200 V pk (350 V pk non-destructive).\n2. Leave ONLY insulated HV leads from MFC OUTPUT HI/LO to HP 3458A Front INPUT HI/LO (rated 1000 V DC / 700 V RMS AC).\n3. Confirm HP 3458A Front/Rear switch is set to FRONT.".to_string(),
        ),
        WiringGroup::DmmResistance4WLeads => (
            "Connect 4-Wire Kelvin Resistance Leads -> HP 3458A OHMF (HI/LO + SENSE)".to_string(),
            "1. Connect 5700/5720A OUTPUT HI/LO -> HP 3458A INPUT HI/LO.\n2. Connect 5700/5720A SENSE HI/LO -> HP 3458A SENSE HI/LO (4-wire Kelvin).\n3. At 100 MOhm, 57xxCal automatically switches EXTSENSE OFF and 3458A to 2W OHM per V1.4 ROM rule.".to_string(),
        ),
        WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: None,
        } => (
            "Connect MFC AUX Current + OUTPUT LO -> HP 3458A AMPS (I) + INPUT LO".to_string(),
            "1. Connect 5700/5720A AUX (current post) -> HP 3458A Front AMPS (I, 1 A fused) post.\n2. Connect 5700/5720A OUTPUT LO -> HP 3458A Front INPUT LO.\n3. Direct 3458A current input is limited to <= 1.05 A (57xxCal selects CUR_POST AUX automatically).".to_string(),
        ),
        WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: Some(r),
        } => (
            format!("Connect Current Output Through {r} Ohm Precision Shunt -> HP 3458A INPUT HI/LO"),
            format!(
                "1. Connect 5700/5720A current output (AUX + OUTPUT LO) across the {r} Ohm 4-terminal current shunt current posts.\n2. Connect the shunt potential sense terminals to HP 3458A Front INPUT HI/LO (unplug 3458A SENSE HI/LO if a pentahose/hexahose was attached)."
            ),
        ),
        WiringGroup::DmmPentahose5Wire => (
            "Connect 5-Wire Pentahose Harness (HI/LO + SENSE HI/LO + MFC AUX -> 3458A I)".to_string(),
            "1. Wire 1 & 2: MFC OUTPUT HI -> 3458A INPUT HI;  MFC OUTPUT LO -> 3458A INPUT LO.\n2. Wire 3 & 4: MFC SENSE HI -> 3458A SENSE HI;  MFC SENSE LO -> 3458A SENSE LO.\n3. Wire 5: MFC AUX (current post) -> 3458A AMPS (I, 1 A fused post).\n4. Covers DCV (<= 200 V), ACV (<= 140 V RMS), 2W/4W OHM (1 Ohm..100 MOhm), and DCI/ACI (<= 1.05 A) hands-free. 57xxCal will automatically pause in STBY before any > 200 V pk HV step so you can unclip 3458A SENSE HI/LO.".to_string(),
        ),
        WiringGroup::DmmHexahose6Wire => (
            "Connect 6-Wire Hexahose Harness (Pentahose 5-Wire + V-GUARD / Shield Ground)".to_string(),
            "1. Wire 1 & 2: MFC OUTPUT HI -> 3458A INPUT HI;  MFC OUTPUT LO -> 3458A INPUT LO.\n2. Wire 3 & 4: MFC SENSE HI -> 3458A SENSE HI;  MFC SENSE LO -> 3458A SENSE LO.\n3. Wire 5: MFC AUX (current post) -> 3458A AMPS (I, 1 A fused post).\n4. Wire 6 (Guard / Shield): MFC V-GUARD (and cable shield drain) -> 3458A GUARD (tie shield ground at one end only to avoid ground loops).\n5. Covers <= 200 V pk DCV/ACV, OHM, and <= 1.05 A DCI/ACI hands-free; pauses in STBY before any > 200 V pk HV step.".to_string(),
        ),
    }
}

impl EngineWorker {
    fn run(mut self) {
        while let Ok(cmd) = self.cmd_rx.recv() {
            if matches!(cmd, EngineCommand::Shutdown) {
                break;
            }
            if !matches!(cmd, EngineCommand::EmergencyStandby) {
                self.emergency_stop.store(false, Ordering::SeqCst);
            }
            self.handle_command(cmd);
        }
    }

    fn handle_command(&mut self, cmd: EngineCommand) {
        match cmd {
            EngineCommand::ScanVisaResources => {
                let res = self
                    .hub
                    .discover_visa_resources()
                    .map_err(|e| e.to_string());
                let _ = self.ev_tx.send(EngineEvent::VisaResourcesDiscovered(res));
            }
            EngineCommand::SetJournalPath { path } => {
                let desc = path
                    .as_ref()
                    .map(|p| format!("Bus journal enabled: {}", p.display()))
                    .unwrap_or_else(|| "Bus journal disabled".to_string());
                self.hub.monitor.set_journal_path_opt(path);
                self.log(LogLevel::Info, desc);
            }
            EngineCommand::UpdateSimKnobs { knobs } => {
                {
                    let mut sb = self.hub.sim_bench.lock();
                    sb.fast_settle = knobs.fast_settle;
                    sb.ambient_temp_c = knobs.ambient_temp_c;
                    sb.inject_linear_drift_ppm_per_read = knobs.inject_linear_drift_ppm_per_read;
                    sb.inject_outlier_every_n = knobs.inject_outlier_every_n;
                    sb.calibrator.cal_switch_enabled = knobs.cal_switch_enabled;
                }
                self.log(
                    LogLevel::Info,
                    format!(
                        "Updated SimBench: fast_settle={}, cal_switch={}, temp={:.1} C, drift={:+.2} ppm/rd",
                        knobs.fast_settle,
                        knobs.cal_switch_enabled,
                        knobs.ambient_temp_c,
                        knobs.inject_linear_drift_ppm_per_read
                    ),
                );
            }
            EngineCommand::ConnectAndPoll { config } => {
                self.last_calibrator_ep = Some(config.calibrator_endpoint.clone());
                self.last_config = config.clone();

                let mut fluke_desc = None;
                match self.hub.open_session(
                    "fluke5700",
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                ) {
                    Ok(sess) => {
                        let mut fluke = Fluke5700Driver::new(sess);
                        match fluke.identify() {
                            Ok(st) => {
                                fluke_desc = Some(format!(
                                    "{} SN {} (FW {})",
                                    crate::protocol::model_display_str(st.model),
                                    st.serial,
                                    st.firmware
                                ));
                                let _ = fluke.query_options();
                                let _ = fluke.snapshot_metadata();
                                let _ = fluke.drain_faults();
                                if let Some(state) = fluke.live_state() {
                                    let _ = self
                                        .ev_tx
                                        .send(EngineEvent::CalibratorState(state.clone()));
                                }
                            }
                            Err(e) => self.emit_error("Calibrator identify", e.to_string()),
                        }
                    }
                    Err(e) => self.emit_error("Calibrator connect", e.to_string()),
                }

                let mut meter_desc = None;
                match self.hub.open_session(
                    "hp3458a",
                    config.meter_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                ) {
                    Ok(sess) => {
                        let mut meter = Hp3458ADriver::new(sess);
                        match meter.identify() {
                            Ok((id, rev)) => {
                                meter_desc = Some(format!("{id} (REV {rev})"));
                                let _ = meter.drain_errors();
                                let _ = meter.query_temp_c();
                                let _ = self
                                    .ev_tx
                                    .send(EngineEvent::MeterState(meter.live_state().clone()));
                            }
                            Err(e) => self.emit_error("HP 3458A identify", e.to_string()),
                        }
                        meter.release_to_free_run();
                    }
                    Err(e) => self.emit_error("HP 3458A connect", e.to_string()),
                }

                if let (Some(f), Some(m)) = (fluke_desc, meter_desc) {
                    self.log(LogLevel::Success, format!("Connected: {f} + {m}"));
                }
            }
            EngineCommand::DisconnectBench { config } => {
                if let Ok(sess) = self.hub.open_session(
                    "fluke5700",
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                ) {
                    let mut fluke = Fluke5700Driver::new(sess);
                    let _ = fluke.disconnect_local();
                }
                if let Ok(sess) = self.hub.open_session(
                    "hp3458a",
                    config.meter_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                ) {
                    let mut meter = Hp3458ADriver::new(sess);
                    let _ = meter.disconnect_local();
                }
                self.hub.close_pooled_connections();
                let _ = self.ev_tx.send(EngineEvent::BenchDisconnected);
                self.log(
                    LogLevel::Info,
                    "Disconnected bench instruments (STBY, TARM AUTO, IEEE-488 GTL local control restored)"
                        .to_string(),
                );
            }
            EngineCommand::ManualReadOnlyQuery {
                config,
                target_is_meter,
                query,
            } => {
                let label = if target_is_meter {
                    "HP 3458A"
                } else {
                    "Fluke 5700/5720A"
                };
                let ep = if target_is_meter {
                    config.meter_endpoint.clone()
                } else {
                    config.calibrator_endpoint.clone()
                };
                self.execute_manual_endpoint_query(ep, label.to_string(), target_is_meter, query);
            }
            EngineCommand::ManualEndpointQuery {
                endpoint,
                label,
                is_3458a,
                query,
            } => {
                self.execute_manual_endpoint_query(endpoint, label, is_3458a, query);
            }
            EngineCommand::CaptureCalibratorBackup { config } => {
                self.last_config = config.clone();
                self.emit_phase(None, "Capturing 5700/5720A CAL_CLST? backup...", 0.2, true);
                match self.hub.open_session(
                    "fluke5700",
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                ) {
                    Ok(sess) => {
                        let mut fluke = Fluke5700Driver::new(sess);
                        match vault::capture_calibrator_backup(&mut fluke, &config.output_dir) {
                            Ok((path, manifest)) => {
                                let active_vs_prev_diff =
                                    vault::diff_manifest_active_vs_prev(&manifest);
                                let active_vs_default_diff =
                                    vault::diff_manifest_active_vs_rom_defaults(&manifest);
                                self.log(
                                    LogLevel::Success,
                                    format!(
                                        "Saved SHA-256 verified calibrator backup ({} constants) -> {}",
                                        manifest.active_constants.len(),
                                        path.display()
                                    ),
                                );
                                let _ = self.ev_tx.send(EngineEvent::CalibratorBackupSaved {
                                    path,
                                    manifest,
                                    active_vs_prev_diff,
                                    active_vs_default_diff,
                                });
                            }
                            Err(e) => self.emit_error("Calibrator backup", e.to_string()),
                        }
                    }
                    Err(e) => self.emit_error("Calibrator open", e.to_string()),
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::CaptureMeter3458ABackup {
                config,
                include_u132_nvram,
            } => {
                self.last_config = config.clone();
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = Some(config.meter_endpoint.clone());
                }
                let bus_lock = self.hub.bus_lock_for(&config.meter_endpoint);
                let _bus_guard = bus_lock.lock();
                match self.hub.open_session(
                    "hp3458a",
                    config.meter_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                ) {
                    Ok(sess) => {
                        let mut meter = Hp3458ADriver::new(sess);
                        let ev_tx = self.ev_tx.clone();
                        let on_progress = move |current: usize, total: usize| {
                            if current % 64 == 0 || current == total {
                                let _ = ev_tx.send(EngineEvent::PhaseStatus {
                                    phase: None,
                                    step_title: format!(
                                        "Dumping HP 3458A U132 NVRAM ({current}/{total} bytes)"
                                    ),
                                    progress_0_to_1: current as f32 / (total.max(1) as f32),
                                    running: true,
                                });
                            }
                        };
                        match vault::capture_meter_3458a_backup(
                            &mut meter,
                            &config.output_dir,
                            include_u132_nvram,
                            on_progress,
                        ) {
                            Ok((json_path, nvram_bin_path, backup)) => {
                                self.log(
                                    LogLevel::Success,
                                    format!(
                                        "Saved HP 3458A backup ({} constants) -> {}",
                                        backup.constants.len(),
                                        json_path.display()
                                    ),
                                );
                                let _ = self.ev_tx.send(EngineEvent::MeterBackupSaved {
                                    json_path,
                                    nvram_bin_path,
                                    backup,
                                });
                            }
                            Err(e) => self.emit_error("HP 3458A backup", e.to_string()),
                        }
                        meter.release_to_free_run();
                    }
                    Err(e) => self.emit_error("HP 3458A open", e.to_string()),
                }
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = None;
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::ResetRangeConstants { config } => {
                self.last_config = config.clone();
                match self.hub.open_session(
                    "fluke5700",
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::CalibrationUnlocked {
                        allow_hv_above_100v: false,
                        allow_wizard_cco: false,
                    },
                ) {
                    Ok(sess) => {
                        let mut fluke = Fluke5700Driver::new(sess);
                        match vault::capture_calibrator_backup(&mut fluke, &config.output_dir) {
                            Ok((path, manifest)) => {
                                let _ = self.ev_tx.send(EngineEvent::CalibratorBackupSaved {
                                    path,
                                    active_vs_prev_diff: vault::diff_manifest_active_vs_prev(
                                        &manifest,
                                    ),
                                    active_vs_default_diff:
                                        vault::diff_manifest_active_vs_rom_defaults(&manifest),
                                    manifest,
                                });
                                match fluke.format_range_constants() {
                                    Ok(()) => {
                                        let _ = fluke.snapshot_metadata();
                                        if let Some(st) = fluke.live_state() {
                                            let _ = self
                                                .ev_tx
                                                .send(EngineEvent::CalibratorState(st.clone()));
                                        }
                                        self.log(
                                            LogLevel::Success,
                                            "Reset TW1..TW60 range multipliers to 1.0 via FORMAT RNG"
                                                .into(),
                                        );
                                    }
                                    Err(e) => self.emit_error("FORMAT RNG", e.to_string()),
                                }
                            }
                            Err(e) => self.emit_error(
                                "Pre-reset backup failed; FORMAT RNG aborted",
                                e.to_string(),
                            ),
                        }
                    }
                    Err(e) => self.emit_error("Calibrator open", e.to_string()),
                }
            }
            EngineCommand::RestoreCalibratorBackup {
                config,
                backup_path,
                range_tweaks_only,
                force_cross_serial,
            } => {
                self.last_config = config.clone();
                match vault::load_calibrator_backup(&backup_path) {
                    Ok(manifest) => {
                        let is_sim =
                            matches!(config.calibrator_endpoint, EndpointConfig::Simulated { .. });
                        match self.hub.open_session(
                            "fluke5700",
                            config.calibrator_endpoint.clone(),
                            WriteGateMode::CalibrationUnlocked {
                                allow_hv_above_100v: false,
                                allow_wizard_cco: true,
                            },
                        ) {
                            Ok(sess) => {
                                let mut fluke = Fluke5700Driver::new(sess);
                                let ev_tx = self.ev_tx.clone();
                                let on_progress = move |idx: usize, total: usize, name: &str| {
                                    if idx % 10 == 0 || idx == total {
                                        let _ = ev_tx.send(EngineEvent::PhaseStatus {
                                            phase: None,
                                            step_title: format!(
                                                "Restoring constant {name} ({idx}/{total})"
                                            ),
                                            progress_0_to_1: idx as f32 / (total.max(1) as f32),
                                            running: true,
                                        });
                                    }
                                };
                                match vault::restore_calibrator_backup_guarded(
                                    &mut fluke,
                                    &manifest,
                                    &config.output_dir,
                                    is_sim,
                                    range_tweaks_only,
                                    force_cross_serial,
                                    on_progress,
                                ) {
                                    Ok(summary) => {
                                        self.log(
                                            LogLevel::Success,
                                            format!(
                                                "Guarded SETCCO restore complete: {} written / {} inspected (WIZARD relocked: {})",
                                                summary.constants_written,
                                                summary.constants_inspected,
                                                summary.wizard_relocked
                                            ),
                                        );
                                        let _ =
                                            self.ev_tx.send(EngineEvent::RestoreCompleted(summary));
                                    }
                                    Err(e) => self.emit_error("Guarded restore", e.to_string()),
                                }
                            }
                            Err(e) => self.emit_error("Calibrator open", e.to_string()),
                        }
                    }
                    Err(e) => self.emit_error("Backup load/integrity", e.to_string()),
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::DiffBackups {
                left_path,
                right_path,
            } => match vault::load_calibrator_backup(&left_path) {
                Ok(left) => {
                    let left_lbl = format!("{} ({})", left.serial, left_path.display());
                    let diff_res = match right_path {
                        Some(rp) => vault::load_calibrator_backup(&rp).map(|right| {
                            let right_lbl = format!("{} ({})", right.serial, rp.display());
                            vault::diff_constant_maps(
                                &left_lbl,
                                &left.active_constants,
                                &right_lbl,
                                &right.active_constants,
                            )
                        }),
                        None => Ok(vault::diff_manifest_active_vs_rom_defaults(&left)),
                    };
                    match diff_res {
                        Ok(diff) => {
                            let _ = self.ev_tx.send(EngineEvent::VaultDiffReady(diff));
                        }
                        Err(e) => self.emit_error("Diff right backup", e.to_string()),
                    }
                }
                Err(e) => self.emit_error("Diff left backup", e.to_string()),
            },
            EngineCommand::GeneratePdfReport {
                results,
                config,
                calibrator_id,
                meter_id,
                output_path,
            } => {
                match report::generate_pdf_report(
                    &results,
                    &config,
                    &calibrator_id,
                    &meter_id,
                    &output_path,
                ) {
                    Ok(()) => {
                        self.log(
                            LogLevel::Success,
                            format!("Generated PDF report -> {}", output_path.display()),
                        );
                        let _ = self
                            .ev_tx
                            .send(EngineEvent::ReportGenerated { path: output_path });
                    }
                    Err(e) => self.emit_error("PDF generation", e.to_string()),
                }
            }
            EngineCommand::ExportCsvJson {
                results,
                csv_path,
                json_path,
            } => {
                if let Err(e) = report::export_results_csv(&results, &csv_path) {
                    self.emit_error("CSV export", e.to_string());
                    return;
                }
                if let Err(e) = report::export_results_json(&results, &self.last_config, &json_path)
                {
                    self.emit_error("JSON export", e.to_string());
                    return;
                }
                self.log(
                    LogLevel::Success,
                    format!(
                        "Exported CSV ({}) & JSON ({})",
                        csv_path.display(),
                        json_path.display()
                    ),
                );
                let _ = self.ev_tx.send(EngineEvent::ExportCompleted {
                    csv_path,
                    json_path,
                });
            }
            EngineCommand::StartCampaign { config, phases } => {
                self.last_calibrator_ep = Some(config.calibrator_endpoint.clone());
                self.last_config = config.clone();
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = Some(config.meter_endpoint.clone());
                }
                let res = self.run_campaign(config, phases);
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = None;
                }
                let (aborted, summary) = match res {
                    Ok(msg) => (false, msg),
                    Err(CampaignAbort::EmergencyStop) => (
                        true,
                        "Emergency STANDBY (STBY) executed — campaign halted safely".to_string(),
                    ),
                    Err(CampaignAbort::GateAborted) => (
                        true,
                        "Campaign aborted by operator at confirmation gate (STBY)".to_string(),
                    ),
                    Err(CampaignAbort::Error(e)) => {
                        self.emit_error("Campaign error", e.clone());
                        (true, format!("Campaign stopped on error: {e}"))
                    }
                };
                self.log(
                    if aborted {
                        LogLevel::Warn
                    } else {
                        LogLevel::Success
                    },
                    summary.clone(),
                );
                let _ = self
                    .ev_tx
                    .send(EngineEvent::CampaignFinished { aborted, summary });
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::EmergencyStandby => {
                if let Some(ep) = &self.last_calibrator_ep {
                    let bus_lock = self.hub.bus_lock_for(ep);
                    let _bus_guard = bus_lock.try_lock_for(Duration::from_secs(2));
                    if let Ok(mut sess) =
                        self.hub
                            .open_session("fluke5700", ep.clone(), WriteGateMode::ReadOnly)
                    {
                        if sess.is_desync_suspected() {
                            let _ = sess.clear();
                        }
                        let _ = sess.write("STBY", Duration::from_secs(2));
                    }
                }
                self.log(LogLevel::Warn, "Emergency STANDBY (STBY) executed".into());
            }
            _ => {}
        }
    }

    fn run_campaign(
        &mut self,
        config: RunConfiguration,
        phases: Vec<CalibrationPhase>,
    ) -> Result<String, CampaignAbort> {
        let is_both_sim = matches!(config.calibrator_endpoint, EndpointConfig::Simulated { .. })
            && matches!(config.meter_endpoint, EndpointConfig::Simulated { .. });

        let needs_unlock = phases.iter().any(|p| {
            matches!(
                p,
                CalibrationPhase::ZeroCalibration
                    | CalibrationPhase::ExternalArtifactCal
                    | CalibrationPhase::WidebandAndBoostCal
            ) || (*p == CalibrationPhase::RangeAdjustment && config.perform_adjustment)
        });
        let cal_gate = if needs_unlock {
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_100v: config.allow_hv_above_100v,
                allow_wizard_cco: false,
            }
        } else {
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: config.allow_hv_above_100v,
            }
        };

        let mut fluke = Fluke5700Driver::new(
            self.hub
                .open_session("fluke5700", config.calibrator_endpoint.clone(), cal_gate)
                .map_err(|e| CampaignAbort::Error(e.to_string()))?,
        );
        let mut meter = Hp3458ADriver::new(
            self.hub
                .open_session(
                    "hp3458a",
                    config.meter_endpoint.clone(),
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: config.allow_hv_above_100v,
                    },
                )
                .map_err(|e| CampaignAbort::Error(e.to_string()))?,
        );

        let result = self.execute_phases(&mut fluke, &mut meter, &config, &phases, is_both_sim);

        // Unconditional safety guarantee: always return calibrator to STBY and restore 3458A live front-panel run.
        let _ = fluke.standby();
        meter.release_to_free_run();
        if let Some(st) = fluke.live_state() {
            let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
        }

        result
    }

    fn execute_phases(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut Hp3458ADriver,
        config: &RunConfiguration,
        phases: &[CalibrationPhase],
        is_both_sim: bool,
    ) -> Result<String, CampaignAbort> {
        fluke
            .standby()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        fluke
            .identify()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        let opts = fluke
            .query_options()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        let _ = fluke.snapshot_metadata();
        let _ = fluke.drain_faults();
        if let Some(st) = fluke.live_state() {
            let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
        }

        meter
            .identify()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        meter
            .initialize_for_metrology(config.nplc)
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        meter
            .query_temp_c()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        let _ = self
            .ev_tx
            .send(EngineEvent::MeterState(meter.live_state().clone()));

        self.active_wiring = None;
        self.active_campaign_harness = config.cable_harness;
        let mut point_counter = 0usize;
        let auto_gate = is_both_sim && config.auto_confirm_gates_in_sim;

        for (p_idx, &phase) in phases.iter().enumerate() {
            self.check_abort(fluke)?;
            let base_prog = p_idx as f32 / (phases.len().max(1) as f32);

            match phase {
                CalibrationPhase::PreflightAndBackup => {
                    self.emit_phase(
                        Some(phase),
                        "Phase 0: Preflight, HP 3458A Temp/ACAL & Mandatory Backup",
                        base_prog,
                        true,
                    );
                    if meter.live_state().acal_recommended() {
                        let cur = meter.live_state().internal_temp_c.unwrap_or(0.0);
                        let last = meter.live_state().last_acal_temp_c;
                        match self.await_operator_gate(
                            fluke,
                            OperatorGate::AcalRecommended {
                                current_temp_c: cur,
                                last_acal_temp_c: last,
                            },
                            auto_gate,
                        )? {
                            GateDecision::RunAcalThenProceed => {
                                self.emit_phase(
                                    Some(phase),
                                    "Running HP 3458A ACAL ALL (~11 min on hardware)...",
                                    base_prog + 0.05,
                                    true,
                                );
                                meter
                                    .run_acal(AcalKind::All)
                                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                                let _ = self
                                    .ev_tx
                                    .send(EngineEvent::MeterState(meter.live_state().clone()));
                            }
                            GateDecision::AbortToStandby => {
                                return Err(CampaignAbort::GateAborted);
                            }
                            GateDecision::Proceed
                            | GateDecision::ProceedWithHarness(_)
                            | GateDecision::SkipStep => {}
                        }
                    }

                    let (path, manifest) =
                        vault::capture_calibrator_backup(fluke, &config.output_dir)
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    let active_vs_prev_diff = vault::diff_manifest_active_vs_prev(&manifest);
                    let active_vs_default_diff =
                        vault::diff_manifest_active_vs_rom_defaults(&manifest);
                    self.log(
                        LogLevel::Success,
                        format!(
                            "Mandatory pre-campaign backup saved ({} constants): {}",
                            manifest.active_constants.len(),
                            path.display()
                        ),
                    );
                    let _ = self.ev_tx.send(EngineEvent::CalibratorBackupSaved {
                        path,
                        manifest,
                        active_vs_prev_diff,
                        active_vs_default_diff,
                    });
                }
                CalibrationPhase::ZeroCalibration => {
                    self.emit_phase(
                        Some(phase),
                        "Phase 1: Internal Zero Calibration (CAL_ZERO)",
                        base_prog,
                        true,
                    );
                    if self.require_wiring(fluke, WiringGroup::OpenTerminals, auto_gate)?
                        == GateDecision::Proceed
                    {
                        fluke
                            .set_cal_temp(config.ambient_temp_c)
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                        fluke
                            .run_zero_cal()
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                        let _ = fluke.snapshot_metadata();
                        if let Some(st) = fluke.live_state() {
                            let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                        }
                        self.log(LogLevel::Success, "CAL_ZERO completed cleanly".into());
                    }
                }
                CalibrationPhase::ExternalArtifactCal => {
                    self.emit_phase(
                        Some(phase),
                        "Phase 2: External Artifact Calibration (+10V, -10V, 10kOhm, 1Ohm)",
                        base_prog,
                        true,
                    );
                    fluke
                        .set_cal_temp(config.ambient_temp_c)
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;

                    if self.require_wiring(
                        fluke,
                        WiringGroup::Artifact10V {
                            reversed_polarity: false,
                        },
                        auto_gate,
                    )? == GateDecision::Proceed
                    {
                        fluke
                            .run_artifact_ref_step(config.artifact_10v_pos, "V")
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }
                    if self.require_wiring(
                        fluke,
                        WiringGroup::Artifact10V {
                            reversed_polarity: true,
                        },
                        auto_gate,
                    )? == GateDecision::Proceed
                    {
                        fluke
                            .run_artifact_ref_step(config.artifact_10v_neg, "V")
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }
                    if self.require_wiring(
                        fluke,
                        WiringGroup::ArtifactResistance4W {
                            nominal_ohms: 10_000,
                        },
                        auto_gate,
                    )? == GateDecision::Proceed
                    {
                        fluke
                            .run_artifact_ref_step(config.artifact_10k_ohm, "OHM")
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }
                    if self.require_wiring(
                        fluke,
                        WiringGroup::ArtifactResistance4W { nominal_ohms: 1 },
                        auto_gate,
                    )? == GateDecision::Proceed
                    {
                        fluke
                            .run_artifact_ref_step(config.artifact_1_ohm, "OHM")
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }

                    if self.require_wiring(fluke, WiringGroup::OpenTerminals, auto_gate)?
                        == GateDecision::Proceed
                    {
                        self.emit_phase(
                            Some(phase),
                            "Phase 2.5: Internal Self-Calibration Transfer (CAL_ADJ)...",
                            base_prog + 0.08,
                            true,
                        );
                        fluke
                            .run_cal_adj()
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }

                    let shift_report = fluke
                        .read_cal_shifts(true)
                        .unwrap_or_else(|e| format!("(CAL_RPT? CHECK unavailable: {e})"));
                    match self.await_operator_gate(
                        fluke,
                        OperatorGate::ConfirmCalStore { shift_report },
                        auto_gate,
                    )? {
                        GateDecision::Proceed | GateDecision::ProceedWithHarness(_) => {
                            fluke
                                .commit_cal_store()
                                .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                            self.log(
                                LogLevel::Success,
                                "CAL_STORE committed to EEPROM (note: TW1..TW60 reset to 1.0; run Range Adjustment next)"
                                    .into(),
                            );
                        }
                        GateDecision::AbortToStandby => return Err(CampaignAbort::GateAborted),
                        GateDecision::SkipStep | GateDecision::RunAcalThenProceed => {
                            self.log(
                                LogLevel::Warn,
                                "Skipped CAL_STORE commit (EEPROM unchanged)".into(),
                            );
                        }
                    }
                }
                CalibrationPhase::WidebandAndBoostCal => {
                    self.emit_phase(
                        Some(phase),
                        "Phase 3: Checking Wideband (-03) & 5725A Amplifier Options",
                        base_prog,
                        true,
                    );
                    let has_wb = opts
                        .iter()
                        .any(|o| o.to_ascii_uppercase().contains("03") || o.contains("WB"));
                    let has_5725 = opts.iter().any(|o| o.contains("5725"));
                    self.log(
                        LogLevel::Info,
                        format!(
                            "Option inventory: Wideband={has_wb}, 5725A={has_5725} (use thermal transfer standard 5790A for RF wideband flatness)"
                        ),
                    );
                }
                CalibrationPhase::RangeAdjustment => {
                    self.run_range_adjustment_points(
                        fluke,
                        meter,
                        config,
                        is_both_sim,
                        auto_gate,
                        &mut point_counter,
                    )?;
                }
                CalibrationPhase::PerformanceVerification => {
                    self.run_performance_verification_points(
                        fluke,
                        meter,
                        config,
                        is_both_sim,
                        auto_gate,
                        &mut point_counter,
                    )?;
                }
            }
        }

        Ok(format!(
            "Campaign completed cleanly ({} measurement points processed, calibrator in STBY)",
            point_counter
        ))
    }

    fn run_range_adjustment_points(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut Hp3458ADriver,
        config: &RunConfiguration,
        is_both_sim: bool,
        auto_gate: bool,
        point_counter: &mut usize,
    ) -> Result<(), CampaignAbort> {
        let pts: Vec<_> = manual_specs::RANGE_ADJUST_POINTS
            .iter()
            .filter(|pt| {
                config
                    .enabled_functions
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(pt.function))
            })
            .collect();

        let total = pts.len().max(1);
        for (i, pt) in pts.into_iter().enumerate() {
            self.check_abort(fluke)?;
            self.emit_phase(
                Some(CalibrationPhase::RangeAdjustment),
                &format!(
                    "Range {}: {} ({} {}) [{}/{}]",
                    if config.perform_adjustment {
                        "Adjust"
                    } else {
                        "Check"
                    },
                    pt.range_token,
                    pt.cal_value,
                    pt.unit,
                    i + 1,
                    total
                ),
                i as f32 / (total as f32),
                true,
            );

            let is_hv_pt = pt.requires_hv_unlock
                || ((pt.function == "DCV" || pt.function == "ACV") && pt.cal_value.abs() > 100.0);
            if is_hv_pt && !config.allow_hv_above_100v {
                self.log(
                    LogLevel::Warn,
                    format!(
                        "Skipped HV range `{}` ({} V): `allow_hv_above_100v` is locked",
                        pt.range_token, pt.cal_value
                    ),
                );
                continue;
            }
            if let Err(reason) =
                validate_point_against_3458a_specs(pt.function, pt.cal_value, None, pt.freq_hz)
            {
                self.log(
                    LogLevel::Warn,
                    format!(
                        "Skipped `{}` ({} {}): {reason}",
                        pt.range_token, pt.cal_value, pt.unit
                    ),
                );
                continue;
            }
            if (pt.function == "DCI" || pt.function == "ACI")
                && pt.cal_value.abs() > HP3458A_MAX_DIRECT_AMPS
                && config.external_shunt_ohms.is_none()
            {
                self.log(
                    LogLevel::Warn,
                    format!(
                        "Skipped `{}` ({} A): exceeds HP 3458A 1.05 A direct terminal limit (configure External Shunt)",
                        pt.range_token, pt.cal_value
                    ),
                );
                continue;
            }
            let active_shunt_ohms = validate_current_shunt_for_3458a(
                pt.function,
                pt.cal_value,
                pt.freq_hz,
                config.external_shunt_ohms,
            )
            .map_err(CampaignAbort::Error)?;

            fluke
                .standby()
                .map_err(|e| CampaignAbort::Error(e.to_string()))?;

            let req_group = required_dmm_wiring_group(
                self.active_campaign_harness,
                pt.function,
                pt.cal_value.abs(),
                active_shunt_ohms,
            );
            if self.require_wiring(fluke, req_group, auto_gate)? == GateDecision::SkipStep {
                continue;
            }

            let cal_func = match pt.function {
                "DCV" => CalFunction::DcVolts,
                "ACV" => CalFunction::AcVolts,
                "DCI" => CalFunction::DcCurrent,
                "ACI" => CalFunction::AcCurrent,
                "OHM" if pt.requires_ext_sense => CalFunction::Resistance4W,
                "OHM" => CalFunction::Resistance2W,
                _ => CalFunction::DcVolts,
            };

            let pt_freq = (pt.freq_hz > 0.0).then_some(pt.freq_hz);
            let scale = if let Some(r_shunt) = active_shunt_ohms {
                let v_func = if pt.function == "DCI" {
                    CalFunction::DcVolts
                } else {
                    CalFunction::AcVolts
                };
                meter
                    .configure_measurement_with_freq(v_func, pt.cal_value.abs() * r_shunt, pt_freq)
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                1.0 / r_shunt
            } else {
                meter
                    .configure_measurement_with_freq(cal_func, pt.cal_value, pt_freq)
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                1.0
            };

            let stored_val = if config.perform_adjustment {
                let unit_arg = if pt.function == "OHM" { "" } else { pt.unit };
                fluke
                    .begin_range_cal(
                        pt.range_token,
                        pt.cal_value,
                        unit_arg,
                        pt.requires_ext_sense,
                    )
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?
            } else {
                let st = fluke
                    .program_and_verify_output(
                        cal_func,
                        pt.cal_value,
                        pt.freq_hz,
                        pt.requires_ext_sense,
                        pt.cal_value.abs() <= 2.2 && (pt.function == "DCI" || pt.function == "ACI"),
                        false,
                    )
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                fluke
                    .operate()
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                st.output_value
            };

            if let Some(st) = fluke.live_state() {
                let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
            }

            let ref_nominal = if pt.function == "OHM" {
                stored_val
            } else {
                pt.cal_value
            };
            let spec_ppm = fluke
                .query_live_uncert(ref_nominal)
                .map(|u| u.ppm)
                .unwrap_or_else(|_| pt.total_spec_24h_ppm())
                .max(1e-6);
            let ref_uncert_ppm = manual_specs::meter_3458a_uncertainty_ppm(
                pt.function,
                ref_nominal,
                config.ref_spec_interval,
                config.meter_has_opt002,
                None,
            );
            let tur = ref_uncert_ppm.and_then(|ru| manual_specs::compute_tur(spec_ppm, ru));

            let eff_settle = if is_both_sim && config.sim_fast_settle {
                0.02
            } else {
                pt.settle_secs
            };
            self.wait_with_countdown_and_abort(fluke, pt.range_token, eff_settle)?;

            let point_label = if pt.freq_hz > 0.0 {
                format!("{} {} @ {:.0} Hz", pt.cal_value, pt.unit, pt.freq_hz)
            } else {
                format!("{} {}", pt.cal_value, pt.unit)
            };

            let pre_readings = self.acquire_streaming_burst(
                fluke,
                meter,
                config.readings_per_point,
                config.nplc,
                scale,
                &point_label,
                pt.function,
                SampleStage::Pre,
                ref_nominal,
                spec_ppm,
                tur,
            )?;

            let pre_stats = SampleBurstStats::compute(ref_nominal, pre_readings);
            let pct_pre = (pre_stats.mean_ppm / spec_ppm) * 100.0;
            let pre_grade = SpecGrade::from_pct_of_spec(pct_pre);

            let mut post_stats = None;
            let mut post_grade = None;
            let mut pct_of_spec_post = None;
            let mut applied_adjustment = None;

            if config.perform_adjustment {
                if pre_stats.readings.is_empty() || !pre_stats.mean.is_finite() {
                    let _ = fluke.standby();
                    return Err(CampaignAbort::Error(format!(
                        "Refused range trim on `{}`: invalid HP 3458A burst statistics",
                        pt.range_token
                    )));
                }
                let delta = if pt.function == "OHM" {
                    pre_stats.mean - stored_val
                } else {
                    pt.cal_value - pre_stats.mean
                };
                let rel_err = if ref_nominal.abs() > 0.0 {
                    delta.abs() / ref_nominal.abs()
                } else {
                    f64::INFINITY
                };
                if !delta.is_finite() || rel_err > MAX_RANGE_TRIM_REL_FRACTION {
                    let _ = fluke.standby();
                    return Err(CampaignAbort::Error(format!(
                        "Refused unsafe closed-loop range trim on `{}`: measured {:.6e} vs nominal {:.6e} ({:.2}% discrepancy exceeds {:.1}% open-lead safety window; EEPROM untouched)",
                        pt.range_token,
                        pre_stats.mean,
                        ref_nominal,
                        rel_err * 100.0,
                        MAX_RANGE_TRIM_REL_FRACTION * 100.0
                    )));
                }
                fluke
                    .apply_range_cal_adjustment(delta, true)
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                applied_adjustment = Some(delta);

                let post_ref_nominal = if pt.function == "OHM" {
                    fluke
                        .snapshot_metadata()
                        .map(|m| m.output_value)
                        .unwrap_or(stored_val)
                } else {
                    pt.cal_value
                };

                self.wait_with_countdown_and_abort(fluke, pt.range_token, eff_settle * 0.5)?;

                let post_readings = self.acquire_streaming_burst(
                    fluke,
                    meter,
                    config.readings_per_point,
                    config.nplc,
                    scale,
                    &point_label,
                    pt.function,
                    SampleStage::Post,
                    post_ref_nominal,
                    spec_ppm,
                    tur,
                )?;
                let ps = SampleBurstStats::compute(post_ref_nominal, post_readings);
                let pct_post = (ps.mean_ppm / spec_ppm) * 100.0;
                post_grade = Some(SpecGrade::from_pct_of_spec(pct_post));
                pct_of_spec_post = Some(pct_post);
                post_stats = Some(ps);
            }

            fluke
                .standby()
                .map_err(|e| CampaignAbort::Error(e.to_string()))?;
            if let Some(st) = fluke.live_state() {
                let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
            }

            let idx = *point_counter;
            *point_counter += 1;
            let _ = self
                .ev_tx
                .send(EngineEvent::PointCompleted(RangePointResult {
                    index: idx,
                    completed_at: Utc::now(),
                    phase: CalibrationPhase::RangeAdjustment,
                    function: pt.function.to_string(),
                    range_token: pt.range_token.to_string(),
                    point_label,
                    nominal: pt.cal_value,
                    unit: pt.unit.to_string(),
                    freq_hz: pt.freq_hz,
                    spec_ppm,
                    ref_uncert_ppm,
                    tur,
                    pre_stats,
                    post_stats,
                    applied_adjustment,
                    pre_grade,
                    post_grade,
                    pct_of_spec_pre: pct_pre,
                    pct_of_spec_post,
                    notes: String::new(),
                }));
        }

        Ok(())
    }

    fn run_performance_verification_points(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut Hp3458ADriver,
        config: &RunConfiguration,
        is_both_sim: bool,
        auto_gate: bool,
        point_counter: &mut usize,
    ) -> Result<(), CampaignAbort> {
        let mut table_plan: Vec<(&'static str, &'static str, &'static [ManualVerificationRow])> =
            Vec::new();
        for f in &config.enabled_functions {
            match f.trim().to_ascii_uppercase().as_str() {
                "OHM" => table_plan.push(("OHM", "OHM", manual_specs::OHM_3_16)),
                "DCV" => table_plan.push(("DCV", "V", manual_specs::DCV_3_18)),
                "DCI" => table_plan.push(("DCI", "A", manual_specs::DCI_3_20)),
                "ACV" => table_plan.push(("ACV", "V", manual_specs::ACV_3_23)),
                _ => {}
            }
        }

        let total_rows: usize = table_plan
            .iter()
            .map(|(_, _, t)| t.len())
            .sum::<usize>()
            .max(1);
        let mut seen_rows = 0usize;

        for (func_code, unit_str, rows) in table_plan {
            for row in rows {
                seen_rows += 1;
                self.check_abort(fluke)?;

                if row.nominal == 0.0 {
                    continue;
                }
                let max_row_mag = row
                    .nominal
                    .abs()
                    .max(row.range_lock_from.map(f64::abs).unwrap_or(0.0));
                let is_hv = (func_code == "DCV" || func_code == "ACV") && max_row_mag > 100.0;
                if is_hv && !config.allow_hv_above_100v {
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "Verification: skipped HV row {} {} ({}) — HV lock active",
                            row.nominal, unit_str, row.range_token
                        ),
                    );
                    continue;
                }
                if let Err(reason) = validate_point_against_3458a_specs(
                    func_code,
                    row.nominal,
                    row.range_lock_from,
                    row.freq_hz,
                ) {
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "Verification: skipped {} {} @ {:.0} Hz ({}): {reason}",
                            row.nominal, unit_str, row.freq_hz, row.range_token
                        ),
                    );
                    continue;
                }
                if func_code == "DCI"
                    && row.nominal.abs() > HP3458A_MAX_DIRECT_AMPS
                    && config.external_shunt_ohms.is_none()
                {
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "Verification: skipped {} A ({}) — exceeds HP 3458A 1.05 A direct limit",
                            row.nominal, row.range_token
                        ),
                    );
                    continue;
                }
                let active_shunt_ohms = validate_current_shunt_for_3458a(
                    func_code,
                    row.nominal,
                    row.freq_hz,
                    config.external_shunt_ohms,
                )
                .map_err(CampaignAbort::Error)?;

                fluke
                    .standby()
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;

                let req_group = required_dmm_wiring_group(
                    self.active_campaign_harness,
                    func_code,
                    max_row_mag,
                    active_shunt_ohms,
                );
                if self.require_wiring(fluke, req_group, auto_gate)? == GateDecision::SkipStep {
                    continue;
                }

                let ext_sense = func_code == "OHM" && row.nominal < 50e6;
                let cal_func = match func_code {
                    "DCV" => CalFunction::DcVolts,
                    "ACV" => CalFunction::AcVolts,
                    "DCI" => CalFunction::DcCurrent,
                    "OHM" if ext_sense => CalFunction::Resistance4W,
                    _ => CalFunction::Resistance2W,
                };

                let point_label = if row.freq_hz > 0.0 {
                    format!("{} {} @ {:.0} Hz", row.nominal, unit_str, row.freq_hz)
                } else if row.range_lock_from.is_some() {
                    format!("{} {} (Locked {})", row.nominal, unit_str, row.range_token)
                } else {
                    format!("{} {}", row.nominal, unit_str)
                };

                self.emit_phase(
                    Some(CalibrationPhase::PerformanceVerification),
                    &format!("Verify {func_code}: {point_label} [{seen_rows}/{total_rows}]"),
                    seen_rows as f32 / (total_rows as f32),
                    true,
                );

                let fixed_meter_range = row
                    .range_lock_from
                    .and_then(|v| manual_specs::meter_3458a_range_for(func_code, v));
                let row_freq = (row.freq_hz > 0.0).then_some(row.freq_hz);
                let scale = if let Some(r_shunt) = active_shunt_ohms {
                    meter
                        .configure_measurement_with_freq(
                            CalFunction::DcVolts,
                            row.nominal.abs() * r_shunt,
                            None,
                        )
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    1.0 / r_shunt
                } else {
                    meter
                        .configure_measurement_with_freq(
                            cal_func,
                            fixed_meter_range.unwrap_or(row.nominal),
                            row_freq,
                        )
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    1.0
                };

                let ref_nominal = if let Some(lock_val) = row.range_lock_from {
                    let _ = fluke
                        .program_and_verify_output(
                            cal_func,
                            lock_val,
                            row.freq_hz,
                            ext_sense,
                            func_code == "DCI",
                            true,
                        )
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    let step_cmd = format_out(row.nominal, unit_str, row.freq_hz);
                    fluke
                        .session_mut()
                        .write(&step_cmd, Duration::from_secs(2))
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    let faults = fluke
                        .drain_faults()
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    if !faults.is_empty() {
                        let _ = fluke.standby();
                        return Err(CampaignAbort::Error(format!(
                            "Faults stepping locked range: {faults:?}"
                        )));
                    }
                    let meta = fluke
                        .snapshot_metadata()
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    let val_tol = (row.nominal.abs() * 1e-3).max(1e-9);
                    if (meta.output_value - row.nominal).abs() > val_tol
                        || (meta.frequency_hz - row.freq_hz).abs() > 0.5
                    {
                        let _ = fluke.standby();
                        return Err(CampaignAbort::Error(format!(
                            "Readback mismatch stepping locked range: expected {} {} @ {} Hz, got {} {:?} @ {} Hz",
                            row.nominal,
                            unit_str,
                            row.freq_hz,
                            meta.output_value,
                            meta.output_unit,
                            meta.frequency_hz
                        )));
                    }
                    fluke
                        .operate()
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    row.nominal
                } else {
                    let st = fluke
                        .program_and_verify_output(
                            cal_func,
                            row.nominal,
                            row.freq_hz,
                            ext_sense,
                            func_code == "DCI",
                            false,
                        )
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    fluke
                        .operate()
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    if func_code == "OHM" {
                        st.output_value
                    } else {
                        row.nominal
                    }
                };

                if let Some(st) = fluke.live_state() {
                    let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                }

                let spec_ppm = fluke
                    .query_live_uncert(ref_nominal)
                    .map(|u| u.ppm)
                    .unwrap_or_else(|_| row.effective_spec_90d_ppm())
                    .max(1e-6);
                let ref_uncert_ppm = manual_specs::meter_3458a_uncertainty_ppm(
                    func_code,
                    ref_nominal,
                    config.ref_spec_interval,
                    config.meter_has_opt002,
                    fixed_meter_range,
                )
                .or(row.ref_spec_ppm);
                let tur = ref_uncert_ppm.and_then(|ru| manual_specs::compute_tur(spec_ppm, ru));

                let settle_secs = manual_specs::lookup_range_adjust_point(row.range_token)
                    .map(|p| p.settle_secs)
                    .unwrap_or(5.0);
                let eff_settle = if is_both_sim && config.sim_fast_settle {
                    0.02
                } else {
                    settle_secs
                };
                self.wait_with_countdown_and_abort(fluke, row.range_token, eff_settle)?;

                let readings = self.acquire_streaming_burst(
                    fluke,
                    meter,
                    config.readings_per_point,
                    config.nplc,
                    scale,
                    &point_label,
                    func_code,
                    SampleStage::Pre,
                    ref_nominal,
                    spec_ppm,
                    tur,
                )?;

                fluke
                    .standby()
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                if let Some(st) = fluke.live_state() {
                    let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                }

                let pre_stats = SampleBurstStats::compute(ref_nominal, readings);
                let pct_pre = (pre_stats.mean_ppm / spec_ppm) * 100.0;
                let pre_grade = SpecGrade::from_pct_of_spec(pct_pre);

                let mut notes = String::new();
                if let Some(n) = row.manual_note {
                    notes.push_str(n);
                }
                if let Some(en) = row.manual_errata_note {
                    if !notes.is_empty() {
                        notes.push_str(" | ");
                    }
                    notes.push_str(en);
                }

                let idx = *point_counter;
                *point_counter += 1;
                let _ = self
                    .ev_tx
                    .send(EngineEvent::PointCompleted(RangePointResult {
                        index: idx,
                        completed_at: Utc::now(),
                        phase: CalibrationPhase::PerformanceVerification,
                        function: func_code.to_string(),
                        range_token: row.range_token.to_string(),
                        point_label,
                        nominal: ref_nominal,
                        unit: unit_str.to_string(),
                        freq_hz: row.freq_hz,
                        spec_ppm,
                        ref_uncert_ppm,
                        tur,
                        pre_stats,
                        post_stats: None,
                        applied_adjustment: None,
                        pre_grade,
                        post_grade: None,
                        pct_of_spec_pre: pct_pre,
                        pct_of_spec_post: None,
                        notes,
                    }));
            }
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn acquire_streaming_burst(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut Hp3458ADriver,
        nreads: usize,
        nplc: f64,
        scale: f64,
        point_label: &str,
        func_code: &str,
        stage: SampleStage,
        ref_nominal: f64,
        spec_ppm: f64,
        tur: Option<f64>,
    ) -> Result<Vec<f64>, CampaignAbort> {
        let burst_start = Instant::now();
        let mut scaled_readings = Vec::with_capacity(nreads.max(1));
        let mut abort_seen = false;

        let res = meter.read_burst_streaming(nreads.max(1), nplc, |i, val, st| {
            if self.emergency_stop.load(Ordering::SeqCst) || self.check_abort_no_stby().is_err() {
                abort_seen = true;
                return;
            }
            let scaled_val = val * scale;
            scaled_readings.push(scaled_val);
            let err_ppm = if ref_nominal.abs() > 0.0 {
                ((scaled_val - ref_nominal) / ref_nominal) * 1e6
            } else {
                0.0
            };
            let _ = self.ev_tx.send(EngineEvent::LiveSample(LiveSampleEvent {
                point_label: point_label.to_string(),
                function: func_code.to_string(),
                stage,
                sample_index: i,
                target_samples: nreads.max(1),
                elapsed_secs: burst_start.elapsed().as_secs_f64(),
                nominal: ref_nominal,
                raw_reading: scaled_val,
                error_ppm: err_ppm,
                spec_ppm,
                tur,
                meter_temp_c: st.internal_temp_c,
            }));
            let _ = self.ev_tx.send(EngineEvent::MeterState(st.clone()));
        });

        if abort_seen {
            let _ = fluke.standby();
            return Err(CampaignAbort::EmergencyStop);
        }
        if let Err(e) = res {
            let _ = fluke.standby();
            return Err(CampaignAbort::Error(format!("HP 3458A burst error: {e}")));
        }
        Ok(scaled_readings)
    }

    fn check_abort_no_stby(&mut self) -> Result<(), CampaignAbort> {
        if self.emergency_stop.load(Ordering::SeqCst) {
            return Err(CampaignAbort::EmergencyStop);
        }
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            if matches!(
                cmd,
                EngineCommand::Shutdown | EngineCommand::EmergencyStandby
            ) {
                return Err(CampaignAbort::EmergencyStop);
            }
        }
        Ok(())
    }

    fn check_abort(&mut self, fluke: &mut Fluke5700Driver) -> Result<(), CampaignAbort> {
        if self.check_abort_no_stby().is_err() {
            let _ = fluke.standby();
            return Err(CampaignAbort::EmergencyStop);
        }
        Ok(())
    }

    fn wait_with_countdown_and_abort(
        &mut self,
        fluke: &mut Fluke5700Driver,
        label: &str,
        secs: f64,
    ) -> Result<(), CampaignAbort> {
        if secs <= 0.0 {
            return Ok(());
        }
        let start = Instant::now();
        let dur = Duration::from_secs_f64(secs);
        let slice = Duration::from_millis(50);
        let mut last_emit = Instant::now() - Duration::from_millis(250);

        while start.elapsed() < dur {
            self.check_abort(fluke)?;
            if last_emit.elapsed() >= Duration::from_millis(200) {
                let remaining = dur.saturating_sub(start.elapsed()).as_secs_f64();
                let _ = self.ev_tx.send(EngineEvent::SettlingCountdown {
                    point_label: label.to_string(),
                    remaining_secs: remaining.max(0.0),
                    total_secs: secs,
                });
                last_emit = Instant::now();
            }
            thread::sleep(slice.min(dur.saturating_sub(start.elapsed())));
        }
        Ok(())
    }

    fn await_operator_gate(
        &mut self,
        fluke: &mut Fluke5700Driver,
        gate: OperatorGate,
        auto_confirm: bool,
    ) -> Result<GateDecision, CampaignAbort> {
        fluke.standby().map_err(|e| {
            CampaignAbort::Error(format!("Failed to confirm STBY before gate: {e}"))
        })?;
        if let Some(st) = fluke.live_state() {
            let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
        }
        if auto_confirm {
            self.log(
                LogLevel::Info,
                "Auto-confirmed operator gate (Simulated bench)".into(),
            );
            return Ok(GateDecision::Proceed);
        }

        let _ = self.ev_tx.send(EngineEvent::GatePending(gate));
        loop {
            if self.emergency_stop.load(Ordering::SeqCst) {
                let _ = fluke.standby();
                return Err(CampaignAbort::EmergencyStop);
            }
            if let Ok(cmd) = self.cmd_rx.recv_timeout(Duration::from_millis(100)) {
                match cmd {
                    EngineCommand::ResolveGate { decision } => return Ok(decision),
                    EngineCommand::EmergencyStandby | EngineCommand::Shutdown => {
                        let _ = fluke.standby();
                        return Err(CampaignAbort::EmergencyStop);
                    }
                    _ => {}
                }
            }
        }
    }

    fn require_wiring(
        &mut self,
        fluke: &mut Fluke5700Driver,
        group: WiringGroup,
        auto_confirm: bool,
    ) -> Result<GateDecision, CampaignAbort> {
        if self.active_wiring != Some(group) {
            let (title, instructions) = describe_wiring_group(group);
            let res = self.await_operator_gate(
                fluke,
                OperatorGate::WiringChange {
                    group,
                    title,
                    instructions,
                },
                auto_confirm,
            )?;
            if res == GateDecision::AbortToStandby {
                return Err(CampaignAbort::GateAborted);
            }
            match res {
                GateDecision::Proceed => {
                    self.active_wiring = Some(group);
                    Ok(GateDecision::Proceed)
                }
                GateDecision::ProceedWithHarness(chosen_mode) => {
                    self.active_campaign_harness = chosen_mode;
                    self.last_config.cable_harness = chosen_mode;
                    let eff_group = group.for_harness_mode(chosen_mode);
                    self.active_wiring = Some(eff_group);
                    self.log(
                        LogLevel::Info,
                        format!("Confirmed lead harness at gate: {}", chosen_mode.label()),
                    );
                    Ok(GateDecision::Proceed)
                }
                other => Ok(other),
            }
        } else {
            Ok(GateDecision::Proceed)
        }
    }

    fn execute_manual_endpoint_query(
        &mut self,
        endpoint: EndpointConfig,
        label: String,
        is_3458a: bool,
        query: String,
    ) {
        let bus_target = endpoint.format_bus_target(&label, is_3458a);
        let reply_label = format!("{} [{}]", label.trim(), endpoint.bus_summary());
        if is_3458a && query.to_ascii_uppercase().contains("*IDN?") {
            let msg = "Refused `*IDN?` to HP 3458A (HPL instrument; use `ID?` instead)".to_string();
            self.log(LogLevel::Warn, msg.clone());
            let _ = self.ev_tx.send(EngineEvent::ManualQueryReply {
                target: reply_label,
                query,
                reply: Err(msg),
            });
            return;
        }

        let bus_lock = self.hub.bus_lock_for(&endpoint);
        let _bus_guard = bus_lock.lock();
        let io_timeout = Duration::from_secs(8);
        let reply = match self.hub.open_session_with_timeout(
            &bus_target,
            endpoint,
            WriteGateMode::ReadOnly,
            io_timeout,
        ) {
            Ok(mut sess) => {
                let q_trimmed = query.trim();
                if is_3458a {
                    let mut meter = Hp3458ADriver::new(sess);
                    let res = if q_trimmed.eq_ignore_ascii_case("ID?") {
                        meter
                            .prepare_for_queries_with_timeout(io_timeout)
                            .map_err(|e| e.to_string())
                            .and_then(|()| meter.query_id_only().map_err(|e| e.to_string()))
                    } else {
                        meter
                            .prepare_for_queries_with_timeout(io_timeout)
                            .map_err(|e| e.to_string())
                            .and_then(|()| {
                                meter
                                    .session_mut()
                                    .query(q_trimmed, io_timeout)
                                    .map(|s| s.trim().to_string())
                                    .map_err(|e| e.to_string())
                            })
                    };
                    meter.release_to_free_run();
                    res
                } else {
                    sess.query(q_trimmed, io_timeout)
                        .map(|s| s.trim().to_string())
                        .map_err(|e| e.to_string())
                }
            }
            Err(e) => Err(e.to_string()),
        };
        let _ = self.ev_tx.send(EngineEvent::ManualQueryReply {
            target: reply_label,
            query,
            reply,
        });
    }

    fn emit_phase(
        &self,
        phase: Option<CalibrationPhase>,
        step_title: &str,
        progress_0_to_1: f32,
        running: bool,
    ) {
        let _ = self.ev_tx.send(EngineEvent::PhaseStatus {
            phase,
            step_title: step_title.to_string(),
            progress_0_to_1: progress_0_to_1.clamp(0.0, 1.0),
            running,
        });
    }

    fn emit_error(&self, context: &str, message: String) {
        self.log(LogLevel::Error, format!("{context}: {message}"));
        let _ = self.ev_tx.send(EngineEvent::Error {
            context: context.to_string(),
            message,
        });
    }

    fn log(&self, level: LogLevel, message: String) {
        let _ = self.ev_tx.send(EngineEvent::Log {
            timestamp: Utc::now(),
            level,
            message,
        });
    }
}

// ============================================================================
// Dedicated Concurrent Background Worker: Multi-Unit HP 3458A `CAL? 72` Monitor
// ============================================================================

impl Cal72MonitorWorker {
    fn run(mut self) {
        loop {
            if self.active && self.stop_flag.load(Ordering::SeqCst) {
                self.handle_stop();
                continue;
            }
            let next_cmd = if self.active {
                match self.cmd_rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(cmd) => Some(cmd),
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match self.cmd_rx.recv() {
                    Ok(cmd) => Some(cmd),
                    Err(_) => break,
                }
            };

            if let Some(cmd) = next_cmd {
                if matches!(cmd, EngineCommand::Shutdown) {
                    // Preserve `monitoring_active` in the on-disk checkpoint across app close / OS reboot
                    // so `LoadOrResumeCal72Session` resumes automatically on relaunch!
                    break;
                }
                self.handle_command(cmd);
            } else if self.active {
                let due = self.next_due_utc.map(|t| Utc::now() >= t).unwrap_or(true);
                if due {
                    self.execute_cycle();
                }
            }
        }
    }

    fn handle_command(&mut self, cmd: EngineCommand) {
        match cmd {
            EngineCommand::LoadOrResumeCal72Session {
                log_dir,
                allow_auto_resume,
            } => {
                self.handle_load_or_resume(log_dir, allow_auto_resume);
            }
            EngineCommand::StartCal72Monitor {
                config,
                capture_immediately,
            } => {
                self.handle_start(config, capture_immediately);
            }
            EngineCommand::StopCal72Monitor => {
                self.handle_stop();
            }
            EngineCommand::TriggerCal72PollNow { config } => {
                self.reload_slot_histories(&config);
                self.config = config;
                self.execute_cycle();
            }
            EngineCommand::ImportExternalCal72Log {
                config,
                slot_index,
                external_path,
                format,
                merge_with_existing,
                start_session_after_import,
            } => {
                self.handle_import_external(
                    config,
                    slot_index,
                    external_path,
                    format,
                    merge_with_existing,
                    start_session_after_import,
                );
            }
            EngineCommand::ArchiveAndResetCal72Slot { config, slot_index } => {
                self.handle_archive_reset_slot(config, slot_index);
            }
            EngineCommand::ArchiveAndResetAllCal72 {
                config,
                start_immediately,
            } => {
                self.handle_archive_reset_all(config, start_immediately);
            }
            _ => {}
        }
    }

    fn log(&self, level: LogLevel, message: String) {
        let _ = self.ev_tx.send(EngineEvent::Log {
            timestamp: Utc::now(),
            level,
            message,
        });
    }

    fn emit_error(&self, context: &str, message: String) {
        self.log(LogLevel::Error, format!("{context}: {message}"));
        let _ = self.ev_tx.send(EngineEvent::Error {
            context: context.to_string(),
            message,
        });
    }

    fn reload_slot_histories(&mut self, config: &Cal72MonitorConfig) {
        for slot in &config.slots {
            let csv_path = slot.resolved_csv_path(&config.log_dir);
            if let Ok(samples) = cal72_monitor::load_slot_csv(&csv_path, &slot.slot_id) {
                self.histories.insert(slot.slot_id.clone(), samples);
            }
        }
    }

    fn save_checkpoint(&self) {
        let ckpt = Cal72SessionCheckpoint {
            schema_version: 1,
            updated_at_utc: Utc::now(),
            monitoring_active: self.active,
            last_cycle_utc: self.last_cycle_utc,
            next_due_utc: self.next_due_utc,
            config: self.config.clone(),
        };
        if let Err(e) = ckpt.save(&self.config.log_dir) {
            self.log(
                LogLevel::Warn,
                format!("Failed to save CAL72 checkpoint: {e}"),
            );
        }
    }

    fn emit_status(&self, polling_now: bool, status_text: impl Into<String>) {
        let _ = self.ev_tx.send(EngineEvent::Cal72Status {
            active: self.active,
            polling_now,
            status_text: status_text.into(),
            last_cycle_utc: self.last_cycle_utc,
            next_due_utc: self.next_due_utc,
        });
    }

    fn handle_load_or_resume(&mut self, log_dir: std::path::PathBuf, allow_auto_resume: bool) {
        let loaded_ckpt = match Cal72SessionCheckpoint::load(&log_dir) {
            Ok(c) => c,
            Err(e) => {
                self.log(
                    LogLevel::Warn,
                    format!(
                        "Could not parse CAL72 checkpoint in {}: {e}",
                        log_dir.display()
                    ),
                );
                None
            }
        };

        let effective_cfg = loaded_ckpt
            .as_ref()
            .map(|c| c.config.clone())
            .unwrap_or_else(|| {
                let mut c = self.config.clone();
                c.log_dir = log_dir.clone();
                c
            });

        self.config = effective_cfg.clone();
        self.histories.clear();

        let mut slot_data = Vec::new();
        for slot in &effective_cfg.slots {
            let csv_path = slot.resolved_csv_path(&effective_cfg.log_dir);
            let samples =
                cal72_monitor::load_slot_csv(&csv_path, &slot.slot_id).unwrap_or_default();
            let analysis = cal72_monitor::analyze_slot_with_limit(
                &slot.slot_id,
                &samples,
                effective_cfg.drift_limit_ppm_per_day,
            );
            self.histories.insert(slot.slot_id.clone(), samples.clone());
            slot_data.push((slot.slot_id.clone(), csv_path, samples, analysis));
        }

        let should_resume = allow_auto_resume
            && loaded_ckpt
                .as_ref()
                .is_some_and(|c| c.monitoring_active && c.config.auto_resume_on_launch);

        if let Some(ref ckpt) = loaded_ckpt {
            self.last_cycle_utc = ckpt.last_cycle_utc;
            self.next_due_utc = ckpt.next_due_utc;
        }
        self.active = should_resume;

        let _ = self.ev_tx.send(EngineEvent::Cal72SessionLoaded {
            config: loaded_ckpt.map(|c| c.config),
            active: self.active,
            next_due_utc: self.next_due_utc,
            slot_data,
        });

        if should_resume {
            self.log(
                LogLevel::Success,
                format!(
                    "Auto-resumed background 3458A CAL? 72 monitor from {}",
                    effective_cfg.log_dir.display()
                ),
            );
            self.emit_status(
                false,
                "Resumed active background CAL? 72 monitoring schedule",
            );
        } else {
            self.emit_status(false, "Loaded saved CAL? 72 histories (Idle)");
        }
    }

    fn handle_start(&mut self, config: Cal72MonitorConfig, capture_immediately: bool) {
        self.stop_flag.store(false, Ordering::SeqCst);
        self.reload_slot_histories(&config);
        self.config = config;
        self.active = true;

        for slot in &self.config.slots {
            let csv_path = slot.resolved_csv_path(&self.config.log_dir);
            let samples = self
                .histories
                .get(&slot.slot_id)
                .cloned()
                .unwrap_or_default();
            let analysis = cal72_monitor::analyze_slot_with_limit(
                &slot.slot_id,
                &samples,
                self.config.drift_limit_ppm_per_day,
            );
            let _ = self.ev_tx.send(EngineEvent::Cal72SlotUpdated {
                slot_id: slot.slot_id.clone(),
                csv_path,
                samples,
                analysis,
            });
        }

        if capture_immediately {
            self.next_due_utc = Some(Utc::now());
            self.save_checkpoint();
            self.execute_cycle();
        } else {
            let secs = self.config.effective_interval_secs() as i64;
            self.next_due_utc = Some(Utc::now() + chrono::Duration::seconds(secs));
            self.save_checkpoint();
            self.emit_status(
                false,
                "Background CAL? 72 monitoring active; waiting for next scheduled cycle",
            );
        }
    }

    fn handle_stop(&mut self) {
        self.active = false;
        self.next_due_utc = None;
        self.save_checkpoint();
        // Emit stopped state BEFORE touching network/VXI-11 sockets so the UI responds instantaneously (< 10 ms)
        // even if a gateway was powered off or slow to close.
        self.emit_status(false, "Monitoring stopped");
        self.log(
            LogLevel::Info,
            "Stopped 3458A stability monitor; returning idle meters to LOCAL control".into(),
        );

        let leased = self
            .leased_campaign_meter
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let quick_timeout = Duration::from_millis(1200);

        for slot in &self.config.slots {
            if !slot.enabled || leased.as_ref() == Some(&slot.endpoint) {
                continue;
            }
            let bus_lock = self.hub.bus_lock_for(&slot.endpoint);
            let Some(_bus_guard) = bus_lock.try_lock_for(Duration::from_millis(300)) else {
                continue;
            };
            let target_name = slot.endpoint.format_bus_target(&slot.label, true);
            if let Ok(sess) = self.hub.open_session_with_timeout(
                &target_name,
                slot.endpoint.clone(),
                WriteGateMode::ReadOnly,
                quick_timeout,
            ) {
                let mut dmm = Hp3458ADriver::new(sess);
                let _ = dmm.disconnect_local();
            }
        }
        self.emit_status(false, "Monitoring stopped (idle 3458As returned to LOCAL)");
    }

    fn abort_all_on_comm_failure(
        &mut self,
        slot: &cal72_monitor::Cal72SlotConfig,
        stage: &str,
        err: &str,
    ) {
        let msg = format!(
            "Check communication with '{}' on {} ({stage} failed / timed out after {}s: {err}). All monitoring operations aborted.",
            slot.label,
            slot.endpoint.bus_summary(),
            self.config.io_timeout_secs.max(2),
        );
        self.active = false;
        self.next_due_utc = None;
        self.save_checkpoint();
        self.emit_error(
            &format!("Communication timeout — {}", slot.label),
            msg.clone(),
        );
        self.emit_status(false, format!("ABORTED: {msg}"));
    }

    /// Waits up to `wait_secs` in `200 ms` interruptible ticks, returning `false` immediately if
    /// `stop_flag` or `StopCal72Monitor` / `Shutdown` is signaled.
    fn wait_acal_interruptible(&mut self, wait_secs: u32, banner_prefix: &str) -> bool {
        if wait_secs == 0 {
            return !self.stop_flag.load(Ordering::SeqCst);
        }
        let total = Duration::from_secs(u64::from(wait_secs));
        let start = Instant::now();
        let mut last_ui_tick = Instant::now() - Duration::from_secs(2);
        while start.elapsed() < total {
            if self.stop_flag.load(Ordering::SeqCst) {
                self.handle_stop();
                return false;
            }
            while let Ok(cmd) = self.cmd_rx.try_recv() {
                match cmd {
                    EngineCommand::StopCal72Monitor | EngineCommand::Shutdown => {
                        self.stop_flag.store(true, Ordering::SeqCst);
                        self.handle_stop();
                        return false;
                    }
                    other => self.handle_command(other),
                }
            }
            if last_ui_tick.elapsed() >= Duration::from_millis(950) {
                let rem = total.saturating_sub(start.elapsed()).as_secs();
                self.emit_status(
                    true,
                    format!(
                        "{banner_prefix} — {:02}:{:02} remaining (click Stop to abort)",
                        rem / 60,
                        rem % 60
                    ),
                );
                let _ = self.ev_tx.send(EngineEvent::SettlingCountdown {
                    point_label: banner_prefix.to_string(),
                    remaining_secs: rem as f64,
                    total_secs: wait_secs as f64,
                });
                last_ui_tick = Instant::now();
            }
            let rem_dur = total.saturating_sub(start.elapsed());
            thread::sleep(Duration::from_millis(200).min(rem_dur));
        }
        true
    }

    fn handle_import_external(
        &mut self,
        mut config: Cal72MonitorConfig,
        slot_index: usize,
        external_path: std::path::PathBuf,
        format: cal72_monitor::ExternalLogFormat,
        merge_with_existing: bool,
        start_session_after_import: bool,
    ) {
        if start_session_after_import {
            if let Some(s) = config.slots.get_mut(slot_index) {
                s.enabled = true;
            }
        }
        self.reload_slot_histories(&config);
        self.config = config;
        let Some(slot) = self.config.slots.get(slot_index).cloned() else {
            self.emit_error("CAL72 import", format!("Invalid slot index {slot_index}"));
            return;
        };

        match cal72_monitor::ingest_external_log_with_format(&external_path, &slot.slot_id, format)
        {
            Ok(mut imported) => {
                let imported_cnt = imported.len();
                let target_csv = slot.resolved_csv_path(&self.config.log_dir);
                if merge_with_existing {
                    if let Some(existing) = self.histories.get(&slot.slot_id) {
                        imported.extend(existing.iter().cloned());
                    }
                }
                cal72_monitor::renormalize_samples(&mut imported);
                if let Err(e) = cal72_monitor::write_all_samples_csv(&target_csv, &imported) {
                    self.emit_error("CAL72 CSV write", e.to_string());
                    return;
                }
                let last_imported_ts = imported.last().map(|s| s.timestamp_utc);
                let analysis = cal72_monitor::analyze_slot_with_limit(
                    &slot.slot_id,
                    &imported,
                    self.config.drift_limit_ppm_per_day,
                );
                self.histories
                    .insert(slot.slot_id.clone(), imported.clone());
                if start_session_after_import {
                    self.active = true;
                    let now = Utc::now();
                    let interval_dur =
                        chrono::Duration::minutes(self.config.interval_minutes.max(1) as i64);
                    // Schedule next poll relative to imported tail (immediately if older than interval).
                    let due = last_imported_ts
                        .map(|ts| (ts + interval_dur).max(now))
                        .unwrap_or(now);
                    self.last_cycle_utc = last_imported_ts;
                    self.next_due_utc = Some(due);
                }
                self.save_checkpoint();
                let _ = self.ev_tx.send(EngineEvent::Cal72SlotUpdated {
                    slot_id: slot.slot_id.clone(),
                    csv_path: target_csv.clone(),
                    samples: imported,
                    analysis,
                });
                if start_session_after_import {
                    self.emit_status(
                        false,
                        format!(
                            "Session started from imported {} ({imported_cnt} rows) — continuous background active",
                            slot.label
                        ),
                    );
                    if self.next_due_utc.is_some_and(|d| d <= Utc::now()) {
                        self.execute_cycle();
                    }
                }
                self.log(
                    LogLevel::Success,
                    format!(
                        "Imported {imported_cnt} rows ({}) into {} -> {}{}",
                        format.menu_label(),
                        slot.label,
                        target_csv.display(),
                        if start_session_after_import {
                            " and started continuous session"
                        } else {
                            ""
                        }
                    ),
                );
            }
            Err(e) => self.emit_error("External CAL72 log import", e.to_string()),
        }
    }

    fn move_file_checked(src: &Path, dst: &Path) -> Result<(), String> {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
        }
        if std::fs::rename(src, dst).is_ok() {
            return Ok(());
        }
        std::fs::copy(src, dst)
            .map_err(|e| format!("Failed copying {} -> {}: {e}", src.display(), dst.display()))?;
        std::fs::remove_file(src).map_err(|e| {
            format!(
                "Copied backup to {}, but {} is locked by another process ({e})",
                dst.display(),
                src.display()
            )
        })
    }

    fn unique_archive_dir(log_dir: &Path, stamp: &str) -> PathBuf {
        let base = log_dir.join(format!("archive_{stamp}"));
        if !base.exists() {
            return base;
        }
        for idx in 1..=999 {
            let candidate = log_dir.join(format!("archive_{stamp}_{idx}"));
            if !candidate.exists() {
                return candidate;
            }
        }
        log_dir.join(format!("archive_{stamp}_overflow"))
    }

    fn handle_archive_reset_slot(&mut self, config: Cal72MonitorConfig, slot_index: usize) {
        self.config = config;
        let Some(slot) = self.config.slots.get(slot_index).cloned() else {
            return;
        };
        let csv_path = slot.resolved_csv_path(&self.config.log_dir);
        if csv_path.exists() {
            let stamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
            let archive_dir = Self::unique_archive_dir(&self.config.log_dir, &stamp);
            let fname = csv_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("slot_cal72.csv");
            let archived = archive_dir.join(fname);
            if let Err(err) = Self::move_file_checked(&csv_path, &archived) {
                self.emit_error(
                    "Archive & Reset Slot",
                    format!(
                        "Aborted reset so prior data is not overwritten or merged: {err}. Close any external viewer holding '{}' and retry.",
                        csv_path.display()
                    ),
                );
                return;
            }
            self.log(
                LogLevel::Info,
                format!(
                    "Archived prior {} CSV log -> {}",
                    slot.label,
                    archived.display()
                ),
            );
        }
        self.histories.insert(slot.slot_id.clone(), Vec::new());
        self.save_checkpoint();
        let analysis = cal72_monitor::analyze_slot(&slot.slot_id, &[]);
        let _ = self.ev_tx.send(EngineEvent::Cal72SlotUpdated {
            slot_id: slot.slot_id,
            csv_path,
            samples: Vec::new(),
            analysis,
        });
    }

    fn handle_archive_reset_all(&mut self, config: Cal72MonitorConfig, start_immediately: bool) {
        self.config = config;
        let stamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let archive_dir = Self::unique_archive_dir(&self.config.log_dir, &stamp);
        let mut archived_files = 0usize;

        for slot in &self.config.slots {
            let csv_path = slot.resolved_csv_path(&self.config.log_dir);
            if csv_path.exists() {
                let fname = csv_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("slot_cal72.csv");
                let dest = archive_dir.join(fname);
                if let Err(err) = Self::move_file_checked(&csv_path, &dest) {
                    self.emit_error(
                        "New Fresh Session",
                        format!(
                            "Aborted Fresh Session reset because '{}' could not be moved cleanly ({err}). Close Excel or any process locking the CSV and retry.",
                            csv_path.display()
                        ),
                    );
                    return;
                }
                archived_files += 1;
            }
        }

        let ckpt_path = Cal72SessionCheckpoint::state_file_path(&self.config.log_dir);
        if ckpt_path.exists() && archived_files > 0 {
            let _ = std::fs::copy(
                &ckpt_path,
                archive_dir.join("cal72_monitor_checkpoint.json"),
            );
        }

        self.histories.clear();
        self.last_cycle_utc = None;
        self.active = start_immediately;
        self.next_due_utc = start_immediately.then(Utc::now);
        self.save_checkpoint();

        for slot in &self.config.slots {
            let csv_path = slot.resolved_csv_path(&self.config.log_dir);
            self.histories.insert(slot.slot_id.clone(), Vec::new());
            let analysis = cal72_monitor::analyze_slot(&slot.slot_id, &[]);
            let _ = self.ev_tx.send(EngineEvent::Cal72SlotUpdated {
                slot_id: slot.slot_id.clone(),
                csv_path,
                samples: Vec::new(),
                analysis,
            });
        }

        let archive_note = if archived_files > 0 {
            format!(
                "Archived {archived_files} prior CSV log(s) -> {}",
                archive_dir.display()
            )
        } else {
            format!(
                "Initialized clean Day-0 session in {}",
                self.config.log_dir.display()
            )
        };
        self.log(LogLevel::Success, archive_note.clone());

        if start_immediately {
            self.stop_flag.store(false, Ordering::SeqCst);
            self.execute_cycle();
        } else {
            self.emit_status(false, format!("Fresh Day-0 session ready ({archive_note})"));
        }
    }

    fn execute_cycle(&mut self) {
        let enabled_slots: Vec<_> = self
            .config
            .slots
            .iter()
            .filter(|s| s.enabled)
            .cloned()
            .collect();
        if enabled_slots.is_empty() {
            self.emit_status(false, "No 3458A slots enabled");
            return;
        }

        let poll_mode = self.config.poll_mode;
        let run_noise = self.config.run_noise_probe;
        let noise_nplc = self.config.noise_nplc;
        let noise_samples = self.config.noise_samples;
        let run_ap_lin = self.config.run_aperture_linearity_probe;
        let log_dir = self.config.log_dir.clone();
        let all_sim = self.config.all_enabled_are_simulated();
        let io_timeout = Duration::from_secs(u64::from(self.config.io_timeout_secs.clamp(2, 120)));
        let drift_limit = self.config.drift_limit_ppm_per_day;

        let gate_mode = if poll_mode.runs_acal() || run_noise {
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            }
        } else {
            WriteGateMode::ReadOnly
        };

        // Partition out any meter currently leased by a foreground 57xxCal calibration campaign
        let mut ready_slots = Vec::with_capacity(enabled_slots.len());
        let mut deferred_busy_count = 0usize;
        for slot in enabled_slots {
            let is_leased = self
                .leased_campaign_meter
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .is_some_and(|leased_ep| leased_ep == slot.endpoint);
            if is_leased {
                deferred_busy_count += 1;
                self.log(
                    LogLevel::Info,
                    format!(
                        "CAL72 monitor deferred {} during active calibration phase; will resume automatically when calibration finishes",
                        slot.label
                    ),
                );
            } else {
                ready_slots.push(slot);
            }
        }

        let mut polled_count = 0usize;

        if !ready_slots.is_empty() {
            // Phase 1: Connect, verify `ID?`, and (when ACAL is requested) trigger non-blocking
            // `INBUF ON` + `ACAL` across ALL enabled meters first so N meters run ACAL in parallel
            // instead of 5x slower sequentially!
            let mut prepared_units = Vec::with_capacity(ready_slots.len());
            for (idx, slot) in ready_slots.iter().enumerate() {
                if self.stop_flag.load(Ordering::SeqCst) {
                    self.handle_stop();
                    return;
                }
                let action_lbl = if poll_mode.runs_acal() {
                    format!("Triggering {}", poll_mode.event_tag())
                } else {
                    "Connecting".to_string()
                };
                self.emit_status(
                    true,
                    format!(
                        "{action_lbl} on {} ({}/{}) [{}]...",
                        slot.label,
                        idx + 1,
                        ready_slots.len(),
                        slot.endpoint.bus_summary()
                    ),
                );

                let bus_lock = self.hub.bus_lock_for(&slot.endpoint);
                let _bus_guard = bus_lock.lock();
                let target_name = slot.endpoint.format_bus_target(&slot.label, true);
                let sess = match self.hub.open_session_with_timeout(
                    &target_name,
                    slot.endpoint.clone(),
                    gate_mode,
                    io_timeout,
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        drop(_bus_guard);
                        self.abort_all_on_comm_failure(slot, "connect", &e.to_string());
                        return;
                    }
                };

                let mut dmm = Hp3458ADriver::new(sess);
                let (id_str, rev_str) = match dmm.identify_with_timeout(io_timeout) {
                    Ok(pair) => pair,
                    Err(e) => {
                        drop(_bus_guard);
                        self.abort_all_on_comm_failure(slot, "ID?", &e.to_string());
                        return;
                    }
                };

                let pre_errs = dmm.drain_errors().unwrap_or_default();
                if let Some(acal_kind) = match poll_mode {
                    Cal72PollMode::AcalDcvAndQuery => Some(AcalKind::DcVolts),
                    Cal72PollMode::AcalAllAndQuery => Some(AcalKind::All),
                    Cal72PollMode::PassiveReadOnly => None,
                } {
                    if let Err(e) = dmm.start_acal_nonblocking(acal_kind, io_timeout) {
                        dmm.release_to_free_run();
                        drop(_bus_guard);
                        self.abort_all_on_comm_failure(slot, poll_mode.event_tag(), &e.to_string());
                        return;
                    }
                }
                drop(_bus_guard);
                prepared_units.push((slot.clone(), id_str, rev_str, pre_errs));
            }

            // Phase 2: Shared interruptible parallel ACAL wait across all meters (`0s` on Simulated)
            if poll_mode.runs_acal() && !all_sim {
                let wait_secs = match poll_mode {
                    Cal72PollMode::AcalDcvAndQuery => self.config.acal_dcv_wait_secs.max(5),
                    Cal72PollMode::AcalAllAndQuery => self.config.acal_all_wait_secs.max(10),
                    Cal72PollMode::PassiveReadOnly => 0,
                };
                let banner = format!(
                    "Parallel {} running across {} meter(s)",
                    poll_mode.event_tag(),
                    prepared_units.len()
                );
                if !self.wait_acal_interruptible(wait_secs, &banner) {
                    return;
                }
            }

            // Phase 3: Poll IEEE-488 STB Ready (`0x10`) and sequentially read `ERRSTR?`, `TEMP?`,
            // and the full multi-domain `CAL?` constant suite from every meter!
            let total_prepared = prepared_units.len();
            for (idx, (slot, id_str, rev_str, mut collected_errs)) in
                prepared_units.into_iter().enumerate()
            {
                if self.stop_flag.load(Ordering::SeqCst) {
                    self.handle_stop();
                    return;
                }
                self.emit_status(
                    true,
                    format!(
                        "Reading {} constants from {} ({}/{}) [{}]...",
                        poll_mode.event_tag(),
                        slot.label,
                        idx + 1,
                        total_prepared,
                        slot.endpoint.bus_summary()
                    ),
                );

                let bus_lock = self.hub.bus_lock_for(&slot.endpoint);
                let _bus_guard = bus_lock.lock();
                let target_name = slot.endpoint.format_bus_target(&slot.label, true);
                let sess = match self.hub.open_session_with_timeout(
                    &target_name,
                    slot.endpoint.clone(),
                    gate_mode,
                    io_timeout,
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        drop(_bus_guard);
                        self.abort_all_on_comm_failure(&slot, "reconnect", &e.to_string());
                        return;
                    }
                };
                let mut dmm = Hp3458ADriver::new(sess);

                if poll_mode.runs_acal() && !all_sim {
                    // Confirm STB bit 4 (`0x10` = Ready for Instructions) in interruptible 500 ms ticks
                    // so slightly slower individual 3458As finish cleanly before we query `TEMP?`.
                    let grace = Duration::from_secs(
                        u64::from(self.config.io_timeout_secs.max(10))
                            .saturating_mul(12)
                            .min(240),
                    );
                    let stb_start = Instant::now();
                    loop {
                        if self.stop_flag.load(Ordering::SeqCst) {
                            drop(_bus_guard);
                            self.handle_stop();
                            return;
                        }
                        match dmm.is_ready_for_instructions() {
                            Ok(true) => break,
                            Ok(false) => {
                                if stb_start.elapsed() >= grace {
                                    drop(_bus_guard);
                                    self.abort_all_on_comm_failure(
                                        &slot,
                                        "ACAL completion STB ready",
                                        "meter did not assert Ready bit 0x10 within grace window",
                                    );
                                    return;
                                }
                            }
                            Err(e) => {
                                drop(_bus_guard);
                                self.abort_all_on_comm_failure(
                                    &slot,
                                    "IEEE-488 STB poll",
                                    &e.to_string(),
                                );
                                return;
                            }
                        }
                        thread::sleep(Duration::from_millis(500));
                    }
                } else if !poll_mode.runs_acal() {
                    if let Err(e) = dmm.prepare_for_queries_with_timeout(io_timeout) {
                        drop(_bus_guard);
                        self.abort_all_on_comm_failure(&slot, "prepare", &e.to_string());
                        return;
                    }
                }

                let (
                    temp_c,
                    cal72,
                    cal73,
                    cal_40k_ohm,
                    cal_7v_ref,
                    calnum,
                    extra_constants,
                    post_acal_errs,
                ) = match dmm.read_post_acal_suite(io_timeout) {
                    Ok(suite) => suite,
                    Err(e) => {
                        dmm.release_to_free_run();
                        drop(_bus_guard);
                        self.abort_all_on_comm_failure(
                            &slot,
                            "CAL? suite readback",
                            &e.to_string(),
                        );
                        return;
                    }
                };
                collected_errs.extend(post_acal_errs);

                let (dcv_mean_v, rms_noise_ppm, allan_dev_ppm, nplc1_vs_100_ppm) = if run_noise {
                    match dmm.measure_dcv_noise_and_aperture_linearity(
                        10.0,
                        noise_nplc,
                        noise_samples,
                        run_ap_lin,
                    ) {
                        Ok(probe) => {
                            collected_errs.extend(probe.hardware_errors);
                            (
                                Some(probe.mean_v),
                                Some(probe.rms_noise_ppm),
                                Some(probe.allan_dev_ppm),
                                probe.nplc1_vs_100_offset_ppm,
                            )
                        }
                        Err(e) => {
                            self.log(
                                LogLevel::Warn,
                                format!("{} noise/aperture probe warning: {e}", slot.label),
                            );
                            (None, None, None, None)
                        }
                    }
                } else {
                    (None, None, None, None)
                };

                if let Ok(post_errs) = dmm.drain_errors() {
                    collected_errs.extend(post_errs);
                }
                dmm.release_to_free_run();
                drop(_bus_guard);

                let err_codes = collected_errs
                    .iter()
                    .map(|(c, m)| format!("{c}:{m}"))
                    .collect::<Vec<_>>()
                    .join(" | ");

                let hist = self.histories.entry(slot.slot_id.clone()).or_default();

                let sample_ts =
                    if all_sim && matches!(slot.endpoint, EndpointConfig::Simulated { .. }) {
                        match hist.last() {
                            Some(prev) => prev.timestamp_utc + chrono::Duration::hours(6),
                            None => Utc::now(),
                        }
                    } else {
                        Utc::now()
                    };

                let (elapsed_hours, cal72_ppm) = if let Some(first) = hist.first() {
                    let dt_h =
                        ((sample_ts - first.timestamp_utc).num_milliseconds() as f64) / 3_600_000.0;
                    let c0 = if first.cal72.abs() > 1e-12 {
                        first.cal72
                    } else {
                        1.0
                    };
                    (dt_h.max(0.0), ((cal72 - c0) / c0) * 1e6)
                } else {
                    (0.0, 0.0)
                };

                let sample = Cal72Sample {
                    timestamp_utc: sample_ts,
                    elapsed_hours,
                    slot_id: slot.slot_id.clone(),
                    meter_id: format!("{id_str} REV {rev_str}"),
                    event_kind: poll_mode.event_tag().to_string(),
                    temp_c,
                    cal72,
                    cal72_ppm,
                    cal73,
                    cal_40k_ohm,
                    cal_7v_ref,
                    calnum,
                    dcv_mean_v,
                    rms_noise_ppm,
                    allan_dev_ppm,
                    nplc1_vs_100_ppm,
                    err_codes,
                    extra_constants,
                };

                let csv_path = slot.resolved_csv_path(&log_dir);
                let csv_res = cal72_monitor::append_sample_csv(&csv_path, &sample);
                hist.push(sample);
                let samples_snapshot = hist.clone();
                if let Err(e) = csv_res {
                    self.emit_error(&format!("{} CSV append", slot.label), e.to_string());
                }

                polled_count += 1;
                let analysis = cal72_monitor::analyze_slot_with_limit(
                    &slot.slot_id,
                    &samples_snapshot,
                    drift_limit,
                );
                let _ = self.ev_tx.send(EngineEvent::Cal72SlotUpdated {
                    slot_id: slot.slot_id.clone(),
                    csv_path,
                    samples: samples_snapshot,
                    analysis,
                });
            }
        }

        let now = Utc::now();
        self.last_cycle_utc = Some(now);
        let deferred_note = if deferred_busy_count > 0 {
            format!(" ({deferred_busy_count} busy calibration meter deferred)")
        } else {
            String::new()
        };
        if self.active {
            let secs = self.config.effective_interval_secs() as i64;
            self.next_due_utc = Some(now + chrono::Duration::seconds(secs));
            self.save_checkpoint();
            self.emit_status(
                false,
                format!(
                    "Background active — polled {polled_count} unit(s){deferred_note}; next cycle scheduled"
                ),
            );
        } else {
            self.save_checkpoint();
            self.emit_status(
                false,
                format!(
                    "Captured single CAL? 72 cycle across {polled_count} unit(s){deferred_note}"
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_connect_poll_and_readonly_console_query() {
        let ch = spawn_engine();
        let config = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 9,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 25,
            },
            ..RunConfiguration::default()
        };
        ch.cmd_tx
            .send(EngineCommand::ConnectAndPoll {
                config: config.clone(),
            })
            .unwrap();

        let mut got_cal = false;
        let mut got_meter = false;
        let mut got_bus = false;
        for _ in 0..80 {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(50)) {
                match ev {
                    EngineEvent::CalibratorState(_) => got_cal = true,
                    EngineEvent::MeterState(_) => got_meter = true,
                    EngineEvent::Bus(_) => got_bus = true,
                    _ => {}
                }
                if got_cal && got_meter && got_bus {
                    break;
                }
            }
        }
        assert!(got_cal && got_meter && got_bus);

        // 1. Valid read-only query to calibrator succeeds
        ch.cmd_tx
            .send(EngineCommand::ManualReadOnlyQuery {
                config: config.clone(),
                target_is_meter: false,
                query: "*IDN?".to_string(),
            })
            .unwrap();
        let mut idn_ok = false;
        for _ in 0..40 {
            if let Ok(EngineEvent::ManualQueryReply { reply, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                assert!(reply.unwrap().contains("FLUKE"));
                idn_ok = true;
                break;
            }
        }
        assert!(idn_ok);

        // 2. Write command (`OUT 10 V`) via console is blocked by ReadOnly gate
        ch.cmd_tx
            .send(EngineCommand::ManualReadOnlyQuery {
                config: config.clone(),
                target_is_meter: false,
                query: "OUT 10 V, 0 HZ".to_string(),
            })
            .unwrap();
        let mut gate_blocked = false;
        for _ in 0..40 {
            if let Ok(EngineEvent::ManualQueryReply { reply, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                assert!(reply.is_err());
                gate_blocked = true;
                break;
            }
        }
        assert!(gate_blocked);

        // 3. `*IDN?` to HP 3458A is blocked before hitting HPL
        ch.cmd_tx
            .send(EngineCommand::ManualReadOnlyQuery {
                config,
                target_is_meter: true,
                query: "*IDN?".to_string(),
            })
            .unwrap();
        let mut hpl_blocked = false;
        for _ in 0..40 {
            if let Ok(EngineEvent::ManualQueryReply { reply, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                assert!(reply.is_err());
                hpl_blocked = true;
                break;
            }
        }
        assert!(hpl_blocked);
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn engine_dc_and_ohm_range_adjustment_and_verification_on_simbench() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("cal5700_engine_campaign_test");
        let _ = std::fs::remove_dir_all(&out_dir);
        let config = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 9,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 25,
            },
            enabled_functions: vec!["DCV".into(), "OHM".into()],
            perform_adjustment: true,
            allow_hv_above_100v: true,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: true,
            readings_per_point: 5,
            output_dir: out_dir,
            ..RunConfiguration::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config,
                phases: vec![
                    CalibrationPhase::PreflightAndBackup,
                    CalibrationPhase::ZeroCalibration,
                    CalibrationPhase::RangeAdjustment,
                    CalibrationPhase::PerformanceVerification,
                ],
            })
            .unwrap();

        let mut adj_pts = 0usize;
        let mut ver_pts = 0usize;
        let mut saw_backup = false;
        let mut saw_pre_sample = false;
        let mut saw_post_sample = false;
        let mut last_cal_operate = true;
        let mut finished = false;

        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(20)) {
            match ev {
                EngineEvent::CalibratorBackupSaved { .. } => saw_backup = true,
                EngineEvent::LiveSample(s) => match s.stage {
                    SampleStage::Pre => saw_pre_sample = true,
                    SampleStage::Post => saw_post_sample = true,
                    SampleStage::Settling => {}
                },
                EngineEvent::CalibratorState(st) => {
                    last_cal_operate = st.operate;
                }
                EngineEvent::PointCompleted(res) => match res.phase {
                    CalibrationPhase::RangeAdjustment => {
                        let ps = res.post_stats.as_ref().expect("post_stats present");
                        assert!(
                            ps.mean_ppm.abs() < res.pre_stats.mean_ppm.abs(),
                            "Expected post error < pre error on {}: pre={}, post={}",
                            res.range_token,
                            res.pre_stats.mean_ppm,
                            ps.mean_ppm
                        );
                        assert_eq!(res.post_grade, Some(SpecGrade::Good));
                        assert!(res.tur.is_some(), "Expected TUR on {}", res.range_token);
                        adj_pts += 1;
                    }
                    CalibrationPhase::PerformanceVerification => {
                        assert!(res.tur.is_some());
                        ver_pts += 1;
                    }
                    _ => {}
                },
                EngineEvent::CampaignFinished { aborted, summary } => {
                    assert!(!aborted, "Campaign unexpectedly aborted: {summary}");
                    finished = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(finished);
        assert!(saw_backup);
        assert!(saw_pre_sample && saw_post_sample);
        assert!(!last_cal_operate, "Calibrator must end in STBY");
        assert_eq!(adj_pts, 23); // 6 DCV + 17 OHM
        assert_eq!(ver_pts, 27); // 10 DCV_3_18 + 17 OHM_3_16
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn engine_emergency_standby_aborts_settling_immediately() {
        let ch = spawn_engine();
        let config = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 9,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 25,
            },
            enabled_functions: vec!["DCV".into()],
            perform_adjustment: true,
            allow_hv_above_100v: true,
            sim_fast_settle: false, // Full 10s settling on DC220MV
            auto_confirm_gates_in_sim: true,
            readings_per_point: 5,
            ..RunConfiguration::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config,
                phases: vec![CalibrationPhase::RangeAdjustment],
            })
            .unwrap();

        let mut triggered_at = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::SettlingCountdown { .. } = ev {
                triggered_at = Some(Instant::now());
                ch.trigger_emergency_standby();
                break;
            }
        }
        let t0 = triggered_at.expect("Should enter SettlingCountdown");

        let mut aborted = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(2)) {
            if let EngineEvent::CampaignFinished { aborted: a, .. } = ev {
                aborted = a;
                break;
            }
        }
        assert!(aborted);
        assert!(t0.elapsed() < Duration::from_millis(500));
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn connect_manual_query_backup_and_campaign_succeed_against_cold_power_on_3458a() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join("cal5700_cold_3458a_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let config = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            enabled_functions: vec!["DCV".into()],
            perform_adjustment: false,
            allow_hv_above_100v: false,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: true,
            readings_per_point: 3,
            output_dir: out_dir,
            ..RunConfiguration::default()
        };

        // 1. Cold power-on 3458A (`END OFF`, `TARM AUTO`, `QFORMAT ALPHA`, queued + in-flight readings) -> ConnectAndPoll
        hub.sim_bench.lock().meter.emulate_cold_power_on();
        ch.cmd_tx
            .send(EngineCommand::ConnectAndPoll {
                config: config.clone(),
            })
            .unwrap();
        let mut saw_meter_id = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(3)) {
            if let EngineEvent::MeterState(st) = ev {
                assert_eq!(st.id_string, "HP3458A");
                assert!(st.internal_temp_c.is_some());
                saw_meter_id = true;
                break;
            }
            if let EngineEvent::Error { context, message } = ev {
                panic!("ConnectAndPoll failed in {context}: {message}");
            }
        }
        assert!(saw_meter_id);
        // Drain trailing log event and verify meter was restored to TARM AUTO
        std::thread::sleep(Duration::from_millis(30));
        while ch.event_rx.try_recv().is_ok() {}
        assert_eq!(hub.sim_bench.lock().meter.tarm_mode, "AUTO");

        // 2. Cold power-on 3458A -> ManualReadOnlyQuery ("ID?" and "TEMP?")
        hub.sim_bench.lock().meter.emulate_cold_power_on();
        ch.cmd_tx
            .send(EngineCommand::ManualReadOnlyQuery {
                config: config.clone(),
                target_is_meter: true,
                query: "ID?".to_string(),
            })
            .unwrap();
        let mut manual_id_ok = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(3)) {
            if let EngineEvent::ManualQueryReply { reply, .. } = ev {
                assert_eq!(reply.unwrap(), "HP3458A");
                manual_id_ok = true;
                break;
            }
        }
        assert!(manual_id_ok);

        // 3. Cold power-on 3458A -> CaptureMeter3458ABackup
        hub.sim_bench.lock().meter.emulate_cold_power_on();
        ch.cmd_tx
            .send(EngineCommand::CaptureMeter3458ABackup {
                config: config.clone(),
                include_u132_nvram: false,
            })
            .unwrap();
        let mut backup_ok = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::MeterBackupSaved { backup, .. } = ev {
                assert_eq!(backup.id_string, "HP3458A");
                assert_eq!(backup.firmware_rev, "9,2");
                assert_eq!(backup.calnum, 42);
                backup_ok = true;
                break;
            }
            if let EngineEvent::Error { context, message } = ev {
                panic!("Meter backup failed in {context}: {message}");
            }
        }
        assert!(backup_ok);

        // 4. Cold power-on 3458A -> StartCampaign (`PRESET NORM` resets `END OFF`, must re-enable `END ALWAYS`!)
        hub.sim_bench.lock().meter.emulate_cold_power_on();
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config,
                phases: vec![CalibrationPhase::RangeAdjustment],
            })
            .unwrap();
        let mut campaign_ok = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            if let EngineEvent::CampaignFinished { aborted, summary } = ev {
                assert!(!aborted, "Cold-boot 3458A campaign aborted: {summary}");
                campaign_ok = true;
                break;
            }
        }
        assert!(campaign_ok);
        assert_eq!(hub.sim_bench.lock().meter.tarm_mode, "AUTO");

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn multi_3458a_cal72_monitor_flags_sn18a_u180_drift_persists_csv_and_auto_resumes() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let log_dir = std::env::temp_dir().join(format!(
            "cal5700_multi_cal72_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(7)
        ));
        let _ = std::fs::remove_dir_all(&log_dir);

        let mut cfg = Cal72MonitorConfig::new_with_mode(true);
        cfg.log_dir = log_dir.clone();
        cfg.sim_accelerated_secs = 3600; // manual trigger in deterministic test
        cfg.noise_samples = 5;

        // Run 8 cycles (= 42 simulated hours across 4 independent 3458A units!)
        for _ in 0..8 {
            ch.cmd_tx
                .send(EngineCommand::TriggerCal72PollNow {
                    config: cfg.clone(),
                })
                .unwrap();
            let mut updated_slots = 0usize;
            while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
                if let EngineEvent::Cal72SlotUpdated { .. } = ev {
                    updated_slots += 1;
                    if updated_slots == 4 {
                        break;
                    }
                }
            }
            assert_eq!(updated_slots, 4);
        }

        // Start scheduled monitor so checkpoint records `monitoring_active = true`, then simulate reboot!
        ch.cmd_tx
            .send(EngineCommand::StartCal72Monitor {
                config: cfg.clone(),
                capture_immediately: false,
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(60));
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        std::thread::sleep(Duration::from_millis(60));

        // Spawn fresh engine after "system reboot" and verify auto-resume + SN18A verdicts!
        let ch2 = spawn_engine_with_hub(hub);
        ch2.cmd_tx
            .send(EngineCommand::LoadOrResumeCal72Session {
                log_dir: log_dir.clone(),
                allow_auto_resume: true,
            })
            .unwrap();

        let mut loaded_ok = false;
        while let Ok(ev) = ch2.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::Cal72SessionLoaded {
                active, slot_data, ..
            } = ev
            {
                assert!(active, "Monitor must auto-resume after simulated OS reboot");
                assert_eq!(slot_data.len(), 4);
                // Slot 1 (`hp3458a_ref`): ReferenceGrade / HealthyPass
                assert!(matches!(
                    slot_data[0].3.verdict,
                    cal72_monitor::U180HealthVerdict::ReferenceGrade
                        | cal72_monitor::U180HealthVerdict::HealthyPass
                ));
                // Slot 3 (`hp3458a_sn18a`): +0.68 ppm/day > 0.43 ppm/day -> Sn18aDriftFail!
                assert_eq!(
                    slot_data[2].3.verdict,
                    cal72_monitor::U180HealthVerdict::Sn18aDriftFail
                );
                loaded_ok = true;
                break;
            }
        }
        assert!(loaded_ok);

        ch2.cmd_tx.send(EngineCommand::StopCal72Monitor).unwrap();
        let _ = ch2.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    #[test]
    fn cal72_monitor_runs_concurrently_during_and_after_calibration_campaign() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub);
        let log_dir = std::env::temp_dir().join(format!(
            "cal5700_concurrent_cal72_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(99)
        ));
        let _ = std::fs::remove_dir_all(&log_dir);

        // Configure Slot 1 to share the exact calibration 3458A (`hp3458a`, pad 22) while Slots 2..4
        // monitor independent 3458As (`pad 23..25`).
        let mut cal72_cfg = Cal72MonitorConfig::new_with_mode(true);
        cal72_cfg.log_dir = log_dir.clone();
        cal72_cfg.sim_accelerated_secs = 1;
        cal72_cfg.noise_samples = 3;
        cal72_cfg.slots[0].endpoint = EndpointConfig::Simulated {
            profile: "hp3458a".into(),
            pad: 22,
        };

        // Start a calibration campaign that PAUSES at an operator wiring gate (`auto_confirm_gates_in_sim = false`)!
        let run_cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            enabled_functions: vec!["DCV".into()],
            perform_adjustment: false,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: false, // Pauses `cal5700-engine` at WiringChange modal!
            readings_per_point: 3,
            output_dir: log_dir.join("reports"),
            ..RunConfiguration::default()
        };

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: run_cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut saw_gate = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(3)) {
            if matches!(ev, EngineEvent::GatePending(_)) {
                saw_gate = true;
                break;
            }
        }
        assert!(saw_gate, "Campaign should pause at operator wiring gate");

        // While `cal5700-engine` is blocked waiting on operator confirmation, trigger background CAL72!
        // Slots 2, 3, and 4 MUST poll right away on `cal5700-cal72-mon`, while Slot 1 (`pad 22`) is
        // safely deferred because it is leased to the active calibration campaign!
        ch.cmd_tx
            .send(EngineCommand::StartCal72Monitor {
                config: cal72_cfg.clone(),
                capture_immediately: true,
            })
            .unwrap();

        let mut during_campaign_slots = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok(EngineEvent::Cal72SlotUpdated {
                slot_id, samples, ..
            }) = ch.event_rx.recv_timeout(Duration::from_millis(100))
            {
                if !samples.is_empty() {
                    during_campaign_slots.push(slot_id);
                    if during_campaign_slots.len() >= 3 {
                        break;
                    }
                }
            }
        }
        assert!(during_campaign_slots.contains(&"slot_2".to_string()));
        assert!(during_campaign_slots.contains(&"slot_3".to_string()));
        assert!(during_campaign_slots.contains(&"slot_4".to_string()));
        assert!(
            !during_campaign_slots.contains(&"slot_1".to_string()),
            "Leased campaign 3458A must not be interrupted with ACAL DCV mid-campaign"
        );

        // Now finish/abort the calibration campaign (`AbortToStandby`) -> lease releases, and
        // continuous background CAL72 monitoring automatically picks up `slot_1` as well!
        ch.cmd_tx
            .send(EngineCommand::ResolveGate {
                decision: GateDecision::AbortToStandby,
            })
            .unwrap();

        let mut saw_slot1_after_campaign = false;
        let deadline2 = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline2 {
            if let Ok(EngineEvent::Cal72SlotUpdated {
                slot_id, samples, ..
            }) = ch.event_rx.recv_timeout(Duration::from_millis(150))
            {
                if slot_id == "slot_1" && !samples.is_empty() {
                    saw_slot1_after_campaign = true;
                    break;
                }
            }
        }
        assert!(
            saw_slot1_after_campaign,
            "Continuous background CAL72 monitor must automatically resume polling slot_1 once calibration finishes"
        );

        ch.cmd_tx.send(EngineCommand::StopCal72Monitor).unwrap();
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    #[test]
    fn acv_campaign_with_hv_unlocked_never_exceeds_3458a_700v_rms_1000v_peak() {
        let hub = TransportHub::new();
        let bus_rx = hub.monitor.subscribe();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join(format!(
            "cal5700_acv_safety_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(101)
        ));

        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            enabled_functions: vec!["ACV".into()],
            perform_adjustment: true,
            allow_hv_above_100v: true,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: true,
            readings_per_point: 3,
            nplc: 1.0,
            output_dir: out_dir.clone(),
            ..RunConfiguration::default()
        };

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![
                    CalibrationPhase::RangeAdjustment,
                    CalibrationPhase::PerformanceVerification,
                ],
            })
            .unwrap();

        let mut finished = None;
        let mut skip_logs = Vec::new();
        let mut completed_pts = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(200)) {
                match ev {
                    EngineEvent::Log {
                        level: LogLevel::Warn,
                        message,
                        ..
                    } => {
                        skip_logs.push(message);
                    }
                    EngineEvent::PointCompleted(pt) => completed_pts.push(pt),
                    EngineEvent::CampaignFinished { aborted, summary } => {
                        finished = Some((aborted, summary));
                        break;
                    }
                    _ => {}
                }
            }
        }

        let (aborted, summary) = finished.expect("ACV campaign did not finish");
        assert!(!aborted, "ACV campaign unexpectedly aborted: {summary}");
        // AC2_2MV..AC220V (6 range adj points) + safe ACV_3_23 rows <= 600 V RMS must run,
        // while AC1100V (750 V) and 1000 V AC verification rows must be skipped with warnings!
        assert!(
            completed_pts
                .iter()
                .any(|p| (p.nominal - 600.0).abs() < 1e-6),
            "600 V AC verification rows (<= 700 V RMS / 848.5 V pk) should complete"
        );
        assert!(
            !completed_pts.iter().any(|p| p.nominal.abs() > 700.0),
            "No ACV point > 700 V RMS may ever execute"
        );
        assert!(
            skip_logs.iter().any(|m| m.contains("AC1100V")),
            "Expected explicit skip warning for AC1100V (750 V), got {skip_logs:?}"
        );
        assert!(
            skip_logs.iter().any(|m| m.contains("1000 V")),
            "Expected explicit skip warning for 1000 V AC rows, got {skip_logs:?}"
        );

        // Inspect every raw GPIB command transmitted to the calibrator
        while let Ok(b) = bus_rx.try_recv() {
            let payload_up = b.payload.trim().to_ascii_uppercase();
            if payload_up.starts_with("OUT ") || payload_up.starts_with("CAL_RNG ") {
                assert!(
                    !payload_up.contains("750")
                        && (!payload_up.contains("1000 V") || payload_up.contains("0 HZ")),
                    "Unsafe AC HV command leaked onto GPIB bus: {}",
                    b.payload
                );
                assert!(
                    !payload_up.contains("AC1100V"),
                    "AC1100V CAL_RNG must never reach the GPIB bus: {}",
                    b.payload
                );
            }
        }
        assert!(!hub.sim_bench.lock().calibrator.operate);

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn open_lead_discrepancy_aborts_range_trim_to_stby_without_touching_eeprom() {
        let hub = TransportHub::new();
        {
            let mut sb = hub.sim_bench.lock();
            sb.calibrator.cal_switch_enabled = true;
            // Inject massive -5% (-50,000 ppm) discrepancy per read to simulate loose/open sense/input lead
            sb.inject_linear_drift_ppm_per_read = -50_000.0;
        }
        let baseline_eeprom = hub.sim_bench.lock().calibrator.eeprom_active.clone();

        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join(format!(
            "cal5700_open_lead_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(102)
        ));
        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            enabled_functions: vec!["DCV".into()],
            perform_adjustment: true,
            allow_hv_above_100v: true,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: true,
            readings_per_point: 3,
            nplc: 1.0,
            output_dir: out_dir.clone(),
            ..RunConfiguration::default()
        };

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::RangeAdjustment],
            })
            .unwrap();

        let mut finished = None;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(EngineEvent::CampaignFinished { aborted, summary }) =
                ch.event_rx.recv_timeout(Duration::from_millis(200))
            {
                finished = Some((aborted, summary));
                break;
            }
        }
        let (aborted, summary) = finished.expect("Campaign did not finish");
        assert!(aborted, "Open-lead discrepancy must abort RangeAdjustment");
        assert!(
            summary.contains("open-lead safety window; EEPROM untouched"),
            "Unexpected abort summary: {summary}"
        );
        {
            let sb = hub.sim_bench.lock();
            assert!(
                !sb.calibrator.operate,
                "Calibrator must be forced to STBY on abort"
            );
            assert_eq!(
                sb.calibrator.eeprom_active, baseline_eeprom,
                "EEPROM constants must remain completely untouched!"
            );
        }

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn pentahose_and_hexahose_unify_low_voltage_ohm_and_aux_current_while_gating_hv_above_200v_peak(
    ) {
        for (mode, unified) in [
            (
                CableHarnessMode::Pentahose5Wire,
                WiringGroup::DmmPentahose5Wire,
            ),
            (
                CableHarnessMode::Hexahose6WireGuard,
                WiringGroup::DmmHexahose6Wire,
            ),
        ] {
            // <= 200 V peak DCV/ACV, all OHM ranges, and <= 1.05 A DCI/ACI share one harness group
            assert_eq!(required_dmm_wiring_group(mode, "DCV", 100.0, None), unified);
            assert_eq!(required_dmm_wiring_group(mode, "DCV", 200.0, None), unified);
            assert_eq!(required_dmm_wiring_group(mode, "ACV", 100.0, None), unified); // 141.4 V pk <= 200 V pk
            assert_eq!(required_dmm_wiring_group(mode, "OHM", 100e6, None), unified);
            assert_eq!(required_dmm_wiring_group(mode, "DCI", 1.0, None), unified);
            assert_eq!(required_dmm_wiring_group(mode, "ACI", 1.0, None), unified);

            // > 200 V peak (e.g. 200 V RMS AC = 282.8 V pk, or 1000 V DC) MUST break out to HV 2W
            // so the operator unplugs 3458A SENSE HI/LO (rated <= 200 V pk) before energizing!
            assert_eq!(
                required_dmm_wiring_group(mode, "ACV", 200.0, None),
                WiringGroup::DmmHighVoltage2WireLeads
            );
            assert_eq!(
                required_dmm_wiring_group(mode, "DCV", 1000.0, None),
                WiringGroup::DmmHighVoltage2WireLeads
            );

            // > 1.05 A current with external shunt always breaks out to external shunt wiring
            assert_eq!(
                required_dmm_wiring_group(mode, "DCI", 2.0, Some(0.1)),
                WiringGroup::DmmCurrentLeads {
                    external_shunt_ohms: Some(0.1)
                }
            );
        }
    }

    #[test]
    fn choosing_pentahose_at_first_live_gate_switches_running_campaign_hands_free() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub);
        let out_dir = std::env::temp_dir().join(format!(
            "cal5700_live_harness_switch_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(103)
        ));

        // Start with default IndividualLeads, auto_confirm_gates_in_sim = false so the real
        // OperatorGate::WiringChange fires when doing the work across DCV + OHM + DCI (<= 1 A)!
        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            enabled_functions: vec!["DCV".into(), "OHM".into(), "DCI".into()],
            perform_adjustment: false,
            allow_hv_above_100v: false,
            cable_harness: CableHarnessMode::IndividualLeads,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: false,
            readings_per_point: 2,
            nplc: 1.0,
            output_dir: out_dir.clone(),
            ..RunConfiguration::default()
        };

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::RangeAdjustment],
            })
            .unwrap();

        let mut wiring_gates_seen = 0usize;
        let mut finished = None;
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(200)) {
                match ev {
                    EngineEvent::GatePending(OperatorGate::WiringChange { group, .. }) => {
                        wiring_gates_seen += 1;
                        assert!(group.is_selectable_dmm_harness_group());
                        // Operator picks 5-Wire Pentahose right inside the first gate!
                        ch.cmd_tx
                            .send(EngineCommand::ResolveGate {
                                decision: GateDecision::ProceedWithHarness(
                                    CableHarnessMode::Pentahose5Wire,
                                ),
                            })
                            .unwrap();
                    }
                    EngineEvent::CampaignFinished { aborted, summary } => {
                        finished = Some((aborted, summary));
                        break;
                    }
                    _ => {}
                }
            }
        }

        let (aborted, summary) = finished.expect("Campaign did not finish");
        assert!(!aborted, "Campaign unexpectedly aborted: {summary}");
        assert_eq!(
            wiring_gates_seen, 1,
            "Switching to Pentahose at Gate #1 must run DCV (<=100V) + OHM + DCI (<=1A) with zero further wiring prompts!"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn parallel_acal_broadcasts_before_readback_records_all_constants_and_aborts_on_blackhole_vxi11(
    ) {
        let hub = TransportHub::new();
        let bus_rx = hub.monitor.subscribe();
        let ch = spawn_engine_with_hub(hub);
        let log_dir = std::env::temp_dir().join(format!(
            "cal5700_parallel_acal_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(204)
        ));

        let mut cfg = Cal72MonitorConfig::new_with_mode(true);
        cfg.log_dir = log_dir.clone();
        cfg.poll_mode = Cal72PollMode::AcalAllAndQuery;
        cfg.run_noise_probe = false;

        ch.cmd_tx
            .send(EngineCommand::TriggerCal72PollNow {
                config: cfg.clone(),
            })
            .unwrap();

        let mut slot_samples = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && slot_samples.len() < 4 {
            if let Ok(EngineEvent::Cal72SlotUpdated { samples, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(100))
            {
                slot_samples.push(samples);
            }
        }
        assert_eq!(slot_samples.len(), 4);
        // Full constant suite must be recorded on every slot!
        assert!(slot_samples[0][0].constant_value("CAL78_R10k").is_some());
        assert!(slot_samples[0][0].constant_value("CAL71_DCV1V").is_some());
        assert!(slot_samples[0][0]
            .constant_value("CAL176_ACAL_TEMP")
            .is_some());

        // Verify bus ordering: all 4 `ACAL ALL` commands MUST be sent before ANY `CAL? 72` query!
        let mut bus_cmds = Vec::new();
        while let Ok(b) = bus_rx.try_recv() {
            bus_cmds.push(b.payload);
        }
        let acal_positions: Vec<usize> = bus_cmds
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p.trim() == "ACAL ALL").then_some(i))
            .collect();
        let first_cal72_pos = bus_cmds
            .iter()
            .position(|p| p.trim() == "CAL? 72")
            .expect("CAL? 72 query present");
        assert_eq!(acal_positions.len(), 4, "4 ACAL ALL commands expected");
        assert!(
            *acal_positions.last().unwrap() < first_cal72_pos,
            "All 4 meters must receive ACAL ALL before the first meter's CAL? 72 is read!"
        );

        // Verify ManualEndpointQuery populates structured BusEvent address columns:
        ch.cmd_tx
            .send(EngineCommand::ManualEndpointQuery {
                endpoint: EndpointConfig::Simulated {
                    profile: "hp3458a_ref".into(),
                    pad: 22,
                },
                label: "3458A Golden".into(),
                is_3458a: true,
                query: "TEMP?".into(),
            })
            .unwrap();
        let mut got_manual = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(2)) {
            if let EngineEvent::ManualQueryReply { target, reply, .. } = ev {
                assert!(target.contains("3458A Golden") && target.contains("PAD 22"));
                assert!(reply.unwrap().parse::<f64>().is_ok());
                got_manual = true;
                break;
            }
        }
        assert!(got_manual);

        // Verify blackhole VXI-11 gateway times out cleanly and aborts with device/bus message!
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _blackhole_srv = std::thread::spawn(move || {
            if let Ok((_sock, _)) = listener.accept() {
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        let mut bad_cfg = Cal72MonitorConfig::new_with_mode(false);
        bad_cfg.log_dir = log_dir.clone();
        bad_cfg.io_timeout_secs = 2;
        bad_cfg.slots = vec![cal72_monitor::Cal72SlotConfig {
            slot_id: "slot_x".into(),
            label: "3459X".into(),
            enabled: true,
            endpoint: EndpointConfig::Vxi11Lan {
                host: format!("127.0.0.1:{}", addr.port()),
                interface: "gpib0".into(),
                pad: 11,
            },
            csv_override: None,
        }];
        let t_abort = Instant::now();
        ch.cmd_tx
            .send(EngineCommand::StartCal72Monitor {
                config: bad_cfg,
                capture_immediately: true,
            })
            .unwrap();
        let mut saw_comm_err = false;
        let mut saw_stopped_status = false;
        while Instant::now() < t_abort + Duration::from_secs(6) {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                match ev {
                    EngineEvent::Error { message, .. } => {
                        if message.contains("Check communication with '3459X'")
                            && message.contains("PAD 11")
                        {
                            saw_comm_err = true;
                        }
                    }
                    EngineEvent::Cal72Status {
                        active: false,
                        status_text,
                        ..
                    } if status_text.starts_with("ABORTED:") => {
                        saw_stopped_status = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(
            saw_comm_err,
            "Expected clear device/bus communication error"
        );
        assert!(
            saw_stopped_status,
            "Expected monitor to abort & stop cleanly"
        );
        assert!(t_abort.elapsed() < Duration::from_secs(5));

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&log_dir);
    }
}
