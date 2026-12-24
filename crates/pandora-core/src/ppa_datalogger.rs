//! Multi-instrument **Pandora-PPA Datalogger** engine (supports all Pandora DMMs,
//! Keithley/Tektronix DMM6500, and SMUs acting as detectors, including zero-SMU
//! configurations for manual or non-remote sources).
//!
//! Coherently stamps every captured sample point with live `Thermal Control A` and
//! `Thermal Control B` temperatures/setpoints whenever those controllers are active.

use crate::datalogger::{DatalogFunction, DatalogSample};
use crate::thermal_sweep::ThermalLiveSyncSnapshot;
use crate::vi_tracer::PpaInstrumentInstance;
use chrono::{DateTime, Utc};
use crossbeam_channel::{unbounded, Receiver, Sender};
use pandora_instruments::smu::{DeltaDetectorKind, SmuFamily, SmuProtocol};
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Shared live snapshots of Thermal Control A and B read coherently on every datalog sample.
#[derive(Debug, Clone, Default)]
pub struct SharedThermalSync {
    pub channel_a: Arc<Mutex<ThermalLiveSyncSnapshot>>,
    pub channel_b: Arc<Mutex<ThermalLiveSyncSnapshot>>,
}

impl SharedThermalSync {
    pub fn snapshot_a(&self) -> ThermalLiveSyncSnapshot {
        self.channel_a.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn snapshot_b(&self) -> ThermalLiveSyncSnapshot {
        self.channel_b.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

/// One configured detector channel inside a PPA Datalogger run (either a DMM or an SMU).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PpaDatalogChannelSpec {
    pub slot_id: String,
    pub label: String,
    pub family: SmuFamily,
    pub detector_kind: DeltaDetectorKind,
    pub endpoint: EndpointConfig,
    pub function: DatalogFunction,
    pub range: Option<f64>,
    pub nplc: f64,
    pub enabled: bool,
}

impl PpaDatalogChannelSpec {
    pub fn from_instance(inst: &PpaInstrumentInstance) -> Self {
        Self {
            slot_id: format!("INST-{}", inst.id),
            label: format!("{} [{}]", inst.alias, inst.display_summary()),
            family: inst.family,
            detector_kind: inst.detector_kind,
            endpoint: inst.endpoint.clone(),
            function: inst.datalog_function,
            range: inst.datalog_range,
            nplc: inst.datalog_nplc,
            enabled: inst.enabled && inst.datalog_enabled,
        }
    }
}

/// Configuration for a PPA Datalogger session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PpaDatalogConfig {
    pub channels: Vec<PpaDatalogChannelSpec>,
    pub sample_interval_secs: f64,
    /// Optional finite sample limit (`None` = continuous until operator clicks STOP).
    pub max_samples: Option<usize>,
    pub session_note: String,
}

impl Default for PpaDatalogConfig {
    fn default() -> Self {
        Self {
            channels: Vec::new(),
            sample_interval_secs: 1.0,
            max_samples: None,
            session_note: String::new(),
        }
    }
}

/// Single coherent sample emitted by the PPA Datalogger worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PpaDatalogPoint {
    pub slot_id: String,
    pub sample: DatalogSample,
    pub thermal_a_sv_c: Option<f64>,
    pub thermal_a_temp_c: Option<f64>,
    pub thermal_b_sv_c: Option<f64>,
    pub thermal_b_temp_c: Option<f64>,
}

/// Commands sent from the PPA GUI to the datalogger background worker.
#[derive(Debug, Clone)]
pub enum PpaDatalogCommand {
    Start(Box<PpaDatalogConfig>),
    Stop,
}

/// Events streamed from the PPA datalogger worker back to the GUI.
#[derive(Debug, Clone)]
pub enum PpaDatalogEvent {
    Status(String),
    Point(Box<PpaDatalogPoint>),
    Finished { total_points: usize, aborted: bool },
    Error(String),
}

/// Handle to the non-blocking PPA datalogger background worker.
pub struct PpaDatalogChannels {
    pub cmd_tx: Sender<PpaDatalogCommand>,
    pub evt_rx: Receiver<PpaDatalogEvent>,
    pub stop_flag: Arc<AtomicBool>,
}

/// Spawns the dedicated background thread for PPA Datalogger mode (0-SMU and mixed SMU+DMM).
pub fn spawn_ppa_datalogger_worker(thermal_sync: SharedThermalSync) -> PpaDatalogChannels {
    let (cmd_tx, cmd_rx) = unbounded::<PpaDatalogCommand>();
    let (evt_tx, evt_rx) = unbounded::<PpaDatalogEvent>();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop_flag);

    thread::Builder::new()
        .name("pandora-ppa-datalogger".to_string())
        .spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    PpaDatalogCommand::Stop => {
                        worker_stop.store(true, Ordering::SeqCst);
                    }
                    PpaDatalogCommand::Start(cfg) => {
                        worker_stop.store(false, Ordering::SeqCst);
                        run_ppa_datalog_session(&cfg, &worker_stop, &evt_tx, &thermal_sync);
                    }
                }
            }
        })
        .expect("spawn pandora-ppa-datalogger");

    PpaDatalogChannels {
        cmd_tx,
        evt_rx,
        stop_flag,
    }
}

fn simulate_detector_reading(
    ch: &PpaDatalogChannelSpec,
    seq: usize,
    elapsed_s: f64,
    t_a: Option<f64>,
    t_b: Option<f64>,
) -> f64 {
    let base = match ch.function {
        DatalogFunction::DcVolts => 10.0,
        DatalogFunction::AcVolts => 1.0,
        DatalogFunction::Ohms2W | DatalogFunction::Ohms4W => 10_000.0,
        DatalogFunction::DcCurrent | DatalogFunction::AcCurrent => 0.010,
        DatalogFunction::Frequency => 1_000.0,
    };
    let idx_hash = ch
        .slot_id
        .bytes()
        .fold(1u64, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u64)) as f64;
    let tc_ppm = t_a.or(t_b).map(|tc| (tc - 23.0) * -0.45).unwrap_or(0.0);
    let drift_ppm = 0.02 * (elapsed_s / 3600.0);
    let noise_ppm = 0.18 * ((seq as f64) * 1.37 + idx_hash * 0.13).sin()
        + 0.07 * ((seq as f64) * 3.11 + idx_hash * 0.29).cos();
    base * (1.0 + (tc_ppm + drift_ppm + noise_ppm) * 1e-6)
}

fn run_ppa_datalog_session(
    cfg: &PpaDatalogConfig,
    stop: &AtomicBool,
    evt_tx: &Sender<PpaDatalogEvent>,
    thermal_sync: &SharedThermalSync,
) {
    let active_channels: Vec<&PpaDatalogChannelSpec> =
        cfg.channels.iter().filter(|c| c.enabled).collect();
    if active_channels.is_empty() {
        let _ = evt_tx.send(PpaDatalogEvent::Error(
            "No enabled detector channels configured. Add a DMM or SMU in Hardware Setup.".into(),
        ));
        return;
    }

    let interval = cfg.sample_interval_secs.clamp(0.05, 3600.0);
    let _ = evt_tx.send(PpaDatalogEvent::Status(format!(
        "Datalogging {} detector channel(s) every {:.2} s (no sweep active)...",
        active_channels.len(),
        interval
    )));

    let hub = TransportHub::new();
    let timeout = Duration::from_secs(5);
    let mut sessions: BTreeMap<String, Box<dyn pandora_transport::GpibSession>> = BTreeMap::new();

    for ch in &active_channels {
        if matches!(ch.endpoint, EndpointConfig::Simulated { .. }) {
            continue;
        }
        match hub.open_session(
            &ch.label,
            ch.endpoint.clone(),
            WriteGateMode::SmuCharacterization {
                allow_hv_above_100v: false,
            },
        ) {
            Ok(mut sess) => {
                if !ch.family.is_smu() {
                    for cmd in ch.detector_kind.init_commands(1, ch.nplc) {
                        let _ = sess.write(&cmd, timeout);
                    }
                }
                sessions.insert(ch.slot_id.clone(), sess);
            }
            Err(e) => {
                let _ = evt_tx.send(PpaDatalogEvent::Error(format!(
                    "Failed to open {}: {e}",
                    ch.label
                )));
                return;
            }
        }
    }

    let started = Instant::now();
    let mut total_points = 0usize;
    let mut seq = 0usize;
    let mut aborted = false;

    loop {
        if stop.load(Ordering::SeqCst) {
            aborted = true;
            break;
        }
        if let Some(max_n) = cfg.max_samples {
            if seq >= max_n {
                break;
            }
        }

        let elapsed_s = started.elapsed().as_secs_f64();
        let snap_a = thermal_sync.snapshot_a();
        let snap_b = thermal_sync.snapshot_b();
        let ta_temp = snap_a
            .active
            .then_some(snap_a.ref_temp_c.or(snap_a.pv_temp_c))
            .flatten();
        let ta_sv = snap_a.active.then_some(snap_a.sv_temp_c).flatten();
        let tb_temp = snap_b
            .active
            .then_some(snap_b.ref_temp_c.or(snap_b.pv_temp_c))
            .flatten();
        let tb_sv = snap_b.active.then_some(snap_b.sv_temp_c).flatten();

        for ch in &active_channels {
            if stop.load(Ordering::SeqCst) {
                aborted = true;
                break;
            }
            let now: DateTime<Utc> = Utc::now();
            let value = if matches!(ch.endpoint, EndpointConfig::Simulated { .. }) {
                simulate_detector_reading(ch, seq, elapsed_s, ta_temp, tb_temp)
            } else if let Some(sess) = sessions.get_mut(&ch.slot_id) {
                let query = if ch.family.is_smu() {
                    SmuProtocol::measure_iv_query(ch.family, 1)
                } else {
                    ch.detector_kind.measure_voltage_query().to_string()
                };
                match sess.query(&query, timeout) {
                    Ok(reply) => DeltaDetectorKind::parse_voltage_reply(&reply).unwrap_or(f64::NAN),
                    Err(e) => {
                        let _ = evt_tx.send(PpaDatalogEvent::Status(format!(
                            "Read warning on {}: {e}",
                            ch.label
                        )));
                        continue;
                    }
                }
            } else {
                continue;
            };

            if !value.is_finite() {
                continue;
            }

            let sample = DatalogSample {
                timestamp_utc: now,
                elapsed_secs: elapsed_s,
                slot_id: ch.slot_id.clone(),
                value,
                unit: ch.function.unit().to_string(),
                function_label: format!(
                    "{} {}",
                    ch.function.short_label(),
                    ch.function.format_range(ch.range)
                ),
                env_temp_c: ta_temp.or(tb_temp),
                env_rh_pct: None,
                env_pressure_hpa: None,
                resumed_after_acal: false,
                gap_before_s: None,
                failed_reads_before: None,
            };

            let _ = evt_tx.send(PpaDatalogEvent::Point(Box::new(PpaDatalogPoint {
                slot_id: ch.slot_id.clone(),
                sample,
                thermal_a_sv_c: ta_sv,
                thermal_a_temp_c: ta_temp,
                thermal_b_sv_c: tb_sv,
                thermal_b_temp_c: tb_temp,
            })));
            total_points += 1;
        }

        seq += 1;
        if let Some(max_n) = cfg.max_samples {
            if seq >= max_n {
                break;
            }
        }

        let target_next = (seq as f64) * interval;
        while started.elapsed().as_secs_f64() < target_next {
            if stop.load(Ordering::SeqCst) {
                aborted = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if aborted {
            break;
        }
    }

    let _ = evt_tx.send(PpaDatalogEvent::Finished {
        total_points,
        aborted,
    });
}

/// Exports captured PPA Datalogger multi-channel samples (with Thermal Control A/B columns) to CSV.
pub fn export_ppa_datalog_csv(
    samples_by_slot: &BTreeMap<String, Vec<PpaDatalogPoint>>,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut w = BufWriter::new(file);
    writeln!(
        w,
        "slot_id,idx,timestamp_utc,elapsed_s,value,unit,function,thermal_a_sv_c,thermal_a_temp_c,thermal_b_sv_c,thermal_b_temp_c"
    )
    .map_err(|e| e.to_string())?;
    for (slot, pts) in samples_by_slot {
        for (idx, p) in pts.iter().enumerate() {
            let opt = |v: Option<f64>| v.map(|x| format!("{x:.5}")).unwrap_or_default();
            writeln!(
                w,
                "{},{},{},{:.4},{:.12e},{},{},{},{},{},{}",
                slot,
                idx,
                p.sample.timestamp_utc.to_rfc3339(),
                p.sample.elapsed_secs,
                p.sample.value,
                p.sample.unit,
                p.sample.function_label,
                opt(p.thermal_a_sv_c),
                opt(p.thermal_a_temp_c),
                opt(p.thermal_b_sv_c),
                opt(p.thermal_b_temp_c),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppa_datalogger_runs_zero_smu_dmm6500_and_stamps_thermal_ab() {
        let sync = SharedThermalSync::default();
        if let Ok(mut a) = sync.channel_a.lock() {
            a.active = true;
            a.sv_temp_c = Some(25.0);
            a.ref_temp_c = Some(24.98);
        }
        if let Ok(mut b) = sync.channel_b.lock() {
            b.active = true;
            b.sv_temp_c = Some(30.0);
            b.ref_temp_c = Some(30.02);
        }

        let channels = spawn_ppa_datalogger_worker(sync);
        let cfg = PpaDatalogConfig {
            channels: vec![PpaDatalogChannelSpec {
                slot_id: "INST-1".into(),
                label: "DMM6500-Bench".into(),
                family: SmuFamily::ExternalDmm,
                detector_kind: DeltaDetectorKind::KeithleyDmm6500,
                endpoint: EndpointConfig::Simulated {
                    profile: "dmm6500".into(),
                    pad: 16,
                },
                function: DatalogFunction::DcVolts,
                range: Some(10.0),
                nplc: 1.0,
                enabled: true,
            }],
            sample_interval_secs: 0.05,
            max_samples: Some(4),
            session_note: "Zero-SMU test".into(),
        };
        channels
            .cmd_tx
            .send(PpaDatalogCommand::Start(Box::new(cfg)))
            .expect("send start");

        let mut pts = Vec::new();
        while let Ok(evt) = channels.evt_rx.recv_timeout(Duration::from_secs(5)) {
            match evt {
                PpaDatalogEvent::Point(p) => pts.push(*p),
                PpaDatalogEvent::Finished { .. } => break,
                PpaDatalogEvent::Error(e) => panic!("unexpected error: {e}"),
                PpaDatalogEvent::Status(_) => {}
            }
        }
        assert_eq!(pts.len(), 4);
        assert_eq!(pts[0].thermal_a_sv_c, Some(25.0));
        assert_eq!(pts[0].thermal_a_temp_c, Some(24.98));
        assert_eq!(pts[0].thermal_b_sv_c, Some(30.0));
        assert_eq!(pts[0].thermal_b_temp_c, Some(30.02));
    }
}
