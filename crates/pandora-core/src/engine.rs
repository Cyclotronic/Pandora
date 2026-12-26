//! Background calibration, verification, GPIB monitor, and vault worker engine.

use crate::{
    cal72_monitor::{self, Cal72MonitorConfig, Cal72PollMode, Cal72Sample, Cal72SessionCheckpoint},
    datron_specs::{
        generate_datron_autocal_table, generate_datron_verification_table_for_profile,
        DatronLeadSetup, DatronSpecInterval,
    },
    manual_specs::{self, ManualVerificationRow, VerificationPointProfile},
    primary_dmm::{DmmBackupOutcome, PrimaryDmmReadError, PrimaryDmmSession},
    protocol::{
        backfill_missing_custom_point_functions, compute_best_fit_inl_ppm_fs,
        default_soak_delay_secs_for_point, export_ac_flatness_records, export_linearity_records,
        fluke_5790a_alternate_acv_points, fluke_5790a_granular_aci_points,
        fluke_5790a_granular_acv_points, recompute_ac_flatness_relative_metrics,
        truncate_to_source_digits, AcFlatnessPointRecord, AcFlatnessSweepConfig, CalCheckSummary,
        CalibratorFamily, CaptureStageMode, CurrentPostChoice, EngineChannels, EngineCommand,
        EngineEvent, EnvSensorConfig, FailedAttempt, GateCalibrator, GateContext, GateDecision,
        InstrumentRoles, LabEnvSummary, LinearityPointRecord, LinearityRefMeter,
        LinearitySweepConfig, LiveSampleEvent, LogLevel, ManualBusOp, OperatorGate,
        PointDetectorChoice, RangePointResult, ReadbackSource, RunConfiguration, SampleStage,
    },
    record_journal::{journal_file_name, RecordJournal},
    report, vault, CableHarnessMode, CalibrationPhase, SampleBurstStats, SpecGrade, WiringGroup,
};
use chrono::Utc;
use crossbeam_channel::{Receiver, Sender};
use pandora_instruments::{
    datron4708::{Datron4708Driver, DatronModel, DatronOutputRequest},
    fluke5700::{append_calcheck_csv, Fluke5700Driver},
    fluke5790a::FLUKE_5790A_MIN_MEASURABLE_V,
    hp3458a::{AcalKind, Hp3458ADriver},
    thp_sensor::poll_thp_reading_monitored,
    thp_sensor::ThpSensorConfig,
    units::format_out,
    CalFunction, CalibratorLiveState, CalibratorModel,
};
use pandora_transport::{
    gate::{
        HP3458A_HV_AC_MAX_FREQ_HZ, HP3458A_MAX_ACV_RMS_VOLTS, HP3458A_MAX_DCV_VOLTS,
        HP3458A_MAX_DIRECT_AMPS, HP3458A_MAX_PEAK_VOLTS, HP3458A_MAX_VOLT_HZ,
    },
    EndpointConfig, TransportHub, WriteGateMode,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum permissible closed-loop range trim correction (`0.5%` = `5,000 ppm`).
/// Any larger discrepancy indicates open/loose leads, wrong wiring, or gross instrument fault,
/// and aborts to `STBY` before sending `INCR` or `CAL_RNG STORE`.
const MAX_RANGE_TRIM_REL_FRACTION: f64 = 0.005;

/// Maximum permissible voltage drop across an external current shunt fed into HP 3458A `HI/LO`.
const MAX_SHUNT_BURDEN_VOLTS: f64 = 10.0;

/// Maximum peak voltage (`±200 V` peak rated, `±350 V` peak non-destructive) permitted on
/// HP 3458A `SENSE HI/LO` and `LO-to-GUARD` while a 5-wire pentahose or 6-wire hexahose is attached.
const HP3458A_SENSE_MAX_PEAK_VOLTS: f64 = 200.0;

/// Minimum interval between real LAN TCP polls to the THP sensor during fast sample bursts.
const THP_REAL_POLL_MIN_INTERVAL: Duration = Duration::from_millis(250);

fn upgrade_gate_mode_allow_hv(mode: WriteGateMode) -> WriteGateMode {
    match mode {
        WriteGateMode::VerificationOutput { .. } => WriteGateMode::VerificationOutput {
            allow_hv_above_100v: true,
        },
        WriteGateMode::ExtendedStandardOutput { .. } => WriteGateMode::ExtendedStandardOutput {
            allow_hv_above_100v: true,
        },
        WriteGateMode::CalibrationUnlocked { .. } => WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: true,
        },
        WriteGateMode::InteractiveConsole { .. } => WriteGateMode::InteractiveConsole {
            allow_hv_above_100v: true,
        },
        other => other,
    }
}

/// Settling time actually waited for one sweep step. The operator's requested soak is honoured in
/// full (the sweep panels allow up to 600 s); a negative or not-a-number request waits not at all.
/// `fast_settle_secs` is the simulator shortcut, applied only when it is `Some`.
fn effective_sweep_soak_secs(requested_secs: f64, fast_settle_secs: Option<f64>) -> f64 {
    if let Some(fast) = fast_settle_secs {
        return fast;
    }
    if requested_secs.is_finite() {
        requested_secs.max(0.0)
    } else {
        0.0
    }
}

/// Builds the identifier stamped on every point record of one campaign run: the UTC start time to
/// the millisecond plus eight hex digits, e.g. `20261216T153000.123Z-9f3a0007`. The low 16 bits of
/// the suffix are a process-wide counter (so ids made in one process never repeat); the high 16 bits
/// are mixed from the process id and the clock (so two processes starting in the same millisecond
/// differ). It carries no host name, user name or path.
fn new_run_id() -> String {
    use std::sync::atomic::AtomicU32;
    static RUN_COUNTER: AtomicU32 = AtomicU32::new(0);
    let now = Utc::now();
    let n = RUN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = now.timestamp_nanos_opt().unwrap_or(0) as u64;
    let mut state = nanos ^ (u64::from(std::process::id()) << 32);
    let mixed = splitmix64_next(&mut state);
    let suffix = (((mixed >> 48) as u32) << 16) | (n & 0xFFFF);
    format!("{}-{suffix:08x}", now.format("%Y%m%dT%H%M%S%.3fZ"))
}

/// Source label for readings taken with the HP 3458A of this run (the simulator when its endpoint is simulated).
/// The record of a try that failed: `attempt_index` counts from 0 as the retry loops do, the stored
/// attempt number from 1.
fn failed_attempt(attempt_index: usize, reason: &str) -> FailedAttempt {
    FailedAttempt {
        attempt: u32::try_from(attempt_index + 1).unwrap_or(u32::MAX),
        failed_at: Utc::now(),
        reason: reason.to_string(),
    }
}

fn readback_source_3458a(config: &RunConfiguration) -> ReadbackSource {
    let sim = matches!(config.meter_endpoint, EndpointConfig::Simulated { .. });
    match (config.primary_dmm, sim) {
        (crate::PrimaryReferenceDmm::Datron1271, true) => ReadbackSource::SimulatedDatron1271,
        (crate::PrimaryReferenceDmm::Datron1271, false) => ReadbackSource::Datron1271,
        (crate::PrimaryReferenceDmm::Datron1281, true) => ReadbackSource::SimulatedDatron1281,
        (crate::PrimaryReferenceDmm::Datron1281, false) => ReadbackSource::Datron1281,
        (crate::PrimaryReferenceDmm::Datron4950, true) => ReadbackSource::SimulatedDatron4950,
        (crate::PrimaryReferenceDmm::Datron4950, false) => ReadbackSource::Datron4950,
        (crate::PrimaryReferenceDmm::Fluke8508a, true) => ReadbackSource::SimulatedFluke8508a,
        (crate::PrimaryReferenceDmm::Fluke8508a, false) => ReadbackSource::Fluke8508a,
        (crate::PrimaryReferenceDmm::Keithley2001, true) => ReadbackSource::SimulatedKeithley2001,
        (crate::PrimaryReferenceDmm::Keithley2001, false) => ReadbackSource::Keithley2001,
        (crate::PrimaryReferenceDmm::Keithley2002, true) => ReadbackSource::SimulatedKeithley2002,
        (crate::PrimaryReferenceDmm::Keithley2002, false) => ReadbackSource::Keithley2002,
        (crate::PrimaryReferenceDmm::Hp34420a, true) => ReadbackSource::SimulatedHp34420a,
        (crate::PrimaryReferenceDmm::Hp34420a, false) => ReadbackSource::Hp34420a,
        (crate::PrimaryReferenceDmm::Keithley182, true) => ReadbackSource::SimulatedKeithley182,
        (crate::PrimaryReferenceDmm::Keithley182, false) => ReadbackSource::Keithley182,
        (crate::PrimaryReferenceDmm::Keithley2182, true) => ReadbackSource::SimulatedKeithley2182,
        (crate::PrimaryReferenceDmm::Keithley2182, false) => ReadbackSource::Keithley2182,
        (crate::PrimaryReferenceDmm::SiglentSdm3065x, true) => {
            ReadbackSource::SimulatedSiglentSdm3065x
        }
        (crate::PrimaryReferenceDmm::SiglentSdm3065x, false) => ReadbackSource::SiglentSdm3065x,
        (crate::PrimaryReferenceDmm::Hp3458A, true) => ReadbackSource::SimulatedHp3458A,
        (crate::PrimaryReferenceDmm::Hp3458A, false) => ReadbackSource::Hp3458A,
    }
}

/// Source label for readings taken with the Fluke 5790 of this run (the simulator when its endpoint is simulated).
fn readback_source_5790a(config: &RunConfiguration) -> ReadbackSource {
    if matches!(
        config.meter_5790a_endpoint,
        Some(EndpointConfig::Simulated { .. })
    ) {
        ReadbackSource::SimulatedFluke5790A
    } else {
        ReadbackSource::Fluke5790A
    }
}

fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn sample_std_dev_vec(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let mean = values.iter().sum::<f64>() / (values.len() as f64);
    let ssd: f64 = values.iter().map(|&v| (v - mean) * (v - mean)).sum();
    (ssd / ((values.len() - 1) as f64)).sqrt()
}

fn cap_env_samples(values: Vec<f64>) -> Vec<f64> {
    let max_pts = crate::MAX_STORED_BURST_SAMPLES;
    let n = values.len();
    if n <= max_pts || max_pts == 0 {
        return values;
    }
    if max_pts == 1 {
        return vec![values[0]];
    }
    (0..max_pts)
        .map(|k| {
            let idx = (k as u128 * (n - 1) as u128 / (max_pts - 1) as u128) as usize;
            values[idx]
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
struct BurstEnvCollector {
    temps_c: Vec<f64>,
    rhs_pct: Vec<f64>,
    pressures_hpa: Vec<f64>,
}

#[derive(Debug, Clone, Default)]
struct BurstEnvFields {
    env_temp_c: Option<f64>,
    env_rh_pct: Option<f64>,
    env_pressure_hpa: Option<f64>,
    env_temp_std_c: Option<f64>,
    env_rh_std_pct: Option<f64>,
    env_pressure_std_hpa: Option<f64>,
    env_sample_count: usize,
    env_temp_samples_c: Vec<f64>,
    env_rh_samples_pct: Vec<f64>,
    env_pressure_samples_hpa: Vec<f64>,
}

impl BurstEnvCollector {
    fn record(&mut self, reading: Option<(f64, f64, Option<f64>)>) {
        if let Some((t, h, p_opt)) = reading {
            if t.is_finite() {
                self.temps_c.push(t);
            }
            if h.is_finite() {
                self.rhs_pct.push(h);
            }
            if let Some(p) = p_opt.filter(|v| v.is_finite()) {
                self.pressures_hpa.push(p);
            }
        }
    }

    fn extend(&mut self, other: Self) {
        self.temps_c.extend(other.temps_c);
        self.rhs_pct.extend(other.rhs_pct);
        self.pressures_hpa.extend(other.pressures_hpa);
    }

    fn into_fields(self) -> BurstEnvFields {
        if self.temps_c.is_empty() {
            return BurstEnvFields::default();
        }
        let n = self.temps_c.len();
        let env_temp_c = Some(self.temps_c.iter().sum::<f64>() / (n as f64));
        let env_temp_std_c = Some(sample_std_dev_vec(&self.temps_c));
        let env_rh_pct = (!self.rhs_pct.is_empty())
            .then(|| self.rhs_pct.iter().sum::<f64>() / (self.rhs_pct.len() as f64));
        let env_rh_std_pct = (!self.rhs_pct.is_empty()).then(|| sample_std_dev_vec(&self.rhs_pct));
        let env_pressure_hpa = (!self.pressures_hpa.is_empty())
            .then(|| self.pressures_hpa.iter().sum::<f64>() / (self.pressures_hpa.len() as f64));
        let env_pressure_std_hpa =
            (!self.pressures_hpa.is_empty()).then(|| sample_std_dev_vec(&self.pressures_hpa));
        BurstEnvFields {
            env_temp_c,
            env_rh_pct,
            env_pressure_hpa,
            env_temp_std_c,
            env_rh_std_pct,
            env_pressure_std_hpa,
            env_sample_count: n,
            env_temp_samples_c: cap_env_samples(self.temps_c),
            env_rh_samples_pct: cap_env_samples(self.rhs_pct),
            env_pressure_samples_hpa: cap_env_samples(self.pressures_hpa),
        }
    }
}

fn poll_env_sample_throttled(
    env_cfg: &EnvSensorConfig,
    monitor: &pandora_transport::BusMonitor,
    simulated: bool,
    latest_env: &mut Option<(f64, f64, Option<f64>)>,
    latest_read_at: &mut Option<chrono::DateTime<Utc>>,
    last_real_poll: &mut Option<Instant>,
    ev_tx: &Sender<EngineEvent>,
) -> Option<(f64, f64, Option<f64>)> {
    if !env_cfg.enabled {
        *latest_env = None;
        *latest_read_at = None;
        return None;
    }
    if !simulated
        && latest_env.is_some()
        && last_real_poll.is_some_and(|t| t.elapsed() < THP_REAL_POLL_MIN_INTERVAL)
    {
        return *latest_env;
    }
    if !simulated {
        *last_real_poll = Some(Instant::now());
    }
    let cfg = ThpSensorConfig {
        enabled: true,
        host: env_cfg.host.clone(),
        port: env_cfg.port,
        timeout_ms: 1500,
    };
    match poll_thp_reading_monitored(&cfg, Some(monitor), simulated) {
        Ok(r) => {
            *latest_env = Some((r.temp_c, r.rh_pct, r.pressure_hpa));
            *latest_read_at = Some(Utc::now());
        }
        Err(e) => {
            if latest_env.is_none() {
                let _ = ev_tx.send(EngineEvent::Log {
                    timestamp: Utc::now(),
                    level: LogLevel::Warn,
                    message: format!(
                        "LAN THP sensor ({}:{}) read warning: {e}",
                        env_cfg.host, env_cfg.port
                    ),
                });
            }
        }
    }
    *latest_env
}

fn compute_fluke_limits(config: &RunConfiguration, hv_allowed: bool) -> (f64, f64) {
    let v_lim = if config.current_post.is_datron_4600_solo() {
        // Hard software/hardware clamp protecting Model 4600 Solo INPUT terminals (<= 11.0 V).
        crate::datron_specs::DATRON_4600_SOLO_MAX_VREF_V
    } else if hv_allowed {
        1005.0
    } else {
        105.0
    };
    let has_shunt = config.external_shunt_ohms.is_some()
        || (config.operation_mode == crate::OperationMode::ExtendedCalibration
            && config.extended_standards.use_fixed_current_shunts);
    let a_lim =
        if has_shunt && config.current_post == crate::protocol::CurrentPostChoice::Boost5725A {
            11.0
        } else if has_shunt {
            2.2
        } else {
            1.1
        };
    (v_lim, a_lim)
}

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
    // ACV never uses 4-wire sense leads: > 200 V pk requires HV 2-wire leads (SENSE unplugged),
    // and <= 200 V pk always shows 2-wire voltage leads (`DmmVoltageLeads`) regardless of harness.
    if func_code == "ACV" {
        if max_mag.abs() * std::f64::consts::SQRT_2 > HP3458A_SENSE_MAX_PEAK_VOLTS + 1e-6 {
            return WiringGroup::DmmHighVoltage2WireLeads;
        }
        return WiringGroup::DmmVoltageLeads;
    }
    match harness {
        CableHarnessMode::Pentahose5Wire => WiringGroup::DmmPentahose5Wire,
        CableHarnessMode::Hexahose6WireGuard => WiringGroup::DmmHexahose6Wire,
        CableHarnessMode::IndividualLeads | CableHarnessMode::ShieldedServiceManual => {
            match func_code {
                "DCV" | "ACV" => WiringGroup::DmmVoltageLeads,
                "OHM2W" | "RES2W" if max_mag >= 10e6 => WiringGroup::DmmHighResistance2WGuarded,
                "OHM2W" | "RES2W" => WiringGroup::DmmVoltageLeads,
                // Fluke 57xx supports 4-wire EXTSENSE for 10 MOhm and 19 MOhm, but not 100 MOhm.
                "OHM" if max_mag >= 50e6 => WiringGroup::DmmHighResistance2WGuarded,
                "OHM" => WiringGroup::DmmResistance4WLeads,
                "DCI" | "ACI" => WiringGroup::DmmCurrentLeads {
                    external_shunt_ohms: None,
                },
                _ => WiringGroup::OpenTerminals,
            }
        }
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

fn canonical_endpoint_identity(ep: &EndpointConfig) -> (String, String, u8, Option<u8>) {
    let norm_host = |h: &str| -> String {
        let trimmed = h.trim().to_ascii_lowercase();
        let host_only = trimmed
            .rsplit_once(':')
            .map(|(lhs, _)| lhs)
            .unwrap_or(trimmed.as_str());
        if host_only == "localhost" || host_only == "[::1]" || host_only == "::1" {
            "127.0.0.1".to_string()
        } else {
            host_only.to_string()
        }
    };
    match ep {
        EndpointConfig::Simulated { pad, .. } => ("sim".to_string(), "sim".to_string(), *pad, None),
        EndpointConfig::Vxi11Lan {
            host,
            interface,
            pad,
            sad,
        } => (
            "lan_gpib".to_string(),
            format!(
                "{}/{}",
                norm_host(host),
                interface.trim().to_ascii_lowercase()
            ),
            *pad,
            sad.map(|s| pandora_transport::normalize_gpib_sad(s).unwrap_or(s)),
        ),
        EndpointConfig::LxiRaw { host, port, .. } => (
            "lxi_raw".to_string(),
            format!("{}:{port}", norm_host(host)),
            0,
            None,
        ),
        EndpointConfig::LxiVxi11 { host, device } => {
            let dev = device.trim();
            let dev_norm = if dev.is_empty() {
                "inst0".to_string()
            } else {
                dev.to_ascii_lowercase()
            };
            (
                "lxi_vxi11".to_string(),
                format!("{}/{dev_norm}", norm_host(host)),
                0,
                None,
            )
        }
        EndpointConfig::PrologixEthernet {
            host, port, pad, ..
        } => (
            "prologix_eth".to_string(),
            format!("{}:{port}", norm_host(host)),
            *pad,
            None,
        ),
        EndpointConfig::PrologixUsb { port_name, pad, .. } => (
            "prologix_usb".to_string(),
            port_name.trim().to_ascii_lowercase(),
            *pad,
            None,
        ),
        EndpointConfig::Visa { resource } => {
            let r = resource.trim();
            let parts: Vec<&str> = r.split("::").collect();
            if r.to_ascii_uppercase().starts_with("TCPIP") && parts.len() >= 3 {
                let host = norm_host(parts[1]);
                let segs: Vec<&str> = parts[2].split(',').collect();
                if segs.len() >= 2 {
                    if let Ok(pad) = segs[1].trim().parse::<u8>() {
                        let sad = segs
                            .get(2)
                            .and_then(|s| s.trim().parse::<u8>().ok())
                            .map(|s| pandora_transport::normalize_gpib_sad(s).unwrap_or(s));
                        return (
                            "lan_gpib".to_string(),
                            format!("{host}/{}", segs[0].trim().to_ascii_lowercase()),
                            pad,
                            sad,
                        );
                    }
                }
            } else if parts.len() >= 2 {
                if let Ok(pad) = parts[1].trim().parse::<u8>() {
                    return (
                        "local_gpib".to_string(),
                        parts[0].trim().to_ascii_lowercase(),
                        pad,
                        None,
                    );
                }
            }
            ("visa".to_string(), r.to_ascii_lowercase(), 0, None)
        }
    }
}

fn endpoints_refer_to_same_instrument(a: &EndpointConfig, b: &EndpointConfig) -> bool {
    a == b || canonical_endpoint_identity(a) == canonical_endpoint_identity(b)
}

pub fn spawn_engine() -> EngineChannels {
    spawn_engine_with_hub(TransportHub::new())
}

pub fn spawn_engine_with_hub(hub: TransportHub) -> EngineChannels {
    let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
    let (ev_tx, event_rx) = crossbeam_channel::unbounded();
    let emergency_stop = Arc::new(AtomicBool::new(false));
    let reset_epoch = Arc::new(AtomicU64::new(0));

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
    let cal72_emergency_flag = Arc::new(AtomicBool::new(false));
    let cal72_shutdown_flag = Arc::new(AtomicBool::new(false));
    let leased_campaign_meter: Arc<std::sync::Mutex<Option<EndpointConfig>>> =
        Arc::new(std::sync::Mutex::new(None));
    let active_calibrator_ep: Arc<std::sync::Mutex<Option<(EndpointConfig, CalibratorFamily)>>> =
        Arc::new(std::sync::Mutex::new(None));
    let active_5790a_ep: Arc<
        std::sync::Mutex<Option<(EndpointConfig, crate::protocol::Meter5790AInputChoice)>>,
    > = Arc::new(std::sync::Mutex::new(None));
    let active_meter_ep: Arc<
        std::sync::Mutex<Option<(EndpointConfig, crate::PrimaryReferenceDmm)>>,
    > = Arc::new(std::sync::Mutex::new(None));

    let cal72_stop_router = cal72_stop_flag.clone();
    let cal72_emergency_router = cal72_emergency_flag.clone();
    let cal72_shutdown_router = cal72_shutdown_flag.clone();
    let emergency_stop_router = emergency_stop.clone();
    let reset_epoch_router = reset_epoch.clone();
    let active_cal_ep_router = active_calibrator_ep.clone();
    let active_5790a_ep_router = active_5790a_ep.clone();
    let active_meter_ep_router = active_meter_ep.clone();
    let hub_router = hub.clone();
    let ev_tx_router = ev_tx.clone();
    let paused = Arc::new(AtomicBool::new(false));
    let paused_router = paused.clone();
    let meter_blank_display_flag = Arc::new(AtomicBool::new(false));
    let meter_blank_display_router = meter_blank_display_flag.clone();
    let last_phase_status: Arc<std::sync::Mutex<(Option<CalibrationPhase>, f32, bool)>> =
        Arc::new(std::sync::Mutex::new((None, 0.0, false)));
    let last_phase_router = last_phase_status.clone();

    let _ = thread::Builder::new()
        .name("cal5700-cmd-router".into())
        .spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    EngineCommand::SetPaused { paused: p } => {
                        paused_router.store(p, Ordering::SeqCst);
                        let _ = ev_tx_router.send(EngineEvent::PausedStateChanged { paused: p });
                        if p {
                            if let Ok(lp) = last_phase_router.lock() {
                                if lp.2 {
                                    let _ = ev_tx_router.send(EngineEvent::PhaseStatus {
                                        phase: lp.0,
                                        step_title: "Paused — click Resume to continue".to_string(),
                                        progress_0_to_1: lp.1,
                                        running: true,
                                    });
                                }
                            }
                        }
                    }
                    EngineCommand::Shutdown => {
                        emergency_stop_router.store(true, Ordering::SeqCst);
                        cal72_shutdown_router.store(true, Ordering::SeqCst);
                        cal72_stop_router.store(true, Ordering::SeqCst);
                        let _ = cal_cmd_tx.send(EngineCommand::Shutdown);
                        let _ = cal72_cmd_tx.send(EngineCommand::Shutdown);
                        break;
                    }
                    EngineCommand::EmergencyStandby => {
                        let _epoch = reset_epoch_router.fetch_add(1, Ordering::SeqCst) + 1;
                        paused_router.store(false, Ordering::SeqCst);
                        emergency_stop_router.store(true, Ordering::SeqCst);
                        // Reset All (Esc) aborts all active hardware workers, including the
                        // 3458A stability monitor and datalogger, clears `monitoring_active`
                        // so ACAL cycling stays stopped, and resets connected hardware.
                        cal72_emergency_router.store(true, Ordering::SeqCst);
                        cal72_stop_router.store(true, Ordering::SeqCst);
                        // Discard any already-queued non-Shutdown commands before Reset All runs.
                        let mut saw_shutdown = false;
                        while let Ok(queued) = cmd_rx.try_recv() {
                            if matches!(queued, EngineCommand::Shutdown) {
                                saw_shutdown = true;
                            }
                        }
                        let _ = ev_tx_router.send(EngineEvent::PausedStateChanged { paused: false });
                        let opt_cal = active_cal_ep_router.lock().ok().and_then(|g| g.clone());
                        let opt_5790a_ep = active_5790a_ep_router.lock().ok().and_then(|g| g.clone());
                        let opt_meter_ep = active_meter_ep_router.lock().ok().and_then(|g| g.clone());
                        let hub_stby = hub_router.clone();
                        let ev_stby = ev_tx_router.clone();
                        let _ = thread::Builder::new()
                            .name("cal5700-emerg-stby".into())
                            .spawn(move || {
                                let mut reset_notes: Vec<String> = Vec::new();
                                if let Some((ep, fam)) = opt_cal {
                                    let bus_lock = hub_stby.bus_lock_for(&ep);
                                    let _guard = bus_lock.try_lock_for(Duration::from_secs(2));
                                    let tgt = ep.format_bus_target(fam.short_label(), false);
                                    match hub_stby.open_session_with_timeout(
                                        &tgt,
                                        ep,
                                        WriteGateMode::ReadOnly,
                                        Duration::from_secs(2),
                                    ) {
                                        Ok(mut sess) => {
                                            if fam.is_fluke() {
                                                let mut drv = Fluke5700Driver::new(sess)
                                                    .with_io_timeout(Duration::from_secs(2));
                                                if let Err(e) = drv.emergency_reset_all() {
                                                    let _ = ev_stby.send(EngineEvent::Log {
                                                        timestamp: Utc::now(),
                                                        level: LogLevel::Error,
                                                        message: format!(
                                                            "Reset All calibrator STBY/Clear/*RST failed: {e}"
                                                        ),
                                                    });
                                                } else {
                                                    reset_notes.push(format!("{} STBY+Clear+*RST", fam.short_label()));
                                                }
                                            } else {
                                                let mut drv = Datron4708Driver::with_timeout(
                                                    &mut *sess,
                                                    Duration::from_secs(2),
                                                );
                                                if let Err(e) = drv.emergency_reset_all() {
                                                    let _ = ev_stby.send(EngineEvent::Log {
                                                        timestamp: Utc::now(),
                                                        level: LogLevel::Error,
                                                        message: format!(
                                                            "Reset All Datron O0=/Clear failed: {e}"
                                                        ),
                                                    });
                                                } else {
                                                    reset_notes.push(format!("{} O0=+Clear", fam.short_label()));
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            let _ = ev_stby.send(EngineEvent::Log {
                                                timestamp: Utc::now(),
                                                level: LogLevel::Error,
                                                message: format!(
                                                    "Reset All calibrator session open failed: {e}"
                                                ),
                                            });
                                        }
                                    }
                                }
                                if let Some((ep5790, inp_choice)) = opt_5790a_ep {
                                    let lock5790 = hub_stby.bus_lock_for(&ep5790);
                                    let _g5790 = lock5790.try_lock_for(Duration::from_secs(2));
                                    let tgt5790 = ep5790.format_bus_target("Fluke 5790A", false);
                                    if let Ok(sess5790) = hub_stby.open_session_with_timeout(
                                        &tgt5790,
                                        ep5790,
                                        WriteGateMode::VerificationOutput {
                                            allow_hv_above_100v: false,
                                        },
                                        Duration::from_secs(4),
                                    ) {
                                        let mut drv5790 =
                                            pandora_instruments::Fluke5790ADriver::new(sess5790)
                                                .with_io_timeout(Duration::from_secs(4));
                                        let _ = drv5790.emergency_reset_all();
                                        let _ = drv5790.park_safe_1000v(inp_choice.to_driver_input());
                                        reset_notes.push("5790A Clear+*RST+1000V park".into());
                                    }
                                }
                                if let Some((ep3458, dmm_kind)) = opt_meter_ep {
                                    let lock3458 = hub_stby.bus_lock_for(&ep3458);
                                    let _g3458 = lock3458.try_lock_for(Duration::from_secs(2));
                                    let tgt3458 = ep3458.format_bus_target(dmm_kind.short_label(), true);
                                    if let Ok(sess3458) = hub_stby.open_session_with_timeout(
                                        &tgt3458,
                                        ep3458,
                                        WriteGateMode::ReadOnly,
                                        Duration::from_secs(2),
                                    ) {
                                        if dmm_kind == crate::PrimaryReferenceDmm::Hp3458A {
                                            let mut drv3458 =
                                                Hp3458ADriver::new(sess3458).with_io_timeout(Duration::from_secs(2));
                                            if let Err(e) = drv3458.emergency_reset_all() {
                                                let _ = ev_stby.send(EngineEvent::Log {
                                                    timestamp: Utc::now(),
                                                    level: LogLevel::Error,
                                                    message: format!(
                                                        "Reset All 3458A Clear+RESET failed: {e}"
                                                    ),
                                                });
                                            } else {
                                                reset_notes.push("3458A Clear+RESET".into());
                                            }
                                        } else {
                                            let cfg = RunConfiguration {
                                                primary_dmm: dmm_kind,
                                                ..RunConfiguration::default()
                                            };
                                            let mut dmm = PrimaryDmmSession::new(
                                                sess3458,
                                                &cfg,
                                                Duration::from_secs(2),
                                            );
                                            dmm.emergency_reset();
                                            reset_notes.push(format!("{} reset/park", dmm_kind.short_label()));
                                        }
                                    }
                                }
                                let summary = if reset_notes.is_empty() {
                                    "Reset All completed — all hardware workers stopped; returned to Start/Idle.".to_string()
                                } else {
                                    format!(
                                        "Reset All completed ({}) — all hardware workers stopped; returned to Start/Idle.",
                                        reset_notes.join(", ")
                                    )
                                };
                                let _ = ev_stby.send(EngineEvent::Log {
                                    timestamp: Utc::now(),
                                    level: LogLevel::Warn,
                                    message: summary.clone(),
                                });
                                let _ = ev_stby.send(EngineEvent::PhaseStatus {
                                    phase: None,
                                    step_title: "Reset All completed — Idle".to_string(),
                                    progress_0_to_1: 0.0,
                                    running: false,
                                });
                                let _ = ev_stby.send(EngineEvent::ResetAllCompleted { summary });
                            });
                        let _ = cal_cmd_tx.send(EngineCommand::EmergencyStandby);
                        let _ = cal72_cmd_tx.send(EngineCommand::EmergencyStandby);
                        if saw_shutdown {
                            cal72_shutdown_router.store(true, Ordering::SeqCst);
                            let _ = cal_cmd_tx.send(EngineCommand::Shutdown);
                            let _ = cal72_cmd_tx.send(EngineCommand::Shutdown);
                            break;
                        }
                    }
                    EngineCommand::ConnectAndPoll { ref config }
                    | EngineCommand::StartCampaign { ref config, .. }
                    | EngineCommand::StartLinearitySweep { ref config, .. }
                    | EngineCommand::StartAcFlatnessSweep { ref config, .. }
                    | EngineCommand::Run5790ASelfTest { ref config, .. }
                    | EngineCommand::Read5790ACalReport { ref config, .. }
                    | EngineCommand::Run5790ADcZero { ref config } => {
                        if !matches!(cmd, EngineCommand::ConnectAndPoll { .. }) {
                            paused_router.store(false, Ordering::SeqCst);
                        }
                        if let Ok(mut g) = active_cal_ep_router.lock() {
                            *g = Some((
                                config.calibrator_endpoint.clone(),
                                config.calibrator_family,
                            ));
                        }
                        if let Ok(mut g5) = active_5790a_ep_router.lock() {
                            *g5 = config
                                .meter_5790a_endpoint
                                .clone()
                                .map(|ep| (ep, config.meter_5790a_input));
                        }
                        if let Ok(mut gm) = active_meter_ep_router.lock() {
                            *gm = config
                                .meter_3458a_enabled
                                .then(|| (config.meter_endpoint.clone(), config.primary_dmm));
                        }
                        let _ = cal_cmd_tx.send(cmd);
                    }
                    EngineCommand::StopCal72Monitor => {
                        cal72_stop_router.store(true, Ordering::SeqCst);
                        let _ = cal72_cmd_tx.send(EngineCommand::StopCal72Monitor);
                    }
                    EngineCommand::ArchiveAndResetAllCal72 {
                        config,
                        start_immediately,
                    } => {
                        cal72_emergency_router.store(false, Ordering::SeqCst);
                        cal72_stop_router.store(!start_immediately, Ordering::SeqCst);
                        let _ = cal72_cmd_tx.send(EngineCommand::ArchiveAndResetAllCal72 {
                            config,
                            start_immediately,
                        });
                    }
                    EngineCommand::UpdateCal72Schedule { .. }
                    | EngineCommand::SetCal72SlotDisplayBlank { .. }
                    | EngineCommand::SetCal72SampleAnnotation { .. }
                    | EngineCommand::StopDatalogger => {
                        let _ = cal72_cmd_tx.send(cmd);
                    }
                    EngineCommand::SetMeter3458ADisplayBlank { blank_display, .. } => {
                        meter_blank_display_router.store(blank_display, Ordering::SeqCst);
                        let _ = cal_cmd_tx.send(cmd);
                    }
                    EngineCommand::LoadOrResumeCal72Session { .. }
                    | EngineCommand::StartCal72Monitor { .. }
                    | EngineCommand::StartDatalogger { .. }
                    | EngineCommand::TriggerCal72PollNow { .. }
                    | EngineCommand::ImportExternalCal72Log { .. }
                    | EngineCommand::ArchiveAndResetCal72Slot { .. } => {
                        cal72_emergency_router.store(false, Ordering::SeqCst);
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
        reset_epoch: reset_epoch.clone(),
        active_epoch: 0,
        last_fault_standby_confirmed: true,
        failed_link_target: None,
        leased_campaign_meter: leased_campaign_meter.clone(),
        active_calibrator_ep,
        active_wiring: None,
        skipped_wiring_group: None,
        latest_env: None,
        last_real_env_poll: None,
        latest_env_read_at: None,
        active_campaign_harness: CableHarnessMode::IndividualLeads,
        hv_continuity_verified_for_wiring: false,
        shunt_continuity_verified_for_wiring: false,
        next_gate_id: 0,
        current_run_id: None,
        current_capture_stage: None,
        current_instrument_roles: None,
        resolved_plans: Vec::new(),
        journal: std::sync::Mutex::new(None),
        journal_want: std::sync::Mutex::new(None),
        journal_backlog: std::sync::Mutex::new(Vec::new()),
        journal_fault_active: AtomicBool::new(false),
        diag_bundle_fault_active: AtomicBool::new(false),
        last_calibrator_ep: None,
        last_config: RunConfiguration::default(),
        last_phase_status,
        paused: paused.clone(),
        parked_5790a_in_run: false,
        meter_blank_display_flag,
        deferred_cmds: std::collections::VecDeque::new(),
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
        emergency_flag: cal72_emergency_flag,
        shutdown_flag: cal72_shutdown_flag,
        leased_campaign_meter,
        active: false,
        cycle_in_progress: false,
        config: Cal72MonitorConfig::default(),
        last_cycle_utc: None,
        next_due_utc: None,
        histories: std::collections::BTreeMap::new(),
        consecutive_comm_failures: 0,
        deferred_cmds: std::collections::VecDeque::new(),
        datalog_active: false,
        datalog_config: None,
        datalog_started_utc: None,
        datalog_next_tick: None,
        datalog_needs_reconfigure: false,
        datalog_just_resumed_after_acal: false,
        datalog_gaps: crate::datalogger::DatalogGapTracker::default(),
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
        paused,
    }
}

/// What the record journal of one run needs to be opened (again).
#[derive(Debug, Clone)]
struct JournalWant {
    dir: PathBuf,
    run_id: String,
    capture_stage: CaptureStageMode,
    roles: InstrumentRoles,
    resolved_plan: crate::resolved_plan::ResolvedTestPlan,
}

/// Names the record journal in storage-fault reports.
const RECORD_JOURNAL_SOURCE: &str = "Record journal";

/// Test-only: `(run output folder, bundle base folder)` pairs read by `auto_bundle_base_dir`.
#[cfg(test)]
static TEST_BUNDLE_BASE_OVERRIDES: std::sync::Mutex<Vec<(PathBuf, PathBuf)>> =
    std::sync::Mutex::new(Vec::new());

/// Names the automatic diagnostics bundle in storage-fault reports.
const DIAG_BUNDLE_SOURCE: &str = "Diagnostics bundle";

struct EngineWorker {
    hub: TransportHub,
    cmd_rx: Receiver<EngineCommand>,
    ev_tx: Sender<EngineEvent>,
    emergency_stop: Arc<AtomicBool>,
    reset_epoch: Arc<AtomicU64>,
    active_epoch: u64,
    last_fault_standby_confirmed: bool,
    /// Instrument whose link failed during the current campaign (`InstrumentStateUnknown` target),
    /// recorded where the failing call returned so the campaign error is attributed correctly.
    failed_link_target: Option<&'static str>,
    leased_campaign_meter: Arc<std::sync::Mutex<Option<EndpointConfig>>>,
    active_calibrator_ep: Arc<std::sync::Mutex<Option<(EndpointConfig, CalibratorFamily)>>>,
    active_wiring: Option<WiringGroup>,
    skipped_wiring_group: Option<WiringGroup>,
    latest_env: Option<(f64, f64, Option<f64>)>,
    last_real_env_poll: Option<Instant>,
    /// When `latest_env` was successfully read from the sensor (or generated, in simulation).
    latest_env_read_at: Option<chrono::DateTime<Utc>>,
    active_campaign_harness: CableHarnessMode,
    hv_continuity_verified_for_wiring: bool,
    shunt_continuity_verified_for_wiring: bool,
    next_gate_id: u64,
    /// Identifier of the campaign run in progress, stamped on its point records.
    current_run_id: Option<String>,
    /// Capture stage of the campaign run in progress, stamped on its point records.
    current_capture_stage: Option<CaptureStageMode>,
    /// Instrument roles of the campaign run in progress, stamped on its point records.
    current_instrument_roles: Option<InstrumentRoles>,
    /// Immutable resolved test plans captured at the start of each campaign run in this session.
    resolved_plans: Vec<crate::resolved_plan::ResolvedTestPlan>,
    /// Record journal of the campaign run in progress; `None` when there is none or it was dropped
    /// after an error (see `journal_point`).
    journal: std::sync::Mutex<Option<RecordJournal>>,
    /// Where and how the current run's record journal is to be written; `None` when the run has no
    /// journal. Kept so a journal that could not be opened or written can be retried.
    journal_want: std::sync::Mutex<Option<JournalWant>>,
    /// Point records that were emitted but are not yet in the journal file (its writes failed).
    /// Retried, oldest first, before anything newer is written.
    journal_backlog: std::sync::Mutex<Vec<RangePointResult>>,
    /// True while the record journal has a standing write failure the operator was told about.
    journal_fault_active: AtomicBool,
    /// True while the last automatic diagnostics bundle could not be written.
    diag_bundle_fault_active: AtomicBool,
    last_calibrator_ep: Option<EndpointConfig>,
    last_config: RunConfiguration,
    #[allow(dead_code)]
    last_phase_status: Arc<std::sync::Mutex<(Option<CalibrationPhase>, f32, bool)>>,
    paused: Arc<AtomicBool>,
    parked_5790a_in_run: bool,
    meter_blank_display_flag: Arc<AtomicBool>,
    deferred_cmds: std::collections::VecDeque<EngineCommand>,
}

struct Cal72MonitorWorker {
    hub: TransportHub,
    cmd_rx: Receiver<EngineCommand>,
    ev_tx: Sender<EngineEvent>,
    stop_flag: Arc<AtomicBool>,
    /// Set by the router on Reset All (`EmergencyStandby`) so an in-flight ACAL/cycle aborts
    /// immediately, clears `monitoring_active`, and resets connected 3458A hardware without
    /// issuing trailing `LOCAL` or polling traffic.
    emergency_flag: Arc<AtomicBool>,
    /// Set by the router on app close, before it raises `stop_flag` to interrupt a running cycle.
    shutdown_flag: Arc<AtomicBool>,
    leased_campaign_meter: Arc<std::sync::Mutex<Option<EndpointConfig>>>,
    active: bool,
    cycle_in_progress: bool,
    config: Cal72MonitorConfig,
    last_cycle_utc: Option<chrono::DateTime<Utc>>,
    next_due_utc: Option<chrono::DateTime<Utc>>,
    histories: std::collections::BTreeMap<String, Vec<Cal72Sample>>,
    consecutive_comm_failures: u32,
    deferred_cmds: std::collections::VecDeque<EngineCommand>,
    datalog_active: bool,
    datalog_config: Option<crate::datalogger::DatalogSessionConfig>,
    datalog_started_utc: Option<chrono::DateTime<Utc>>,
    datalog_next_tick: Option<Instant>,
    datalog_needs_reconfigure: bool,
    datalog_just_resumed_after_acal: bool,
    datalog_gaps: crate::datalogger::DatalogGapTracker,
}

#[derive(Debug)]
enum CampaignAbort {
    EmergencyStop,
    GateAborted,
    Error(String),
}

/// Concise human-readable label for an [`OperatorGate`] written to the activity log.
fn operator_gate_log_label(gate: &OperatorGate) -> String {
    match gate {
        OperatorGate::WiringChange { title, .. } => format!("Wiring change: {title}"),
        OperatorGate::AcalRecommended { .. } => "ACAL recommended".to_string(),
        OperatorGate::ConfirmCalStore { .. } => "Confirm CAL_STORE".to_string(),
        OperatorGate::DiagnosticFaultHalt { substate, .. } => {
            format!("Diagnostic fault halt: {substate}")
        }
        OperatorGate::ConfirmHighVoltage {
            max_voltage_v,
            function,
        } => format!("Confirm HV ({function}, {max_voltage_v:.1} V)"),
        OperatorGate::ProtocolStepGate {
            point_label,
            message,
            ..
        } => format!("Protocol step ({point_label}): {message}"),
    }
}

fn gate_decision_log_label(decision: GateDecision) -> String {
    match decision {
        GateDecision::Proceed => "Proceed".to_string(),
        GateDecision::ProceedWithHarness(h) => format!("Proceed ({h:?})"),
        GateDecision::RunAcalThenProceed => "Run ACAL then proceed".to_string(),
        GateDecision::SkipStep => "Skip step".to_string(),
        GateDecision::AbortToStandby => "Abort to standby".to_string(),
    }
}

/// Returns the URL fragment anchor (`#section`) in the illustrated HTML Wiring & Procedure Help
/// corresponding to `group`.
pub fn help_anchor_for_wiring_group(group: WiringGroup) -> &'static str {
    match group {
        WiringGroup::OpenTerminals | WiringGroup::Meter3458AZeroShort { .. } => "#zero",
        WiringGroup::Artifact10V { .. }
        | WiringGroup::ArtifactResistance4W { .. }
        | WiringGroup::Meter3458AArtifact10V
        | WiringGroup::Meter3458AArtifact10k
        | WiringGroup::Meter3458AAcScal => "#artifacts",
        WiringGroup::DmmPentahose5Wire => "#pentahose",
        WiringGroup::DmmHexahose6Wire => "#hexahose",
        WiringGroup::DmmHighResistance2WGuarded => "#high-ohm",
        WiringGroup::DmmHighVoltage2WireLeads
        | WiringGroup::Extended752ADivider { .. }
        | WiringGroup::Extended5790AAcv { .. }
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

/// Bezel state for a Datron that has just read back `O0` standby.
fn datron_standby_state(model: DatronModel, firmware: &str) -> CalibratorLiveState {
    let final_model = match model {
        DatronModel::Datron4808 => CalibratorModel::Datron4808,
        DatronModel::Datron4708 => CalibratorModel::Datron4708,
    };
    CalibratorLiveState {
        state_certainty: pandora_instruments::HardwareStateCertainty::Verified,
        live_uncert_ppm: None,
        cur_post: "FRONT".to_string(),
        updated_at: Utc::now(),
        model: final_model,
        serial: model.display_name().to_string(),
        firmware: firmware.to_string(),
        operate: false,
        high_voltage_active: false,
        function: None,
        output_value: 0.0,
        output_unit: "V".to_string(),
        frequency_hz: 0.0,
        active_range: "10 V".to_string(),
        range_locked: false,
        ext_sense: false,
        ext_guard: false,
        boost_5725a: false,
        cal_switch_enabled: None,
        cal_temp_c: None,
        last_fault: None,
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
            "Connect External +10 V DC Reference Standard -> 57xx OUTPUT HI/LO (Normal Polarity)".to_string(),
            "1. Connect Fluke 732B +10V -> 57xx OUTPUT HI and 732B COM -> 57xx OUTPUT LO using low-thermal tellurium-copper leads (per Fluke 5700A/5720A Series II Operators Manual Fig. 7-3).\n2. Connect 732B GUARD / CHASSIS -> 57xx V-GUARD.\n3. Leave 57xx SENSE HI and SENSE LO open, and allow >= 2 minutes for thermal EMF decay.".to_string(),
        ),
        WiringGroup::Artifact10V {
            reversed_polarity: true,
        } => (
            "Connect External -10 V DC Reference Standard -> 57xx OUTPUT HI/LO (Reversed Polarity)".to_string(),
            "1. Swap the leads at the calibrator end so 732B +10V -> 57xx OUTPUT LO and 732B COM -> 57xx OUTPUT HI.\n2. Connect 732B GUARD -> 57xx V-GUARD, and leave 57xx SENSE HI and SENSE LO open.\n3. Allow >= 2 minutes for thermal EMF decay at the tellurium-copper posts.".to_string(),
        ),
        WiringGroup::ArtifactResistance4W { nominal_ohms } => (
            format!("Connect External {nominal_ohms} Ohm 4-Wire Guarded Resistance Standard"),
            format!(
                "1. Connect Fluke 742A-{nominal_ohms} (or ESI SR104 / characterized 4-wire standard) to 5700/5720A.\n2. Wire 57xx OUTPUT HI/LO -> standard current posts (I+/I-) and 57xx SENSE HI/LO -> potential posts (V+/V-).\n3. Connect 57xx V-GUARD -> standard CASE/GUARD post per SM Rev 2 Fig. 7-2."
            ),
        ),
        WiringGroup::DmmVoltageLeads => (
            "Connect 57xx Shielded 2-Wire Voltage + V-GUARD -> HP 3458A (DCV / <= 200 V pk ACV)".to_string(),
            "1. Connect low-thermal shielded pair from 5700/5720A OUTPUT HI/LO -> HP 3458A Front INPUT HI/LO.\n2. Connect 5700/5720A V-GUARD (shield drain) -> HP 3458A GUARD and set the 3458A GUARD switch to OPEN (unlatched).\n3. Keep 3458A HI/LO SENSE and AMPS (I) open (or switch Harness Mode to 5-Wire / 6-Wire Harness). Confirm 3458A Front/Rear is FRONT.".to_string(),
        ),
        WiringGroup::DmmHighVoltage2WireLeads => (
            "High Voltage AC (> 200 V pk): Unplug 3458A SENSE HI/LO -> 2-Wire INPUT HI/LO Only".to_string(),
            "1. UNPLUG HI SENSE and LO SENSE at the HP 3458A! When 5700/5720A EXTSENSE is OFF, SENSE HI carries full OUTPUT HI voltage while 3458A HI/LO SENSE is rated <= 200 V pk (350 V pk non-destructive).\n2. Leave ONLY HV-rated leads from 57xx OUTPUT HI/LO -> HP 3458A Front INPUT HI/LO (rated 1000 V DC / 700 V RMS AC). Do NOT exceed 200 V pk between LO and GUARD.\n3. Remove any V-GUARD -> 3458A GUARD lead, set the 3458A GUARD switch to TO LO, and confirm Front/Rear is FRONT.".to_string(),
        ),
        WiringGroup::DmmResistance4WLeads => (
            "Connect 4-Wire Guarded Kelvin Resistance Leads -> HP 3458A OHMF (1 Ohm .. 1.9 MOhm)".to_string(),
            "1. Connect 5700/5720A OUTPUT HI/LO -> HP 3458A Front INPUT HI/LO.\n2. Connect 5700/5720A SENSE HI/LO -> HP 3458A Front HI SENSE / LO SENSE (4-wire Kelvin).\n3. Connect 5700/5720A V-GUARD -> HP 3458A GUARD with the 3458A GUARD switch set to OPEN.".to_string(),
        ),
        WiringGroup::DmmHighResistance2WGuarded => (
            "Connect 2-Wire Guarded Coaxial / PTFE High-Resistance Leads -> HP 3458A (10 MOhm .. 100 MOhm)".to_string(),
            "1. UNPLUG SENSE HI, SENSE LO, and AMPS (I) at both instruments to eliminate 4-wire parallel cable capacitance, dielectric soak, and 50/60 Hz hum pickup.\n2. Connect low-leakage PTFE / coaxial leads from 5700/5720A OUTPUT HI/LO -> HP 3458A Front INPUT HI/LO.\n3. Connect 5700/5720A V-GUARD (coax outer shield) -> HP 3458A GUARD and verify the 3458A GUARD switch is OPEN (EXTSENSE OFF, 2-wire OHM).".to_string(),
        ),
        WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: None,
        } => (
            "Connect 57xx AUX Current + OUTPUT LO -> HP 3458A AMPS (I) + INPUT LO".to_string(),
            "1. Connect 5700/5720A AUX (current post) -> HP 3458A Front AMPS (I, 1 A fused) post.\n2. Connect 5700/5720A OUTPUT LO -> HP 3458A Front INPUT LO.\n3. Direct 3458A current input is limited to <= 1.05 A (57xxCal selects CUR_POST AUX automatically).\n4. Leave the 3458A GUARD terminal unconnected with the GUARD switch TO LO.".to_string(),
        ),
        WiringGroup::DmmCurrentLeads {
            external_shunt_ohms: Some(r),
        } => (
            format!("Connect Current Output Across {r} Ohm 4-Wire Shunt -> Meter INPUT HI/LO"),
            format!(
                "1. Connect the {r} Ohm 4-wire shunt current leads: I+ to calibrator AUX/OUTPUT HI, and I- to calibrator OUTPUT LO (or 5725A current posts).\n2. Connect the 4-wire shunt potential sense leads: V+ to meter INPUT HI, and V- to meter INPUT LO (leave meter SENSE HI/LO open).\n3. Leave the 3458A GUARD terminal unconnected with the GUARD switch TO LO (or connect shield to 5790A GUARD when using 5790A)."
            ),
        ),
        WiringGroup::DmmPentahose5Wire => (
            "Connect 5-Wire Combined Harness (OUTPUT HI/LO + SENSE HI/LO + AUX -> 3458A I)".to_string(),
            "1. Wire 1 & 2: 57xx OUTPUT HI -> 3458A INPUT HI;  57xx OUTPUT LO -> 3458A INPUT LO.\n2. Wire 3 & 4: 57xx SENSE HI -> 3458A SENSE HI;  57xx SENSE LO -> 3458A SENSE LO.\n3. Wire 5: 57xx AUX (current post) -> 3458A AMPS (I, 1 A fused post).\n4. Leave the 3458A GUARD terminal unconnected with the GUARD switch TO LO.\n5. Covers DCV (up to 1000 V with calibrator EXTSENSE OFF above 200 V), ACV (<= 140 V RMS), 2W/4W OHM (1 Ohm..100 MOhm), and DCI/ACI (<= 1.05 A) without lead swaps. Automatically pauses in STBY before any > 200 V pk ACV step so you can unclip 3458A SENSE HI/LO.".to_string(),
        ),
        WiringGroup::DmmHexahose6Wire => (
            "Connect 6-Wire Guarded Harness (5-Wire Harness + V-GUARD -> 3458A GUARD)".to_string(),
            "1. Wire 1 & 2: 57xx OUTPUT HI -> 3458A INPUT HI;  57xx OUTPUT LO -> 3458A INPUT LO.\n2. Wire 3 & 4: 57xx SENSE HI -> 3458A SENSE HI;  57xx SENSE LO -> 3458A SENSE LO.\n3. Wire 5: 57xx AUX (current post) -> 3458A AMPS (I, 1 A fused post).\n4. Wire 6 (Guard / Shield): 57xx V-GUARD (and cable shield drain at one end) -> 3458A GUARD, with the 3458A GUARD switch OPEN.\n5. Covers DCV (with calibrator EXTSENSE OFF above 200 V), <= 200 V pk ACV, OHM, and <= 1.05 A DCI/ACI; pauses in STBY before any > 200 V pk ACV step.".to_string(),
        ),
        WiringGroup::Extended752ADivider { ratio_100_to_1 } => {
            let ratio_lbl = if ratio_100_to_1 { "100:1 (1000 V -> 10 V)" } else { "10:1 (100 V -> 10 V)" };
            (
                format!("Extended DCV: Connect Fluke 752A Reference Divider ({ratio_lbl}) + 3458A"),
                format!(
                    "1. Ensure 752A self-calibration balance has been performed.\n2. Connect 5700/5720A OUTPUT HI/LO to Fluke 752A {} input.\n3. Connect 752A divided 10 V output to HP 3458A Front INPUT HI/LO (or null detector + 10 V reference) with low-thermal copper leads.\n4. Connect 57xx V-GUARD -> 752A GUARD and 752A GUARD -> 3458A GUARD, with the 3458A GUARD switch OPEN.",
                    if ratio_100_to_1 { "1000 V (100:1)" } else { "100 V (10:1)" }
                ),
            )
        }
        WiringGroup::Extended5790AAcv { high_voltage_input } => {
            let in_lbl = if high_voltage_input { "INPUT 2 (binding posts, up to 1200 V RMS)" } else { "INPUT 1 (Type-N coax, up to 1200 V RMS)" };
            (
                format!("Extended ACV: Connect Calibrator Output -> Fluke 5790A/B AC Measurement Standard ({in_lbl})"),
                format!(
                    "1. Connect calibrator OUTPUT HI/LO via low-loss coaxial / Type-N adapter to Fluke 5790A/B {in_lbl}.\n2. Connect calibrator GND -> 5790A/B GUARD and select EX GRD on the 5790A/B (indicator lit).\n3. Do NOT leave HP 3458A connected in parallel on > 700 V RMS AC points.\n4. Allow thermal transfer sensor settling before taking readings."
                ),
            )
        }
        WiringGroup::Meter3458AZeroShort { rear_terminals } => {
            let side = if rear_terminals { "REAR" } else { "FRONT" };
            (
                format!("3458A Zero Offset Adjustment (CAL 0): Connect 4-Wire Short to {side} Terminals"),
                format!(
                    "1. Set the HP 3458A Front/Rear terminal switch to {side}.\n2. Connect a low-thermal copper 4-terminal shorting plug across {side} INPUT HI, INPUT LO, HI SENSE, and LO SENSE. Leave GUARD unconnected with the GUARD switch TO LO.\n3. Allow >= 3 minutes for thermal EMFs to decay before proceeding with `CAL 0`."
                ),
            )
        }
        WiringGroup::Meter3458AArtifact10V => (
            "3458A 10 V DC Gain Adjustment (CAL 10): Connect Certified 10 V Reference -> 3458A INPUT HI/LO".to_string(),
            "1. Remove the 4-wire short and set the 3458A Front/Rear switch to FRONT.\n2. Connect your certified +10 V DC standard (e.g. Fluke 732B / 732C) to HP 3458A INPUT HI and INPUT LO using low-thermal tellurium-copper leads. Connect 732B GUARD -> 3458A GUARD with the 3458A GUARD switch OPEN, and tie guard to LO at the 732B.\n3. Allow >= 2 minutes thermal stabilization before running `CAL <10V>`.".to_string(),
        ),
        WiringGroup::Meter3458AArtifact10k => (
            "3458A 10000 Ohm Resistance External Reference (CAL 10000): Connect Certified 10 kOhm Standard (4-Wire Kelvin)".to_string(),
            "1. Connect your certified 10 kOhm standard (e.g. Fluke 742A-10k or ESI SR104) to HP 3458A Front INPUT HI/LO (current) and HI/LO SENSE (potential).\n2. Connect resistor case guard to 3458A GUARD, with the 3458A GUARD switch OPEN.\n3. Allow >= 2 minutes settling before running `OCOMP` -> `DELAY` -> `CAL <10000>`.".to_string(),
        ),
        WiringGroup::Meter3458AAcScal => (
            "3458A High-Frequency AC Service Calibration (SCAL — 03458-90017 p. 32)".to_string(),
            "1. Set the HP 3458A Front/Rear terminal switch to FRONT and the GUARD switch to TO LO.\n2. Connect the characterized RF Synthesizer + short 50 Ohm BNC cable + 50 Ohm resistive load via BNC-to-banana adapter to HP 3458A Front INPUT HI and INPUT LO.\n3. Verify the exact amplitude and frequency shown for this SCAL line before proceeding.".to_string(),
        ),
    }
}

fn describe_wiring_group_for_function(
    group: WiringGroup,
    func_code: Option<&str>,
) -> (String, String) {
    if let (WiringGroup::Extended5790AAcv { high_voltage_input }, Some(fc)) = (group, func_code) {
        if fc.eq_ignore_ascii_case("DCV") {
            let in_lbl = if high_voltage_input {
                "INPUT 2 (binding posts)"
            } else {
                "INPUT 1 (Type-N coax)"
            };
            return (
                format!("Fluke 5790A/B DC Transfer Input: Connect Calibrator Output -> Fluke 5790A/B ({in_lbl})"),
                format!(
                    "1. Connect calibrator OUTPUT HI/LO via low-thermal shielded / Type-N adapter to Fluke 5790A/B {in_lbl} (DC Transfer Input).\n2. Connect calibrator V-GUARD / GND -> 5790A/B GUARD and configure EX GRD on the 5790A/B as required.\n3. Allow thermal transfer sensor settling before taking DC readings."
                ),
            );
        }
    }
    describe_wiring_group(group)
}

impl EngineWorker {
    fn sync_3458a_display_blank(&self, meter: &mut PrimaryDmmSession) {
        let want_blank = self.meter_blank_display_flag.load(Ordering::SeqCst);
        if let Some(m3458) = meter.as_3458a_mut() {
            let desired = if want_blank {
                pandora_instruments::Hp3458ADisplayState::Off
            } else {
                pandora_instruments::Hp3458ADisplayState::On
            };
            if m3458.live_state().display_state != Some(desired)
                && m3458.set_display_blank(want_blank).is_ok()
            {
                let _ = self
                    .ev_tx
                    .send(EngineEvent::MeterState(m3458.live_state().clone()));
            }
        } else if meter.set_display_blank(want_blank).is_ok() {
            meter.emit_live_state(&self.ev_tx);
        }
    }

    fn run(mut self) {
        loop {
            let cmd = if let Some(deferred) = self.deferred_cmds.pop_front() {
                deferred
            } else {
                match self.cmd_rx.recv() {
                    Ok(cmd) => cmd,
                    Err(_) => break,
                }
            };
            if matches!(cmd, EngineCommand::Shutdown) {
                self.deferred_cmds.clear();
                break;
            }
            if matches!(cmd, EngineCommand::EmergencyStandby) {
                // Drain any pending queued commands so nothing executes after Reset All.
                self.deferred_cmds.clear();
                let mut saw_shutdown = false;
                while let Ok(queued) = self.cmd_rx.try_recv() {
                    if matches!(queued, EngineCommand::Shutdown) {
                        saw_shutdown = true;
                    }
                }
                self.handle_command(EngineCommand::EmergencyStandby);
                if saw_shutdown {
                    break;
                }
                continue;
            }
            self.active_epoch = self.reset_epoch.load(Ordering::SeqCst);
            self.emergency_stop.store(false, Ordering::SeqCst);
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
            EngineCommand::ValidateInstrument {
                target_key,
                kind,
                endpoint,
                display_label,
                timeout_secs,
            } => {
                let tmo = Duration::from_secs(timeout_secs.clamp(2, 30));
                let result = pandora_instruments::validate_instrument_endpoint(
                    &self.hub,
                    kind,
                    &endpoint,
                    display_label.as_deref(),
                    tmo,
                );
                let level = if result.ok {
                    LogLevel::Success
                } else {
                    LogLevel::Warn
                };
                self.log(
                    level,
                    format!("Validate [{target_key}]: {}", result.summary_line()),
                );
                let _ = self
                    .ev_tx
                    .send(EngineEvent::InstrumentValidated { target_key, result });
            }
            EngineCommand::RestoreInstrumentDisplay {
                target_key,
                kind,
                endpoint,
                timeout_secs,
            } => {
                let tmo = Duration::from_secs(timeout_secs.clamp(2, 30));
                match pandora_instruments::restore_endpoint_display(&self.hub, kind, &endpoint, tmo)
                {
                    Ok(true) => {
                        let msg = format!(
                            "{}: normal front-panel display restored",
                            kind.display_name()
                        );
                        self.log(LogLevel::Info, msg.clone());
                        let _ = self.ev_tx.send(EngineEvent::InstrumentDisplayRestored {
                            target_key,
                            ok: true,
                            message: msg,
                        });
                    }
                    Ok(false) => {
                        let msg = format!(
                            "{}: front-panel display restore not applicable",
                            kind.display_name()
                        );
                        let _ = self.ev_tx.send(EngineEvent::InstrumentDisplayRestored {
                            target_key,
                            ok: true,
                            message: msg,
                        });
                    }
                    Err(e) => {
                        let msg = format!("Display restore failed: {e}");
                        self.log(LogLevel::Warn, format!("[{target_key}] {msg}"));
                        let _ = self.ev_tx.send(EngineEvent::InstrumentDisplayRestored {
                            target_key,
                            ok: false,
                            message: msg,
                        });
                    }
                }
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
                if let Err(reason) = config.validate_unique_endpoints() {
                    self.emit_error("Duplicate instrument endpoint", reason);
                    self.emit_phase(None, "Idle", 1.0, false);
                    return;
                }
                self.last_calibrator_ep = Some(config.calibrator_endpoint.clone());
                self.last_config = config.clone();
                self.log_user_tags(&config);
                let tmo = config.io_timeout();
                let cal_tgt = config
                    .calibrator_endpoint
                    .format_bus_target(config.calibrator_family.short_label(), false);
                let dmm_tgt = config.meter_endpoint.format_bus_target("HP 3458A", true);

                let mut fluke_desc = None;
                match self.hub.open_session_with_timeout(
                    &cal_tgt,
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                    tmo,
                ) {
                    Ok(mut sess) => {
                        let _ = sess.clear();
                        if config.calibrator_family.is_fluke() {
                            let mut fluke = Fluke5700Driver::new(sess).with_io_timeout(tmo);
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
                                Err(e) => {
                                    let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                                        target: "calibrator".to_string(),
                                        reason: e.to_string(),
                                    });
                                    self.emit_error(
                                        &format!(
                                            "Calibrator identify ({})",
                                            config.calibrator_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        } else {
                            let mut datron = Datron4708Driver::with_timeout(&mut *sess, tmo);
                            match datron.identify() {
                                Ok(id) => {
                                    fluke_desc = Some(format!(
                                        "{} (FW {}, Stamp '{}')",
                                        id.model.display_name(),
                                        id.firmware_v3,
                                        id.cal_message_x8.trim()
                                    ));
                                    let synth = Self::synthesize_datron_live_state(
                                        &mut datron,
                                        &id,
                                        &config,
                                    );
                                    let _ = self.ev_tx.send(EngineEvent::CalibratorState(synth));
                                }
                                Err(e) => {
                                    let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                                        target: "calibrator".to_string(),
                                        reason: e.to_string(),
                                    });
                                    self.emit_error(
                                        &format!(
                                            "Datron identify ({})",
                                            config.calibrator_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                            target: "calibrator".to_string(),
                            reason: e.to_string(),
                        });
                        self.emit_error(
                            &format!(
                                "Calibrator connect ({})",
                                config.calibrator_endpoint.bus_summary()
                            ),
                            e.to_string(),
                        );
                    }
                }

                let mut meter_desc = None;
                if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Datron1271
                {
                    let d1271_tgt = config.meter_endpoint.format_bus_target("Datron 1271", true);
                    match self.hub.open_session_with_timeout(
                        &d1271_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut d1271 = pandora_instruments::Datron1271Driver::new(sess)
                                .with_io_timeout(tmo);
                            match d1271.sync_live_state() {
                                Ok(_) => {
                                    let _ =
                                        d1271.set_input_terminal(config.datron1271_input_terminal);
                                    let _ = d1271.set_selfcorr(config.datron1271_selfcorr);
                                    let st = d1271.live_state().clone();
                                    meter_desc = Some(format!(
                                        "{} {} ({}, {})",
                                        st.identity.manufacturer,
                                        st.identity.model,
                                        st.identity.firmware,
                                        st.input_terminal.label()
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Datron1271State(st));
                                }
                                Err(e) => {
                                    d1271.mark_state_unknown(e.to_string());
                                    let _ = self.ev_tx.send(EngineEvent::Datron1271State(
                                        d1271.live_state().clone(),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Datron 1271 identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Datron1271State(
                                pandora_instruments::Datron1271LiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "Datron 1271 connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Datron4950
                {
                    let d4950_tgt = config.meter_endpoint.format_bus_target("Datron 4950", true);
                    match self.hub.open_session_with_timeout(
                        &d4950_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut d4950 = pandora_instruments::Datron4950Driver::new(sess)
                                .with_io_timeout(tmo);
                            match d4950.sync_live_state() {
                                Ok(_) => {
                                    let _ =
                                        d4950.set_input_terminal(config.datron4950_input_terminal);
                                    let _ = d4950.set_selfcorr(config.datron4950_selfcorr);
                                    d4950.set_shunt_4953_enabled(config.datron4950_shunt_4953);
                                    let st = d4950.live_state().clone();
                                    meter_desc = Some(format!(
                                        "{} {} ({}, {})",
                                        st.identity.manufacturer,
                                        st.identity.model,
                                        st.identity.firmware,
                                        st.input_terminal.label()
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Datron4950State(st));
                                }
                                Err(e) => {
                                    d4950.mark_state_unknown(e.to_string());
                                    let _ = self.ev_tx.send(EngineEvent::Datron4950State(
                                        d4950.live_state().clone(),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Datron 4950 identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Datron4950State(
                                pandora_instruments::Datron4950LiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "Datron 4950 connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Fluke8508a
                {
                    let f8508_tgt = config.meter_endpoint.format_bus_target("Fluke 8508A", true);
                    match self.hub.open_session_with_timeout(
                        &f8508_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut f8508 = pandora_instruments::Fluke8508aDriver::new(sess)
                                .with_io_timeout(tmo);
                            match f8508.sync_live_state() {
                                Ok(_) => {
                                    let _ =
                                        f8508.set_input_terminal(config.fluke8508a_input_terminal);
                                    let st = f8508.live_state().clone();
                                    meter_desc = Some(format!(
                                        "{} {} ({}, {})",
                                        st.identity.manufacturer,
                                        st.identity.model,
                                        st.identity.firmware,
                                        st.input_terminal.label()
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Fluke8508aState(st));
                                }
                                Err(e) => {
                                    f8508.mark_state_unknown(e.to_string());
                                    let _ = self.ev_tx.send(EngineEvent::Fluke8508aState(
                                        f8508.live_state().clone(),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Fluke 8508A identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Fluke8508aState(
                                pandora_instruments::Fluke8508aLiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "Fluke 8508A connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Datron1281
                {
                    let d1281_tgt = config.meter_endpoint.format_bus_target("Datron 1281", true);
                    match self.hub.open_session_with_timeout(
                        &d1281_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut d1281 = pandora_instruments::Datron1281Driver::new(sess)
                                .with_io_timeout(tmo);
                            match d1281.sync_live_state() {
                                Ok(_) => {
                                    let _ =
                                        d1281.set_input_terminal(config.datron1281_input_terminal);
                                    let _ = d1281.set_selfcorr(config.datron1281_selfcorr);
                                    let st = d1281.live_state().clone();
                                    meter_desc = Some(format!(
                                        "{} {} ({}, {})",
                                        st.identity.manufacturer,
                                        st.identity.model,
                                        st.identity.firmware,
                                        st.input_terminal.label()
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Datron1281State(st));
                                }
                                Err(e) => {
                                    d1281.mark_state_unknown(e.to_string());
                                    let _ = self.ev_tx.send(EngineEvent::Datron1281State(
                                        d1281.live_state().clone(),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Datron 1281 identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Datron1281State(
                                pandora_instruments::Datron1281LiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "Datron 1281 connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Keithley2001
                {
                    let k2001_tgt = config
                        .meter_endpoint
                        .format_bus_target("Keithley 2001", true);
                    match self.hub.open_session_with_timeout(
                        &k2001_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut k2001 = pandora_instruments::Keithley2001Driver::new(sess)
                                .with_io_timeout(tmo);
                            match k2001.identify() {
                                Ok(mut st) => {
                                    if config.keithley2001_preamp_1801
                                        && st.preamp_1801_firmware_supported
                                    {
                                        let _ = k2001.set_preamp_1801_state(
                                            true,
                                            config.keithley2001_preamp_filter,
                                        );
                                        st = k2001.live_state().clone();
                                    }
                                    let preamp_note = if st.preamp_1801_firmware_supported {
                                        if st.options.has_1801_preamp() {
                                            "1801 Preamp Unlocked (B-fw)"
                                        } else {
                                            "B-fw (1801 capable)"
                                        }
                                    } else {
                                        "A-fw (1801 locked)"
                                    };
                                    meter_desc = Some(format!(
                                        "{} {} ({}, {})",
                                        st.identity.manufacturer,
                                        st.identity.model,
                                        st.identity.firmware_display_str(),
                                        preamp_note
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Keithley2001State(st));
                                }
                                Err(e) => {
                                    k2001.mark_state_unknown(e.to_string());
                                    let _ = self.ev_tx.send(EngineEvent::Keithley2001State(
                                        k2001.live_state().clone(),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Keithley 2001 identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Keithley2001State(
                                pandora_instruments::Keithley2001LiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "Keithley 2001 connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Keithley2002
                {
                    let k2002_tgt = config
                        .meter_endpoint
                        .format_bus_target("Keithley 2002", true);
                    match self.hub.open_session_with_timeout(
                        &k2002_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut k2002 = pandora_instruments::Keithley2002Driver::new(sess)
                                .with_io_timeout(tmo);
                            match k2002.identify() {
                                Ok(st) => {
                                    meter_desc = Some(format!(
                                        "{} {} ({}, {})",
                                        st.identity.manufacturer,
                                        st.identity.model,
                                        st.identity.firmware_display_str(),
                                        st.options.memory.label()
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Keithley2002State(st));
                                }
                                Err(e) => {
                                    k2002.mark_state_unknown(e.to_string());
                                    let _ = self.ev_tx.send(EngineEvent::Keithley2002State(
                                        k2002.live_state().clone(),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Keithley 2002 identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Keithley2002State(
                                pandora_instruments::Keithley2002LiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "Keithley 2002 connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Hp34420a
                {
                    let nvm_tgt = config.meter_endpoint.format_bus_target("HP 34420A", true);
                    match self.hub.open_session_with_timeout(
                        &nvm_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut nvm =
                                pandora_instruments::Hp34420aDriver::new(sess).with_timeout(tmo);
                            match nvm.initialize() {
                                Ok(id) => {
                                    meter_desc = Some(format!(
                                        "{} {} (SN {}, FW {})",
                                        id.manufacturer, id.model, id.serial, id.firmware
                                    ));
                                    let _ = self
                                        .ev_tx
                                        .send(EngineEvent::Hp34420aState(nvm.live_state().clone()));
                                }
                                Err(e) => {
                                    let _ = self.ev_tx.send(EngineEvent::Hp34420aState(
                                        pandora_instruments::Hp34420aLiveState::unknown(
                                            e.to_string(),
                                        ),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "HP 34420A identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Hp34420aState(
                                pandora_instruments::Hp34420aLiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "HP 34420A connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Keithley182
                {
                    let k182_tgt = config
                        .meter_endpoint
                        .format_bus_target("Keithley 182", true);
                    match self.hub.open_session_with_timeout(
                        &k182_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut k182 =
                                pandora_instruments::Keithley182Driver::new(sess).with_timeout(tmo);
                            match k182.initialize() {
                                Ok(id) => {
                                    meter_desc = Some(format!(
                                        "{} {} (FW {})",
                                        id.manufacturer, id.model, id.firmware
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Keithley182State(
                                        k182.live_state().clone(),
                                    ));
                                }
                                Err(e) => {
                                    let _ = self.ev_tx.send(EngineEvent::Keithley182State(
                                        pandora_instruments::Keithley182LiveState::unknown(
                                            e.to_string(),
                                        ),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Keithley 182 identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Keithley182State(
                                pandora_instruments::Keithley182LiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "Keithley 182 connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::Keithley2182
                {
                    let k2182_tgt = config
                        .meter_endpoint
                        .format_bus_target("Keithley 2182A", true);
                    match self.hub.open_session_with_timeout(
                        &k2182_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut k2182 = pandora_instruments::Keithley2182Driver::new(sess)
                                .with_timeout(tmo);
                            match k2182.initialize() {
                                Ok(id) => {
                                    meter_desc = Some(format!(
                                        "{} {} (SN {}, FW {})",
                                        id.manufacturer, id.model, id.serial, id.firmware
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Keithley2182State(
                                        k2182.live_state().clone(),
                                    ));
                                }
                                Err(e) => {
                                    let _ = self.ev_tx.send(EngineEvent::Keithley2182State(
                                        pandora_instruments::Keithley2182LiveState::unknown(
                                            e.to_string(),
                                        ),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Keithley 2182/2182A identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::Keithley2182State(
                                pandora_instruments::Keithley2182LiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "Keithley 2182/2182A connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled
                    && config.primary_dmm == crate::PrimaryReferenceDmm::SiglentSdm3065x
                {
                    let sdm_tgt = config
                        .meter_endpoint
                        .format_bus_target("Siglent SDM3065X", true);
                    match self.hub.open_session_with_timeout(
                        &sdm_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut sdm = pandora_instruments::SiglentSdm3065xDriver::new(sess)
                                .with_io_timeout(tmo);
                            match sdm.identify() {
                                Ok(st) => {
                                    meter_desc = Some(format!(
                                        "{} {} (SN {}, FW {})",
                                        st.identity.manufacturer,
                                        st.identity.model,
                                        st.identity.serial,
                                        st.identity.firmware
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::SiglentSdm3065xState(st));
                                }
                                Err(e) => {
                                    sdm.mark_state_unknown(e.to_string());
                                    let _ = self.ev_tx.send(EngineEvent::SiglentSdm3065xState(
                                        sdm.live_state().clone(),
                                    ));
                                    self.emit_error(
                                        &format!(
                                            "Siglent SDM3065X identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::SiglentSdm3065xState(
                                pandora_instruments::SiglentSdm3065xLiveState::unknown(
                                    e.to_string(),
                                ),
                            ));
                            self.emit_error(
                                &format!(
                                    "Siglent SDM3065X connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_3458a_enabled {
                    match self.hub.open_session_with_timeout(
                        &dmm_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::ReadOnly,
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut meter = Hp3458ADriver::new(sess).with_io_timeout(tmo);
                            match meter.identify_with_timeout(tmo) {
                                Ok((id, rev)) => {
                                    meter_desc = Some(format!("{id} (REV {rev})"));
                                    let _ = meter.drain_errors();
                                    if let Err(e) = meter.snapshot_live_state() {
                                        meter.mark_state_unknown(e.to_string());
                                        self.emit_error(
                                            &format!(
                                                "HP 3458A poll ({})",
                                                config.meter_endpoint.bus_summary()
                                            ),
                                            e.to_string(),
                                        );
                                    }
                                    if config.keep_display_name.meter_3458a
                                        && !config.meter_3458a_blank_display
                                        && !config.user_tags.meter_3458a.trim().is_empty()
                                    {
                                        let _ =
                                            meter.set_display_label(&config.user_tags.meter_3458a);
                                    }
                                    let _ = self
                                        .ev_tx
                                        .send(EngineEvent::MeterState(meter.live_state().clone()));
                                }
                                Err(e) => {
                                    meter.mark_state_unknown(e.to_string());
                                    let _ = self
                                        .ev_tx
                                        .send(EngineEvent::MeterState(meter.live_state().clone()));
                                    self.emit_error(
                                        &format!(
                                            "HP 3458A identify ({})",
                                            config.meter_endpoint.bus_summary()
                                        ),
                                        e.to_string(),
                                    );
                                }
                            }
                            if config.keep_display_name.meter_3458a
                                && !config.meter_3458a_blank_display
                                && !config.user_tags.meter_3458a.trim().is_empty()
                            {
                                meter.release_to_free_run_keeping_display();
                            } else {
                                meter.release_to_free_run();
                            }
                        }
                        Err(e) => {
                            let _ = self.ev_tx.send(EngineEvent::MeterState(
                                pandora_instruments::Meter3458ALiveState::unknown(e.to_string()),
                            ));
                            self.emit_error(
                                &format!(
                                    "HP 3458A connect ({})",
                                    config.meter_endpoint.bus_summary()
                                ),
                                e.to_string(),
                            );
                        }
                    }
                } else if config.meter_5790a_endpoint.is_some() {
                    self.log(
                        LogLevel::Info,
                        "HP 3458A is disabled; Fluke 5790A is active as reference meter."
                            .to_string(),
                    );
                } else {
                    self.log(
                        LogLevel::Info,
                        "Reference meters (HP 3458A and Fluke 5790A) are disabled — calibrator-only mode."
                            .to_string(),
                    );
                }

                let mut m5790_desc = None;
                if let Some(ref ep5790) = config.meter_5790a_endpoint {
                    let tgt5790 = ep5790.format_bus_target("Fluke 5790A", false);
                    match self.hub.open_session_with_timeout(
                        &tgt5790,
                        ep5790.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut m5790 = pandora_instruments::Fluke5790ADriver::new(sess)
                                .with_io_timeout(tmo);
                            match m5790.identify() {
                                Ok(st) => {
                                    m5790_desc = Some(format!(
                                        "Fluke {} SN {} (FW {})",
                                        st.model,
                                        st.serial,
                                        st.firmware_display()
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st));
                                }
                                Err(e) => {
                                    let msg = format!(
                                        "Fluke 5790A identify ({}): {e}",
                                        ep5790.bus_summary()
                                    );
                                    self.emit_5790a_fault(msg);
                                    let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                                        target: "meter_5790a".to_string(),
                                        reason: e.to_string(),
                                    });
                                    self.emit_error(
                                        &format!("Fluke 5790A identify ({})", ep5790.bus_summary()),
                                        e.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            let msg =
                                format!("Fluke 5790A connect ({}): {e}", ep5790.bus_summary());
                            self.emit_5790a_fault(msg);
                            let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                                target: "meter_5790a".to_string(),
                                reason: e.to_string(),
                            });
                            self.emit_error(
                                &format!("Fluke 5790A connect ({})", ep5790.bus_summary()),
                                e.to_string(),
                            );
                        }
                    }
                }

                let mut parts = Vec::new();
                if let Some(f) = fluke_desc {
                    parts.push(f);
                }
                if let Some(m) = meter_desc {
                    parts.push(m);
                }
                if let Some(m5) = m5790_desc {
                    parts.push(m5);
                }
                if !parts.is_empty() {
                    let joined = parts.join(" + ");
                    self.emit_phase(None, &format!("Connected — {joined}"), 0.0, false);
                    self.log(LogLevel::Success, format!("Connected: {joined}"));
                } else {
                    self.emit_phase(None, "Connection Failed (State Unknown)", 0.0, false);
                }
            }
            EngineCommand::SetMeter3458ADisplayBlank {
                endpoint,
                blank_display,
            } => {
                self.meter_blank_display_flag
                    .store(blank_display, Ordering::SeqCst);
                let dmm_kind = self.last_config.primary_dmm;
                let dmm_lbl = dmm_kind.label();
                let dmm_tgt = endpoint.format_bus_target(dmm_kind.short_label(), true);
                let quick_tmo = Duration::from_secs(4);
                let bus_lock = self.hub.bus_lock_for(&endpoint);
                let Some(_guard) = bus_lock.try_lock_for(Duration::from_millis(500)) else {
                    self.log(
                        LogLevel::Warn,
                        format!("{dmm_lbl} front-panel display toggle skipped: bus busy (lock timeout); hardware state UNKNOWN"),
                    );
                    let _ = self.ev_tx.send(EngineEvent::MeterDisplayState(None));
                    return;
                };
                let gate = if dmm_kind == crate::PrimaryReferenceDmm::Hp3458A {
                    WriteGateMode::ReadOnly
                } else {
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: false,
                    }
                };
                let sess = match self
                    .hub
                    .open_session_with_timeout(&dmm_tgt, endpoint, gate, quick_tmo)
                {
                    Ok(s) => s,
                    Err(e) => {
                        self.log(
                            LogLevel::Warn,
                            format!(
                                "{dmm_lbl} front-panel display toggle failed to connect: {e}; hardware state UNKNOWN"
                            ),
                        );
                        let _ = self.ev_tx.send(EngineEvent::MeterDisplayState(None));
                        return;
                    }
                };
                let mut meter = PrimaryDmmSession::new(sess, &self.last_config, quick_tmo);
                match meter.set_display_blank(blank_display) {
                    Ok(is_on) => {
                        let verified = if is_on {
                            pandora_instruments::Hp3458ADisplayState::On
                        } else {
                            pandora_instruments::Hp3458ADisplayState::Off
                        };
                        meter.emit_live_state(&self.ev_tx);
                        let _ = self
                            .ev_tx
                            .send(EngineEvent::MeterDisplayState(Some(verified)));
                        self.log(
                            LogLevel::Info,
                            format!(
                                "{dmm_lbl} front-panel display verified {}",
                                verified.short_label()
                            ),
                        );
                    }
                    Err(e) => {
                        self.log(
                            LogLevel::Warn,
                            format!(
                                "{dmm_lbl} front-panel display write failed: {e}; hardware state UNKNOWN"
                            ),
                        );
                        let _ = self.ev_tx.send(EngineEvent::MeterDisplayState(None));
                    }
                }
            }
            EngineCommand::DisconnectBench { config } => {
                let tmo = config.io_timeout();
                let cal_tgt = config
                    .calibrator_endpoint
                    .format_bus_target(config.calibrator_family.short_label(), false);
                if let Ok(mut sess) = self.hub.open_session_with_timeout(
                    &cal_tgt,
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: false,
                    },
                    tmo,
                ) {
                    if config.calibrator_family.is_fluke() {
                        let mut fluke = Fluke5700Driver::new(sess).with_io_timeout(tmo);
                        let _ = fluke.restore_safe_idle_state();
                        let _ = fluke.disconnect_local();
                    } else {
                        let mut datron = Datron4708Driver::with_timeout(&mut *sess, tmo);
                        let _ = datron.restore_safe_idle_state();
                        drop(datron);
                        let _ = sess.go_local();
                    }
                }
                if config.meter_3458a_enabled {
                    let dmm_tgt = config
                        .meter_endpoint
                        .format_bus_target(config.primary_dmm.short_label(), true);
                    if let Ok(sess) = self.hub.open_session_with_timeout(
                        &dmm_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::ReadOnly,
                        tmo,
                    ) {
                        let mut meter = PrimaryDmmSession::new(sess, &config, tmo);
                        meter.disconnect_local();
                        meter.emit_live_state(&self.ev_tx);
                    }
                }
                if let Some(ref ep5790) = config.meter_5790a_endpoint {
                    self.emergency_reset_and_park_5790a(&config, None);
                    let tgt5790 = ep5790.format_bus_target("Fluke 5790A", false);
                    if let Ok(mut sess) = self.hub.open_session_with_timeout(
                        &tgt5790,
                        ep5790.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        Duration::from_secs(4),
                    ) {
                        let _ = sess.go_local();
                    }
                }
                self.hub.close_pooled_connections();
                let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                    target: "all".to_string(),
                    reason: "Released to LOCAL control (GTL) — state unpolled".to_string(),
                });
                let _ = self.ev_tx.send(EngineEvent::BenchDisconnected);
                self.emit_phase(None, "Disconnected (Local)", 0.0, false);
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
                } else if config.calibrator_family.is_datron() {
                    config.calibrator_family.short_label()
                } else {
                    "Fluke 5700/5720A"
                };
                let ep = if target_is_meter {
                    config.meter_endpoint.clone()
                } else {
                    config.calibrator_endpoint.clone()
                };
                self.execute_manual_bus_command(
                    0,
                    ep,
                    label.to_string(),
                    target_is_meter,
                    ManualBusOp::Query,
                    query,
                    WriteGateMode::ReadOnly,
                );
            }
            EngineCommand::ManualEndpointQuery {
                request_id,
                endpoint,
                label,
                is_3458a,
                query,
            } => {
                self.execute_manual_bus_command(
                    request_id,
                    endpoint,
                    label,
                    is_3458a,
                    ManualBusOp::Query,
                    query,
                    WriteGateMode::ReadOnly,
                );
            }
            EngineCommand::ManualBusCommand {
                endpoint,
                label,
                is_3458a,
                op,
                payload,
                allow_hv_above_100v,
            } => {
                self.execute_manual_bus_command(
                    0,
                    endpoint,
                    label,
                    is_3458a,
                    op,
                    payload,
                    WriteGateMode::InteractiveConsole {
                        allow_hv_above_100v,
                    },
                );
            }
            EngineCommand::CaptureCalibratorBackup { config } => {
                self.last_config = config.clone();
                let tmo = config.io_timeout();
                let cal_tgt = config
                    .calibrator_endpoint
                    .format_bus_target(config.calibrator_family.short_label(), false);
                if config.calibrator_family.is_datron() {
                    self.emit_phase(
                        None,
                        "Capturing Datron X0..X8 calibration store backup...",
                        0.2,
                        true,
                    );
                    match self.hub.open_session_with_timeout(
                        &cal_tgt,
                        config.calibrator_endpoint.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let mut datron = Datron4708Driver::with_timeout(&mut *sess, tmo);
                            match datron.backup_calibration_stores() {
                                Ok(manifest) => {
                                    let _ = std::fs::create_dir_all(&config.output_dir);
                                    let stamp = Utc::now().format("%Y%m%d_%H%M%S");
                                    let path = config.output_dir.join(format!(
                                        "datron_{}_cal_stores_{stamp}.json",
                                        manifest.model.short_name()
                                    ));
                                    match serde_json::to_string_pretty(&manifest)
                                        .map_err(|e| e.to_string())
                                        .and_then(|s| {
                                            std::fs::write(&path, s).map_err(|e| e.to_string())
                                        }) {
                                        Ok(()) => self.log(
                                            LogLevel::Success,
                                            format!(
                                                "Saved SHA-256 verified {} X0..X8 backup ({} range stores, F4 base {:?}) -> {}",
                                                manifest.model.display_name(),
                                                manifest.entries.len(),
                                                manifest.resistance_base,
                                                path.display()
                                            ),
                                        ),
                                        Err(e) => self.emit_error("Datron backup write", e),
                                    }
                                }
                                Err(e) => self.emit_error("Datron backup", e.to_string()),
                            }
                        }
                        Err(e) => self.emit_error("Datron open", e.to_string()),
                    }
                    self.emit_phase(None, "Idle", 1.0, false);
                    return;
                }
                self.emit_phase(None, "Capturing 5700/5720A CAL_CLST? backup...", 0.2, true);
                match self.hub.open_session_with_timeout(
                    &cal_tgt,
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                    tmo,
                ) {
                    Ok(sess) => {
                        let mut fluke = Fluke5700Driver::new(sess).with_io_timeout(tmo);
                        match vault::capture_calibrator_backup(&mut fluke, &config.output_dir) {
                            Ok((path, manifest)) => {
                                let active_vs_prev_diff =
                                    vault::diff_manifest_active_vs_prev(&manifest);
                                let active_vs_default_diff = active_vs_prev_diff.clone();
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
                let tmo = config.io_timeout();
                let dmm_lbl = config.primary_dmm.label();
                let dmm_tgt = config
                    .meter_endpoint
                    .format_bus_target(config.primary_dmm.short_label(), true);
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = Some(config.meter_endpoint.clone());
                }
                let bus_lock = self.hub.bus_lock_for(&config.meter_endpoint);
                let _bus_guard = bus_lock.lock();
                let gate = if config.primary_dmm == crate::PrimaryReferenceDmm::Hp3458A {
                    WriteGateMode::ReadOnly
                } else {
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: false,
                    }
                };
                match self.hub.open_session_with_timeout(
                    &dmm_tgt,
                    config.meter_endpoint.clone(),
                    gate,
                    tmo,
                ) {
                    Ok(mut sess) => {
                        if sess.is_desync_suspected() {
                            let _ = sess.clear();
                        }
                        let mut meter = PrimaryDmmSession::new(sess, &config, tmo);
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
                        let run_self_test = include_u132_nvram;
                        match meter.capture_dmm_backup(
                            &config.output_dir,
                            include_u132_nvram,
                            run_self_test,
                            &self.emergency_stop,
                            on_progress,
                        ) {
                            Ok(DmmBackupOutcome::Hp3458A {
                                json_path,
                                nvram_bin_path,
                                backup,
                            }) => {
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
                            Ok(DmmBackupOutcome::Generic { json_path, backup }) => {
                                let tst_note = match backup.self_test_passed {
                                    Some(true) => "self-test PASS",
                                    Some(false) => "self-test FAIL",
                                    None => "self-test skipped",
                                };
                                self.log(
                                    LogLevel::Success,
                                    format!(
                                        "Saved {} backup ({tst_note}, cal_date={}) -> {}",
                                        dmm_lbl,
                                        backup.cal_date.as_deref().unwrap_or("n/a"),
                                        json_path.display()
                                    ),
                                );
                                meter.emit_live_state(&self.ev_tx);
                                let _ = self
                                    .ev_tx
                                    .send(EngineEvent::GenericDmmBackupSaved { json_path, backup });
                            }
                            Err(e) => self.emit_error(&format!("{dmm_lbl} backup"), e),
                        }
                        meter.release_to_free_run();
                    }
                    Err(e) => self.emit_error(&format!("{dmm_lbl} open"), e.to_string()),
                }
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = None;
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::ResetRangeConstants { config } => {
                self.last_config = config.clone();
                if !config.adjustments_unlocked {
                    self.emit_error(
                        "Adjustment lock",
                        "FORMAT RNG is locked — enter the 'Unlock Adjustments' password before resetting range constants".to_string(),
                    );
                    self.emit_phase(None, "Idle", 0.0, false);
                    return;
                }
                match self.hub.open_session(
                    "fluke5700",
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::CalibrationUnlocked {
                        allow_hv_above_100v: false,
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
                                    active_vs_default_diff: vault::diff_manifest_active_vs_prev(
                                        &manifest,
                                    ),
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
                        None => Ok(vault::diff_manifest_active_vs_prev(&left)),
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
                mut config,
                calibrator_id,
                meter_id,
                output_path,
                stage,
            } => {
                if config.lab_env_summary.is_none() {
                    config.lab_env_summary = LabEnvSummary::from_results(&results);
                }
                let written = match stage {
                    Some(stage) => {
                        let path = pandora_transport::resolve_app_path(&output_path);
                        report::generate_dual_stage_pdf_reports(
                            &results,
                            &config,
                            &calibrator_id,
                            &meter_id,
                            stage,
                            &path,
                        )
                        .map(|(summary_path, full_path)| vec![full_path, summary_path])
                    }
                    None => report::generate_pdf_reports_for_session(
                        &results,
                        &config,
                        &calibrator_id,
                        &meter_id,
                        &output_path,
                    ),
                };
                match written {
                    Ok(paths) => {
                        let primary = paths
                            .first()
                            .cloned()
                            .unwrap_or_else(|| output_path.clone());
                        let additional_paths = paths.into_iter().skip(1).collect::<Vec<_>>();
                        if additional_paths.is_empty() {
                            self.log(
                                LogLevel::Success,
                                format!(
                                    "Generated {} PDF certificate -> {}",
                                    if stage == Some(report::CertificateStage::AsReturned) {
                                        "As-Returned"
                                    } else {
                                        "As-Found"
                                    },
                                    primary.display()
                                ),
                            );
                        } else {
                            self.log(
                                LogLevel::Success,
                                format!(
                                    "Generated As-Found ({}) + As-Returned ({}) PDF certificates",
                                    primary.display(),
                                    additional_paths[0].display()
                                ),
                            );
                        }
                        let _ = self.ev_tx.send(EngineEvent::ReportGenerated {
                            path: primary,
                            additional_paths,
                        });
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
                if let Err(e) = report::export_results_json_with_plans(
                    &results,
                    &self.last_config,
                    &self.resolved_plans,
                    &json_path,
                ) {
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
                if let Err(reason) = config.validate_unique_endpoints() {
                    self.emit_error("Duplicate instrument endpoint", reason.clone());
                    let _ = self.ev_tx.send(EngineEvent::CampaignAborted {
                        reason: reason.clone(),
                        auto_bundle_path: None,
                    });
                    let _ = self.ev_tx.send(EngineEvent::CampaignFinished {
                        aborted: true,
                        summary: format!("Campaign aborted: {reason}"),
                    });
                    self.emit_phase(None, &format!("ABORTED due to {reason}"), 0.0, false);
                    return;
                }
                let requires_adjustment_unlock = config.operation_mode.writes_nvm()
                    || phases.iter().any(|p| {
                        matches!(
                            p,
                            CalibrationPhase::ExternalArtifactCal
                                | CalibrationPhase::WidebandAndBoostCal
                                | CalibrationPhase::Meter3458AArtifactCal
                        ) || (*p == CalibrationPhase::RangeAdjustment && config.perform_adjustment)
                            || (config.calibrator_family.is_datron()
                                && *p == CalibrationPhase::ZeroCalibration)
                    });
                if requires_adjustment_unlock && !config.adjustments_unlocked {
                    let reason = "Adjustment modes are locked — enter the 'Unlock Adjustments' password in 5. Adjustments before running adjustments".to_string();
                    self.emit_error("Adjustment lock", reason.clone());
                    let _ = self.ev_tx.send(EngineEvent::CampaignAborted {
                        reason: reason.clone(),
                        auto_bundle_path: None,
                    });
                    let _ = self.ev_tx.send(EngineEvent::CampaignFinished {
                        aborted: true,
                        summary: format!("Campaign aborted: {reason}"),
                    });
                    self.emit_phase(None, &format!("ABORTED due to {reason}"), 0.0, false);
                    return;
                }
                self.log_user_tags(&config);
                self.last_calibrator_ep = Some(config.calibrator_endpoint.clone());
                if let Ok(mut g) = self.active_calibrator_ep.lock() {
                    *g = Some((config.calibrator_endpoint.clone(), config.calibrator_family));
                }
                self.last_config = config.clone();
                self.parked_5790a_in_run = false;
                if config.meter_3458a_enabled {
                    if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                        *lease = Some(config.meter_endpoint.clone());
                    }
                }
                self.failed_link_target = None;
                let res = self.run_campaign(config.clone(), phases);
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = None;
                }
                if res.is_err()
                    && !self.parked_5790a_in_run
                    && config.meter_5790a_endpoint.is_some()
                {
                    self.ensure_calibrator_standby_best_effort(&config);
                    self.emergency_reset_and_park_5790a(&config, None);
                }
                let (aborted, summary, abort_reason) = match res {
                    Ok(msg) => (false, msg, None),
                    Err(CampaignAbort::EmergencyStop) => {
                        let msg = if self.last_fault_standby_confirmed {
                            "Reset All executed — calibrator in STANDBY and all workers stopped (Idle)"
                                .to_string()
                        } else {
                            "Reset All requested, but calibrator output state is UNKNOWN — verify front panel STANDBY immediately!"
                                .to_string()
                        };
                        (true, msg, Some("Reset All".to_string()))
                    }
                    Err(CampaignAbort::GateAborted) => (
                        true,
                        "Campaign aborted by operator at confirmation gate (STBY)".to_string(),
                        Some("Gate Aborted".to_string()),
                    ),
                    Err(CampaignAbort::Error(e)) => {
                        let failed = self.failed_link_target.take();
                        self.emit_error_from("Campaign error", e.clone(), failed);
                        (true, format!("Campaign stopped on error: {e}"), Some(e))
                    }
                };

                // The single place every run ends: normally, aborted at a gate, by Reset All, or on an error.
                self.journal_end(aborted);

                let mut bundle_path = None;
                if aborted {
                    let recent_bus = self.hub.monitor.all_events_chronological();
                    match crate::diagnostics::write_debug_capture_bundle_in_dir(
                        self.auto_bundle_base_dir().as_deref(),
                        self.last_config.calibrator_family.short_label(),
                        env!("CARGO_PKG_VERSION"),
                        env!("CARGO_PKG_VERSION"),
                        std::env::consts::OS,
                        None,
                        None,
                        None,
                        abort_reason.as_deref(),
                        &recent_bus,
                    ) {
                        Ok(bundle) => {
                            bundle_path = Some(bundle.json_path);
                            if self.diag_bundle_fault_active.swap(false, Ordering::SeqCst) {
                                let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                    source: DIAG_BUNDLE_SOURCE.to_string(),
                                    message: None,
                                });
                            }
                        }
                        Err(e) => {
                            let message = format!("Diagnostics bundle not written: {e}");
                            self.log(
                                LogLevel::Error,
                                format!("{message}. The abort itself is unaffected."),
                            );
                            self.diag_bundle_fault_active.store(true, Ordering::SeqCst);
                            let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                source: DIAG_BUNDLE_SOURCE.to_string(),
                                message: Some(message),
                            });
                        }
                    }
                    let reason_str = abort_reason.clone().unwrap_or_default();
                    let _ = self.ev_tx.send(EngineEvent::PhaseStatus {
                        phase: None,
                        step_title: format!("ABORTED due to {reason_str}"),
                        progress_0_to_1: 1.0,
                        running: false,
                    });
                    let _ = self.ev_tx.send(EngineEvent::CampaignAborted {
                        reason: reason_str,
                        auto_bundle_path: bundle_path.clone(),
                    });
                }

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
                if !aborted {
                    self.emit_phase(None, "Idle", 1.0, false);
                }
            }
            EngineCommand::RunCalCheck { config } => {
                self.last_config = config.clone();
                let tmo = config.io_timeout();
                let cal_tgt = config
                    .calibrator_endpoint
                    .format_bus_target("Fluke 57xx", false);
                self.emit_phase(
                    None,
                    "Running internal CAL_CHK (CalCheck) in STANDBY...",
                    0.35,
                    true,
                );
                match self.hub.open_session_with_timeout(
                    &cal_tgt,
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: false,
                    },
                    tmo,
                ) {
                    Ok(sess) => {
                        let mut fluke = Fluke5700Driver::new(sess).with_io_timeout(tmo);
                        let ev_tx = self.ev_tx.clone();
                        let stop = self.emergency_stop.clone();
                        match fluke.execute_cal_check_monitored(
                            config.current_post == crate::protocol::CurrentPostChoice::Boost5725A,
                            move || stop.load(Ordering::SeqCst),
                            move |elapsed, total| {
                                let _ = ev_tx.send(EngineEvent::ServiceOperationProgress {
                                    operation: "CalCheck (CAL_CHK)".to_string(),
                                    elapsed_secs: elapsed,
                                    estimated_total_secs: total,
                                    active: true,
                                });
                            },
                        ) {
                            Ok(exec) => {
                                let _ = self.ev_tx.send(EngineEvent::ServiceOperationProgress {
                                    operation: "CalCheck (CAL_CHK)".to_string(),
                                    elapsed_secs: 0,
                                    estimated_total_secs: 0,
                                    active: false,
                                });
                                let csv_opt = match append_calcheck_csv(&config.output_dir, &exec) {
                                    Ok(p) => Some(p),
                                    Err(e) => {
                                        let msg =
                                            format!("Failed to save CAL_CHK history CSV: {e}");
                                        self.log(LogLevel::Error, msg.clone());
                                        let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                            source: "CalCheck CSV".to_string(),
                                            message: Some(msg),
                                        });
                                        None
                                    }
                                };
                                let mut summary = CalCheckSummary::from(exec);
                                summary.history_csv_path = csv_opt.clone();
                                for (fc, fm) in &summary.faults {
                                    self.log(LogLevel::Warn, format!("CAL_CHK fault {fc}: {fm}"));
                                }
                                self.log(
                                    if summary.faults.is_empty() {
                                        LogLevel::Success
                                    } else {
                                        LogLevel::Warn
                                    },
                                    format!(
                                        "Completed CAL_CHK on {} SN {} ({} shift entries, {} faults; CSV: {:?})",
                                        summary.model,
                                        summary.serial,
                                        summary.shifts.len(),
                                        summary.faults.len(),
                                        csv_opt
                                    ),
                                );
                                let _ = self.ev_tx.send(EngineEvent::CalCheckCompleted(summary));
                            }
                            Err(e) => {
                                let _ = self.ev_tx.send(EngineEvent::ServiceOperationProgress {
                                    operation: "CalCheck (CAL_CHK)".to_string(),
                                    elapsed_secs: 0,
                                    estimated_total_secs: 0,
                                    active: false,
                                });
                                self.emit_error("CAL_CHK", e.to_string());
                            }
                        }
                    }
                    Err(e) => self.emit_error("Calibrator open for CAL_CHK", e.to_string()),
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::ReadCalReport { config, check_set } => {
                self.last_config = config.clone();
                let tmo = config.io_timeout();
                let cal_tgt = config
                    .calibrator_endpoint
                    .format_bus_target("Fluke 57xx", false);
                let title = if check_set {
                    "Last CalCheck Report (CAL_RPT? CHECK)"
                } else {
                    "Last Artifact Adjustment Report (CAL_RPT? CAL)"
                };
                self.emit_phase(None, &format!("Reading {title}..."), 0.3, true);
                match self.hub.open_session_with_timeout(
                    &cal_tgt,
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                    tmo,
                ) {
                    Ok(sess) => {
                        let mut fluke = Fluke5700Driver::new(sess).with_io_timeout(tmo);
                        match fluke.read_stored_cal_report(check_set) {
                            Ok(exec) => {
                                let kind_tag = if check_set { "check" } else { "cal" };
                                let txt_opt = match crate::protocol::save_cal_report_text(
                                    &config.output_dir,
                                    kind_tag,
                                    &exec,
                                ) {
                                    Ok(p) => Some(p),
                                    Err(e) => {
                                        let msg =
                                            format!("Failed to save {title} text report: {e}");
                                        self.log(LogLevel::Error, msg.clone());
                                        let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                            source: "Cal Report".to_string(),
                                            message: Some(msg),
                                        });
                                        None
                                    }
                                };
                                let csv_res = if check_set {
                                    append_calcheck_csv(&config.output_dir, &exec)
                                } else {
                                    crate::protocol::append_cal_shifts_csv(
                                        &config.output_dir,
                                        &exec,
                                    )
                                };
                                let csv_opt = match csv_res {
                                    Ok(p) => Some(p),
                                    Err(e) => {
                                        let msg =
                                            format!("Failed to append {title} history CSV: {e}");
                                        self.log(LogLevel::Error, msg.clone());
                                        let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                            source: "Cal Report CSV".to_string(),
                                            message: Some(msg),
                                        });
                                        None
                                    }
                                };
                                let mut summary = CalCheckSummary::from(exec);
                                summary.report_title = title.to_string();
                                summary.report_txt_path = txt_opt.clone();
                                summary.history_csv_path = csv_opt;
                                summary.is_cal_report = !check_set;
                                self.log(
                                    LogLevel::Success,
                                    format!(
                                        "Read {title} from {} SN {} ({} entries; saved: {:?})",
                                        summary.model,
                                        summary.serial,
                                        summary.shifts.len(),
                                        txt_opt
                                    ),
                                );
                                let _ = self.ev_tx.send(EngineEvent::CalCheckCompleted(summary));
                            }
                            Err(e) => self.emit_error(title, e.to_string()),
                        }
                    }
                    Err(e) => self.emit_error("Calibrator open for CAL_RPT?", e.to_string()),
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::RunZeroAdjustment { config } => {
                self.emergency_stop.store(false, Ordering::SeqCst);
                self.last_calibrator_ep = Some(config.calibrator_endpoint.clone());
                self.last_config = config.clone();
                let tmo = config.io_timeout();
                let cal_tgt = config
                    .calibrator_endpoint
                    .format_bus_target("Fluke 57xx", false);
                self.emit_phase(
                    None,
                    "Running routine Internal Zero Adjustment (CAL_ZERO) in STANDBY...",
                    0.2,
                    true,
                );
                match self.hub.open_session_with_timeout(
                    &cal_tgt,
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: false,
                    },
                    tmo,
                ) {
                    Ok(sess) => {
                        let mut fluke = Fluke5700Driver::new(sess).with_io_timeout(tmo);
                        let ev_tx = self.ev_tx.clone();
                        let stop = self.emergency_stop.clone();
                        match fluke.execute_cal_zero_monitored(
                            Some(config.ambient_temp_c),
                            config.current_post == crate::protocol::CurrentPostChoice::Boost5725A,
                            move || stop.load(Ordering::SeqCst),
                            move |elapsed, total| {
                                let _ = ev_tx.send(EngineEvent::ServiceOperationProgress {
                                    operation: "Zero Adjustment (CAL_ZERO)".to_string(),
                                    elapsed_secs: elapsed,
                                    estimated_total_secs: total,
                                    active: true,
                                });
                            },
                        ) {
                            Ok(exec) => {
                                let _ = self.ev_tx.send(EngineEvent::ServiceOperationProgress {
                                    operation: "Zero Adjustment (CAL_ZERO)".to_string(),
                                    elapsed_secs: 0,
                                    estimated_total_secs: 0,
                                    active: false,
                                });
                                if let Some(st) = fluke.live_state() {
                                    let _ =
                                        self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                                }
                                let txt_opt = match crate::protocol::save_cal_report_text(
                                    &config.output_dir,
                                    "zero",
                                    &exec,
                                ) {
                                    Ok(p) => Some(p),
                                    Err(e) => {
                                        let msg =
                                            format!("Failed to save CAL_ZERO text report: {e}");
                                        self.log(LogLevel::Error, msg.clone());
                                        let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                            source: "CAL_ZERO Report".to_string(),
                                            message: Some(msg),
                                        });
                                        None
                                    }
                                };
                                let csv_opt = match append_calcheck_csv(&config.output_dir, &exec) {
                                    Ok(p) => Some(p),
                                    Err(e) => {
                                        let msg =
                                            format!("Failed to append CAL_ZERO history CSV: {e}");
                                        self.log(LogLevel::Error, msg.clone());
                                        let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                            source: "CAL_ZERO CSV".to_string(),
                                            message: Some(msg),
                                        });
                                        None
                                    }
                                };
                                let mut summary = CalCheckSummary::from(exec);
                                summary.report_title =
                                    "Zero Adjustment Summary (CAL_ZERO)".to_string();
                                summary.report_txt_path = txt_opt.clone();
                                summary.history_csv_path = csv_opt;
                                self.log(
                                    LogLevel::Success,
                                    format!(
                                        "Completed CAL_ZERO on {} SN {} (ZERO date: {}, saved: {:?})",
                                        summary.model, summary.serial, summary.zero_date, txt_opt
                                    ),
                                );
                                let _ = self.ev_tx.send(EngineEvent::CalCheckCompleted(summary));
                            }
                            Err(e) => {
                                let _ = self.ev_tx.send(EngineEvent::ServiceOperationProgress {
                                    operation: "Zero Adjustment (CAL_ZERO)".to_string(),
                                    elapsed_secs: 0,
                                    estimated_total_secs: 0,
                                    active: false,
                                });
                                self.emit_error("CAL_ZERO", e.to_string());
                            }
                        }
                    }
                    Err(e) => self.emit_error("Calibrator open for CAL_ZERO", e.to_string()),
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::RunSelfTest { config } => {
                self.run_self_diagnostics_cmd(config, None);
            }
            EngineCommand::RunFlukeDiagnostics { config, scope } => {
                self.run_self_diagnostics_cmd(config, Some(scope));
            }
            EngineCommand::StartLinearitySweep { config, sweep } => {
                if let Err(reason) = config.validate_unique_endpoints() {
                    self.emit_error("Duplicate instrument endpoint", reason);
                    let _ = self.ev_tx.send(EngineEvent::LinearitySweepCompleted {
                        records: Vec::new(),
                        aborted: true,
                    });
                    self.emit_phase(None, "Idle", 1.0, false);
                    return;
                }
                self.emergency_stop.store(false, Ordering::SeqCst);
                self.last_calibrator_ep = Some(config.calibrator_endpoint.clone());
                self.last_config = config.clone();
                self.parked_5790a_in_run = false;
                if sweep.ref_meter == LinearityRefMeter::Hp3458A && config.meter_3458a_enabled {
                    if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                        *lease = Some(config.meter_endpoint.clone());
                    }
                }
                let res = self.execute_linearity_sweep(&config, &sweep);
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = None;
                }
                if !self.parked_5790a_in_run
                    && (sweep.ref_meter == LinearityRefMeter::Fluke5790A || res.is_err())
                    && config.meter_5790a_endpoint.is_some()
                {
                    let mut park_cfg = config.clone();
                    if sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                        park_cfg.meter_5790a_input = sweep.meter_5790a_input;
                    }
                    self.ensure_calibrator_standby_best_effort(&park_cfg);
                    self.emergency_reset_and_park_5790a(&park_cfg, None);
                }
                match res {
                    Ok(records) => {
                        let _ = self.ev_tx.send(EngineEvent::LinearitySweepCompleted {
                            records,
                            aborted: false,
                        });
                    }
                    Err((partial, msg)) => {
                        self.log(LogLevel::Warn, format!("Linearity sweep stopped: {msg}"));
                        let _ = self.ev_tx.send(EngineEvent::LinearitySweepCompleted {
                            records: partial,
                            aborted: true,
                        });
                    }
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::StartAcFlatnessSweep { config, sweep } => {
                if let Err(reason) = config.validate_unique_endpoints() {
                    self.emit_error("Duplicate instrument endpoint", reason);
                    let _ = self.ev_tx.send(EngineEvent::AcFlatnessSweepCompleted {
                        records: Vec::new(),
                        aborted: true,
                    });
                    self.emit_phase(None, "Idle", 1.0, false);
                    return;
                }
                self.emergency_stop.store(false, Ordering::SeqCst);
                self.last_calibrator_ep = Some(config.calibrator_endpoint.clone());
                self.last_config = config.clone();
                self.parked_5790a_in_run = false;
                if sweep.ref_meter == LinearityRefMeter::Hp3458A && config.meter_3458a_enabled {
                    if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                        *lease = Some(config.meter_endpoint.clone());
                    }
                }
                let res = self.execute_ac_flatness_sweep(&config, &sweep);
                if let Ok(mut lease) = self.leased_campaign_meter.lock() {
                    *lease = None;
                }
                if !self.parked_5790a_in_run
                    && (sweep.ref_meter == LinearityRefMeter::Fluke5790A || res.is_err())
                    && config.meter_5790a_endpoint.is_some()
                {
                    let mut park_cfg = config.clone();
                    if sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                        park_cfg.meter_5790a_input = sweep.meter_5790a_input;
                    }
                    self.ensure_calibrator_standby_best_effort(&park_cfg);
                    self.emergency_reset_and_park_5790a(&park_cfg, None);
                }
                match res {
                    Ok(records) => {
                        let _ = self.ev_tx.send(EngineEvent::AcFlatnessSweepCompleted {
                            records,
                            aborted: false,
                        });
                    }
                    Err((partial, msg)) => {
                        self.log(LogLevel::Warn, format!("AC Flatness sweep stopped: {msg}"));
                        let _ = self.ev_tx.send(EngineEvent::AcFlatnessSweepCompleted {
                            records: partial,
                            aborted: true,
                        });
                    }
                }
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::Run5790ASelfTest {
                config,
                include_full_diag,
            } => {
                self.emergency_stop.store(false, Ordering::SeqCst);
                self.last_config = config.clone();
                let label = config.fluke_5790_model.display_name();
                self.emit_phase(None, &format!("Running {label} Self-Test..."), 0.15, true);
                let gate = WriteGateMode::ExtendedStandardOutput {
                    allow_hv_above_100v: false,
                };
                let res = self
                    .open_and_init_5790a(&config, None, gate)
                    .and_then(|mut drv| {
                        drv.run_self_test(include_full_diag, &self.emergency_stop)
                            .map_err(|e| e.to_string())
                    });
                match &res {
                    Ok(r) => self.log(
                        if r.passed {
                            LogLevel::Info
                        } else {
                            LogLevel::Warn
                        },
                        format!(
                            "{} Self-Test {}: *TST?={}, diag={}, faults={}, elapsed={:.1}s",
                            r.model,
                            if r.passed { "PASSED" } else { "FAILED" },
                            r.tst_code,
                            r.diag_ran,
                            r.faults.len(),
                            r.elapsed_secs
                        ),
                    ),
                    Err(e) => self.log(LogLevel::Warn, format!("{label} Self-Test error: {e}")),
                }
                let _ = self.ev_tx.send(EngineEvent::Fluke5790ASelfTestDone(res));
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::Read5790ACalReport { config, kind } => {
                self.emergency_stop.store(false, Ordering::SeqCst);
                self.last_config = config.clone();
                let label = config.fluke_5790_model.display_name();
                self.emit_phase(
                    None,
                    &format!(
                        "Reading {label} Calibration Report (CAL_RPT? {} — may take up to 3 min)...",
                        kind.scpi_arg()
                    ),
                    0.2,
                    true,
                );
                let gate = WriteGateMode::ExtendedStandardOutput {
                    allow_hv_above_100v: false,
                };
                let res = self
                    .open_and_init_5790a(&config, None, gate)
                    .and_then(|mut drv| {
                        drv.read_calibration_report(kind, &self.emergency_stop)
                            .map_err(|e| e.to_string())
                    });
                match &res {
                    Ok(r) => {
                        let out_dir = pandora_transport::resolve_app_path(&config.output_dir);
                        let ts = Utc::now().format("%Y%m%d_%H%M%S");
                        let fname = format!(
                            "Fluke{}_{}_cal_rpt_{}_{ts}.txt",
                            r.model.replace(' ', ""),
                            if r.serial.is_empty() {
                                "unknown"
                            } else {
                                r.serial.as_str()
                            },
                            r.kind.file_tag(),
                        );
                        let path = out_dir.join(fname);
                        match std::fs::create_dir_all(&out_dir)
                            .and_then(|()| std::fs::write(&path, &r.report_text))
                        {
                            Ok(()) => {
                                let detail = if !r.parsed.shifts.is_empty() {
                                    format!(
                                        "{} shift rows, max {:.1}% of spec",
                                        r.parsed.shifts.len(),
                                        r.parsed.max_abs_pct_of_spec.unwrap_or(0.0)
                                    )
                                } else if !r.parsed.constants.is_empty() {
                                    format!("{} constants", r.parsed.constants.len())
                                } else {
                                    format!("{} bytes", r.report_text.len())
                                };
                                self.log(
                                    LogLevel::Info,
                                    format!(
                                        "{} CAL_RPT? {} read ({detail}, cal date {}, {:.1}s) -> {}",
                                        r.model,
                                        r.kind.scpi_arg(),
                                        r.cal_date,
                                        r.elapsed_secs,
                                        path.display()
                                    ),
                                );
                            }
                            Err(e) => {
                                let msg = format!(
                                    "{} CAL_RPT? {} read (cal date {}, {:.1}s), but failed saving to {}: {e}",
                                    r.model,
                                    r.kind.scpi_arg(),
                                    r.cal_date,
                                    r.elapsed_secs,
                                    path.display()
                                );
                                self.log(LogLevel::Error, msg.clone());
                                let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                    source: "5790A Cal Report".to_string(),
                                    message: Some(msg),
                                });
                            }
                        }
                    }
                    Err(e) => self.log(
                        LogLevel::Warn,
                        format!("{label} Calibration Report error: {e}"),
                    ),
                }
                let _ = self.ev_tx.send(EngineEvent::Fluke5790ACalReportDone(res));
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::Run5790ADcZero { config } => {
                self.emergency_stop.store(false, Ordering::SeqCst);
                self.last_config = config.clone();
                let label = config.fluke_5790_model.display_name();
                self.emit_phase(
                    None,
                    &format!("Running {label} Internal DC Zero (CAL_ZERO)..."),
                    0.2,
                    true,
                );
                let gate = WriteGateMode::ExtendedStandardOutput {
                    allow_hv_above_100v: false,
                };
                let res = self
                    .open_and_init_5790a(&config, None, gate)
                    .and_then(|mut drv| {
                        drv.run_dc_zero(&self.emergency_stop)
                            .map_err(|e| e.to_string())
                    });
                match &res {
                    Ok(r) => self.log(
                        if r.passed {
                            LogLevel::Info
                        } else {
                            LogLevel::Warn
                        },
                        format!(
                            "{} DC Zero (CAL_ZERO) {}: faults={}, elapsed={:.1}s",
                            r.model,
                            if r.passed { "PASSED" } else { "FAILED" },
                            r.faults.len(),
                            r.elapsed_secs
                        ),
                    ),
                    Err(e) => self.log(LogLevel::Warn, format!("{label} DC Zero error: {e}")),
                }
                let _ = self.ev_tx.send(EngineEvent::Fluke5790ADcZeroDone(res));
                self.emit_phase(None, "Idle", 1.0, false);
            }
            EngineCommand::EmergencyStandby => {
                // Out-of-band router thread has already raised the abort epoch fence and issued
                // dialect-specific Standby/Clear/Reset. Reset internal worker state to Start/Idle
                // and issue ZERO follow-up polling or bus traffic.
                self.active_wiring = None;
                self.skipped_wiring_group = None;
                self.hv_continuity_verified_for_wiring = false;
                self.shunt_continuity_verified_for_wiring = false;
                self.emit_phase(None, "Reset All completed — Idle", 0.0, false);
            }
            EngineCommand::ClearBusInterfaces {
                config,
                extra_endpoint,
            } => {
                self.handle_clear_bus_interfaces(config, extra_endpoint);
            }
            EngineCommand::ClearInterfaces { config } => {
                self.handle_clear_bus_interfaces(config, None);
            }
            EngineCommand::ScanGpibBus {
                template_endpoint,
                start_pad,
                end_pad,
                probe_idn,
                timeout_ms,
            } => {
                self.emergency_stop.store(false, Ordering::SeqCst);
                let cancel = self.emergency_stop.clone();
                let ev_tx = self.ev_tx.clone();
                let lo_pad = start_pad.min(end_pad).min(30);
                let hi_pad = start_pad.max(end_pad).min(30);
                let capped_ms = timeout_ms.clamp(150, 2_000);
                let probe_timeout = Duration::from_millis(capped_ms.min(900));

                // Delegate all backends (including VXI-11) to `scan_gpib_bus` under strict
                // `WriteGateMode::ReadOnly` with passive `read_stb()` listener detection so we
                // never issue duplicate `clear()` or `TARM HOLD` writes to every GPIB address.
                let on_prog = move |cur, end, hit: Option<&pandora_instruments::GpibScanHit>| {
                    let _ = ev_tx.send(EngineEvent::GpibScanProgress {
                        current_pad: cur,
                        end_pad: end,
                        latest_hit: hit.cloned(),
                    });
                };
                let hits = pandora_instruments::scan_gpib_bus(
                    &self.hub,
                    &template_endpoint,
                    lo_pad,
                    hi_pad,
                    probe_idn,
                    probe_timeout,
                    &cancel,
                    on_prog,
                );
                self.log(
                    LogLevel::Info,
                    format!(
                        "GPIB Bus Scan completed on {} (PAD {lo_pad}..={hi_pad}): {} device(s) detected",
                        template_endpoint.bus_summary(),
                        hits.len()
                    ),
                );
                let _ = self
                    .ev_tx
                    .send(EngineEvent::GpibScanCompleted { hits, error: None });
            }
            EngineCommand::PrecheckBench { config } => {
                if let Err(reason) = config.validate_unique_endpoints() {
                    self.emit_error("Duplicate instrument endpoint", reason.clone());
                    let _ = self.ev_tx.send(EngineEvent::PrecheckCompleted {
                        ok: false,
                        summary_lines: vec![reason],
                    });
                    return;
                }
                let tmo = config.io_timeout();
                let mut ok = true;
                let mut lines = Vec::new();

                let cal_tgt = config
                    .calibrator_endpoint
                    .format_bus_target(config.calibrator_family.short_label(), false);
                let t0 = Instant::now();
                match self.hub.open_session_with_timeout(
                    &cal_tgt,
                    config.calibrator_endpoint.clone(),
                    WriteGateMode::ReadOnly,
                    tmo,
                ) {
                    Ok(mut sess) => {
                        let _ = sess.clear();
                        if config.calibrator_family.is_fluke() {
                            let mut fluke = Fluke5700Driver::new(sess).with_io_timeout(tmo);
                            match fluke.identify() {
                                Ok(st) => {
                                    let _ = fluke.snapshot_metadata();
                                    if let Some(live) = fluke.live_state() {
                                        let _ = self
                                            .ev_tx
                                            .send(EngineEvent::CalibratorState(live.clone()));
                                    }
                                    lines.push(format!(
                                        "[OK] Calibrator {} SN {} (FW {}) on {} — {:.1} ms",
                                        crate::protocol::model_display_str(st.model),
                                        st.serial,
                                        st.firmware,
                                        config.calibrator_endpoint.bus_summary(),
                                        t0.elapsed().as_secs_f64() * 1000.0
                                    ));
                                }
                                Err(e) => {
                                    ok = false;
                                    let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                                        target: "calibrator".to_string(),
                                        reason: e.to_string(),
                                    });
                                    lines.push(format!(
                                        "[FAIL] Calibrator on {}: {e}",
                                        config.calibrator_endpoint.bus_summary()
                                    ));
                                }
                            }
                        } else {
                            let mut datron = Datron4708Driver::with_timeout(&mut *sess, tmo);
                            match datron.identify() {
                                Ok(id) => {
                                    let synth = Self::synthesize_datron_live_state(
                                        &mut datron,
                                        &id,
                                        &config,
                                    );
                                    let _ = self.ev_tx.send(EngineEvent::CalibratorState(synth));
                                    lines.push(format!(
                                        "[OK] {} (FW {}) on {} — {:.1} ms",
                                        id.model.display_name(),
                                        id.firmware_v3,
                                        config.calibrator_endpoint.bus_summary(),
                                        t0.elapsed().as_secs_f64() * 1000.0
                                    ));
                                }
                                Err(e) => {
                                    ok = false;
                                    let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                                        target: "calibrator".to_string(),
                                        reason: e.to_string(),
                                    });
                                    lines.push(format!(
                                        "[FAIL] Datron on {}: {e}",
                                        config.calibrator_endpoint.bus_summary()
                                    ));
                                }
                            }
                        }
                    }
                    Err(e) => {
                        ok = false;
                        let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                            target: "calibrator".to_string(),
                            reason: e.to_string(),
                        });
                        lines.push(format!(
                            "[FAIL] Calibrator gateway {}: {e}",
                            config.calibrator_endpoint.bus_summary()
                        ));
                    }
                }

                if config.meter_3458a_enabled {
                    let dmm_lbl = config.primary_dmm.label();
                    let dmm_tgt = config
                        .meter_endpoint
                        .format_bus_target(config.primary_dmm.short_label(), true);
                    let t1 = Instant::now();
                    match self.hub.open_session_with_timeout(
                        &dmm_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::ReadOnly,
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut meter = PrimaryDmmSession::new(sess, &config, tmo);
                            match meter.identify_with_timeout(tmo) {
                                Ok((id, rev)) => {
                                    let _ = meter.drain_errors();
                                    let temp = if let Some(m3458) = meter.as_3458a_mut() {
                                        let _ = m3458.snapshot_live_state();
                                        m3458.live_state().internal_temp_c
                                    } else {
                                        None
                                    };
                                    let front = meter
                                        .query_terminals_front()
                                        .unwrap_or(Some(true))
                                        .unwrap_or(true);
                                    meter.emit_live_state(&self.ev_tx);
                                    let temp_suffix = temp
                                        .map(|tc| format!(", TEMP={tc:.1}°C"))
                                        .unwrap_or_default();
                                    lines.push(format!(
                                        "[OK] {} (REV {rev}{temp_suffix}, TERM={}) on {} — {:.1} ms",
                                        id,
                                        if front { "FRONT" } else { "REAR!" },
                                        config.meter_endpoint.bus_summary(),
                                        t1.elapsed().as_secs_f64() * 1000.0
                                    ));
                                    if !front {
                                        ok = false;
                                        lines.push(format!(
                                            "[WARN] {dmm_lbl} Front/Rear switch is set to REAR!"
                                        ));
                                    }
                                    meter.release_to_free_run();
                                }
                                Err(e) => {
                                    ok = false;
                                    meter.mark_state_unknown(e.clone());
                                    meter.emit_live_state(&self.ev_tx);
                                    lines.push(format!(
                                        "[FAIL] HP 3458A on {}: {e}",
                                        config.meter_endpoint.bus_summary()
                                    ));
                                }
                            }
                        }
                        Err(e) => {
                            ok = false;
                            let _ = self.ev_tx.send(EngineEvent::MeterState(
                                pandora_instruments::Meter3458ALiveState::unknown(e.to_string()),
                            ));
                            lines.push(format!(
                                "[FAIL] HP 3458A gateway {}: {e}",
                                config.meter_endpoint.bus_summary()
                            ));
                        }
                    }
                } else if config.meter_5790a_endpoint.is_some() {
                    lines.push(
                        "[INFO] HP 3458A disabled — Fluke 5790A active as reference meter"
                            .to_string(),
                    );
                } else {
                    lines.push(
                        "[INFO] Reference meters (HP 3458A and Fluke 5790A) disabled — calibrator-only mode (checks & backups)"
                            .to_string(),
                    );
                }

                if let Some(ref ep5790) = config.meter_5790a_endpoint {
                    let tgt5790 = ep5790.format_bus_target("Fluke 5790A", false);
                    let t2 = Instant::now();
                    match self.hub.open_session_with_timeout(
                        &tgt5790,
                        ep5790.clone(),
                        WriteGateMode::VerificationOutput {
                            allow_hv_above_100v: false,
                        },
                        tmo,
                    ) {
                        Ok(mut sess) => {
                            let _ = sess.clear();
                            let mut m5790 = pandora_instruments::Fluke5790ADriver::new(sess)
                                .with_io_timeout(tmo);
                            match m5790.identify() {
                                Ok(st) => {
                                    lines.push(format!(
                                        "[OK] Fluke {} SN {} (FW {}, WBND={}) on {} — {:.1} ms",
                                        st.model,
                                        st.serial,
                                        st.firmware_display(),
                                        st.has_wbnd,
                                        ep5790.bus_summary(),
                                        t2.elapsed().as_secs_f64() * 1000.0
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st));
                                }
                                Err(e) => {
                                    ok = false;
                                    self.emit_5790a_fault(format!(
                                        "Fluke 5790A precheck ({}): {e}",
                                        ep5790.bus_summary()
                                    ));
                                    let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                                        target: "meter_5790a".to_string(),
                                        reason: e.to_string(),
                                    });
                                    lines.push(format!(
                                        "[FAIL] Fluke 5790A on {}: {e}",
                                        ep5790.bus_summary()
                                    ));
                                }
                            }
                        }
                        Err(e) => {
                            ok = false;
                            self.emit_5790a_fault(format!(
                                "Fluke 5790A gateway ({}): {e}",
                                ep5790.bus_summary()
                            ));
                            let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                                target: "meter_5790a".to_string(),
                                reason: e.to_string(),
                            });
                            lines.push(format!(
                                "[FAIL] Fluke 5790A gateway {}: {e}",
                                ep5790.bus_summary()
                            ));
                        }
                    }
                }

                for l in &lines {
                    self.log(if ok { LogLevel::Info } else { LogLevel::Warn }, l.clone());
                }
                let _ = self.ev_tx.send(EngineEvent::PrecheckCompleted {
                    ok,
                    summary_lines: lines,
                });
            }
            _ => {}
        }
    }

    fn synthesize_datron_live_state(
        datron: &mut Datron4708Driver<'_>,
        id: &pandora_instruments::datron4708::DatronIdentity,
        config: &RunConfiguration,
    ) -> CalibratorLiveState {
        let v0_pair = datron.query_output_v0().unwrap_or((0.0, "V".to_string()));
        let res_base = datron.cached_resistance_base().unwrap_or_default();
        let cal_fn = id
            .status_v2
            .function
            .to_cal_function(id.status_v2.remote_sense);
        let spec_intv = match config.ref_spec_interval {
            manual_specs::CalInterval::Hours24 => crate::datron_specs::DatronSpecInterval::Hours24,
            manual_specs::CalInterval::Days90 => crate::datron_specs::DatronSpecInterval::Days90,
            _ => crate::datron_specs::DatronSpecInterval::Year1,
        };
        let live_unc =
            crate::datron_specs::lookup_datron_spec(id.model, spec_intv, cal_fn, v0_pair.0, None)
                .and_then(|s| s.total_ppm);
        CalibratorLiveState {
            state_certainty: pandora_instruments::HardwareStateCertainty::Verified,
            live_uncert_ppm: live_unc,
            cur_post: "FRONT".to_string(),
            updated_at: Utc::now(),
            model: match id.model {
                DatronModel::Datron4808 => CalibratorModel::Datron4808,
                DatronModel::Datron4708 => CalibratorModel::Datron4708,
            },
            serial: id.model.display_name().to_string(),
            firmware: id.firmware_v3.clone(),
            operate: id.status_v2.operate,
            high_voltage_active: id.stb.high_voltage_active,
            function: Some(cal_fn),
            output_value: v0_pair.0,
            output_unit: v0_pair.1,
            frequency_hz: 0.0,
            active_range: id
                .status_v2
                .function
                .format_range_human(id.status_v2.range_code, id.status_v2.autorange, res_base)
                .split('(')
                .next()
                .unwrap()
                .trim()
                .to_string(),
            range_locked: !id.status_v2.autorange,
            ext_sense: id.status_v2.remote_sense,
            ext_guard: id.status_v2.remote_guard,
            boost_5725a: false,
            cal_switch_enabled: Some(id.status_v2.cal_enabled_w1),
            cal_temp_c: None,
            last_fault: id
                .stb
                .error_code
                .map(|c| (u16::from(c), format!("Datron STB Err {c}"))),
        }
    }

    fn log_user_tags(&self, config: &RunConfiguration) {
        let tags = &config.user_tags;
        if tags.is_empty() {
            return;
        }
        let mut parts = Vec::new();
        if !tags.calibrator.trim().is_empty() {
            parts.push(format!("Calibrator='{}'", tags.calibrator.trim()));
        }
        if !tags.meter_3458a.trim().is_empty() {
            parts.push(format!("3458A='{}'", tags.meter_3458a.trim()));
        }
        if !tags.meter_5790a.trim().is_empty() {
            parts.push(format!("5790A='{}'", tags.meter_5790a.trim()));
        }
        if !tags.thp_sensor.trim().is_empty() {
            parts.push(format!("THP='{}'", tags.thp_sensor.trim()));
        }
        if !parts.is_empty() {
            self.log(
                LogLevel::Info,
                format!("Instrument User Tags: {}", parts.join(", ")),
            );
        }
    }

    fn emit_5790a_fault(&self, message: impl Into<String>) {
        let _ = self.ev_tx.send(EngineEvent::Detector5790AFault {
            message: message.into(),
        });
    }

    fn ensure_calibrator_standby_best_effort(&mut self, config: &RunConfiguration) {
        let ep = config.calibrator_endpoint.clone();
        let bus_lock = self.hub.bus_lock_for(&ep);
        let _guard = bus_lock.try_lock_for(Duration::from_secs(2));
        let fam = config.calibrator_family;
        let tgt = ep.format_bus_target(fam.short_label(), false);
        if let Ok(mut sess) = self.hub.open_session_with_timeout(
            &tgt,
            ep,
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(3),
        ) {
            if fam.is_fluke() {
                let mut drv = Fluke5700Driver::new(sess).with_io_timeout(Duration::from_secs(3));
                let _ = drv.standby();
            } else {
                let mut drv = Datron4708Driver::with_timeout(&mut *sess, Duration::from_secs(3));
                let _ = drv.standby();
            }
        }
    }

    fn emergency_reset_and_park_5790a(
        &mut self,
        config: &RunConfiguration,
        meter5790_opt: Option<&mut pandora_instruments::Fluke5790ADriver>,
    ) {
        self.parked_5790a_in_run = true;
        let pref_inp = config.meter_5790a_input.to_driver_input();
        let mut first_err: Option<String> = None;

        if let Some(m5790) = meter5790_opt {
            match m5790.force_reset_and_park_1000v(pref_inp) {
                Ok(st) => {
                    let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st));
                    self.log(
                        LogLevel::Info,
                        "Fluke 5790A cleared and parked on locked 1000 V range".to_string(),
                    );
                    return;
                }
                Err(e) => {
                    first_err = Some(e.to_string());
                }
            }
        }

        if let Some(ref ep5790) = config.meter_5790a_endpoint {
            let bus_lock = self.hub.bus_lock_for(ep5790);
            let _guard = bus_lock.try_lock_for(Duration::from_secs(2));
            let tgt = ep5790.format_bus_target("Fluke 5790A", false);
            match self.hub.open_session_with_timeout(
                &tgt,
                ep5790.clone(),
                WriteGateMode::VerificationOutput {
                    allow_hv_above_100v: false,
                },
                Duration::from_secs(6),
            ) {
                Ok(sess) => {
                    let mut fresh_drv = pandora_instruments::Fluke5790ADriver::new(sess)
                        .with_io_timeout(Duration::from_secs(6));
                    match fresh_drv.force_reset_and_park_1000v(pref_inp) {
                        Ok(st) => {
                            let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st));
                            self.log(
                                LogLevel::Info,
                                "Fluke 5790A cleared and parked on locked 1000 V range".to_string(),
                            );
                        }
                        Err(e) => {
                            let warn_msg = format!("5790A 1000 V park warning: {e}");
                            self.emit_5790a_fault(warn_msg.clone());
                            self.log(LogLevel::Warn, warn_msg);
                        }
                    }
                }
                Err(e) => {
                    let warn_msg = format!("5790A 1000 V park warning: {e}");
                    self.emit_5790a_fault(warn_msg.clone());
                    self.log(LogLevel::Warn, warn_msg);
                }
            }
        } else if let Some(err_s) = first_err {
            let warn_msg = format!("5790A 1000 V park warning: {err_s}");
            self.emit_5790a_fault(warn_msg.clone());
            self.log(LogLevel::Warn, warn_msg);
        }
    }

    fn handle_clear_bus_interfaces(
        &mut self,
        config: RunConfiguration,
        extra_endpoint: Option<EndpointConfig>,
    ) {
        let mut unique_eps: Vec<(String, EndpointConfig)> = Vec::new();
        let mut push_unique = |label: &str, ep: EndpointConfig| {
            if !unique_eps
                .iter()
                .any(|(_, existing)| endpoints_refer_to_same_instrument(existing, &ep))
            {
                unique_eps.push((label.to_string(), ep));
            }
        };

        if let Some(extra) = extra_endpoint {
            push_unique("Selected Endpoint", extra);
        }
        push_unique(
            config.calibrator_family.short_label(),
            config.calibrator_endpoint.clone(),
        );
        if config.meter_3458a_enabled {
            push_unique("HP 3458A", config.meter_endpoint.clone());
        }
        if let Some(ref ep5790) = config.meter_5790a_endpoint {
            push_unique("Fluke 5790A", ep5790.clone());
        }

        let mut cleared_count = 0usize;
        let mut notes = Vec::with_capacity(unique_eps.len());
        for (lbl, ep) in unique_eps {
            let bus_lock = self.hub.bus_lock_for(&ep);
            let _guard = bus_lock.try_lock_for(Duration::from_secs(2));
            let is_3458a = lbl.contains("3458");
            let tgt = ep.format_bus_target(&lbl, is_3458a);
            match self.hub.open_session_with_timeout(
                &tgt,
                ep.clone(),
                WriteGateMode::VerificationOutput {
                    allow_hv_above_100v: false,
                },
                Duration::from_secs(3),
            ) {
                Ok(mut sess) => match sess.clear() {
                    Ok(()) => {
                        cleared_count += 1;
                        notes.push(format!("{lbl} ({})", ep.bus_summary()));
                    }
                    Err(e) => {
                        notes.push(format!("{lbl} clear warn: {e}"));
                    }
                },
                Err(e) => {
                    notes.push(format!("{lbl} open warn: {e}"));
                }
            }
        }

        if config.meter_5790a_endpoint.is_some() {
            self.emergency_reset_and_park_5790a(&config, None);
        }

        let summary = format!(
            "Cleared {cleared_count} bus interface(s): {}",
            if notes.is_empty() {
                "none".to_string()
            } else {
                notes.join(", ")
            }
        );
        self.log(LogLevel::Success, summary.clone());
        let _ = self.ev_tx.send(EngineEvent::BusInterfacesCleared {
            count: cleared_count,
            summary,
        });
    }

    fn open_and_init_5790a(
        &mut self,
        config: &RunConfiguration,
        extra_pre_cmds: Option<&str>,
        gate: WriteGateMode,
    ) -> Result<pandora_instruments::Fluke5790ADriver, String> {
        let ep5790 = config.meter_5790a_endpoint.clone().ok_or_else(|| {
            let msg =
                "Enable either HP 3458A or Fluke 5790A in 1. Bench Connection before starting calibration."
                    .to_string();
            self.emit_5790a_fault(msg.clone());
            msg
        })?;
        let tmo = config.io_timeout();
        let tgt5790 = ep5790.format_bus_target("Fluke 5790A", false);
        let mut sess5790 = self
            .hub
            .open_session_with_timeout(&tgt5790, ep5790.clone(), gate, tmo)
            .map_err(|e| {
                let msg = format!(
                    "Fluke 5790A connect failed on {}: {e}",
                    ep5790.bus_summary()
                );
                self.emit_5790a_fault(msg.clone());
                msg
            })?;
        let _ = sess5790.clear();
        let mut drv5790 = pandora_instruments::Fluke5790ADriver::new(sess5790).with_io_timeout(tmo);
        let st5790 = match drv5790.identify() {
            Ok(st) => st,
            Err(e) => {
                let msg = format!(
                    "Fluke 5790A identify failed on {}: {e}",
                    ep5790.bus_summary()
                );
                self.emit_5790a_fault(msg.clone());
                self.emergency_reset_and_park_5790a(config, Some(&mut drv5790));
                return Err(msg);
            }
        };
        let _ = self
            .ev_tx
            .send(EngineEvent::Meter5790AState(st5790.clone()));

        let mut pre_cmds: Vec<String> = Vec::new();
        for src in [Some(config.pre_run_5790a_cmds.as_str()), extra_pre_cmds]
            .into_iter()
            .flatten()
        {
            for raw_line in src.lines() {
                let trimmed = raw_line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                for piece in trimmed.split(';').map(str::trim).filter(|c| !c.is_empty()) {
                    if !pre_cmds.iter().any(|existing| existing == piece) {
                        pre_cmds.push(piece.to_string());
                    }
                }
            }
        }

        if !pre_cmds.is_empty() {
            drop(drv5790);
            let mut cmd_sess = self
                .hub
                .open_session_with_timeout(&tgt5790, ep5790.clone(), gate, tmo)
                .map_err(|e| {
                    let msg = format!(
                        "Fluke 5790A pre-run session reopen failed on {}: {e}",
                        ep5790.bus_summary()
                    );
                    self.emit_5790a_fault(msg.clone());
                    self.emergency_reset_and_park_5790a(config, None);
                    msg
                })?;
            for cmd in &pre_cmds {
                if let Err(e) = cmd_sess.write(cmd, tmo) {
                    drop(cmd_sess);
                    let msg = format!("Pre-run Fluke 5790A command `{cmd}` failed: {e}");
                    self.emit_5790a_fault(msg.clone());
                    self.emergency_reset_and_park_5790a(config, None);
                    return Err(msg);
                }
            }
            let mut drv2 =
                pandora_instruments::Fluke5790ADriver::new(cmd_sess).with_io_timeout(tmo);
            drv2.live_state = Some(st5790);
            return Ok(drv2);
        }

        Ok(drv5790)
    }

    fn run_self_diagnostics_cmd(
        &mut self,
        config: RunConfiguration,
        explicit_scope: Option<pandora_instruments::FlukeDiagScope>,
    ) {
        self.emergency_stop.store(false, Ordering::SeqCst);
        self.last_calibrator_ep = Some(config.calibrator_endpoint.clone());
        self.last_config = config.clone();
        let tmo = config.io_timeout();
        let cal_tgt = config
            .calibrator_endpoint
            .format_bus_target(config.calibrator_family.short_label(), false);
        if !config.calibrator_family.is_fluke() {
            self.emit_phase(
                None,
                "Running Datron non-invasive Standby Option & Status Self-Diagnostics...",
                0.4,
                true,
            );
            match self.hub.open_session_with_timeout(
                &cal_tgt,
                config.calibrator_endpoint.clone(),
                WriteGateMode::VerificationOutput {
                    allow_hv_above_100v: false,
                },
                tmo,
            ) {
                Ok(mut sess) => {
                    let mut datron = Datron4708Driver::with_timeout(&mut *sess, tmo);
                    match datron.run_standby_self_diagnostics() {
                        Ok((status_code, faults)) => {
                            if let Ok(id) = datron.identify() {
                                let _ = self.ev_tx.send(EngineEvent::CalibratorState(
                                    datron_standby_state(id.model, &id.firmware_v3),
                                ));
                            }
                            self.log(
                                if status_code == 0 {
                                    LogLevel::Success
                                } else {
                                    LogLevel::Warn
                                },
                                format!(
                                    "Completed Datron standby option & status diagnostics: code={status_code}, findings={} (Note: Stage 1 front-panel 'TEST' self-test requires local mode per Maintenance Handbook §2.3)",
                                    faults.len()
                                ),
                            );
                            let _ = self.ev_tx.send(EngineEvent::SelfTestCompleted {
                                status_code,
                                faults,
                            });
                        }
                        Err(e) => self.emit_error("Datron self-diagnostics", e.to_string()),
                    }
                }
                Err(e) => self.emit_error("Datron open for self-diagnostics", e.to_string()),
            }
            self.emit_phase(None, "Idle", 1.0, false);
            return;
        }

        self.emit_phase(
            None,
            "Running non-invasive Self-Diagnostics (DIAGFLT CONT) in STANDBY...",
            0.05,
            true,
        );
        match self.hub.open_session_with_timeout(
            &cal_tgt,
            config.calibrator_endpoint.clone(),
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            tmo,
        ) {
            Ok(sess) => {
                let mut fluke = Fluke5700Driver::new(sess).with_io_timeout(tmo);
                let _ = fluke.identify();
                let (cal_model_tag, cal_serial_tag, detected_5725a) = fluke
                    .live_state()
                    .map(|st| {
                        (
                            format!("{:?}", st.model),
                            if st.serial.trim().is_empty() {
                                "UNKNOWN".to_string()
                            } else {
                                st.serial.trim().to_string()
                            },
                            st.boost_5725a,
                        )
                    })
                    .unwrap_or_else(|| ("Fluke57xx".to_string(), "UNKNOWN".to_string(), false));
                let scope =
                    explicit_scope.unwrap_or(pandora_instruments::FlukeDiagScope::FullMainframe {
                        include_5725a: detected_5725a
                            || config.current_post == CurrentPostChoice::Boost5725A,
                    });
                let ev_tx_prog = self.ev_tx.clone();
                let ev_tx_halt = self.ev_tx.clone();
                let stop_abort = self.emergency_stop.clone();
                let stop_halt = self.emergency_stop.clone();
                let cmd_rx_halt = self.cmd_rx.clone();
                let mut last_logged_substate = String::new();

                let diag_res = fluke.execute_diagnostics_monitored(
                    scope,
                    move || stop_abort.load(Ordering::SeqCst),
                    move |elapsed_secs, est_total, substate| {
                        if substate != last_logged_substate {
                            last_logged_substate = substate.to_string();
                            let _ = ev_tx_prog.send(EngineEvent::Log {
                                timestamp: Utc::now(),
                                level: LogLevel::Info,
                                message: format!("Self-Diagnostics step: {substate}"),
                            });
                        }
                        let est = est_total.max(1);
                        let _ = ev_tx_prog.send(EngineEvent::ServiceOperationProgress {
                            operation: format!("Self-Diagnostics ({substate})"),
                            elapsed_secs,
                            estimated_total_secs: est,
                            active: true,
                        });
                        let prog = ((elapsed_secs as f32) / (est as f32)).clamp(0.05, 0.95);
                        let _ = ev_tx_prog.send(EngineEvent::PhaseStatus {
                            phase: None,
                            step_title: format!("Self-Diagnostics: {substate}"),
                            progress_0_to_1: prog,
                            running: true,
                        });
                    },
                    |step_faults, substate| {
                        for (fc, fm) in step_faults {
                            let _ = ev_tx_halt.send(EngineEvent::Log {
                                timestamp: Utc::now(),
                                level: LogLevel::Warn,
                                message: format!(
                                    "Self-Diagnostics fault at '{substate}' (continuing): [{fc}] {fm}"
                                ),
                            });
                        }
                        while let Ok(stale) = cmd_rx_halt.try_recv() {
                            if matches!(
                                stale,
                                EngineCommand::EmergencyStandby | EngineCommand::Shutdown
                            ) {
                                stop_halt.store(true, Ordering::SeqCst);
                                return false;
                            }
                        }
                        !stop_halt.load(Ordering::SeqCst)
                    },
                );

                match diag_res {
                    Ok((status_code, faults)) => {
                        let _ = self.ev_tx.send(EngineEvent::ServiceOperationProgress {
                            operation: "Self-Diagnostics".to_string(),
                            elapsed_secs: 0,
                            estimated_total_secs: 0,
                            active: false,
                        });
                        let _ = fluke.snapshot_metadata();
                        if let Some(st) = fluke.live_state() {
                            let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                        }
                        // Persist per-calibrator self-diagnostics history CSV
                        let diag_dir = config.output_dir.clone();
                        let safe_model: String = cal_model_tag
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                            .collect();
                        let safe_ser: String = cal_serial_tag
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                            .collect();
                        let csv_path =
                            diag_dir.join(format!("{safe_model}_{safe_ser}_diag_history.csv"));
                        let write_res: std::io::Result<()> = (|| {
                            std::fs::create_dir_all(&diag_dir)?;
                            let need_hdr = !csv_path.exists();
                            let mut f = std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(&csv_path)?;
                            use std::io::Write;
                            if need_hdr {
                                writeln!(
                                    f,
                                    "timestamp_utc,scope,status_code,fault_code,fault_message"
                                )?;
                            }
                            let ts = Utc::now().to_rfc3339();
                            let sc = scope.diag_scpi_cmd();
                            if faults.is_empty() {
                                writeln!(f, "{ts},{sc},{status_code},0,PASS (No faults)")?;
                            } else {
                                for (fc, fm) in &faults {
                                    let esc = fm.replace('"', "\"\"");
                                    writeln!(f, "{ts},{sc},{status_code},{fc},\"{esc}\"")?;
                                }
                            }
                            Ok(())
                        })();
                        if let Err(e) = write_res {
                            let msg = format!(
                                "Failed to append self-diagnostics CSV ({}): {e}",
                                csv_path.display()
                            );
                            self.log(LogLevel::Error, msg.clone());
                            let _ = self.ev_tx.send(EngineEvent::StorageFault {
                                source: "Self-Diagnostics CSV".to_string(),
                                message: Some(msg),
                            });
                        }
                        for (fc, fm) in &faults {
                            self.log(LogLevel::Warn, format!("Self-Diagnostics fault {fc}: {fm}"));
                        }
                        self.log(
                            if status_code == 0 && faults.is_empty() {
                                LogLevel::Success
                            } else {
                                LogLevel::Warn
                            },
                            format!(
                                "Completed Self-Diagnostics ({}, DIAGFLT CONT): code={status_code}, {} fault(s)",
                                scope.diag_scpi_cmd(),
                                faults.len()
                            ),
                        );
                        let _ = self.ev_tx.send(EngineEvent::SelfTestCompleted {
                            status_code,
                            faults,
                        });
                    }
                    Err(e) => {
                        let _ = self.ev_tx.send(EngineEvent::ServiceOperationProgress {
                            operation: "Self-Diagnostics".to_string(),
                            elapsed_secs: 0,
                            estimated_total_secs: 0,
                            active: false,
                        });
                        self.emit_error(
                            &format!("Self-Diagnostics ({})", scope.diag_scpi_cmd()),
                            e.to_string(),
                        );
                    }
                }
            }
            Err(e) => self.emit_error("Calibrator open for Self-Diagnostics", e.to_string()),
        }
        self.emit_phase(None, "Idle", 1.0, false);
    }

    fn run_campaign(
        &mut self,
        config: RunConfiguration,
        phases: Vec<CalibrationPhase>,
    ) -> Result<String, CampaignAbort> {
        let run_id = new_run_id();
        self.current_run_id = Some(run_id.clone());
        self.current_capture_stage = Some(config.capture_stage);
        self.current_instrument_roles = Some(config.instrument_roles());
        let resolved_plan = crate::resolved_plan::resolve_test_plan(&config, &phases, &run_id);
        self.resolved_plans.retain(|p| p.run_id != run_id);
        self.resolved_plans.push(resolved_plan.clone());
        let _ = self
            .ev_tx
            .send(EngineEvent::RunPlanResolved(resolved_plan.clone()));
        self.journal_begin(&config, &run_id, resolved_plan);
        let meter_sim_ok = if config.meter_3458a_enabled {
            matches!(config.meter_endpoint, EndpointConfig::Simulated { .. })
        } else {
            config
                .meter_5790a_endpoint
                .as_ref()
                .map_or(true, |ep| matches!(ep, EndpointConfig::Simulated { .. }))
        };
        let is_both_sim =
            matches!(config.calibrator_endpoint, EndpointConfig::Simulated { .. }) && meter_sim_ok;
        let tmo = config.io_timeout();
        let cal_tgt = config
            .calibrator_endpoint
            .format_bus_target("Fluke 57xx", false);
        let dmm_tgt = config.meter_endpoint.format_bus_target("HP 3458A", true);

        // Standalone 3458A external artifact adjustment (`CAL 0`, `CAL 10`, `CAL 10E3`, `CALSTR`)
        // operates directly on the 3458A and does not require a Fluke calibrator on the bus.
        if config.operation_mode == crate::OperationMode::ArtifactAdjustment3458A
            || phases == [CalibrationPhase::Meter3458AArtifactCal]
        {
            if !config.meter_3458a_enabled {
                return Err(CampaignAbort::Error(
                    "HP 3458A is disabled in 1. Bench Connection; enable HP 3458A for 3458A Artifact Adjustment."
                        .to_string(),
                ));
            }
            let mut meter = Hp3458ADriver::new(
                self.hub
                    .open_session_with_timeout(
                        &dmm_tgt,
                        config.meter_endpoint.clone(),
                        WriteGateMode::Meter3458AArtifactCalUnlocked,
                        tmo,
                    )
                    .map_err(|e| {
                        CampaignAbort::Error(format!(
                            "HP 3458A connect failed on {}: {e}",
                            config.meter_endpoint.bus_summary()
                        ))
                    })?,
            )
            .with_io_timeout(tmo);
            let is_meter_sim = matches!(config.meter_endpoint, EndpointConfig::Simulated { .. });
            let res = self.run_3458a_artifact_adjustment(&mut meter, &config, is_meter_sim);
            meter.release_to_free_run();
            return res;
        }

        let campaign_needs_ref_meter = phases.iter().any(|p| {
            matches!(
                p,
                CalibrationPhase::RangeAdjustment | CalibrationPhase::PerformanceVerification
            )
        });
        if campaign_needs_ref_meter
            && !config.meter_3458a_enabled
            && config.meter_5790a_endpoint.is_none()
        {
            return Err(CampaignAbort::Error(
                "Enable either HP 3458A or Fluke 5790A in 1. Bench Connection before starting calibration."
                    .to_string(),
            ));
        }
        if !config.meter_3458a_enabled && config.meter_5790a_endpoint.is_some() {
            self.log(
                LogLevel::Info,
                "HP 3458A is disabled; Fluke 5790A is active as primary reference meter."
                    .to_string(),
            );
        }

        if config.calibrator_family.is_datron() {
            return self.run_datron_campaign(&config, &phases, is_both_sim);
        }

        let is_5790a_acv_profile = config.point_profile == VerificationPointProfile::Fluke5790AAcv;
        let is_extended = config.operation_mode == crate::OperationMode::ExtendedCalibration
            || is_5790a_acv_profile
            || config.use_5790a_for_acv
            || config.use_5790a_for_aci
            || (!config.meter_3458a_enabled && config.meter_5790a_endpoint.is_some());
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
            }
        } else if is_extended {
            WriteGateMode::ExtendedStandardOutput {
                allow_hv_above_100v: config.allow_hv_above_100v,
            }
        } else {
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: config.allow_hv_above_100v,
            }
        };

        let mut fluke = Fluke5700Driver::new(
            self.hub
                .open_session_with_timeout(
                    &cal_tgt,
                    config.calibrator_endpoint.clone(),
                    cal_gate,
                    tmo,
                )
                .map_err(|e| {
                    CampaignAbort::Error(format!(
                        "Calibrator connect failed on {}: {e}",
                        config.calibrator_endpoint.bus_summary()
                    ))
                })?,
        )
        .with_io_timeout(tmo);
        fluke.set_extended_standards_mode(is_extended);
        let effective_5730_passcode = if !config.cal_secure_5730a_passcode.trim().is_empty() {
            Some(config.cal_secure_5730a_passcode.clone())
        } else if is_both_sim {
            Some("5730".to_string())
        } else {
            None
        };
        fluke.set_5730a_passcode(effective_5730_passcode);

        let has_custom_5790a = config.point_profile == VerificationPointProfile::CustomTable
            && config
                .custom_points
                .iter()
                .any(|p| p.enabled && p.detector_override == PointDetectorChoice::Fluke5790A);
        let has_custom_3458a = config.point_profile == VerificationPointProfile::CustomTable
            && config.custom_points.iter().any(|p| {
                p.enabled
                    && !matches!(
                        p.detector_override,
                        PointDetectorChoice::Auto | PointDetectorChoice::Fluke5790A
                    )
            });
        let needs_5790a = is_5790a_acv_profile
            || config.use_5790a_for_acv
            || config.use_5790a_for_aci
            || has_custom_5790a
            || (!config.meter_3458a_enabled
                && config.meter_5790a_endpoint.is_some()
                && phases.contains(&CalibrationPhase::PerformanceVerification));
        let mut meter_5790a = if needs_5790a {
            let drv5790 = self
                .open_and_init_5790a(
                    &config,
                    None,
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: true,
                    },
                )
                .map_err(|msg| {
                    let _ = fluke.reset_safe_after_fault();
                    CampaignAbort::Error(msg)
                })?;
            Some(drv5790)
        } else {
            None
        };

        let mut eff_enabled_fns = config.enabled_functions.clone();
        if is_5790a_acv_profile
            && !eff_enabled_fns
                .iter()
                .any(|f| f.eq_ignore_ascii_case("ACV") || f.eq_ignore_ascii_case("ACI"))
        {
            eff_enabled_fns.push("ACV".to_string());
        }
        // Normal ACV/ACI in `eff_enabled_fns` always runs on HP 3458A; Alternate 5790A ACV/ACI
        // (`use_5790a_for_acv` / `use_5790a_for_aci`) is an independent suite so users can run
        // 3458A ACV/ACI alone, Alternate 5790A ACV/ACI alone, or BOTH together.
        let needs_3458a = config.meter_3458a_enabled
            && (has_custom_3458a
                || phases
                    .iter()
                    .any(|p| *p != CalibrationPhase::PerformanceVerification)
                || (!is_5790a_acv_profile && !eff_enabled_fns.is_empty()));

        let mut meter = if needs_3458a {
            let dmm_lbl = config.primary_dmm.label();
            let dmm_tgt = config
                .meter_endpoint
                .format_bus_target(config.primary_dmm.short_label(), true);
            let sess = self
                .hub
                .open_session_with_timeout(
                    &dmm_tgt,
                    config.meter_endpoint.clone(),
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: config.allow_hv_above_100v,
                    },
                    tmo,
                )
                .map_err(|e| {
                    let _ = fluke.reset_safe_after_fault();
                    self.emergency_reset_and_park_5790a(&config, meter_5790a.as_mut());
                    CampaignAbort::Error(format!(
                        "{dmm_lbl} connect failed on {}: {e}",
                        config.meter_endpoint.bus_summary()
                    ))
                })?;
            Some(PrimaryDmmSession::new(sess, &config, tmo))
        } else {
            None
        };

        let result = self.execute_phases(
            &mut fluke,
            &mut meter,
            &mut meter_5790a,
            &config,
            &phases,
            is_both_sim,
        );

        // Unconditional safety & post-fault reset guarantee: ALWAYS place calibrator in STBY first,
        // then release 3458A and park Fluke 5790A on locked 1000 V range on EVERY exit path.
        // For `CampaignAbort::EmergencyStop` (Reset All), the out-of-band Reset All handler has
        // already executed dialect-specific Standby + Clear + Reset; the aborted worker must NOT
        // issue trailing follow-up polling or configuration commands.
        self.last_fault_standby_confirmed = true;
        if matches!(result, Err(CampaignAbort::EmergencyStop)) {
            // Stay completely quiet after Reset All; no trailing polling or `snapshot_metadata()`.
        } else if result.is_err() {
            if let Err(e) = fluke.reset_safe_after_fault() {
                self.last_fault_standby_confirmed = false;
                let msg = format!(
                    "Calibrator output state UNKNOWN — post-fault STANDBY could not be confirmed ({e}); verify front panel immediately!"
                );
                self.log(LogLevel::Error, msg.clone());
                let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                    target: "calibrator".into(),
                    reason: msg,
                });
            }
            if let Some(ref mut m) = meter {
                let _ = m.reset_safe_after_fault();
            }
        } else if let Err(e) = fluke.restore_safe_idle_state() {
            if let Err(stby_err) = fluke.standby() {
                self.last_fault_standby_confirmed = false;
                let msg = format!(
                    "Calibrator output state UNKNOWN at campaign end ({e}; standby check failed: {stby_err})"
                );
                self.log(LogLevel::Error, msg.clone());
                let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                    target: "calibrator".into(),
                    reason: msg,
                });
            } else {
                self.log(
                    LogLevel::Warn,
                    format!("Safe idle state restore warning at campaign end: {e}"),
                );
            }
        }
        if !matches!(result, Err(CampaignAbort::EmergencyStop)) {
            if let Some(ref mut m) = meter {
                m.release_to_free_run();
            }
            if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                self.emergency_reset_and_park_5790a(&config, meter_5790a.as_mut());
            }
            if let Some(st) = fluke.live_state() {
                let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
            }
        }

        result
    }

    fn execute_phases(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut Option<PrimaryDmmSession>,
        meter_5790a: &mut Option<pandora_instruments::Fluke5790ADriver>,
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

        self.meter_blank_display_flag
            .store(config.meter_3458a_blank_display, Ordering::SeqCst);
        if let Some(ref mut m) = meter {
            let dmm_lbl = m.kind().label();
            m.identify_with_timeout(config.io_timeout())
                .map_err(CampaignAbort::Error)?;
            m.initialize_for_metrology(config.nplc)
                .map_err(CampaignAbort::Error)?;
            m.set_ac_aperture_secs(config.ac_aperture_secs);
            if self.meter_blank_display_flag.load(Ordering::SeqCst) {
                let _ = m.set_display_blank(true);
            } else if let Some(m3458) = m.as_3458a_mut() {
                let _ = m3458.query_display_state();
            }
            if let Some(is_front) = m.query_terminals_front().map_err(|e| {
                CampaignAbort::Error(format!("{dmm_lbl} terminal check failed: {e}"))
            })? {
                if !is_front {
                    let _ = fluke.standby();
                    return Err(CampaignAbort::Error(format!(
                        "{dmm_lbl} Front/Rear terminal switch is set to REAR; switch to FRONT before energizing calibrator"
                    )));
                }
            }
            let _ = m.query_temp_c();
            m.emit_live_state(&self.ev_tx);
        }

        // Enforce hardware-level calibrator output limits (`LIMIT`) matching active HV & boost posture.
        let (v_lim, a_lim) = compute_fluke_limits(config, config.allow_hv_above_100v);
        if let Err(e) = fluke.set_voltage_current_limits(v_lim, -v_lim, a_lim, -a_lim) {
            self.log(
                LogLevel::Warn,
                format!("Calibrator LIMIT clamping note: {e}"),
            );
        }
        let _ = fluke.set_ext_guard(config.ext_guard_enabled);
        let dci_or_aci_active = config
            .enabled_functions
            .iter()
            .any(|f| f.eq_ignore_ascii_case("DCI") || f.eq_ignore_ascii_case("ACI"));
        if let Err(e) = fluke.set_current_post(config.current_post.to_fluke_selection()) {
            if dci_or_aci_active
                || config.current_post == crate::protocol::CurrentPostChoice::Boost5725A
            {
                let _ = fluke.standby();
                return Err(CampaignAbort::Error(format!(
                    "Current terminal routing ({}) verification failed: {e}",
                    config.current_post.label()
                )));
            }
            self.log(
                LogLevel::Warn,
                format!("Current post verification note: {e}"),
            );
        }

        for line in config
            .pre_run_calibrator_cmds
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            fluke
                .session_mut()
                .write(line, config.io_timeout())
                .map_err(|e| {
                    let _ = fluke.standby();
                    CampaignAbort::Error(format!("Pre-run calibrator command `{line}` failed: {e}"))
                })?;
        }
        if let Some(ref mut m) = meter {
            let dmm_lbl = m.kind().label();
            for line in config
                .pre_run_meter_cmds
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                m.write_raw(line, config.io_timeout()).map_err(|e| {
                    let _ = fluke.standby();
                    CampaignAbort::Error(format!("Pre-run {dmm_lbl} command `{line}` failed: {e}"))
                })?;
            }
        }

        self.active_wiring = None;
        self.skipped_wiring_group = None;
        self.latest_env = None;
        self.latest_env_read_at = None;
        self.hv_continuity_verified_for_wiring = false;
        self.shunt_continuity_verified_for_wiring = false;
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
                    // Mandatory pre-calibration EEPROM backup before any calibration/adjustment phase.
                    self.emit_phase(
                        Some(phase),
                        "Phase 0: Capturing & verifying mandatory calibrator EEPROM backup...",
                        base_prog + 0.02,
                        true,
                    );
                    let (backup_path, backup_manifest) =
                        vault::capture_calibrator_backup(fluke, &config.output_dir).map_err(|e| {
                            CampaignAbort::Error(format!(
                                "Mandatory pre-calibration EEPROM backup failed (campaign refused): {e}"
                            ))
                        })?;
                    let meta = std::fs::metadata(&backup_path).map_err(|e| {
                        CampaignAbort::Error(format!(
                            "Mandatory backup verification failed ({}): {e}",
                            backup_path.display()
                        ))
                    })?;
                    if meta.len() == 0 {
                        return Err(CampaignAbort::Error(format!(
                            "Mandatory backup file is empty ({})",
                            backup_path.display()
                        )));
                    }
                    self.log(
                        LogLevel::Success,
                        format!(
                            "Mandatory pre-calibration backup verified ({} constants) -> {}",
                            backup_manifest.active_constants.len(),
                            backup_path.display()
                        ),
                    );
                    let active_vs_prev_diff = vault::diff_manifest_active_vs_prev(&backup_manifest);
                    let active_vs_default_diff = active_vs_prev_diff.clone();
                    let _ = self.ev_tx.send(EngineEvent::CalibratorBackupSaved {
                        path: backup_path,
                        manifest: backup_manifest,
                        active_vs_default_diff,
                        active_vs_prev_diff,
                    });
                    if let Some(ref mut m) = meter {
                        let acal_info = m.as_3458a().and_then(|m3458| {
                            if m3458.live_state().acal_recommended() {
                                Some((
                                    m3458.live_state().internal_temp_c.unwrap_or(0.0),
                                    m3458.live_state().last_acal_temp_c,
                                ))
                            } else {
                                None
                            }
                        });
                        if let Some((cur, last)) = acal_info {
                            match self.await_operator_gate(
                                fluke,
                                OperatorGate::AcalRecommended {
                                    current_temp_c: cur,
                                    last_acal_temp_c: last,
                                },
                                auto_gate,
                            )? {
                                GateDecision::RunAcalThenProceed => {
                                    if self.require_wiring(
                                        fluke,
                                        Some(m),
                                        WiringGroup::OpenTerminals,
                                        is_both_sim,
                                        auto_gate,
                                    )? == GateDecision::Proceed
                                    {
                                        self.emit_phase(
                                            Some(phase),
                                            "Running HP 3458A ACAL ALL (~11 min on hardware)...",
                                            base_prog + 0.05,
                                            true,
                                        );
                                        let stop_ref = &self.emergency_stop;
                                        if let Some(m3458) = m.as_3458a_mut() {
                                            m3458
                                                .run_acal_cancellable(AcalKind::All, || {
                                                    stop_ref.load(Ordering::SeqCst)
                                                })
                                                .map_err(|e| match e {
                                                    pandora_instruments::hp3458a::MeterError::Cancelled => {
                                                        CampaignAbort::EmergencyStop
                                                    }
                                                    other => CampaignAbort::Error(other.to_string()),
                                                })?;
                                        }
                                        m.emit_live_state(&self.ev_tx);
                                    }
                                }
                                GateDecision::AbortToStandby => {
                                    return Err(CampaignAbort::GateAborted);
                                }
                                GateDecision::Proceed
                                | GateDecision::ProceedWithHarness(_)
                                | GateDecision::SkipStep => {}
                            }
                        }
                    }
                }
                CalibrationPhase::ZeroCalibration => {
                    self.emit_phase(
                        Some(phase),
                        "Phase 1: Internal Zero Calibration (CAL_ZERO)",
                        base_prog,
                        true,
                    );
                    if self.require_wiring(
                        fluke,
                        meter.as_mut(),
                        WiringGroup::OpenTerminals,
                        is_both_sim,
                        auto_gate,
                    )? == GateDecision::Proceed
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
                        meter.as_mut(),
                        WiringGroup::Artifact10V {
                            reversed_polarity: false,
                        },
                        is_both_sim,
                        auto_gate,
                    )? == GateDecision::Proceed
                    {
                        fluke
                            .run_artifact_ref_step(config.artifact_10v_pos, "V")
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }
                    if self.require_wiring(
                        fluke,
                        meter.as_mut(),
                        WiringGroup::Artifact10V {
                            reversed_polarity: true,
                        },
                        is_both_sim,
                        auto_gate,
                    )? == GateDecision::Proceed
                    {
                        fluke
                            .run_artifact_ref_step(config.artifact_10v_neg, "V")
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }
                    if self.require_wiring(
                        fluke,
                        meter.as_mut(),
                        WiringGroup::ArtifactResistance4W {
                            nominal_ohms: 10_000,
                        },
                        is_both_sim,
                        auto_gate,
                    )? == GateDecision::Proceed
                    {
                        fluke
                            .run_artifact_ref_step(config.artifact_10k_ohm, "OHM")
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }
                    if self.require_wiring(
                        fluke,
                        meter.as_mut(),
                        WiringGroup::ArtifactResistance4W { nominal_ohms: 1 },
                        is_both_sim,
                        auto_gate,
                    )? == GateDecision::Proceed
                    {
                        fluke
                            .run_artifact_ref_step(config.artifact_1_ohm, "OHM")
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    }

                    if self.require_wiring(
                        fluke,
                        meter.as_mut(),
                        WiringGroup::OpenTerminals,
                        is_both_sim,
                        auto_gate,
                    )? == GateDecision::Proceed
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
                    let m = meter.as_mut().ok_or_else(|| {
                        CampaignAbort::Error(
                            "HP 3458A reference meter is required for Range Adjustment".into(),
                        )
                    })?;
                    self.run_range_adjustment_points(
                        fluke,
                        m,
                        config,
                        is_both_sim,
                        auto_gate,
                        &mut point_counter,
                    )?;
                }
                CalibrationPhase::PerformanceVerification => {
                    let has_5725a = fluke.live_state().is_some_and(|s| s.boost_5725a)
                        || opts.iter().any(|o| o.contains("5725"))
                        || config.current_post == CurrentPostChoice::Boost5725A;
                    self.run_performance_verification_points(
                        fluke,
                        meter,
                        meter_5790a,
                        config,
                        has_5725a,
                        is_both_sim,
                        auto_gate,
                        &mut point_counter,
                    )?;
                }
                CalibrationPhase::Meter3458AArtifactCal => {
                    fluke.standby().map_err(|e| {
                        CampaignAbort::Error(format!(
                            "Refused 3458A Artifact Adjustment: failed to confirm calibrator STBY ({e})"
                        ))
                    })?;
                    let m = meter
                        .as_mut()
                        .and_then(|d| d.as_3458a_mut())
                        .ok_or_else(|| {
                            CampaignAbort::Error(
                            "HP 3458A reference meter is required for 3458A Artifact Adjustment"
                                .into(),
                        )
                        })?;
                    let prev_gate = m.session_mut().gate_mode();
                    m.session_mut()
                        .set_gate_mode(WriteGateMode::Meter3458AArtifactCalUnlocked);
                    let adj_res = self.run_3458a_artifact_adjustment(m, config, is_both_sim);
                    m.session_mut().set_gate_mode(prev_gate);
                    let _ = adj_res?;
                }
            }
        }

        Ok(format!(
            "Procedure completed cleanly ({} measurement points processed, calibrator in STBY)",
            point_counter
        ))
    }

    fn run_range_adjustment_points(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut PrimaryDmmSession,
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

        if pts.is_empty() {
            return Err(CampaignAbort::Error(
                "No enabled test points match the selected calibration functions. Enable at least one function and test point in Calibration Settings / Test Points Editor."
                    .to_string(),
            ));
        }

        let total = pts.len().max(1);
        for (i, pt) in pts.into_iter().enumerate() {
            self.check_abort(fluke)?;
            self.wait_if_paused()?;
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
            if self.require_wiring(fluke, Some(meter), req_group, is_both_sim, auto_gate)?
                == GateDecision::SkipStep
            {
                continue;
            }

            if is_hv_pt && !self.hv_continuity_verified_for_wiring {
                self.verify_low_voltage_hv_continuity(
                    fluke,
                    meter,
                    1.0,
                    is_both_sim && config.sim_fast_settle,
                )?;
                self.hv_continuity_verified_for_wiring = true;
            }
            let cur_post_aux =
                pt.cal_value.abs() <= 2.2 && (pt.function == "DCI" || pt.function == "ACI");
            if let Some(r_shunt) = active_shunt_ohms {
                if !self.shunt_continuity_verified_for_wiring {
                    self.verify_external_shunt_continuity(
                        fluke,
                        meter,
                        r_shunt,
                        cur_post_aux,
                        is_both_sim && config.sim_fast_settle,
                    )?;
                    self.shunt_continuity_verified_for_wiring = true;
                }
            }

            let eff_ext_sense = pt.function == "OHM"
                && pt.requires_ext_sense
                && self.active_wiring != Some(WiringGroup::DmmHighResistance2WGuarded);
            let cal_func = match pt.function {
                "DCV" => CalFunction::DcVolts,
                "ACV" => CalFunction::AcVolts,
                "DCI" => CalFunction::DcCurrent,
                "ACI" => CalFunction::AcCurrent,
                "OHM" if eff_ext_sense => CalFunction::Resistance4W,
                "OHM" => CalFunction::Resistance2W,
                _ => CalFunction::DcVolts,
            };

            self.sync_3458a_display_blank(meter);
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
                    .begin_range_cal_with_post(
                        pt.range_token,
                        pt.cal_value,
                        unit_arg,
                        eff_ext_sense,
                        cur_post_aux,
                    )
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?
            } else {
                let st = fluke
                    .program_and_verify_output(
                        cal_func,
                        pt.cal_value,
                        pt.freq_hz,
                        eff_ext_sense,
                        cur_post_aux,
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
            let (spec_ppm, spec_source) = match fluke.query_live_uncert(ref_nominal) {
                Ok(u) => (u.ppm.max(1e-6), "UNCERT? live".to_string()),
                Err(_) => (
                    pt.total_spec_24h_ppm().max(1e-6),
                    "Manual table fallback".to_string(),
                ),
            };
            let ref_uncert_ppm = if let Some(r_shunt) = active_shunt_ohms {
                let v_drop = (ref_nominal.abs() * r_shunt).max(1e-6);
                let v_func_str = if pt.function == "DCI" { "DCV" } else { "ACV" };
                let u_dmm = manual_specs::meter_3458a_uncertainty_for_tier(
                    v_func_str,
                    v_drop,
                    pt.freq_hz,
                    config.ref_spec_interval,
                    config.effective_meter_ref_tier(),
                    None,
                );
                let u_shunt = config.extended_standards.current_shunt_uncert_ppm.max(1.0);
                u_dmm.map(|ud| ud.hypot(u_shunt)).or(Some(u_shunt))
            } else {
                let eff_func = if pt.function == "OHM" && !eff_ext_sense {
                    "OHM2W"
                } else {
                    pt.function
                };
                manual_specs::meter_3458a_uncertainty_for_tier(
                    eff_func,
                    ref_nominal,
                    pt.freq_hz,
                    config.ref_spec_interval,
                    config.effective_meter_ref_tier(),
                    None,
                )
            };
            let prelim_tur = ref_uncert_ppm.and_then(|ru| manual_specs::compute_tur(spec_ppm, ru));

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

            let (mut pre_readings, mut point_env) = self.acquire_streaming_burst(
                fluke,
                meter,
                config.readings_per_point,
                config.discard_first_readings,
                config.nplc,
                scale,
                &point_label,
                pt.function,
                SampleStage::Pre,
                ref_nominal,
                spec_ppm,
                prelim_tur,
            )?;

            let mut pre_stats = SampleBurstStats::compute_with_discard(
                ref_nominal,
                pre_readings,
                config.discard_first_readings,
                ref_uncert_ppm,
            );

            // If adjustment is requested and the initial burst showed transient settling or an outlier
            // (yet remains inside the 0.5% open-lead window), allow one additional settle + re-burst.
            if config.perform_adjustment
                && pre_stats.readings.len() >= 4
                && (pre_stats.is_trending || !pre_stats.outlier_indices.is_empty())
                && pre_stats.mean.is_finite()
                && ((pre_stats.mean - ref_nominal).abs() / ref_nominal.abs().max(1e-9))
                    <= MAX_RANGE_TRIM_REL_FRACTION
            {
                self.log(
                    LogLevel::Info,
                    format!(
                        "Re-settling `{}` before trim (initial burst trending={}, outliers={})",
                        pt.range_token,
                        pre_stats.is_trending,
                        pre_stats.outlier_indices.len()
                    ),
                );
                self.wait_with_countdown_and_abort(fluke, pt.range_token, eff_settle)?;
                (pre_readings, point_env) = self.acquire_streaming_burst(
                    fluke,
                    meter,
                    config.readings_per_point,
                    config.discard_first_readings,
                    config.nplc,
                    scale,
                    &point_label,
                    pt.function,
                    SampleStage::Pre,
                    ref_nominal,
                    spec_ppm,
                    prelim_tur,
                )?;
                pre_stats = SampleBurstStats::compute_with_discard(
                    ref_nominal,
                    pre_readings,
                    config.discard_first_readings,
                    ref_uncert_ppm,
                );
            }

            let tur = pre_stats
                .full_meas_uncert_ppm
                .and_then(|u| manual_specs::compute_tur(spec_ppm, u))
                .or(prelim_tur);
            let pct_pre = (pre_stats.mean_ppm / spec_ppm.abs().max(1e-9)) * 100.0;
            let pre_grade = SpecGrade::from_pct_of_spec(pct_pre);

            let mut post_stats = None;
            let mut post_grade = None;
            let mut pct_of_spec_post = None;
            let mut applied_adjustment = None;
            let mut final_uut_nominal = ref_nominal;
            let mut pt_notes = String::new();
            if let Some(t) = tur.filter(|&t| t < 1.0) {
                let msg = format!(
                    "Low TUR ({t:.2}:1 < 1.0) on `{}` — conformance verdict is IndeterminateLowTur",
                    pt.range_token
                );
                self.log(LogLevel::Warn, msg);
                pt_notes.push_str(&format!("Low TUR ({t:.2}:1 < 1.0)"));
            }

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
                if pre_stats.is_trending || !pre_stats.outlier_indices.is_empty() {
                    let _ = fluke.standby();
                    return Err(CampaignAbort::Error(format!(
                        "Refused closed-loop range trim on `{}`: unstable pre-trim burst (trending={}, outliers={}; EEPROM untouched)",
                        pt.range_token,
                        pre_stats.is_trending,
                        pre_stats.outlier_indices.len()
                    )));
                }

                // Stage 1: Preview trim in RAM (`INCR` + `CAL_RNG NULL`) WITHOUT `CAL_RNG STORE`!
                let preview_out = fluke
                    .preview_range_cal_trim(delta)
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;

                let post_ref_nominal = if pt.function == "OHM" {
                    preview_out
                } else {
                    pt.cal_value
                };
                final_uut_nominal = post_ref_nominal;

                self.wait_with_countdown_and_abort(fluke, pt.range_token, eff_settle * 0.5)?;

                let (post_readings, post_env) = self.acquire_streaming_burst(
                    fluke,
                    meter,
                    config.readings_per_point,
                    config.discard_first_readings,
                    config.nplc,
                    scale,
                    &point_label,
                    pt.function,
                    SampleStage::Post,
                    post_ref_nominal,
                    spec_ppm,
                    tur,
                )?;
                point_env.extend(post_env);
                let ps = SampleBurstStats::compute_with_discard(
                    post_ref_nominal,
                    post_readings,
                    config.discard_first_readings,
                    ref_uncert_ppm,
                );
                if !ps.mean.is_finite()
                    || ps.is_trending
                    || !ps.outlier_indices.is_empty()
                    || (ps.mean_ppm.abs() > spec_ppm
                        && ps.mean_ppm.abs() >= pre_stats.mean_ppm.abs())
                    || ps.mean_ppm.abs() > (MAX_RANGE_TRIM_REL_FRACTION * 1e6)
                {
                    let _ = fluke.standby();
                    return Err(CampaignAbort::Error(format!(
                        "Refused `CAL_RNG STORE` on `{}`: post-trim verification failed to converge ({:+.2} ppm vs spec ±{:.2} ppm, trending={}, outliers={}; EEPROM untouched)",
                        pt.range_token,
                        ps.mean_ppm,
                        spec_ppm,
                        ps.is_trending,
                        ps.outlier_indices.len()
                    )));
                }

                // Stage 2: Commit to EEPROM (`CAL_RNG STORE`) ONLY after verified post-trim readback!
                fluke
                    .commit_range_cal_store()
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                applied_adjustment = Some(delta);

                let pct_post = (ps.mean_ppm / spec_ppm.abs().max(1e-9)) * 100.0;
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

            let env_f = point_env.into_fields();
            let idx = *point_counter;
            *point_counter += 1;
            self.emit_point(RangePointResult {
                index: idx,
                completed_at: Utc::now(),
                phase: CalibrationPhase::RangeAdjustment,
                function: pt.function.to_string(),
                range_token: pt.range_token.to_string(),
                point_label,
                nominal_setpoint: Some(pt.cal_value),
                nominal: final_uut_nominal,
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
                notes: pt_notes,
                spec_source,
                skipped_reason: None,
                env_temp_c: env_f.env_temp_c,
                env_rh_pct: env_f.env_rh_pct,
                env_pressure_hpa: env_f.env_pressure_hpa,
                env_temp_std_c: env_f.env_temp_std_c,
                env_rh_std_pct: env_f.env_rh_std_pct,
                env_pressure_std_hpa: env_f.env_pressure_std_hpa,
                env_sample_count: env_f.env_sample_count,
                env_temp_samples_c: env_f.env_temp_samples_c,
                env_rh_samples_pct: env_f.env_rh_samples_pct,
                env_pressure_samples_hpa: env_f.env_pressure_samples_hpa,
                measured_freq_hz: (pt.freq_hz > 0.0).then_some(pt.freq_hz),
                annotation: None,
                dmm_range_label: None,
                run_id: None,
                attempt: Some(1),
                capture_stage: None,
                units_basis: None,
                readback_source: Some(readback_source_3458a(config)),
                instrument_roles: None,
                post_run_id: None,
                post_attempt: None,
                superseded_post: Vec::new(),
                point_id: String::new(),
                readback_at: Some(Utc::now()),
                failed_attempts: Vec::new(),
                env_age_secs: None,
            });
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn run_performance_verification_points(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut Option<PrimaryDmmSession>,
        meter_5790a: &mut Option<pandora_instruments::Fluke5790ADriver>,
        config: &RunConfiguration,
        has_5725a: bool,
        is_both_sim: bool,
        auto_gate: bool,
        point_counter: &mut usize,
    ) -> Result<(), CampaignAbort> {
        struct DynVerifyRow {
            func_code: String,
            unit_str: String,
            range_token: String,
            nominal: f64,
            freq_hz: f64,
            range_lock_from: Option<f64>,
            spec_fallback_ppm: f64,
            ref_override_ppm: Option<f64>,
            dmm_range_override: Option<f64>,
            samples_override: Option<usize>,
            reject_override: Option<usize>,
            nplc_override: Option<f64>,
            aper_override: Option<f64>,
            soak_override_secs: Option<f64>,
            detector_override: PointDetectorChoice,
            sense_mode: crate::protocol::SenseModeChoice,
            max_retries: usize,
            gate_before: Option<String>,
            gate_wiring: Option<WiringGroup>,
            parallel_triggers: Vec<String>,
            settle_secs: Option<f64>,
            note: Option<String>,
            errata_note: Option<String>,
        }

        let mut eff_cfg = config.clone();
        if eff_cfg.point_profile == VerificationPointProfile::CustomTable {
            backfill_missing_custom_point_functions(
                &mut eff_cfg.custom_points,
                eff_cfg.point_profile,
            );
        }
        if eff_cfg.point_profile == VerificationPointProfile::Fluke5790AAcv
            && !eff_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("ACV") || f.eq_ignore_ascii_case("ACI"))
        {
            eff_cfg.enabled_functions.push("ACV".to_string());
        }
        if !eff_cfg.meter_3458a_enabled {
            let before_len = eff_cfg.enabled_functions.len();
            eff_cfg.enabled_functions.retain(|f| {
                !matches!(
                    f.trim().to_ascii_uppercase().as_str(),
                    "OHM" | "OHM2W" | "RES2W" | "OHMF" | "RES4W"
                )
            });
            if eff_cfg.enabled_functions.len() < before_len {
                self.log(
                    LogLevel::Warn,
                    "HP 3458A is disabled; filtered out resistance functions (OHM / OHM2W) because Fluke 5790A cannot measure resistance."
                        .to_string(),
                );
            }
        }
        let config = &eff_cfg;

        let mut dyn_rows: Vec<DynVerifyRow> = Vec::new();
        match config.point_profile {
            VerificationPointProfile::ServiceManual => {
                for f in &config.enabled_functions {
                    let fu = f.trim().to_ascii_uppercase();
                    let zeroes = manual_specs::zero_verify_points_for_function(&fu);
                    let make_zero_row = |zp: manual_specs::AlignedVerifyPoint| {
                        let spec_fb = match config.ref_spec_interval {
                            manual_specs::CalInterval::Hours24
                            | manual_specs::CalInterval::Days90 => zp.spec_90d_ppm,
                            manual_specs::CalInterval::Year1
                            | manual_specs::CalInterval::Years2 => zp.spec_1y_ppm,
                        };
                        DynVerifyRow {
                            func_code: zp.function.to_string(),
                            unit_str: zp.unit.to_string(),
                            range_token: zp.range_token.to_string(),
                            nominal: zp.nominal,
                            freq_hz: zp.freq_hz,
                            range_lock_from: zp.range_lock_from,
                            spec_fallback_ppm: spec_fb.max(1e-6),
                            ref_override_ppm: None,
                            dmm_range_override: zp.meter_fixed_range,
                            samples_override: None,
                            reject_override: None,
                            nplc_override: None,
                            aper_override: None,
                            soak_override_secs: None,
                            detector_override: PointDetectorChoice::Auto,
                            sense_mode: crate::protocol::SenseModeChoice::Auto,
                            max_retries: crate::protocol::default_point_retries(),
                            gate_before: None,
                            gate_wiring: None,
                            parallel_triggers: Vec::new(),
                            settle_secs: Some(zp.settle_secs),
                            note: (!zp.note.is_empty()).then(|| zp.note.to_string()),
                            errata_note: None,
                        }
                    };
                    let (fc, u, tbl): (&str, &str, &[ManualVerificationRow]) = match fu.as_str() {
                        "OHM" => ("OHM", "OHM", manual_specs::OHM_3_16),
                        "OHM2W" | "RES2W" => ("OHM2W", "OHM", manual_specs::OHM_3_16),
                        "DCV" => ("DCV", "V", manual_specs::DCV_3_18),
                        "DCI" => ("DCI", "A", manual_specs::DCI_3_20),
                        "ACV" => ("ACV", "V", manual_specs::ACV_3_23),
                        "ACI" => ("ACI", "A", manual_specs::ACI_VERIFY),
                        _ => continue,
                    };
                    if fc == "OHM" || fc == "OHM2W" {
                        for zp in &zeroes {
                            dyn_rows.push(make_zero_row(*zp));
                        }
                    }
                    let mut emitted_zero_ranges: Vec<&str> = Vec::new();
                    for r in tbl {
                        if (fc == "DCV" || fc == "DCI")
                            && !emitted_zero_ranges.contains(&r.range_token)
                        {
                            emitted_zero_ranges.push(r.range_token);
                            if let Some(zp) = zeroes.iter().find(|z| z.range_token == r.range_token)
                            {
                                dyn_rows.push(make_zero_row(*zp));
                            }
                        }
                        let fallback = manual_specs::fluke_model_uut_spec_ppm(
                            config.calibrator_family,
                            fc,
                            r.nominal,
                            r.freq_hz,
                            config.ref_spec_interval,
                        )
                        .unwrap_or_else(|| r.effective_spec_90d_ppm())
                        .max(1e-6);
                        let ref_ov = if fc == "OHM2W" { None } else { r.ref_spec_ppm };
                        dyn_rows.push(DynVerifyRow {
                            func_code: fc.to_string(),
                            unit_str: u.to_string(),
                            range_token: r.range_token.to_string(),
                            nominal: r.nominal,
                            freq_hz: r.freq_hz,
                            range_lock_from: r.range_lock_from,
                            spec_fallback_ppm: fallback,
                            ref_override_ppm: ref_ov,
                            dmm_range_override: None,
                            samples_override: None,
                            reject_override: None,
                            nplc_override: None,
                            aper_override: None,
                            soak_override_secs: None,
                            detector_override: PointDetectorChoice::Auto,
                            sense_mode: crate::protocol::SenseModeChoice::Auto,
                            max_retries: crate::protocol::default_point_retries(),
                            gate_before: None,
                            gate_wiring: None,
                            parallel_triggers: Vec::new(),
                            settle_secs: None,
                            note: r.manual_note.map(str::to_string),
                            errata_note: r.manual_errata_note.map(str::to_string),
                        });
                    }
                }
            }
            VerificationPointProfile::Dmm3458AAligned => {
                for f in &config.enabled_functions {
                    let fc = f.trim().to_ascii_uppercase();
                    for ap in manual_specs::dmm_3458a_aligned_verify_points_for_function(&fc) {
                        let spec_fb = match config.ref_spec_interval {
                            manual_specs::CalInterval::Hours24
                            | manual_specs::CalInterval::Days90 => ap.spec_90d_ppm,
                            manual_specs::CalInterval::Year1
                            | manual_specs::CalInterval::Years2 => ap.spec_1y_ppm,
                        };
                        dyn_rows.push(DynVerifyRow {
                            func_code: ap.function.to_string(),
                            unit_str: ap.unit.to_string(),
                            range_token: ap.range_token.to_string(),
                            nominal: ap.nominal,
                            freq_hz: ap.freq_hz,
                            range_lock_from: ap.range_lock_from,
                            spec_fallback_ppm: spec_fb.max(1e-6),
                            ref_override_ppm: None,
                            dmm_range_override: ap.meter_fixed_range,
                            samples_override: None,
                            reject_override: None,
                            nplc_override: None,
                            aper_override: None,
                            soak_override_secs: None,
                            detector_override: PointDetectorChoice::Auto,
                            sense_mode: crate::protocol::SenseModeChoice::Auto,
                            max_retries: crate::protocol::default_point_retries(),
                            gate_before: None,
                            gate_wiring: None,
                            parallel_triggers: Vec::new(),
                            settle_secs: Some(ap.settle_secs),
                            note: (!ap.note.is_empty()).then(|| ap.note.to_string()),
                            errata_note: None,
                        });
                    }
                }
            }
            VerificationPointProfile::Fluke5790AAcv => {
                let use_inp1 =
                    config.meter_5790a_input == crate::protocol::Meter5790AInputChoice::Input1;
                let include_acv = config
                    .enabled_functions
                    .iter()
                    .any(|f| f.trim().eq_ignore_ascii_case("ACV"))
                    || !config
                        .enabled_functions
                        .iter()
                        .any(|f| f.trim().eq_ignore_ascii_case("ACI"));
                let include_aci = config
                    .enabled_functions
                    .iter()
                    .any(|f| f.trim().eq_ignore_ascii_case("ACI"));
                if include_acv {
                    for cp in fluke_5790a_alternate_acv_points(
                        config.calibrator_family,
                        has_5725a,
                        use_inp1,
                    ) {
                        let fallback = manual_specs::fluke_model_uut_spec_ppm(
                            config.calibrator_family,
                            "ACV",
                            cp.value,
                            cp.freq_hz,
                            config.ref_spec_interval,
                        )
                        .unwrap_or(100.0);
                        dyn_rows.push(DynVerifyRow {
                            func_code: cp.function,
                            unit_str: cp.unit,
                            range_token: cp.range_token,
                            nominal: cp.value,
                            freq_hz: cp.freq_hz,
                            range_lock_from: cp.range_lock_from,
                            spec_fallback_ppm: fallback,
                            ref_override_ppm: cp.custom_ref_uncert_ppm,
                            dmm_range_override: cp.dmm_range_override,
                            samples_override: cp.samples_override,
                            reject_override: cp.reject_override,
                            nplc_override: cp.nplc_override,
                            aper_override: cp.aper_override,
                            soak_override_secs: cp.soak_delay_secs,
                            detector_override: PointDetectorChoice::Fluke5790A,
                            sense_mode: crate::protocol::SenseModeChoice::Auto,
                            max_retries: crate::protocol::default_point_retries(),
                            gate_before: None,
                            gate_wiring: None,
                            parallel_triggers: Vec::new(),
                            settle_secs: None,
                            note: Some("Fluke 5790A ACV matrix point".to_string()),
                            errata_note: None,
                        });
                    }
                }
                if include_aci {
                    for cp in fluke_5790a_granular_aci_points(false) {
                        let fallback = manual_specs::fluke_model_uut_spec_ppm(
                            config.calibrator_family,
                            "ACI",
                            cp.value,
                            cp.freq_hz,
                            config.ref_spec_interval,
                        )
                        .unwrap_or(150.0);
                        dyn_rows.push(DynVerifyRow {
                            func_code: cp.function,
                            unit_str: cp.unit,
                            range_token: cp.range_token,
                            nominal: cp.value,
                            freq_hz: cp.freq_hz,
                            range_lock_from: cp.range_lock_from,
                            spec_fallback_ppm: fallback,
                            ref_override_ppm: cp.custom_ref_uncert_ppm,
                            dmm_range_override: cp.dmm_range_override,
                            samples_override: cp.samples_override,
                            reject_override: cp.reject_override,
                            nplc_override: cp.nplc_override,
                            aper_override: cp.aper_override,
                            soak_override_secs: cp.soak_delay_secs,
                            detector_override: PointDetectorChoice::Fluke5790A,
                            sense_mode: crate::protocol::SenseModeChoice::Auto,
                            max_retries: crate::protocol::default_point_retries(),
                            gate_before: None,
                            gate_wiring: None,
                            parallel_triggers: Vec::new(),
                            settle_secs: None,
                            note: Some("Fluke 5790A + A40B ACI point".to_string()),
                            errata_note: None,
                        });
                    }
                }
            }
            VerificationPointProfile::CustomTable => {
                let mut dropped_by_fn_filter = false;
                for cp in &config.custom_points {
                    if !cp.enabled {
                        continue;
                    }
                    let fc = cp.function.trim().to_ascii_uppercase();
                    if fc != "GATE"
                        && !config
                            .enabled_functions
                            .iter()
                            .any(|ef| ef.eq_ignore_ascii_case(&fc))
                    {
                        dropped_by_fn_filter = true;
                        continue;
                    }
                    let fallback = if cp.value.abs() <= 1e-15 {
                        manual_specs::zero_verify_points_for_function(&fc)
                            .into_iter()
                            .find(|z| z.range_token.eq_ignore_ascii_case(cp.range_token.trim()))
                            .map(|z| z.spec_90d_ppm)
                            .unwrap_or(10.0)
                    } else {
                        manual_specs::fluke_model_uut_spec_ppm(
                            config.calibrator_family,
                            &fc,
                            cp.value,
                            cp.freq_hz,
                            config.ref_spec_interval,
                        )
                        .unwrap_or(10.0)
                    };
                    dyn_rows.push(DynVerifyRow {
                        func_code: fc,
                        unit_str: cp.unit.trim().to_string(),
                        range_token: cp.range_token.trim().to_string(),
                        nominal: cp.value,
                        freq_hz: cp.freq_hz,
                        range_lock_from: cp.range_lock_from,
                        spec_fallback_ppm: fallback,
                        ref_override_ppm: cp.custom_ref_uncert_ppm,
                        dmm_range_override: cp.dmm_range_override,
                        samples_override: cp.samples_override,
                        reject_override: cp.reject_override,
                        nplc_override: cp.nplc_override,
                        aper_override: cp.aper_override,
                        soak_override_secs: cp.soak_delay_secs,
                        detector_override: cp.detector_override,
                        sense_mode: cp.sense_mode,
                        max_retries: cp.max_retries,
                        gate_before: cp.gate_before.clone(),
                        gate_wiring: cp.wiring_group,
                        parallel_triggers: cp.parallel_triggers.clone(),
                        settle_secs: None,
                        note: None,
                        errata_note: None,
                    });
                }
                // Prune GATE rows orphaned when enabled_functions filters out all points under a GATE.
                if dropped_by_fn_filter {
                    let mut pruned = Vec::with_capacity(dyn_rows.len());
                    for row in dyn_rows {
                        if row.func_code == "GATE"
                            && pruned
                                .last()
                                .is_some_and(|prev: &DynVerifyRow| prev.func_code == "GATE")
                        {
                            pruned.pop();
                        }
                        pruned.push(row);
                    }
                    while pruned
                        .last()
                        .is_some_and(|r: &DynVerifyRow| r.func_code == "GATE")
                    {
                        pruned.pop();
                    }
                    dyn_rows = pruned;
                }
            }
        }

        if dyn_rows.is_empty() {
            return Err(CampaignAbort::Error(
                "No enabled test points match the selected calibration functions. Enable at least one function and test point in Calibration Settings / Test Points Editor."
                    .to_string(),
            ));
        }

        let total_rows = dyn_rows.len().max(1);
        let mut seen_rows = 0usize;
        let mut hv_unlocked_in_run = config.allow_hv_above_100v;
        let mut hv_declined_in_run = false;
        let active_sample_stage = if config.capture_stage == CaptureStageMode::AsReturned {
            SampleStage::Post
        } else {
            SampleStage::Pre
        };

        // Independently append Alternate Fluke 5790A ACV / ACI suites (can run alone or alongside standard 3458A ACV/ACI).
        if matches!(
            config.point_profile,
            VerificationPointProfile::ServiceManual | VerificationPointProfile::Dmm3458AAligned
        ) {
            if config.use_5790a_for_acv {
                for cp in
                    fluke_5790a_granular_acv_points(false, config.calibrator_family, has_5725a)
                {
                    let fallback = manual_specs::fluke_model_uut_spec_ppm(
                        config.calibrator_family,
                        "ACV",
                        cp.value,
                        cp.freq_hz,
                        config.ref_spec_interval,
                    )
                    .unwrap_or(100.0);
                    dyn_rows.push(DynVerifyRow {
                        func_code: "ACV".to_string(),
                        unit_str: cp.unit,
                        range_token: cp.range_token,
                        nominal: cp.value,
                        freq_hz: cp.freq_hz,
                        range_lock_from: cp.range_lock_from,
                        spec_fallback_ppm: fallback,
                        ref_override_ppm: cp.custom_ref_uncert_ppm,
                        dmm_range_override: cp.dmm_range_override,
                        samples_override: cp.samples_override,
                        reject_override: cp.reject_override,
                        nplc_override: cp.nplc_override,
                        aper_override: cp.aper_override,
                        soak_override_secs: cp.soak_delay_secs,
                        detector_override: PointDetectorChoice::Fluke5790A,
                        sense_mode: cp.sense_mode,
                        max_retries: cp.max_retries,
                        gate_before: cp.gate_before.clone(),
                        gate_wiring: cp.wiring_group,
                        parallel_triggers: cp.parallel_triggers.clone(),
                        settle_secs: None,
                        note: Some("Alternate Fluke 5790A ACV point".to_string()),
                        errata_note: None,
                    });
                }
            }
            if config.use_5790a_for_aci {
                for cp in fluke_5790a_granular_aci_points(false) {
                    let fallback = manual_specs::fluke_model_uut_spec_ppm(
                        config.calibrator_family,
                        "ACI",
                        cp.value,
                        cp.freq_hz,
                        config.ref_spec_interval,
                    )
                    .unwrap_or(100.0);
                    dyn_rows.push(DynVerifyRow {
                        func_code: "ACI".to_string(),
                        unit_str: cp.unit,
                        range_token: cp.range_token,
                        nominal: cp.value,
                        freq_hz: cp.freq_hz,
                        range_lock_from: cp.range_lock_from,
                        spec_fallback_ppm: fallback,
                        ref_override_ppm: cp.custom_ref_uncert_ppm,
                        dmm_range_override: cp.dmm_range_override,
                        samples_override: cp.samples_override,
                        reject_override: cp.reject_override,
                        nplc_override: cp.nplc_override,
                        aper_override: cp.aper_override,
                        soak_override_secs: cp.soak_delay_secs,
                        detector_override: PointDetectorChoice::Fluke5790A,
                        sense_mode: cp.sense_mode,
                        max_retries: cp.max_retries,
                        gate_before: cp.gate_before.clone(),
                        gate_wiring: cp.wiring_group,
                        parallel_triggers: cp.parallel_triggers.clone(),
                        settle_secs: None,
                        note: Some("Alternate Fluke 5790A ACI point".to_string()),
                        errata_note: None,
                    });
                }
            }
        }

        let is_extended = config.operation_mode == crate::OperationMode::ExtendedCalibration
            || config.point_profile == VerificationPointProfile::Fluke5790AAcv
            || config.use_5790a_for_acv
            || config.use_5790a_for_aci
            || (!config.meter_3458a_enabled && config.meter_5790a_endpoint.is_some());
        let next_is_freq_only: Vec<bool> = (0..dyn_rows.len())
            .map(|i| {
                let cur = &dyn_rows[i];
                let Some(nxt) = dyn_rows.get(i + 1) else {
                    return false;
                };
                matches!(cur.func_code.as_str(), "ACV" | "ACI")
                    && cur.func_code == nxt.func_code
                    && cur.range_token == nxt.range_token
                    && (cur.nominal - nxt.nominal).abs() <= cur.nominal.abs().max(1e-9) * 1e-9
                    && cur.sense_mode == nxt.sense_mode
                    && cur.detector_override == nxt.detector_override
                    && cur.range_lock_from.is_none()
                    && nxt.range_lock_from.is_none()
                    && nxt.gate_before.is_none()
            })
            .collect();
        let dyn_rows_len = dyn_rows.len();
        let mut prev_57xx_kept_live = false;
        for (row_idx, row) in dyn_rows.into_iter().enumerate() {
            let cur_next_is_freq_only = next_is_freq_only[row_idx];
            let has_more_rows = row_idx + 1 < dyn_rows_len;
            let func_code = row.func_code.as_str();
            let unit_str = row.unit_str.as_str();
            let eff_samples = row
                .samples_override
                .unwrap_or(config.readings_per_point)
                .max(1);
            let eff_reject = row
                .reject_override
                .unwrap_or(config.discard_first_readings)
                .min(eff_samples.saturating_sub(1));
            let eff_nplc = row
                .nplc_override
                .unwrap_or(config.nplc)
                .clamp(0.001, 1000.0);
            let eff_soak_override = row.soak_override_secs.or(config.global_soak_delay_secs);
            let use_live_5790a = match row.detector_override {
                PointDetectorChoice::Fluke5790A => true,
                PointDetectorChoice::Auto => !config.meter_3458a_enabled,
                _ => false,
            };
            {
                seen_rows += 1;
                self.check_abort(fluke)?;

                let is_zero_pt = row.nominal.abs() <= 1e-15;
                if is_zero_pt && (func_code == "ACV" || func_code == "ACI") {
                    continue;
                }
                let zero_ref_scale =
                    is_zero_pt.then(|| row.range_lock_from.map(f64::abs).unwrap_or(1.0).max(1e-12));
                let point_label = if row.freq_hz > 0.0 {
                    format!("{} {} @ {:.0} Hz", row.nominal, unit_str, row.freq_hz)
                } else if row.range_lock_from.is_some() {
                    format!("{} {} (Locked {})", row.nominal, unit_str, row.range_token)
                } else {
                    format!("{} {}", row.nominal, unit_str)
                };

                let emit_skipped =
                    |this: &mut Self, pc: &mut usize, reason: String, extra_note: Option<&str>| {
                        let idx = *pc;
                        *pc += 1;
                        this.log(
                            LogLevel::Warn,
                            format!(
                                "Verification: skipped {point_label} ({}) — {reason}",
                                row.range_token
                            ),
                        );
                        let mut notes = format!("SKIPPED: {reason}");
                        if let Some(en) = extra_note {
                            notes.push_str(" | ");
                            notes.push_str(en);
                        }
                        this.emit_point(RangePointResult {
                            index: idx,
                            completed_at: Utc::now(),
                            phase: CalibrationPhase::PerformanceVerification,
                            function: func_code.to_string(),
                            range_token: row.range_token.clone(),
                            point_label: point_label.clone(),
                            nominal_setpoint: Some(row.nominal),
                            nominal: 0.0,
                            unit: unit_str.to_string(),
                            freq_hz: row.freq_hz,
                            spec_ppm: row.spec_fallback_ppm,
                            ref_uncert_ppm: None,
                            tur: None,
                            pre_stats: SampleBurstStats::compute_with_discard(
                                row.nominal,
                                Vec::new(),
                                0,
                                None,
                            ),
                            post_stats: None,
                            applied_adjustment: None,
                            pre_grade: SpecGrade::Weak,
                            post_grade: None,
                            pct_of_spec_pre: 0.0,
                            pct_of_spec_post: None,
                            notes,
                            spec_source: "Protocol table (skipped)".to_string(),
                            skipped_reason: Some(reason),
                            env_temp_c: None,
                            env_rh_pct: None,
                            env_pressure_hpa: None,
                            env_temp_std_c: None,
                            env_rh_std_pct: None,
                            env_pressure_std_hpa: None,
                            env_sample_count: 0,
                            env_temp_samples_c: Vec::new(),
                            env_rh_samples_pct: Vec::new(),
                            env_pressure_samples_hpa: Vec::new(),
                            measured_freq_hz: None,
                            annotation: None,
                            dmm_range_label: None,
                            run_id: None,
                            attempt: None,
                            capture_stage: None,
                            units_basis: None,
                            readback_source: None,
                            instrument_roles: None,
                            post_run_id: None,
                            post_attempt: None,
                            superseded_post: Vec::new(),
                            point_id: String::new(),
                            readback_at: None,
                            failed_attempts: Vec::new(),
                            env_age_secs: None,
                        });
                    };

                self.wait_if_paused()?;
                self.check_abort(fluke)?;
                if config.calibrator_family.is_fluke()
                    && !has_5725a
                    && crate::protocol::fluke_point_requires_5725a(
                        func_code,
                        row.nominal,
                        row.freq_hz,
                    )
                {
                    emit_skipped(
                        self,
                        point_counter,
                        "Requires Fluke 5725A booster amplifier (not attached)".to_string(),
                        row.note.as_deref(),
                    );
                    continue;
                }
                if use_live_5790a {
                    let check_shunt = if func_code == "ACI" || func_code == "DCI" {
                        Some(
                            config
                                .a40b_shunt_resistance_override_ohms
                                .or(config.external_shunt_ohms)
                                .unwrap_or_else(|| {
                                    pandora_instruments::fluke5790a::default_a40b_shunt_ohms_for_current(
                                        row.nominal,
                                    )
                                }),
                        )
                    } else {
                        None
                    };
                    let raw_5790_v = match check_shunt {
                        Some(rs) => row.nominal.abs() * rs,
                        None => row.nominal.abs(),
                    };
                    if is_zero_pt || raw_5790_v < FLUKE_5790A_MIN_MEASURABLE_V {
                        let reason = "Below Fluke 5790A 600 µV minimum measurable input threshold"
                            .to_string();
                        emit_skipped(self, point_counter, reason, None);
                        continue;
                    }
                }
                if let Some(ref gate_msg) = row.gate_before {
                    if !gate_msg.trim().is_empty() {
                        let stby_ok = fluke.standby().is_ok();
                        if let Some(st) = fluke.live_state() {
                            let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                        }
                        match self.await_meter_only_gate(
                            OperatorGate::ProtocolStepGate {
                                point_label: point_label.clone(),
                                message: gate_msg.clone(),
                                wiring_group: row.gate_wiring,
                            },
                            auto_gate,
                            self.gate_context(GateCalibrator::Fluke57xx, stby_ok),
                        )? {
                            GateDecision::AbortToStandby => {
                                let _ = fluke.standby();
                                return Err(CampaignAbort::GateAborted);
                            }
                            GateDecision::SkipStep => {
                                emit_skipped(
                                    self,
                                    point_counter,
                                    format!("Skipped at protocol gate: {gate_msg}"),
                                    None,
                                );
                                continue;
                            }
                            GateDecision::ProceedWithHarness(chosen_mode) => {
                                self.active_campaign_harness = chosen_mode;
                                self.last_config.cable_harness = chosen_mode;
                                if let Some(wg) = row.gate_wiring {
                                    self.active_wiring = Some(wg.for_harness_mode(chosen_mode));
                                    self.hv_continuity_verified_for_wiring = false;
                                    self.shunt_continuity_verified_for_wiring = false;
                                }
                            }
                            GateDecision::Proceed | GateDecision::RunAcalThenProceed => {
                                if let Some(wg) = row.gate_wiring {
                                    let eff = if wg.is_selectable_dmm_harness_group() {
                                        wg.for_harness_mode(self.active_campaign_harness)
                                    } else {
                                        wg
                                    };
                                    self.active_wiring = Some(eff);
                                    self.hv_continuity_verified_for_wiring = false;
                                    self.shunt_continuity_verified_for_wiring = false;
                                }
                            }
                        }
                    }
                }
                if func_code == "GATE" {
                    continue;
                }
                if !row.parallel_triggers.is_empty() {
                    self.log(
                        LogLevel::Info,
                        format!(
                            "Parallel trigger targets active for {point_label}: {}",
                            row.parallel_triggers.join(", ")
                        ),
                    );
                }
                let max_row_mag = row
                    .nominal
                    .abs()
                    .max(row.range_lock_from.map(f64::abs).unwrap_or(0.0));
                let is_hv = (func_code == "DCV" || func_code == "ACV") && max_row_mag > 100.0;
                if is_hv && !hv_unlocked_in_run && !auto_gate && !hv_declined_in_run {
                    let stby_ok = fluke.standby().is_ok();
                    if let Some(st) = fluke.live_state() {
                        let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                    }
                    match self.await_meter_only_gate(
                        OperatorGate::ConfirmHighVoltage {
                            max_voltage_v: 1000.0_f64.max(max_row_mag),
                            function: func_code.to_string(),
                        },
                        false,
                        self.gate_context(GateCalibrator::Fluke57xx, stby_ok),
                    )? {
                        GateDecision::AbortToStandby => {
                            let _ = fluke.standby();
                            return Err(CampaignAbort::GateAborted);
                        }
                        GateDecision::SkipStep => {
                            hv_declined_in_run = true;
                        }
                        _ => {
                            hv_unlocked_in_run = true;
                            let new_gm =
                                upgrade_gate_mode_allow_hv(fluke.session_mut().gate_mode());
                            fluke.session_mut().set_gate_mode(new_gm);
                            if let Some(ref mut dmm_s) = meter {
                                dmm_s.set_gate_mode_allow_hv();
                            }
                            // Re-issue hardware `LIMIT` on the calibrator so it is no longer clamped at ±105 V.
                            let (v_lim, a_lim) = compute_fluke_limits(config, true);
                            if let Err(e) =
                                fluke.set_voltage_current_limits(v_lim, -v_lim, a_lim, -a_lim)
                            {
                                let _ = fluke.standby();
                                return Err(CampaignAbort::Error(format!(
                                    "Failed to raise calibrator hardware LIMIT to ±{v_lim} V after HV approval: {e}"
                                )));
                            }
                            self.log(
                                LogLevel::Info,
                                format!(
                                    "Operator authorized High-Voltage (>100 V) interlock for {func_code} campaign points (hardware LIMIT raised to ±{v_lim} V)."
                                ),
                            );
                        }
                    }
                }
                if is_hv && !hv_unlocked_in_run {
                    let reason = "HV >100 V safety lock is active".to_string();
                    emit_skipped(self, point_counter, reason, None);
                    continue;
                }

                let handle_point_err = |this: &mut Self,
                                        fluke_drv: &mut Fluke5700Driver,
                                        pc: &mut usize,
                                        err_msg: String,
                                        failed: Vec<FailedAttempt>|
                 -> Result<(), CampaignAbort> {
                    // Always attempt calibrator STANDBY first (even on timeout/transport errors),
                    // then clear the bus if desynchronized or standby failed, and drain faults.
                    let stby_res = fluke_drv.standby();
                    if stby_res.is_err() || fluke_drv.session().is_desync_suspected() {
                        let _ = fluke_drv.session_mut().clear();
                        let _ = fluke_drv.standby();
                    }
                    let _ = fluke_drv.drain_faults();
                    if config.dont_stop_on_faults {
                        this.log(
                                LogLevel::Warn,
                                format!(
                                    "Point {point_label} faulted (`Don't stop with faults` active): {err_msg}"
                                ),
                            );
                        this.failed_link_target = None;
                        let idx = *pc;
                        *pc += 1;
                        this.emit_point(RangePointResult {
                            index: idx,
                            completed_at: Utc::now(),
                            phase: CalibrationPhase::PerformanceVerification,
                            function: func_code.to_string(),
                            range_token: row.range_token.clone(),
                            point_label: point_label.clone(),
                            nominal_setpoint: Some(row.nominal),
                            nominal: row.nominal,
                            unit: unit_str.to_string(),
                            freq_hz: row.freq_hz,
                            spec_ppm: row.spec_fallback_ppm,
                            ref_uncert_ppm: None,
                            tur: None,
                            pre_stats: SampleBurstStats::compute_with_discard(
                                row.nominal,
                                Vec::new(),
                                0,
                                None,
                            ),
                            post_stats: None,
                            applied_adjustment: None,
                            pre_grade: SpecGrade::Fail,
                            post_grade: None,
                            pct_of_spec_pre: 999.9,
                            pct_of_spec_post: None,
                            notes: format!("FAULT (continued): {err_msg}"),
                            spec_source: "Fault diagnostic capture".to_string(),
                            skipped_reason: Some(format!("FAULT (continued): {err_msg}")),
                            env_temp_c: None,
                            env_rh_pct: None,
                            env_pressure_hpa: None,
                            env_temp_std_c: None,
                            env_rh_std_pct: None,
                            env_pressure_std_hpa: None,
                            env_sample_count: 0,
                            env_temp_samples_c: Vec::new(),
                            env_rh_samples_pct: Vec::new(),
                            env_pressure_samples_hpa: Vec::new(),
                            measured_freq_hz: None,
                            annotation: None,
                            dmm_range_label: None,
                            run_id: None,
                            attempt: None,
                            capture_stage: None,
                            units_basis: None,
                            readback_source: None,
                            instrument_roles: None,
                            post_run_id: None,
                            post_attempt: None,
                            superseded_post: Vec::new(),
                            point_id: String::new(),
                            readback_at: None,
                            failed_attempts: failed,
                            env_age_secs: None,
                        });
                        Ok(())
                    } else {
                        Err(CampaignAbort::Error(err_msg))
                    }
                };

                // Dedicated Fluke 5790A DCV / ACV / ACI / DCI path (3458A is NOT used at all on these points!)
                if use_live_5790a {
                    let is_dc_5790 = func_code == "DCV" || func_code == "DCI" || row.freq_hz <= 0.0;
                    let a40b_r = if func_code == "ACI" || func_code == "DCI" {
                        Some(
                            config
                                .a40b_shunt_resistance_override_ohms
                                .or(config.external_shunt_ohms)
                                .unwrap_or_else(|| {
                                    pandora_instruments::fluke5790a::default_a40b_shunt_ohms_for_current(
                                        row.nominal,
                                    )
                                }),
                        )
                    } else {
                        None
                    };
                    fluke
                        .standby()
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    let req_group = if let Some(rs) = a40b_r {
                        WiringGroup::DmmCurrentLeads {
                            external_shunt_ohms: Some(rs),
                        }
                    } else {
                        WiringGroup::Extended5790AAcv {
                            high_voltage_input: config.meter_5790a_input
                                == crate::protocol::Meter5790AInputChoice::Input2,
                        }
                    };
                    // When running from Test Points Editor (CustomTable), explicit GATE rows are
                    // the single source of truth for wiring confirmation prompts; skip extra
                    // automatic WiringChange modals while preserving standby & hardware checks.
                    let custom_protocol_mode =
                        config.point_profile == VerificationPointProfile::CustomTable;
                    if !custom_protocol_mode
                        && self.require_wiring_with_func_hint(
                            fluke,
                            None,
                            req_group,
                            Some(func_code),
                            is_both_sim,
                            auto_gate,
                        )? == GateDecision::SkipStep
                    {
                        emit_skipped(
                            self,
                            point_counter,
                            "Skipped by operator at wiring gate".to_string(),
                            None,
                        );
                        continue;
                    }
                    if is_both_sim {
                        self.hub.sim_bench.lock().external_shunt_ohms = a40b_r;
                    }

                    let cal_func = match func_code {
                        "DCV" => CalFunction::DcVolts,
                        "DCI" => CalFunction::DcCurrent,
                        "ACI" => CalFunction::AcCurrent,
                        _ => CalFunction::AcVolts,
                    };
                    let cur_post_aux =
                        (func_code == "ACI" || func_code == "DCI") && row.nominal.abs() <= 2.2;
                    let expected_5790_v = match a40b_r {
                        Some(rs) => row.nominal * rs,
                        None => row.nominal,
                    };
                    let input_5790 = config.meter_5790a_input.to_driver_input();

                    self.emit_phase(
                        Some(CalibrationPhase::PerformanceVerification),
                        &format!("5790A {func_code}: {point_label} [{seen_rows}/{total_rows}]"),
                        seen_rows as f32 / (total_rows as f32),
                        true,
                    );

                    let total_reads = eff_samples + eff_reject;
                    let max_attempts = row.max_retries + 1;
                    let ref_nominal = if is_dc_5790 {
                        row.nominal
                    } else {
                        row.nominal.abs()
                    };
                    let mut final_readings = Vec::new();
                    let mut final_burst_env = BurstEnvCollector::default();
                    let mut final_spec_ppm = row.spec_fallback_ppm;
                    let mut final_spec_source = "Protocol table fallback".to_string();
                    let mut final_live_5790_u: Option<f64> = None;
                    let mut final_latest_5790_freq_hz: Option<f64> = None;
                    let mut final_err: Option<String> = None;
                    let mut final_attempt: u32 = 1;
                    let mut failed_attempts: Vec<FailedAttempt> = Vec::new();
                    let mut final_readback_at: Option<chrono::DateTime<Utc>> = None;

                    for attempt in 0..max_attempts {
                        if attempt > 0 {
                            self.log(
                                LogLevel::Warn,
                                format!(
                                    "Retrying Fluke 5790A point {point_label} (attempt {}/{max_attempts})...",
                                    attempt + 1
                                ),
                            );
                        }
                        let m5790 = meter_5790a.as_mut().ok_or_else(|| {
                            let msg = "Fluke 5790A session is not open".to_string();
                            self.emit_5790a_fault(msg.clone());
                            CampaignAbort::Error(msg)
                        })?;
                        let cfg_5790_res = m5790.configure_measurement_with_options(
                            input_5790,
                            expected_5790_v.abs(),
                            if is_dc_5790 { 0.0 } else { row.freq_hz },
                            row.dmm_range_override,
                            config.meter_5790a_ext_guard,
                            config.meter_5790a_hires,
                            config.meter_5790a_dfilt_mode.as_option_str(),
                            config.meter_5790a_dfilt_restart.as_option_str(),
                        );
                        if let Err(e) = cfg_5790_res {
                            let err_s = e.to_string();
                            self.emit_5790a_fault(format!(
                                "Fluke 5790A configure ({point_label}): {err_s}"
                            ));
                            let _ = m5790.force_reset_and_park_1000v(input_5790);
                            if let Some(ref st5) = m5790.live_state {
                                let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                            }
                            failed_attempts.push(failed_attempt(attempt, &err_s));
                            final_err = Some(err_s);
                            continue;
                        }
                        if let Some(ref st5) = m5790.live_state {
                            let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                        }

                        let is_ac_func = matches!(func_code, "ACV" | "ACI");
                        let ext_sense_5790 =
                            matches!(row.sense_mode, crate::protocol::SenseModeChoice::FourWire);
                        let prog_5790_res: Result<(), String> =
                            if let Some(lock_val) = row.range_lock_from.filter(|_| !is_ac_func) {
                                (|| -> Result<(), String> {
                                    let _ = fluke
                                        .program_and_verify_output(
                                            cal_func,
                                            lock_val,
                                            row.freq_hz,
                                            ext_sense_5790,
                                            cur_post_aux,
                                            true,
                                        )
                                        .map_err(|e| e.to_string())?;
                                    let step_cmd = format_out(row.nominal, unit_str, row.freq_hz);
                                    fluke
                                        .session_mut()
                                        .write(
                                            &format!("{step_cmd}; *WAI"),
                                            config.io_timeout().max(Duration::from_secs(15)),
                                        )
                                        .map_err(|e| e.to_string())?;
                                    let faults = fluke.drain_faults().map_err(|e| e.to_string())?;
                                    if !faults.is_empty() {
                                        return Err(format!(
                                            "Faults stepping locked range: {faults:?}"
                                        ));
                                    }
                                    let _ = fluke.snapshot_metadata();
                                    fluke.operate().map_err(|e| e.to_string())
                                })()
                            } else if is_ac_func
                                && config.keep_source_alive_5790a
                                && prev_57xx_kept_live
                            {
                                fluke
                                    .program_and_verify_output_live_keep_alive(
                                        cal_func,
                                        row.nominal,
                                        row.freq_hz,
                                        ext_sense_5790,
                                        cur_post_aux,
                                        false,
                                    )
                                    .map(|_| ())
                                    .map_err(|e| e.to_string())
                            } else if is_ac_func && prev_57xx_kept_live {
                                fluke
                                    .program_and_verify_output_live_if_same_range(
                                        cal_func,
                                        row.nominal,
                                        row.freq_hz,
                                        ext_sense_5790,
                                        cur_post_aux,
                                        false,
                                    )
                                    .map(|_| ())
                                    .map_err(|e| e.to_string())
                            } else {
                                fluke
                                    .program_and_verify_output(
                                        cal_func,
                                        row.nominal,
                                        row.freq_hz,
                                        ext_sense_5790,
                                        cur_post_aux,
                                        false,
                                    )
                                    .and_then(|_| fluke.operate())
                                    .map_err(|e| e.to_string())
                            };
                        if let Err(err_s) = prog_5790_res {
                            let _ = fluke.standby();
                            let _ = fluke.drain_faults();
                            failed_attempts.push(failed_attempt(attempt, &err_s));
                            final_err = Some(err_s);
                            continue;
                        }
                        if let Some(st) = fluke.live_state() {
                            let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                        }

                        let (spec_ppm, spec_source) = match fluke.query_live_uncert(ref_nominal) {
                            Ok(u) => (u.ppm.max(1e-6), "UNCERT? live".to_string()),
                            Err(_) => {
                                (row.spec_fallback_ppm, "Protocol table fallback".to_string())
                            }
                        };

                        let eff_settle = if is_both_sim && config.sim_fast_settle {
                            0.02
                        } else {
                            eff_soak_override.or(row.settle_secs).unwrap_or_else(|| {
                                default_soak_delay_secs_for_point(
                                    config.calibrator_family,
                                    func_code,
                                    &row.range_token,
                                    row.nominal,
                                    row.freq_hz,
                                )
                            })
                        };
                        self.wait_with_countdown_and_abort(fluke, &row.range_token, eff_settle)?;

                        let mut readings = Vec::with_capacity(total_reads);
                        let mut burst_env = BurstEnvCollector::default();
                        let mut live_5790_u: Option<f64> = None;
                        let mut latest_5790_freq_hz: Option<f64> = None;
                        let mut burst_err: Option<String> = None;
                        let mut settler = crate::settling::SamplesToSettleEvaluator::new(
                            config.samples_to_settle,
                            Some(ref_nominal.abs()),
                            config.custom_ref_uncert_ppm,
                        );
                        let t_start = Instant::now();
                        for s_idx in 0..total_reads {
                            self.check_abort(fluke)?;
                            let m5790_ref = meter_5790a.as_mut().unwrap();
                            match m5790_ref
                                .measure_settled(config.io_timeout().max(Duration::from_secs(12)))
                            {
                                Ok(rdg) => {
                                    // Fluke 5790A/5790B reports signed DC readings directly; never overwrite
                                    // polarity with `ref_nominal` so reversed polarity is caught as a failure.
                                    let _ = is_dc_5790;
                                    let signed_v = rdg.volts;
                                    let scaled = match a40b_r {
                                        Some(rs) => signed_v / rs,
                                        None => signed_v,
                                    };
                                    if rdg.uncert_ppm.is_some() {
                                        live_5790_u = rdg.uncert_ppm;
                                    }
                                    if rdg.freq_hz > 0.0 && rdg.freq_hz.is_finite() {
                                        latest_5790_freq_hz = Some(rdg.freq_hz);
                                    }
                                    if let Some(ref st5) = m5790_ref.live_state {
                                        let _ = self
                                            .ev_tx
                                            .send(EngineEvent::Meter5790AState(st5.clone()));
                                    }
                                    let env_cur = poll_env_sample_throttled(
                                        &config.env_sensor,
                                        &self.hub.monitor,
                                        is_both_sim,
                                        &mut self.latest_env,
                                        &mut self.latest_env_read_at,
                                        &mut self.last_real_env_poll,
                                        &self.ev_tx,
                                    );
                                    if s_idx >= eff_reject {
                                        burst_env.record(env_cur);
                                    }
                                    let (env_t, env_h, env_p) = match env_cur {
                                        Some((t, h, p)) => (Some(t), Some(h), p),
                                        None => (None, None, None),
                                    };
                                    let err_ppm = ((scaled - ref_nominal)
                                        / ref_nominal.abs().max(1e-12))
                                        * 1e6;
                                    let _ =
                                        self.ev_tx.send(EngineEvent::LiveSample(LiveSampleEvent {
                                            point_label: point_label.clone(),
                                            function: func_code.to_string(),
                                            stage: if s_idx < eff_reject {
                                                SampleStage::Settling
                                            } else {
                                                active_sample_stage
                                            },
                                            sample_index: s_idx + 1,
                                            target_samples: total_reads,
                                            elapsed_secs: t_start.elapsed().as_secs_f64(),
                                            nominal: ref_nominal,
                                            raw_reading: scaled,
                                            error_ppm: err_ppm,
                                            spec_ppm,
                                            tur: None,
                                            meter_temp_c: None,
                                            env_temp_c: env_t,
                                            env_rh_pct: env_h,
                                            env_pressure_hpa: env_p,
                                            measured_freq_hz: latest_5790_freq_hz,
                                        }));
                                    readings.push(scaled);
                                    if s_idx >= eff_reject {
                                        let st_settle = settler.push_sample(scaled);
                                        if st_settle.settled {
                                            self.log(
                                                LogLevel::Info,
                                                format!(
                                                    "Samples to settle ({point_label}): stopped early at {}/{total_reads} samples (1σ={:.3} ppm, drift={:.3} ppm, limit={:.3} ppm)",
                                                    s_idx + 1,
                                                    st_settle.window_stdev_ppm,
                                                    st_settle.window_drift_ppm,
                                                    st_settle.effective_threshold_ppm
                                                ),
                                            );
                                            break;
                                        }
                                    }
                                }
                                Err(e) => {
                                    // Absorb an initial unsettled conversion during `reject_first`
                                    // settling discards when the 5790A briefly reports underrange.
                                    if s_idx < eff_reject
                                        && matches!(
                                            e,
                                            pandora_instruments::Fluke5790AError::Underrange { .. }
                                        )
                                    {
                                        self.log(
                                            LogLevel::Warn,
                                            format!(
                                                "Fluke 5790A settling discard #{}/{eff_reject} ({point_label}) absorbed transient underrange: {e}",
                                                s_idx + 1
                                            ),
                                        );
                                        readings.push(ref_nominal);
                                        continue;
                                    }
                                    burst_err = Some(e.to_string());
                                    break;
                                }
                            }
                        }

                        if let Some(err_s) = burst_err {
                            failed_attempts.push(failed_attempt(attempt, &err_s));
                            final_err = Some(err_s);
                            if attempt + 1 < max_attempts {
                                let _ = fluke.standby();
                                if let Some(st) = fluke.live_state() {
                                    let _ =
                                        self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                                }
                                if let Some(ref mut m5) = meter_5790a {
                                    let _ = m5.force_reset_and_park_1000v(input_5790);
                                    if let Some(ref st5) = m5.live_state {
                                        let _ = self
                                            .ev_tx
                                            .send(EngineEvent::Meter5790AState(st5.clone()));
                                    }
                                }
                                continue;
                            }
                            break;
                        }

                        final_readings = readings;
                        final_burst_env = burst_env;
                        final_spec_ppm = spec_ppm;
                        final_spec_source = spec_source;
                        final_live_5790_u = live_5790_u;
                        final_latest_5790_freq_hz = latest_5790_freq_hz;
                        final_attempt = u32::try_from(attempt + 1).unwrap_or(u32::MAX);
                        final_readback_at = Some(Utc::now());
                        final_err = None;
                        break;
                    }

                    // Keep-alive / frequency-only live transition:
                    // 1. When only frequency changes for the next point on the same range/amplitude/sense,
                    //    stay live without dropping to STBY.
                    // 2. When "Do not turn off source (1mV keep-alive)" is active for ACV and more points
                    //    remain, reprogram to 1 mV @ 1 kHz ACV without returning to STBY.
                    // 3. Always drop to STBY on error, last row, range-lock exit, or non-ACV modes.
                    if final_err.is_none() && cur_next_is_freq_only {
                        prev_57xx_kept_live = true;
                    } else if final_err.is_none()
                        && has_more_rows
                        && config.keep_source_alive_5790a
                        && func_code == "ACV"
                        && row.range_lock_from.is_none()
                    {
                        let _ = fluke.session_mut().write(
                            "OUT 0.001 V, 1000 HZ; *WAI",
                            config.io_timeout().max(Duration::from_secs(15)),
                        );
                        let _ = fluke.snapshot_metadata();
                        prev_57xx_kept_live = true;
                    } else {
                        fluke
                            .standby()
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                        prev_57xx_kept_live = false;
                    }
                    if row.range_lock_from.is_some() && !matches!(func_code, "ACV" | "ACI") {
                        let _ = fluke
                            .session_mut()
                            .write("RANGELCK OFF; *WAI", config.io_timeout());
                        let _ = fluke.snapshot_metadata();
                    }
                    if let Some(st) = fluke.live_state() {
                        let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                    }
                    if let Some(err_s) = final_err {
                        self.emit_5790a_fault(format!(
                            "Fluke 5790A measurement ({point_label}) after {max_attempts} attempt(s): {err_s}"
                        ));
                        if let Some(ref mut m5) = meter_5790a {
                            let _ = m5.force_reset_and_park_1000v(input_5790);
                            if let Some(ref st5) = m5.live_state {
                                let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                            }
                        }
                        handle_point_err(self, fluke, point_counter, err_s, failed_attempts)?;
                        continue;
                    }

                    let readings = final_readings;
                    let burst_env = final_burst_env;
                    let spec_ppm = final_spec_ppm;
                    let spec_source = final_spec_source;
                    let live_5790_u = final_live_5790_u;
                    let latest_5790_freq_hz = final_latest_5790_freq_hz;

                    let base_5790_u = live_5790_u.or_else(|| {
                        manual_specs::fluke_5790a_acv_uncert_ppm_on_range(
                            row.dmm_range_override,
                            expected_5790_v.abs(),
                            if row.freq_hz > 0.0 {
                                row.freq_hz
                            } else {
                                1000.0
                            },
                            config.ref_spec_interval,
                        )
                    });
                    let ref_uncert_ppm = row
                        .ref_override_ppm
                        .or(config.custom_ref_uncert_ppm)
                        .or_else(|| match (a40b_r, base_5790_u) {
                            (Some(_), Some(u_v)) => {
                                let u_sh =
                                    config.extended_standards.current_shunt_uncert_ppm.max(1.0);
                                Some(u_v.hypot(u_sh))
                            }
                            (Some(_), None) => {
                                Some(config.extended_standards.current_shunt_uncert_ppm.max(1.0))
                            }
                            (None, other) => other,
                        });
                    let pre_stats = SampleBurstStats::compute_with_discard(
                        ref_nominal,
                        readings,
                        eff_reject,
                        ref_uncert_ppm,
                    );
                    let tur = pre_stats
                        .full_meas_uncert_ppm
                        .and_then(|u| manual_specs::compute_tur(spec_ppm, u));
                    let pct_pre = (pre_stats.mean_ppm / spec_ppm.abs().max(1e-9)) * 100.0;
                    let pre_grade = SpecGrade::from_pct_of_spec(pct_pre);
                    let freq_note = latest_5790_freq_hz
                        .map(|fz| format!(", f={fz:.2} Hz"))
                        .unwrap_or_default();
                    let notes = match a40b_r {
                        Some(rs) => {
                            format!(
                                "Std: Fluke 5790A ({}) + A40B Shunt ({rs} Ω){freq_note}",
                                input_5790.as_str()
                            )
                        }
                        None if is_dc_5790 => {
                            format!("Std: Fluke 5790A DC Transfer ({})", input_5790.as_str())
                        }
                        None => format!("Std: Fluke 5790A ({}){freq_note}", input_5790.as_str()),
                    };
                    let env_f = burst_env.into_fields();
                    let idx = *point_counter;
                    *point_counter += 1;
                    self.emit_point(RangePointResult {
                        index: idx,
                        completed_at: Utc::now(),
                        phase: CalibrationPhase::PerformanceVerification,
                        function: func_code.to_string(),
                        range_token: row.range_token,
                        point_label,
                        nominal_setpoint: Some(row.nominal),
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
                        spec_source,
                        skipped_reason: None,
                        env_temp_c: env_f.env_temp_c,
                        env_rh_pct: env_f.env_rh_pct,
                        env_pressure_hpa: env_f.env_pressure_hpa,
                        env_temp_std_c: env_f.env_temp_std_c,
                        env_rh_std_pct: env_f.env_rh_std_pct,
                        env_pressure_std_hpa: env_f.env_pressure_std_hpa,
                        env_sample_count: env_f.env_sample_count,
                        env_temp_samples_c: env_f.env_temp_samples_c,
                        env_rh_samples_pct: env_f.env_rh_samples_pct,
                        env_pressure_samples_hpa: env_f.env_pressure_samples_hpa,
                        measured_freq_hz: latest_5790_freq_hz,
                        annotation: None,
                        dmm_range_label: Some(match row.dmm_range_override {
                            Some(rng) => format!(
                                "5790A {} {unit_str}",
                                pandora_instruments::units::format_trimmed_value(rng, 4)
                            ),
                            None => "5790A Auto".to_string(),
                        }),
                        run_id: None,
                        attempt: Some(final_attempt),
                        capture_stage: None,
                        units_basis: None,
                        readback_source: Some(readback_source_5790a(config)),
                        instrument_roles: None,
                        post_run_id: None,
                        post_attempt: None,
                        superseded_post: Vec::new(),
                        point_id: String::new(),
                        readback_at: final_readback_at,
                        failed_attempts,
                        env_age_secs: None,
                    });
                    continue;
                }

                let use_ext_752a = is_extended
                    && func_code == "DCV"
                    && max_row_mag >= 100.0
                    && config.extended_standards.use_752a_hv_dcv;
                let configured_shunt = if is_extended
                    && (func_code == "DCI" || func_code == "ACI")
                    && config.extended_standards.use_fixed_current_shunts
                    && row.nominal.abs() > HP3458A_MAX_DIRECT_AMPS
                {
                    Some(config.extended_standards.high_current_shunt_ohms)
                } else {
                    config.external_shunt_ohms
                };

                let exceeds_3458a_envelope = validate_point_against_3458a_specs(
                    func_code,
                    row.nominal,
                    row.range_lock_from,
                    row.freq_hz,
                );
                if let Err(reason) = exceeds_3458a_envelope {
                    let ext_note = (is_extended
                        && func_code == "ACV"
                        && config.extended_standards.use_5790a_acv)
                        .then_some("Requires external Fluke 5790A manual readout");
                    emit_skipped(self, point_counter, reason, ext_note);
                    continue;
                }
                if (func_code == "DCI" || func_code == "ACI")
                    && row.nominal.abs() > HP3458A_MAX_DIRECT_AMPS
                    && configured_shunt.is_none()
                {
                    let reason =
                        "Exceeds HP 3458A 1.05 A direct input limit (no external shunt configured)"
                            .to_string();
                    emit_skipped(self, point_counter, reason, None);
                    continue;
                }
                let active_shunt_ohms = validate_current_shunt_for_3458a(
                    func_code,
                    row.nominal,
                    row.freq_hz,
                    configured_shunt,
                )
                .map_err(CampaignAbort::Error)?;

                fluke
                    .standby()
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;

                let req_group = if use_ext_752a {
                    WiringGroup::Extended752ADivider {
                        ratio_100_to_1: max_row_mag >= 500.0,
                    }
                } else {
                    required_dmm_wiring_group(
                        self.active_campaign_harness,
                        func_code,
                        max_row_mag,
                        active_shunt_ohms,
                    )
                };
                let custom_protocol_mode =
                    config.point_profile == VerificationPointProfile::CustomTable;
                if custom_protocol_mode {
                    // Test Points Editor GATE rows own operator wiring prompts; still verify
                    // 3458A Front/Rear terminal switch when wiring group changes.
                    let eff_req = if req_group.is_selectable_dmm_harness_group() {
                        req_group.for_harness_mode(self.active_campaign_harness)
                    } else {
                        req_group
                    };
                    if self.active_wiring != Some(req_group) && self.active_wiring != Some(eff_req)
                    {
                        if let Some(m) = meter.as_mut() {
                            let dmm_lbl = m.kind().label();
                            if let Some(is_front) = m.query_terminals_front().map_err(|e| {
                                CampaignAbort::Error(format!(
                                    "{dmm_lbl} terminal check failed: {e}"
                                ))
                            })? {
                                if !is_front {
                                    let _ = fluke.standby();
                                    return Err(CampaignAbort::Error(format!(
                                        "{dmm_lbl} Front/Rear switch is set to REAR; switch to FRONT before proceeding"
                                    )));
                                }
                            }
                        }
                        self.hv_continuity_verified_for_wiring = false;
                        self.shunt_continuity_verified_for_wiring = false;
                        self.active_wiring = Some(eff_req);
                    }
                } else if self.require_wiring(
                    fluke,
                    meter.as_mut(),
                    req_group,
                    is_both_sim,
                    auto_gate,
                )? == GateDecision::SkipStep
                {
                    emit_skipped(
                        self,
                        point_counter,
                        "Skipped by operator at wiring gate".to_string(),
                        None,
                    );
                    continue;
                }

                let dmm = meter.as_mut().ok_or_else(|| {
                    CampaignAbort::Error("HP 3458A session is not open for DMM point".into())
                })?;

                if is_hv && !self.hv_continuity_verified_for_wiring {
                    let expected_div = if use_ext_752a && !is_both_sim {
                        if max_row_mag >= 500.0 {
                            100.0
                        } else {
                            10.0
                        }
                    } else {
                        1.0
                    };
                    if let Err(e) = self.verify_low_voltage_hv_continuity(
                        fluke,
                        dmm,
                        expected_div,
                        is_both_sim && config.sim_fast_settle,
                    ) {
                        match e {
                            CampaignAbort::Error(msg) => {
                                handle_point_err(self, fluke, point_counter, msg, Vec::new())?;
                                continue;
                            }
                            other => return Err(other),
                        }
                    }
                    self.hv_continuity_verified_for_wiring = true;
                }
                let cur_post_aux =
                    row.nominal.abs() <= 2.2 && (func_code == "DCI" || func_code == "ACI");
                if let Some(r_shunt) = active_shunt_ohms {
                    if !self.shunt_continuity_verified_for_wiring {
                        if let Err(e) = self.verify_external_shunt_continuity(
                            fluke,
                            dmm,
                            r_shunt,
                            cur_post_aux,
                            is_both_sim && config.sim_fast_settle,
                        ) {
                            match e {
                                CampaignAbort::Error(msg) => {
                                    handle_point_err(self, fluke, point_counter, msg, Vec::new())?;
                                    continue;
                                }
                                other => return Err(other),
                            }
                        }
                        self.shunt_continuity_verified_for_wiring = true;
                    }
                }

                let default_ext_sense = match row.detector_override {
                    PointDetectorChoice::Hp3458AOhm2W => false,
                    PointDetectorChoice::Hp3458AOhmf4W => row.nominal < 50e6,
                    _ => {
                        func_code == "OHM"
                            && row.nominal < 50e6
                            && self.active_wiring != Some(WiringGroup::DmmHighResistance2WGuarded)
                    }
                };
                let ext_sense = match row.sense_mode {
                    crate::protocol::SenseModeChoice::Auto => default_ext_sense,
                    crate::protocol::SenseModeChoice::TwoWire => false,
                    crate::protocol::SenseModeChoice::FourWire => {
                        if func_code == "OHM" {
                            row.nominal < 50e6
                        } else {
                            true
                        }
                    }
                };
                let cal_func = match func_code {
                    "DCV" => CalFunction::DcVolts,
                    "ACV" => CalFunction::AcVolts,
                    "DCI" => CalFunction::DcCurrent,
                    "ACI" => CalFunction::AcCurrent,
                    "OHM" if ext_sense => CalFunction::Resistance4W,
                    _ => CalFunction::Resistance2W,
                };

                self.emit_phase(
                    Some(CalibrationPhase::PerformanceVerification),
                    &format!(
                        "{} {func_code}: {point_label} [{seen_rows}/{total_rows}]",
                        if is_extended {
                            "Extended Cal"
                        } else {
                            "Basic Cal"
                        }
                    ),
                    seen_rows as f32 / (total_rows as f32),
                    true,
                );

                let fixed_meter_range = if is_zero_pt {
                    row.dmm_range_override.or(match func_code {
                        "DCV" => Some(0.1),
                        "DCI" => Some(100e-9),
                        "OHM" | "OHM2W" | "RES2W" => Some(10.0),
                        _ => Some(0.1),
                    })
                } else {
                    row.dmm_range_override.or_else(|| {
                        row.range_lock_from.and_then(|v| {
                            manual_specs::meter_3458a_range_for_freq(func_code, v, row.freq_hz)
                        })
                    })
                };
                let row_freq = (row.freq_hz > 0.0).then_some(row.freq_hz);
                let mut active_zero_dmm_rng = fixed_meter_range.unwrap_or(0.1).abs();
                let scale_res: Result<f64, String> = if use_ext_752a && !is_zero_pt {
                    let div_ratio = if max_row_mag >= 500.0 { 100.0 } else { 10.0 };
                    if is_both_sim {
                        dmm.configure_measurement_with_freq(
                            CalFunction::DcVolts,
                            row.nominal.abs().max(10.0),
                            None,
                        )
                        .map(|_| 1.0)
                        .map_err(|e| e.to_string())
                    } else {
                        dmm.configure_measurement_with_freq(CalFunction::DcVolts, 10.0, None)
                            .map(|_| div_ratio)
                            .map_err(|e| e.to_string())
                    }
                } else if let Some(r_shunt) = active_shunt_ohms.filter(|_| !is_zero_pt) {
                    let shunt_v_func = if func_code == "ACI" {
                        CalFunction::AcVolts
                    } else {
                        CalFunction::DcVolts
                    };
                    dmm.configure_measurement_with_freq(
                        shunt_v_func,
                        row.nominal.abs() * r_shunt,
                        row_freq,
                    )
                    .map(|_| 1.0 / r_shunt)
                    .map_err(|e| e.to_string())
                } else {
                    let safe_dmm_rng = if is_zero_pt {
                        active_zero_dmm_rng
                    } else {
                        fixed_meter_range
                            .map(|r| r.abs().max(row.nominal.abs()))
                            .unwrap_or(row.nominal)
                    };
                    active_zero_dmm_rng = safe_dmm_rng.abs();
                    dmm.configure_measurement_with_freq(cal_func, safe_dmm_rng, row_freq)
                        .map(|_| 1.0)
                        .map_err(|e| e.to_string())
                };
                let scale = match scale_res {
                    Ok(s) => s,
                    Err(msg) => {
                        handle_point_err(self, fluke, point_counter, msg, Vec::new())?;
                        continue;
                    }
                };

                let is_ac_func = matches!(func_code, "ACV" | "ACI");
                let prog_res: Result<f64, String> = if let Some(lock_val) =
                    row.range_lock_from.filter(|_| !is_ac_func)
                {
                    (|| -> Result<f64, String> {
                        let _ = fluke
                            .program_and_verify_output(
                                cal_func,
                                lock_val,
                                row.freq_hz,
                                ext_sense,
                                cur_post_aux,
                                true,
                            )
                            .map_err(|e| e.to_string())?;
                        let step_cmd = format_out(row.nominal, unit_str, row.freq_hz);
                        fluke
                            .session_mut()
                            .write(
                                &format!("{step_cmd}; *WAI"),
                                config.io_timeout().max(Duration::from_secs(15)),
                            )
                            .map_err(|e| e.to_string())?;
                        let faults = fluke.drain_faults().map_err(|e| e.to_string())?;
                        if !faults.is_empty() {
                            return Err(format!("Faults stepping locked range: {faults:?}"));
                        }
                        let meta = fluke.snapshot_metadata().map_err(|e| e.to_string())?;
                        let val_tol = if row.nominal.abs() == 0.0 {
                            1e-4
                        } else {
                            (row.nominal.abs() * 1e-3).max(1e-9)
                        };
                        if (meta.output_value - row.nominal).abs() > val_tol
                            || (meta.frequency_hz - row.freq_hz).abs() > 0.5
                        {
                            return Err(format!(
                                "Readback mismatch stepping locked range: expected {} {} @ {} Hz, got {} {:?} @ {} Hz",
                                row.nominal,
                                unit_str,
                                row.freq_hz,
                                meta.output_value,
                                meta.output_unit,
                                meta.frequency_hz
                            ));
                        }
                        fluke.operate().map_err(|e| e.to_string())?;
                        Ok(row.nominal)
                    })()
                } else if is_ac_func && config.keep_source_alive_5790a && prev_57xx_kept_live {
                    fluke
                        .program_and_verify_output_live_keep_alive(
                            cal_func,
                            row.nominal,
                            row.freq_hz,
                            ext_sense,
                            cur_post_aux,
                            false,
                        )
                        .map(|_| row.nominal)
                        .map_err(|e| e.to_string())
                } else if is_ac_func && prev_57xx_kept_live {
                    fluke
                        .program_and_verify_output_live_if_same_range(
                            cal_func,
                            row.nominal,
                            row.freq_hz,
                            ext_sense,
                            cur_post_aux,
                            false,
                        )
                        .map(|_| row.nominal)
                        .map_err(|e| e.to_string())
                } else {
                    fluke
                        .program_and_verify_output(
                            cal_func,
                            row.nominal,
                            row.freq_hz,
                            ext_sense,
                            cur_post_aux,
                            false,
                        )
                        .and_then(|st| {
                            fluke.operate()?;
                            Ok(
                                if (func_code == "OHM" || func_code == "OHM2W") && !is_zero_pt {
                                    st.output_value
                                } else {
                                    row.nominal
                                },
                            )
                        })
                        .map_err(|e| e.to_string())
                };
                let ref_nominal = match prog_res {
                    Ok(v) => v,
                    Err(msg) => {
                        handle_point_err(self, fluke, point_counter, msg, Vec::new())?;
                        continue;
                    }
                };

                if let Some(st) = fluke.live_state() {
                    let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                }

                let (spec_ppm, spec_source) = if let Some(z_scale) = zero_ref_scale {
                    match fluke.query_live_uncert(0.0) {
                        Ok(u) if u.abs_value > 0.0 => (
                            ((u.abs_value / z_scale) * 1e6).max(1e-6),
                            "UNCERT? live (zero floor)".to_string(),
                        ),
                        _ => (row.spec_fallback_ppm, "Protocol table fallback".to_string()),
                    }
                } else {
                    match fluke.query_live_uncert(ref_nominal) {
                        Ok(u) => (u.ppm.max(1e-6), "UNCERT? live".to_string()),
                        Err(_) => (row.spec_fallback_ppm, "Protocol table fallback".to_string()),
                    }
                };
                let ref_uncert_ppm = if let Some(custom_u) =
                    row.ref_override_ppm.or(config.custom_ref_uncert_ppm)
                {
                    Some(custom_u.max(0.01))
                } else if let Some(z_scale) = zero_ref_scale {
                    let eff_func = if (func_code == "OHM" && !ext_sense) || func_code == "OHM2W" {
                        "OHM2W"
                    } else {
                        func_code
                    };
                    manual_specs::meter_3458a_zero_uncertainty_ppm_fs(
                        eff_func,
                        active_zero_dmm_rng,
                        z_scale,
                        config.ref_spec_interval,
                        config.effective_meter_ref_tier(),
                    )
                } else if is_extended
                    && func_code == "ACV"
                    && config.extended_standards.use_5790a_acv
                {
                    manual_specs::fluke_5790a_acv_uncert_ppm_checked(
                        ref_nominal,
                        row.freq_hz,
                        config.ref_spec_interval,
                    )
                    .or(Some(
                        config.extended_standards.acv_5790a_uncert_ppm.max(1.0),
                    ))
                } else if use_ext_752a {
                    let u_752 = config.extended_standards.dcv_752a_uncert_ppm.max(0.1);
                    let u_3458_10v = manual_specs::meter_3458a_uncertainty_for_tier(
                        "DCV",
                        10.0,
                        0.0,
                        config.ref_spec_interval,
                        config.effective_meter_ref_tier(),
                        Some(10.0),
                    )
                    .unwrap_or(0.0);
                    Some(u_752.hypot(u_3458_10v))
                } else if let Some(r_shunt) = active_shunt_ohms {
                    let u_shunt = config.extended_standards.current_shunt_uncert_ppm.max(1.0);
                    let v_drop = (ref_nominal.abs() * r_shunt).max(1e-6);
                    let v_func_str = if func_code == "ACI" { "ACV" } else { "DCV" };
                    let u_3458_v = manual_specs::meter_3458a_uncertainty_for_tier(
                        v_func_str,
                        v_drop,
                        row.freq_hz,
                        config.ref_spec_interval,
                        config.effective_meter_ref_tier(),
                        None,
                    )
                    .unwrap_or(0.0);
                    Some(u_shunt.hypot(u_3458_v))
                } else {
                    let eff_func = if func_code == "OHM" && !ext_sense {
                        "OHM2W"
                    } else {
                        func_code
                    };
                    manual_specs::meter_3458a_uncertainty_for_tier(
                        eff_func,
                        ref_nominal,
                        row.freq_hz,
                        config.ref_spec_interval,
                        config.effective_meter_ref_tier(),
                        fixed_meter_range,
                    )
                };
                let prelim_tur =
                    ref_uncert_ppm.and_then(|ru| manual_specs::compute_tur(spec_ppm, ru));

                let settle_secs = eff_soak_override.or(row.settle_secs).unwrap_or_else(|| {
                    default_soak_delay_secs_for_point(
                        config.calibrator_family,
                        func_code,
                        &row.range_token,
                        row.nominal,
                        row.freq_hz,
                    )
                });
                let eff_settle = if is_both_sim && config.sim_fast_settle {
                    0.02
                } else {
                    settle_secs
                };
                self.wait_with_countdown_and_abort(fluke, &row.range_token, eff_settle)?;

                let dmm_ref = meter.as_mut().unwrap();
                let eff_aper = row
                    .aper_override
                    .unwrap_or(config.ac_aperture_secs)
                    .clamp(5.0e-7, 1.0);
                dmm_ref.set_ac_aperture_secs(eff_aper);
                let (readings, burst_env) = match self.acquire_streaming_burst_scaled(
                    fluke,
                    dmm_ref,
                    eff_samples,
                    eff_reject,
                    eff_nplc,
                    scale,
                    &point_label,
                    func_code,
                    active_sample_stage,
                    ref_nominal,
                    zero_ref_scale,
                    spec_ppm,
                    prelim_tur,
                    row_freq,
                ) {
                    Ok(r) => r,
                    Err(CampaignAbort::Error(msg)) => {
                        let _ = fluke.standby();
                        if row.range_lock_from.is_some() && !is_ac_func {
                            let _ = fluke
                                .session_mut()
                                .write("RANGELCK OFF; *WAI", config.io_timeout());
                        }
                        handle_point_err(self, fluke, point_counter, msg, Vec::new())?;
                        continue;
                    }
                    Err(other) => return Err(other),
                };

                if cur_next_is_freq_only {
                    prev_57xx_kept_live = true;
                } else if has_more_rows
                    && config.keep_source_alive_5790a
                    && func_code == "ACV"
                    && row.range_lock_from.is_none()
                {
                    let _ = fluke.session_mut().write(
                        "OUT 0.001 V, 1000 HZ; *WAI",
                        config.io_timeout().max(Duration::from_secs(15)),
                    );
                    let _ = fluke.snapshot_metadata();
                    prev_57xx_kept_live = true;
                } else {
                    fluke
                        .standby()
                        .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                    prev_57xx_kept_live = false;
                }
                if row.range_lock_from.is_some() && !is_ac_func {
                    let _ = fluke
                        .session_mut()
                        .write("RANGELCK OFF; *WAI", config.io_timeout());
                    let _ = fluke.snapshot_metadata();
                }
                if let Some(st) = fluke.live_state() {
                    let _ = self.ev_tx.send(EngineEvent::CalibratorState(st.clone()));
                }

                let pre_stats = SampleBurstStats::compute_with_discard_and_scale(
                    ref_nominal,
                    zero_ref_scale,
                    readings,
                    eff_reject,
                    ref_uncert_ppm,
                );
                let tur = pre_stats
                    .full_meas_uncert_ppm
                    .and_then(|u| manual_specs::compute_tur(spec_ppm, u))
                    .or(prelim_tur);
                let pct_pre = (pre_stats.mean_ppm / spec_ppm.abs().max(1e-9)) * 100.0;
                let pre_grade = SpecGrade::from_pct_of_spec(pct_pre);

                let mut notes = String::new();
                if use_ext_752a {
                    notes.push_str(if max_row_mag >= 500.0 {
                        "Std: Fluke 752A (100:1) + 3458A"
                    } else {
                        "Std: Fluke 752A (10:1) + 3458A"
                    });
                } else if is_extended
                    && func_code == "ACV"
                    && config.extended_standards.use_5790a_acv
                {
                    notes.push_str("Std: Fluke 5790A AC Spec Budget");
                } else if let Some(rs) = active_shunt_ohms {
                    notes.push_str(&format!("Std: Fixed Shunt ({rs} Ω) + 3458A"));
                }
                if let Some(ref n) = row.note {
                    if !notes.is_empty() {
                        notes.push_str(" | ");
                    }
                    notes.push_str(n);
                }
                if let Some(ref en) = row.errata_note {
                    if !notes.is_empty() {
                        notes.push_str(" | ");
                    }
                    notes.push_str(en);
                }

                let env_f = burst_env.into_fields();
                let idx = *point_counter;
                *point_counter += 1;
                self.emit_point(RangePointResult {
                    index: idx,
                    completed_at: Utc::now(),
                    phase: CalibrationPhase::PerformanceVerification,
                    function: func_code.to_string(),
                    range_token: row.range_token,
                    point_label,
                    nominal_setpoint: Some(row.nominal),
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
                    spec_source,
                    skipped_reason: None,
                    env_temp_c: env_f.env_temp_c,
                    env_rh_pct: env_f.env_rh_pct,
                    env_pressure_hpa: env_f.env_pressure_hpa,
                    env_temp_std_c: env_f.env_temp_std_c,
                    env_rh_std_pct: env_f.env_rh_std_pct,
                    env_pressure_std_hpa: env_f.env_pressure_std_hpa,
                    env_sample_count: env_f.env_sample_count,
                    env_temp_samples_c: env_f.env_temp_samples_c,
                    env_rh_samples_pct: env_f.env_rh_samples_pct,
                    env_pressure_samples_hpa: env_f.env_pressure_samples_hpa,
                    measured_freq_hz: row_freq,
                    annotation: None,
                    dmm_range_label: Some(match fixed_meter_range {
                        Some(rng) => format!(
                            "{} {} {unit_str}",
                            config.primary_dmm.short_label(),
                            pandora_instruments::units::format_trimmed_value(rng, 4)
                        ),
                        None => meter
                            .as_ref()
                            .map(|d| d.active_range_label(cal_func))
                            .unwrap_or_else(|| {
                                format!("{} Auto", config.primary_dmm.short_label())
                            }),
                    }),
                    run_id: None,
                    attempt: Some(1),
                    capture_stage: None,
                    units_basis: None,
                    readback_source: Some(readback_source_3458a(config)),
                    instrument_roles: None,
                    post_run_id: None,
                    post_attempt: None,
                    superseded_post: Vec::new(),
                    point_id: String::new(),
                    readback_at: Some(Utc::now()),
                    failed_attempts: Vec::new(),
                    env_age_secs: None,
                });
            }
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn acquire_streaming_burst(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut PrimaryDmmSession,
        nreads: usize,
        discard_first: usize,
        nplc: f64,
        scale: f64,
        point_label: &str,
        func_code: &str,
        stage: SampleStage,
        ref_nominal: f64,
        spec_ppm: f64,
        tur: Option<f64>,
    ) -> Result<(Vec<f64>, BurstEnvCollector), CampaignAbort> {
        self.acquire_streaming_burst_scaled(
            fluke,
            meter,
            nreads,
            discard_first,
            nplc,
            scale,
            point_label,
            func_code,
            stage,
            ref_nominal,
            None,
            spec_ppm,
            tur,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn acquire_streaming_burst_scaled(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut PrimaryDmmSession,
        nreads: usize,
        discard_first: usize,
        nplc: f64,
        scale: f64,
        point_label: &str,
        func_code: &str,
        stage: SampleStage,
        ref_nominal: f64,
        zero_ref_scale: Option<f64>,
        spec_ppm: f64,
        tur: Option<f64>,
        measured_freq_hz: Option<f64>,
    ) -> Result<(Vec<f64>, BurstEnvCollector), CampaignAbort> {
        let total = nreads.max(1);
        let eff_discard = discard_first.min(total.saturating_sub(1));
        let burst_start = Instant::now();
        let mut scaled_readings = Vec::with_capacity(total);
        let mut burst_env = BurstEnvCollector::default();
        let mut abort_seen = false;
        let is_sim_env = matches!(fluke.session().endpoint(), EndpointConfig::Simulated { .. })
            && meter.is_simulated();
        let eff_denom = if ref_nominal.abs() > 1e-15 {
            Some(ref_nominal.abs())
        } else {
            zero_ref_scale
                .filter(|v| v.is_finite() && v.abs() > 1e-15)
                .map(f64::abs)
        };

        let stop_ref = &self.emergency_stop;
        let ev_tx_ref = &self.ev_tx;
        let env_cfg_ref = &self.last_config.env_sensor;
        let mon_ref = &self.hub.monitor;
        let latest_env_ref = &mut self.latest_env;
        let latest_read_at_ref = &mut self.latest_env_read_at;
        let last_poll_ref = &mut self.last_real_env_poll;
        let ref_u_ppm = self.last_config.custom_ref_uncert_ppm.or_else(|| {
            tur.filter(|&t| t.is_finite() && t > 0.0)
                .map(|t| spec_ppm / t)
        });
        let mut settler = crate::settling::SamplesToSettleEvaluator::new(
            self.last_config.samples_to_settle,
            eff_denom,
            ref_u_ppm,
        );
        let mut settled_early = false;
        let res = meter.read_burst_streaming_cancellable(
            total,
            nplc,
            || stop_ref.load(Ordering::SeqCst),
            |i, val, st| {
                if stop_ref.load(Ordering::SeqCst) {
                    abort_seen = true;
                    return std::ops::ControlFlow::Break(());
                }
                let env_cur = poll_env_sample_throttled(
                    env_cfg_ref,
                    mon_ref,
                    is_sim_env,
                    latest_env_ref,
                    latest_read_at_ref,
                    last_poll_ref,
                    ev_tx_ref,
                );
                if i >= eff_discard {
                    burst_env.record(env_cur);
                }
                let (env_temp_c, env_rh_pct, env_pressure_hpa) = match env_cur {
                    Some((t, h, p)) => (Some(t), Some(h), p),
                    None => (None, None, None),
                };
                let scaled_val = val * scale;
                scaled_readings.push(scaled_val);
                let err_ppm = if let Some(denom) = eff_denom {
                    ((scaled_val - ref_nominal) / denom) * 1e6
                } else {
                    0.0
                };
                let sample_stage = if i < eff_discard {
                    SampleStage::Settling
                } else {
                    stage
                };
                let _ = ev_tx_ref.send(EngineEvent::LiveSample(LiveSampleEvent {
                    point_label: point_label.to_string(),
                    function: func_code.to_string(),
                    stage: sample_stage,
                    sample_index: i,
                    target_samples: total,
                    elapsed_secs: burst_start.elapsed().as_secs_f64(),
                    nominal: ref_nominal,
                    raw_reading: scaled_val,
                    error_ppm: err_ppm,
                    spec_ppm,
                    tur,
                    meter_temp_c: st.and_then(|s| s.internal_temp_c),
                    env_temp_c,
                    env_rh_pct,
                    env_pressure_hpa,
                    measured_freq_hz,
                }));
                if let Some(st) = st {
                    let _ = ev_tx_ref.send(EngineEvent::MeterState(st.clone()));
                }
                if i >= eff_discard && settler.push_sample(scaled_val).settled {
                    settled_early = true;
                    return std::ops::ControlFlow::Break(());
                }
                std::ops::ControlFlow::Continue(())
            },
        );

        if settled_early {
            let st_s = settler.last_status();
            self.log(
                LogLevel::Info,
                format!(
                    "Samples to settle ({point_label}): stopped early at {}/{total} samples (1σ={:.3} ppm, drift={:.3} ppm, limit={:.3} ppm)",
                    scaled_readings.len(),
                    st_s.window_stdev_ppm,
                    st_s.window_drift_ppm,
                    st_s.effective_threshold_ppm
                ),
            );
        }

        if abort_seen
            || (!settled_early && matches!(res, Err(PrimaryDmmReadError::Cancelled)))
            || self.check_abort_no_stby().is_err()
        {
            if let Err(e) = fluke.standby() {
                self.log(
                    LogLevel::Error,
                    format!("Emergency STBY verification error after burst abort: {e}"),
                );
            }
            return Err(CampaignAbort::EmergencyStop);
        }
        if !settled_early {
            if let Err(e) = res {
                if let Err(se) = fluke.standby() {
                    self.log(
                        LogLevel::Error,
                        format!("STBY verification error after burst failure: {se}"),
                    );
                }
                if !matches!(
                    e,
                    PrimaryDmmReadError::Overload | PrimaryDmmReadError::Cancelled
                ) {
                    self.failed_link_target = Some("meter_3458a");
                }
                return Err(CampaignAbort::Error(format!(
                    "{} burst error: {e}",
                    meter.kind().label()
                )));
            }
        }
        Ok((scaled_readings, burst_env))
    }

    fn is_aborted_flag_or_epoch(&self) -> bool {
        self.emergency_stop.load(Ordering::SeqCst)
            || self.reset_epoch.load(Ordering::SeqCst) != self.active_epoch
    }

    fn check_abort_no_stby(&mut self) -> Result<(), CampaignAbort> {
        if self.is_aborted_flag_or_epoch() {
            return Err(CampaignAbort::EmergencyStop);
        }
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                EngineCommand::Shutdown => {
                    self.deferred_cmds.clear();
                    self.deferred_cmds.push_front(EngineCommand::Shutdown);
                    return Err(CampaignAbort::EmergencyStop);
                }
                EngineCommand::EmergencyStandby => {
                    self.deferred_cmds.clear();
                    return Err(CampaignAbort::EmergencyStop);
                }
                other => {
                    self.deferred_cmds.push_back(other);
                }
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

    /// Abortable settling wait with a countdown for a calibrator that is parked by the caller.
    /// Emergency standby and shutdown are checked every 100 ms; on abort the caller puts its own
    /// source in standby.
    fn wait_with_countdown_no_stby(&mut self, label: &str, secs: f64) -> Result<(), CampaignAbort> {
        if !secs.is_finite() || secs <= 0.0 {
            return Ok(());
        }
        let start = Instant::now();
        while start.elapsed().as_secs_f64() < secs {
            self.check_abort_no_stby()?;
            let rem = (secs - start.elapsed().as_secs_f64()).max(0.0);
            let _ = self.ev_tx.send(EngineEvent::SettlingCountdown {
                point_label: label.to_string(),
                remaining_secs: rem,
                total_secs: secs,
            });
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn wait_with_countdown_and_abort(
        &mut self,
        fluke: &mut Fluke5700Driver,
        label: &str,
        secs: f64,
    ) -> Result<(), CampaignAbort> {
        if !secs.is_finite() || secs <= 0.0 {
            return Ok(());
        }
        let clamped_secs = secs.min(86_400.0);
        let Ok(dur) = Duration::try_from_secs_f64(clamped_secs) else {
            return Ok(());
        };
        let start = Instant::now();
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

    fn gate_context(&self, calibrator: GateCalibrator, standby_confirmed: bool) -> GateContext {
        let endpoint = match calibrator {
            GateCalibrator::NotUsed => &self.last_config.meter_endpoint,
            _ => &self.last_config.calibrator_endpoint,
        };
        GateContext {
            calibrator,
            standby_confirmed,
            simulated: matches!(endpoint, EndpointConfig::Simulated { .. }),
        }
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

        // Drain any stale queued `ResolveGate` commands before issuing a fresh `gate_id`.
        while let Ok(stale) = self.cmd_rx.try_recv() {
            match stale {
                EngineCommand::EmergencyStandby | EngineCommand::Shutdown => {
                    let _ = fluke.standby();
                    return Err(CampaignAbort::EmergencyStop);
                }
                EngineCommand::ResolveGate { gate_id, .. } => {
                    self.log(
                        LogLevel::Warn,
                        format!("Ignored stale ResolveGate (gate_id={gate_id}) queued before active gate"),
                    );
                }
                _ => {}
            }
        }

        self.next_gate_id = self.next_gate_id.wrapping_add(1).max(1);
        let expected_gate_id = self.next_gate_id;
        let gate_label = operator_gate_log_label(&gate);
        let _ = self.ev_tx.send(EngineEvent::GatePending {
            gate_id: expected_gate_id,
            gate,
            // `fluke.standby()?` above is the readback evidence.
            context: self.gate_context(GateCalibrator::Fluke57xx, true),
        });
        loop {
            if self.emergency_stop.load(Ordering::SeqCst) {
                let _ = fluke.standby();
                return Err(CampaignAbort::EmergencyStop);
            }
            if let Ok(cmd) = self.cmd_rx.recv_timeout(Duration::from_millis(100)) {
                match cmd {
                    EngineCommand::ResolveGate { gate_id, decision } => {
                        if gate_id == expected_gate_id {
                            self.log(
                                LogLevel::Info,
                                format!(
                                    "Operator answered prompt #{gate_id} ({gate_label}): {}",
                                    gate_decision_log_label(decision)
                                ),
                            );
                            return Ok(decision);
                        }
                        self.log(
                            LogLevel::Warn,
                            format!(
                                "Ignored mismatched ResolveGate (got gate_id={gate_id}, expected {expected_gate_id})"
                            ),
                        );
                    }
                    EngineCommand::EmergencyStandby | EngineCommand::Shutdown => {
                        let _ = fluke.standby();
                        return Err(CampaignAbort::EmergencyStop);
                    }
                    _ => {}
                }
            }
        }
    }

    fn await_meter_only_gate(
        &mut self,
        gate: OperatorGate,
        auto_confirm: bool,
        context: GateContext,
    ) -> Result<GateDecision, CampaignAbort> {
        if auto_confirm {
            return Ok(GateDecision::Proceed);
        }
        while let Ok(stale) = self.cmd_rx.try_recv() {
            if matches!(
                stale,
                EngineCommand::EmergencyStandby | EngineCommand::Shutdown
            ) {
                return Err(CampaignAbort::EmergencyStop);
            }
        }
        self.next_gate_id = self.next_gate_id.wrapping_add(1).max(1);
        let expected_gate_id = self.next_gate_id;
        let gate_label = operator_gate_log_label(&gate);
        let _ = self.ev_tx.send(EngineEvent::GatePending {
            gate_id: expected_gate_id,
            gate,
            context,
        });
        loop {
            if self.emergency_stop.load(Ordering::SeqCst) {
                return Err(CampaignAbort::EmergencyStop);
            }
            if let Ok(cmd) = self.cmd_rx.recv_timeout(Duration::from_millis(100)) {
                match cmd {
                    EngineCommand::ResolveGate { gate_id, decision } => {
                        if gate_id == expected_gate_id {
                            self.log(
                                LogLevel::Info,
                                format!(
                                    "Operator answered prompt #{gate_id} ({gate_label}): {}",
                                    gate_decision_log_label(decision)
                                ),
                            );
                            return Ok(decision);
                        }
                        self.log(
                            LogLevel::Warn,
                            format!(
                                "Ignored mismatched ResolveGate (got gate_id={gate_id}, expected {expected_gate_id})"
                            ),
                        );
                    }
                    EngineCommand::EmergencyStandby | EngineCommand::Shutdown => {
                        return Err(CampaignAbort::EmergencyStop);
                    }
                    _ => {}
                }
            }
        }
    }

    fn run_3458a_artifact_adjustment(
        &mut self,
        meter: &mut Hp3458ADriver,
        config: &RunConfiguration,
        is_sim: bool,
    ) -> Result<String, CampaignAbort> {
        let auto_gate = is_sim && config.auto_confirm_gates_in_sim;
        let a3458 = &config.artifact_3458a;
        let sec_opt =
            (!a3458.security_code.trim().is_empty()).then_some(a3458.security_code.trim());

        self.emit_phase(
            Some(CalibrationPhase::Meter3458AArtifactCal),
            "3458A Artifact Adjustment: Identifying & backing up pre-adjustment CAL? constants...",
            0.05,
            true,
        );
        let (id, rev) = meter
            .identify_with_timeout(config.io_timeout())
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        let _ = meter.drain_errors();
        let temp_pre = meter
            .query_temp_c()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        let _ = self
            .ev_tx
            .send(EngineEvent::MeterState(meter.live_state().clone()));

        let (pre_json_path, pre_nvram_path, pre_backup) =
            vault::capture_meter_3458a_backup(meter, &config.output_dir, false, |_, _| {})
                .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        self.log(
            LogLevel::Success,
            format!(
                "Saved pre-adjustment 3458A backup ({id} REV {rev}, TEMP?={temp_pre:.2} C) -> {}",
                pre_json_path.display()
            ),
        );
        let _ = self.ev_tx.send(EngineEvent::MeterBackupSaved {
            json_path: pre_json_path,
            nvram_bin_path: pre_nvram_path,
            backup: pre_backup.clone(),
        });

        let pre_7v = meter.query_cal_constant(2, Some(1)).ok();
        let pre_40k = meter.query_cal_constant(1, Some(1)).ok();
        let pre_cal72 = meter.query_cal_constant(72, None).ok();

        let mut steps_done = 0usize;
        let mut completed_steps: Vec<&'static str> = Vec::new();
        let mut skipped_steps: Vec<&'static str> = Vec::new();
        if !a3458.cal_zero_rear {
            self.log(
                LogLevel::Warn,
                "3458A Artifact Adjustment: Rear Zero (`CAL 0` rear) is unchecked — rear terminal zero offsets will remain uncalibrated"
                    .to_string(),
            );
            skipped_steps.push("Rear CAL 0 (unchecked)");
        }

        let mut acal_completed = false;
        let step_res: Result<(), CampaignAbort> = (|| {
            if a3458.cal_zero_front {
                self.check_abort_no_stby()?;
                let grp = WiringGroup::Meter3458AZeroShort {
                    rear_terminals: false,
                };
                let (title, instructions) = describe_wiring_group(grp);
                match self.await_meter_only_gate(
                    OperatorGate::WiringChange {
                        group: grp,
                        title,
                        instructions,
                    },
                    auto_gate,
                    self.gate_context(GateCalibrator::NotUsed, false),
                )? {
                    GateDecision::AbortToStandby => return Err(CampaignAbort::GateAborted),
                    GateDecision::SkipStep => skipped_steps.push("Front CAL 0 (skipped at gate)"),
                    _ => {
                        if is_sim && auto_gate {
                            self.hub.sim_bench.lock().meter.front_terminals = true;
                        }
                        let is_front = meter
                            .query_terminals_front()
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                        if !is_front {
                            return Err(CampaignAbort::Error(
                            "Refused Front `CAL 0`: HP 3458A Front/Rear switch is set to REAR (TERM? = 2)"
                                .to_string(),
                        ));
                        }
                        self.emit_phase(
                            Some(CalibrationPhase::Meter3458AArtifactCal),
                            "Running HP 3458A Front Zero Offset Adjustment (CAL 0)...",
                            0.25,
                            true,
                        );
                        let stop_ref = &self.emergency_stop;
                        meter
                            .run_artifact_cal_zero_cancellable(sec_opt, || {
                                stop_ref.load(Ordering::SeqCst)
                            })
                            .map_err(|e| match e {
                                pandora_instruments::hp3458a::MeterError::Cancelled => {
                                    CampaignAbort::EmergencyStop
                                }
                                other => CampaignAbort::Error(other.to_string()),
                            })?;
                        steps_done += 1;
                        completed_steps.push("Front CAL 0");
                        self.log(
                            LogLevel::Success,
                            "Completed 3458A Front Zero Adjustment (CAL 0)".into(),
                        );
                    }
                }
            } else {
                skipped_steps.push("Front CAL 0 (unchecked)");
            }

            if a3458.cal_zero_rear {
                self.check_abort_no_stby()?;
                let grp = WiringGroup::Meter3458AZeroShort {
                    rear_terminals: true,
                };
                let (title, instructions) = describe_wiring_group(grp);
                match self.await_meter_only_gate(
                    OperatorGate::WiringChange {
                        group: grp,
                        title,
                        instructions,
                    },
                    auto_gate,
                    self.gate_context(GateCalibrator::NotUsed, false),
                )? {
                    GateDecision::AbortToStandby => return Err(CampaignAbort::GateAborted),
                    GateDecision::SkipStep => skipped_steps.push("Rear CAL 0 (skipped at gate)"),
                    _ => {
                        if is_sim && auto_gate {
                            self.hub.sim_bench.lock().meter.front_terminals = false;
                        }
                        let is_front = meter
                            .query_terminals_front()
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                        if is_front {
                            return Err(CampaignAbort::Error(
                            "Refused Rear `CAL 0`: HP 3458A Front/Rear switch is still set to FRONT (TERM? = 1)"
                                .to_string(),
                        ));
                        }
                        self.emit_phase(
                            Some(CalibrationPhase::Meter3458AArtifactCal),
                            "Running HP 3458A Rear Zero Offset Adjustment (CAL 0)...",
                            0.40,
                            true,
                        );
                        let stop_ref = &self.emergency_stop;
                        meter
                            .run_artifact_cal_zero_cancellable(sec_opt, || {
                                stop_ref.load(Ordering::SeqCst)
                            })
                            .map_err(|e| match e {
                                pandora_instruments::hp3458a::MeterError::Cancelled => {
                                    CampaignAbort::EmergencyStop
                                }
                                other => CampaignAbort::Error(other.to_string()),
                            })?;
                        steps_done += 1;
                        completed_steps.push("Rear CAL 0");
                        self.log(
                            LogLevel::Success,
                            "Completed 3458A Rear Zero Adjustment (CAL 0)".into(),
                        );
                    }
                }
            }

            if a3458.cal_10v_enabled {
                self.check_abort_no_stby()?;
                let grp = WiringGroup::Meter3458AArtifact10V;
                let (title, instructions) = describe_wiring_group(grp);
                match self.await_meter_only_gate(
                    OperatorGate::WiringChange {
                        group: grp,
                        title,
                        instructions,
                    },
                    auto_gate,
                    self.gate_context(GateCalibrator::NotUsed, false),
                )? {
                    GateDecision::AbortToStandby => return Err(CampaignAbort::GateAborted),
                    GateDecision::SkipStep => skipped_steps.push("10 V Gain (skipped at gate)"),
                    _ => {
                        if is_sim && auto_gate {
                            self.hub.sim_bench.lock().meter.front_terminals = true;
                        }
                        let is_front = meter
                            .query_terminals_front()
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                        if !is_front {
                            return Err(CampaignAbort::Error(
                            "Refused `CAL 10`: HP 3458A Front/Rear switch is set to REAR (TERM? = 2)"
                                .to_string(),
                        ));
                        }
                        self.emit_phase(
                            Some(CalibrationPhase::Meter3458AArtifactCal),
                            &format!(
                                "Running HP 3458A 10 V DC Gain Adjustment (CAL {:.8})...",
                                a3458.exact_10v
                            ),
                            0.60,
                            true,
                        );
                        let stop_ref = &self.emergency_stop;
                        meter
                            .run_artifact_cal_10v_cancellable(a3458.exact_10v, sec_opt, || {
                                stop_ref.load(Ordering::SeqCst)
                            })
                            .map_err(|e| match e {
                                pandora_instruments::hp3458a::MeterError::Cancelled => {
                                    CampaignAbort::EmergencyStop
                                }
                                other => CampaignAbort::Error(other.to_string()),
                            })?;
                        steps_done += 1;
                        completed_steps.push("10 V Gain");
                        self.log(
                            LogLevel::Success,
                            format!(
                                "Completed 3458A 10 V DC Adjustment (CAL {:.8})",
                                a3458.exact_10v
                            ),
                        );
                    }
                }
            } else {
                skipped_steps.push("10 V Gain (unchecked)");
            }

            if a3458.cal_10k_enabled {
                self.check_abort_no_stby()?;
                let grp = WiringGroup::Meter3458AArtifact10k;
                let (title, instructions) = describe_wiring_group(grp);
                match self.await_meter_only_gate(
                    OperatorGate::WiringChange {
                        group: grp,
                        title,
                        instructions,
                    },
                    auto_gate,
                    self.gate_context(GateCalibrator::NotUsed, false),
                )? {
                    GateDecision::AbortToStandby => return Err(CampaignAbort::GateAborted),
                    GateDecision::SkipStep => skipped_steps.push("10 kOhm Gain (skipped at gate)"),
                    _ => {
                        if is_sim && auto_gate {
                            self.hub.sim_bench.lock().meter.front_terminals = true;
                        }
                        let is_front = meter
                            .query_terminals_front()
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                        if !is_front {
                            return Err(CampaignAbort::Error(
                            "Refused `CAL 10E3`: HP 3458A Front/Rear switch is set to REAR (TERM? = 2)"
                                .to_string(),
                        ));
                        }
                        self.emit_phase(
                        Some(CalibrationPhase::Meter3458AArtifactCal),
                        &format!(
                            "Running HP 3458A 10000 Ohm Adjustment (OCOMP {}, DELAY {:.4}, CAL {:.5})...",
                            if a3458.cal_10k_ocomp_on { "ON" } else { "OFF" },
                            a3458.cal_10k_delay_secs,
                            a3458.exact_10k_ohm
                        ),
                        0.68,
                        true,
                    );
                        let stop_ref = &self.emergency_stop;
                        meter
                            .run_artifact_cal_10k_with_options_cancellable(
                                a3458.exact_10k_ohm,
                                a3458.cal_10k_ocomp_on,
                                a3458.cal_10k_delay_secs,
                                sec_opt,
                                || stop_ref.load(Ordering::SeqCst),
                            )
                            .map_err(|e| match e {
                                pandora_instruments::hp3458a::MeterError::Cancelled => {
                                    CampaignAbort::EmergencyStop
                                }
                                other => CampaignAbort::Error(other.to_string()),
                            })?;
                        steps_done += 1;
                        completed_steps.push("10000 Ohm External Reference");
                        self.log(
                        LogLevel::Success,
                        format!(
                            "Completed 3458A 10000 Ohm Adjustment (OCOMP {}, DELAY {:.4}, CAL {:.5})",
                            if a3458.cal_10k_ocomp_on { "ON" } else { "OFF" },
                            a3458.cal_10k_delay_secs,
                            a3458.exact_10k_ohm
                        ),
                    );
                    }
                }
            } else {
                skipped_steps.push("10000 Ohm External Reference (unchecked)");
            }

            // High-Frequency AC Service Calibration (`SCAL` — 03458-90017 Page 32, Lines A through H),
            // placed between 10 kOhm 4W External Reference and post-adjustment ACAL ALL.
            let mut scal_queue: Vec<(
                &'static str,
                &'static str,
                &'static str,
                &'static str,
                &'static str,
            )> = Vec::new();
            if a3458.scal_freq_1e5_enabled {
                scal_queue.push((
                    "Line A",
                    "3 V rms (3–10 V rms)",
                    "100 kHz",
                    "1E5",
                    "Frequency Adjustment (internal crystal timebase)",
                ));
            }
            if a3458.scal_10v_enabled {
                scal_queue.push((
                    "Line B",
                    "3 V rms (3–10 V rms)",
                    "100 kHz",
                    "10",
                    "10 V AC Range Low-Freq. Voltage Reference",
                ));
                scal_queue.push((
                    "Line C",
                    "3 V rms (characterized flatness setting)",
                    "2 MHz",
                    "10",
                    "10 V AC Range Time Interpolator & Flatness",
                ));
                scal_queue.push((
                    "Line D",
                    "3 V rms (characterized flatness setting)",
                    "8 MHz",
                    "10",
                    "10 V AC Range High-Freq. Flatness Adjustment",
                ));
            }
            if a3458.scal_1v_enabled {
                scal_queue.push((
                    "Line E",
                    "1 V rms (300 mV–1 V rms)",
                    "100 kHz",
                    "1",
                    "1 V AC Range Low-Freq. Voltage Reference",
                ));
                scal_queue.push((
                    "Line F",
                    "1 V rms (characterized flatness setting)",
                    "8 MHz",
                    "1",
                    "1 V AC Range High-Freq. Flatness Adjustment",
                ));
            }
            if a3458.scal_100mv_enabled {
                scal_queue.push((
                    "Line G",
                    "100 mV rms (30–100 mV rms)",
                    "100 kHz",
                    ".1",
                    "100 mV AC Range Low-Freq. Voltage Reference",
                ));
                scal_queue.push((
                    "Line H",
                    "100 mV rms (characterized flatness setting)",
                    "8 MHz",
                    ".1",
                    "100 mV AC Range High-Freq. Flatness Adjustment",
                ));
            }
            let scal_total = scal_queue.len();
            for (s_idx, (line, amp, freq, scal_val, desc)) in scal_queue.into_iter().enumerate() {
                self.check_abort_no_stby()?;
                let grp = WiringGroup::Meter3458AAcScal;
                let title = format!(
                "3458A AC Service Cal {line} ({}/{scal_total}): {desc} — Apply {amp} @ {freq} -> SCAL {scal_val}",
                s_idx + 1
            );
                let instructions = format!(
                "Reference: HP 3458A Calibration Manual 03458-90017, Chapter 3, Page 32 ({line}).\n\
                 1. Verify HP 3458A Front/Rear switch is set to FRONT and GUARD switch is set to TO LO.\n\
                 2. Connect your RF Synthesizer through a short 50 Ohm BNC cable + 50 Ohm resistive load + BNC-to-banana adapter to HP 3458A Front INPUT HI and INPUT LO.\n\
                 3. Set Synthesizer output to: {amp} sinewave at {freq} (using the flatness-characterized voltage recorded with thermal converters per 03458-90017 pp. 28-30).\n\
                 4. Click Proceed to execute `SCAL {scal_val}` (timeout: 15 s)."
            );
                match self.await_meter_only_gate(
                    OperatorGate::WiringChange {
                        group: grp,
                        title,
                        instructions,
                    },
                    auto_gate,
                    self.gate_context(GateCalibrator::NotUsed, false),
                )? {
                    GateDecision::AbortToStandby => return Err(CampaignAbort::GateAborted),
                    GateDecision::SkipStep => {
                        skipped_steps.push(line);
                    }
                    _ => {
                        if is_sim && auto_gate {
                            self.hub.sim_bench.lock().meter.front_terminals = true;
                        }
                        let is_front = meter
                            .query_terminals_front()
                            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
                        if !is_front {
                            return Err(CampaignAbort::Error(format!(
                            "Refused `SCAL {scal_val}` ({line}): HP 3458A Front/Rear switch is set to REAR (TERM? = 2)"
                        )));
                        }
                        let frac = 0.72 + 0.14 * ((s_idx + 1) as f32 / scal_total.max(1) as f32);
                        self.emit_phase(
                        Some(CalibrationPhase::Meter3458AArtifactCal),
                        &format!("Running HP 3458A AC Service Cal {line} (SCAL {scal_val}: {amp} @ {freq})..."),
                        frac,
                        true,
                    );
                        let stop_ref = &self.emergency_stop;
                        meter
                            .run_artifact_scal_cancellable(scal_val, sec_opt, || {
                                stop_ref.load(Ordering::SeqCst)
                            })
                            .map_err(|e| match e {
                                pandora_instruments::hp3458a::MeterError::Cancelled => {
                                    CampaignAbort::EmergencyStop
                                }
                                other => CampaignAbort::Error(other.to_string()),
                            })?;
                        steps_done += 1;
                        completed_steps.push(line);
                        self.log(
                        LogLevel::Success,
                        format!(
                            "Completed 3458A AC Service Cal {line}: SCAL {scal_val} ({amp} @ {freq} — {desc})"
                        ),
                    );
                    }
                }
            }

            if a3458.run_acal_all_after && steps_done > 0 {
                self.check_abort_no_stby()?;
                let grp = WiringGroup::OpenTerminals;
                // The shared open-terminals text names calibrator posts; no calibrator is in this run.
                let (title, _) = describe_wiring_group(grp);
                let instructions = "1. Disconnect all test leads and standards from the HP 3458A input terminals.\n2. Allow thermal EMF stabilization before proceeding with `ACAL ALL`.".to_string();
                match self.await_meter_only_gate(
                    OperatorGate::WiringChange {
                        group: grp,
                        title,
                        instructions,
                    },
                    auto_gate,
                    self.gate_context(GateCalibrator::NotUsed, false),
                )? {
                    GateDecision::AbortToStandby => {
                        return Err(CampaignAbort::GateAborted);
                    }
                    GateDecision::SkipStep => {
                        skipped_steps.push("Post-Adj ACAL ALL (skipped at gate)");
                    }
                    GateDecision::Proceed
                    | GateDecision::ProceedWithHarness(_)
                    | GateDecision::RunAcalThenProceed => {
                        self.emit_phase(
                            Some(CalibrationPhase::Meter3458AArtifactCal),
                            "Running post-adjustment HP 3458A ACAL ALL...",
                            0.90,
                            true,
                        );
                        let stop_ref = &self.emergency_stop;
                        meter
                            .run_acal_cancellable(AcalKind::All, || stop_ref.load(Ordering::SeqCst))
                            .map_err(|e| match e {
                                pandora_instruments::hp3458a::MeterError::Cancelled => {
                                    CampaignAbort::EmergencyStop
                                }
                                other => CampaignAbort::Error(other.to_string()),
                            })?;
                        completed_steps.push("Post-Adj ACAL ALL");
                        acal_completed = true;
                    }
                }
            }

            if !a3458.calstr_stamp.trim().is_empty()
                && steps_done > 0
                && (!a3458.run_acal_all_after || acal_completed)
            {
                meter
                    .write_calstr(a3458.calstr_stamp.trim(), sec_opt)
                    .map_err(|e| CampaignAbort::Error(e.to_string()))?;
            }
            Ok(())
        })();

        if let Err(abort) = step_res {
            if !completed_steps.is_empty() {
                let partial_list = completed_steps.join(", ");
                self.log(
                    LogLevel::Warn,
                    format!(
                        "3458A Artifact Adjustment stopped mid-sequence after writing [{partial_list}]; capturing best-effort post-partial-adjustment backup."
                    ),
                );
                if let Ok((post_json_path, post_nvram_path, post_backup)) =
                    vault::capture_meter_3458a_backup(meter, &config.output_dir, false, |_, _| {})
                {
                    let _ = self.ev_tx.send(EngineEvent::MeterBackupSaved {
                        json_path: post_json_path,
                        nvram_bin_path: post_nvram_path,
                        backup: post_backup,
                    });
                }
                return Err(match abort {
                    CampaignAbort::Error(msg) => CampaignAbort::Error(format!(
                        "{msg} (already written to 3458A NVRAM: [{partial_list}])"
                    )),
                    other => other,
                });
            }
            return Err(abort);
        }

        let post_7v = meter.query_cal_constant(2, Some(1)).ok();
        let post_40k = meter.query_cal_constant(1, Some(1)).ok();
        let post_cal72 = meter.query_cal_constant(72, None).ok();
        let _ = meter.query_temp_c();
        let _ = self
            .ev_tx
            .send(EngineEvent::MeterState(meter.live_state().clone()));

        if let (Some(b), Some(a)) = (pre_7v, post_7v) {
            let shift_ppm = ((a - b) / b) * 1e6;
            self.log(
                LogLevel::Info,
                format!("3458A CAL? 2,1 (7V LTZ1000 Ref): {b:.8} -> {a:.8} ({shift_ppm:+.2} ppm)"),
            );
        }
        if let (Some(b), Some(a)) = (pre_40k, post_40k) {
            let shift_ppm = ((a - b) / b) * 1e6;
            self.log(
                LogLevel::Info,
                format!("3458A CAL? 1,1 (40 kOhm Ref): {b:.5} -> {a:.5} ({shift_ppm:+.2} ppm)"),
            );
        }
        if let (Some(b), Some(a)) = (pre_cal72, post_cal72) {
            let shift_ppm = ((a - b) / b) * 1e6;
            self.log(
                LogLevel::Info,
                format!("3458A CAL? 72 (10 V DCV Gain): {b:.8} -> {a:.8} ({shift_ppm:+.2} ppm)"),
            );
        }

        if let Ok((post_json_path, post_nvram_path, post_backup)) =
            vault::capture_meter_3458a_backup(meter, &config.output_dir, false, |_, _| {})
        {
            let mut rows = Vec::new();
            let mut changed_count = 0usize;
            for (&k, &after_v) in &post_backup.constants {
                let before_v = pre_backup.constants.get(&k).copied();
                let abs_delta = before_v.map(|bv| after_v - bv);
                let ppm_delta = before_v.and_then(|bv| {
                    if bv.abs() > 1e-15 {
                        Some(((after_v - bv) / bv) * 1e6)
                    } else {
                        None
                    }
                });
                let changed = abs_delta.is_some_and(|d| d.abs() > 1e-12);
                if changed {
                    changed_count += 1;
                }
                rows.push(crate::ConstantDiffRow {
                    id: Some(k),
                    name: format!("CAL? {k}"),
                    category: crate::ConstantCategory::ExternalArtifactRef,
                    left_value: Some(after_v),
                    right_value: before_v,
                    abs_delta,
                    ppm_delta,
                    changed,
                });
            }
            let _ = self.ev_tx.send(EngineEvent::MeterBackupSaved {
                json_path: post_json_path,
                nvram_bin_path: post_nvram_path,
                backup: post_backup,
            });
            let _ = self
                .ev_tx
                .send(EngineEvent::VaultDiffReady(crate::VaultComparison {
                    left_label: format!("3458A Post-Adj ({id})"),
                    right_label: format!("3458A Pre-Adj ({id})"),
                    total_compared: rows.len(),
                    changed_count,
                    rows,
                }));
        }

        let done_str = if completed_steps.is_empty() {
            "none".to_string()
        } else {
            completed_steps.join(", ")
        };
        let skip_str = if skipped_steps.is_empty() {
            "none".to_string()
        } else {
            skipped_steps.join(", ")
        };
        Ok(format!(
            "3458A Artifact Adjustment completed ({steps_done} executed: [{done_str}]; skipped: [{skip_str}] on {id})"
        ))
    }

    fn require_wiring(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: Option<&mut PrimaryDmmSession>,
        group: WiringGroup,
        is_both_sim: bool,
        auto_confirm: bool,
    ) -> Result<GateDecision, CampaignAbort> {
        self.require_wiring_with_func_hint(fluke, meter, group, None, is_both_sim, auto_confirm)
    }

    fn require_wiring_with_func_hint(
        &mut self,
        fluke: &mut Fluke5700Driver,
        mut meter: Option<&mut PrimaryDmmSession>,
        group: WiringGroup,
        func_hint: Option<&str>,
        is_both_sim: bool,
        auto_confirm: bool,
    ) -> Result<GateDecision, CampaignAbort> {
        if self.skipped_wiring_group == Some(group) {
            return Ok(GateDecision::SkipStep);
        }
        if self.skipped_wiring_group.is_some_and(|g| g != group) {
            self.skipped_wiring_group = None;
        }
        let eff_req = if group.is_selectable_dmm_harness_group() {
            group.for_harness_mode(self.active_campaign_harness)
        } else {
            group
        };
        if self.active_wiring != Some(group) && self.active_wiring != Some(eff_req) {
            let (title, instructions) = describe_wiring_group_for_function(group, func_hint);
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
            if res == GateDecision::SkipStep {
                self.skipped_wiring_group = Some(group);
                return Ok(GateDecision::SkipStep);
            }
            let eff_group = match res {
                GateDecision::Proceed => group,
                GateDecision::ProceedWithHarness(chosen_mode) => {
                    self.active_campaign_harness = chosen_mode;
                    self.last_config.cable_harness = chosen_mode;
                    let mapped = group.for_harness_mode(chosen_mode);
                    self.log(
                        LogLevel::Info,
                        format!("Confirmed lead harness at gate: {}", chosen_mode.label()),
                    );
                    mapped
                }
                other => return Ok(other),
            };

            // Reset per-wiring continuity proofs whenever physical lead topology changes.
            self.hv_continuity_verified_for_wiring = false;
            self.shunt_continuity_verified_for_wiring = false;

            // Update SimBench physical lead state when auto-confirming on the virtual bench.
            if is_both_sim && auto_confirm {
                let mut sb = self.hub.sim_bench.lock();
                sb.sense_leads_open = matches!(
                    eff_group,
                    WiringGroup::DmmHighVoltage2WireLeads
                        | WiringGroup::DmmHighResistance2WGuarded
                        | WiringGroup::DmmCurrentLeads {
                            external_shunt_ohms: Some(_)
                        }
                );
                sb.external_shunt_ohms = match eff_group {
                    WiringGroup::DmmCurrentLeads {
                        external_shunt_ohms,
                    } => external_shunt_ohms,
                    _ => None,
                };
            }

            // Re-verify HP 3458A Front/Rear terminal switch on every DMM lead change.
            if !matches!(
                eff_group,
                WiringGroup::OpenTerminals
                    | WiringGroup::Artifact10V { .. }
                    | WiringGroup::ArtifactResistance4W { .. }
                    | WiringGroup::Extended5790AAcv { .. }
            ) {
                if let Some(m) = meter.as_deref_mut() {
                    let dmm_lbl = m.kind().label();
                    if let Some(is_front) = m.query_terminals_front().map_err(|e| {
                        CampaignAbort::Error(format!("{dmm_lbl} terminal check failed: {e}"))
                    })? {
                        if !is_front {
                            let _ = fluke.standby();
                            return Err(CampaignAbort::Error(format!(
                                "{dmm_lbl} Front/Rear switch is set to REAR; switch to FRONT before proceeding"
                            )));
                        }
                    }
                }
            }

            // Measured electrical open-sense proof BEFORE allowing `> 200 V pk` 2-wire HV energization!
            if eff_group == WiringGroup::DmmHighVoltage2WireLeads {
                if let Some(m) = meter {
                    self.verify_hv_2w_sense_leads_open(
                        fluke,
                        m,
                        is_both_sim && self.last_config.sim_fast_settle,
                    )?;
                }
            }

            self.active_wiring = Some(eff_group);
            Ok(GateDecision::Proceed)
        } else {
            Ok(GateDecision::Proceed)
        }
    }

    /// Passive `10 kOhm` 2W vs 4W electrical interlock proving BOTH:
    /// 1. `INPUT HI/LO` 2-wire HV leads are connected (`OHM 10000` reads `8..12 kOhm`), AND
    /// 2. `HI/LO SENSE` leads (rated `<= 200 V pk`) are physically unplugged (`OHMF 10000` overloads).
    fn verify_hv_2w_sense_leads_open(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut PrimaryDmmSession,
        fast_sim: bool,
    ) -> Result<(), CampaignAbort> {
        fluke
            .standby()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        fluke
            .program_and_verify_output(
                CalFunction::Resistance2W,
                10_000.0,
                0.0,
                false,
                false,
                false,
            )
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        fluke
            .operate()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;

        let probe_wait = if fast_sim { 0.01 } else { 0.4 };
        self.wait_with_countdown_and_abort(
            fluke,
            "10 kOhm 2W/4W HV sense-lead interlock",
            probe_wait,
        )?;

        // 1. Verify 2-wire INPUT HI/LO continuity (~10 kOhm).
        meter
            .configure_measurement_with_freq(CalFunction::Resistance2W, 10_000.0, None)
            .map_err(|e| {
                let _ = fluke.standby();
                CampaignAbort::Error(e.to_string())
            })?;
        let stop_ref = &self.emergency_stop;
        let r2w = meter.read_burst_streaming_cancellable(
            1,
            1.0,
            || stop_ref.load(Ordering::SeqCst),
            |_, _, _| std::ops::ControlFlow::Continue(()),
        );
        let r2w_val = match r2w {
            Ok(v) if !v.is_empty() => v[0],
            Err(PrimaryDmmReadError::Cancelled) => {
                let _ = fluke.standby();
                return Err(CampaignAbort::EmergencyStop);
            }
            other => {
                let _ = fluke.standby();
                return Err(CampaignAbort::Error(format!(
                    "HV 2-wire continuity interlock failed (2W 10 kOhm read error: {other:?})"
                )));
            }
        };
        if !(8_000.0..=12_000.0).contains(&r2w_val) {
            let _ = fluke.standby();
            return Err(CampaignAbort::Error(format!(
                "HV 2-wire continuity interlock failed: 2W 10 kOhm read {r2w_val:.1} Ohm (expected 8,000..12,000 Ohm); verify INPUT HI/LO leads"
            )));
        }

        // 2. Verify 4-wire HI/LO SENSE leads are physically unplugged (`OHMF 10000` must overload).
        meter
            .configure_measurement_with_freq(CalFunction::Resistance4W, 10_000.0, None)
            .map_err(|e| {
                let _ = fluke.standby();
                CampaignAbort::Error(e.to_string())
            })?;
        let stop_ref = &self.emergency_stop;
        let r4w = meter.read_burst_streaming_cancellable(
            1,
            1.0,
            || stop_ref.load(Ordering::SeqCst),
            |_, _, _| std::ops::ControlFlow::Continue(()),
        );
        let _ = fluke.standby();

        match r4w {
            Err(PrimaryDmmReadError::Overload) => {
                self.log(
                    LogLevel::Success,
                    format!(
                        "HV 2-wire sense-lead interlock PASSED: 2W={r2w_val:.1} Ohm, 4W OHMF=OPEN/OVLD (HI/LO SENSE unplugged)"
                    ),
                );
                Ok(())
            }
            Ok(v) if !v.is_empty() && v[0].abs() >= 1.0e9 => {
                self.log(
                    LogLevel::Success,
                    format!(
                        "HV 2-wire sense-lead interlock PASSED: 2W={r2w_val:.1} Ohm, 4W OHMF=OPEN (HI/LO SENSE unplugged)"
                    ),
                );
                Ok(())
            }
            Err(PrimaryDmmReadError::Cancelled) => {
                Err(CampaignAbort::EmergencyStop)
            }
            Ok(v) if !v.is_empty() => Err(CampaignAbort::Error(format!(
                "SAFETY INTERLOCK TRIPPED: HP 3458A HI/LO SENSE leads appear STILL CONNECTED (4W OHMF 10 kOhm read {:.1} Ohm instead of open/overload)! Unplug SENSE leads (rated <=200 V pk) before applying >200 V.",
                v[0]
            ))),
            other => Err(CampaignAbort::Error(format!(
                "HV 2-wire sense-lead interlock inconclusive ({other:?}); unplug HI/LO SENSE leads and retry"
            ))),
        }
    }

    /// Low-voltage (`10 V DC`) continuity check executed once per wiring setup before applying `> 100 V`.
    fn verify_low_voltage_hv_continuity(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut PrimaryDmmSession,
        expected_divider_ratio: f64,
        fast_sim: bool,
    ) -> Result<(), CampaignAbort> {
        let expected_v = 10.0 / expected_divider_ratio.max(1.0);
        fluke
            .standby()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        meter
            .configure_measurement_with_freq(CalFunction::DcVolts, expected_v.max(0.1), None)
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        fluke
            .program_and_verify_output(CalFunction::DcVolts, 10.0, 0.0, false, false, false)
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        fluke
            .operate()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;

        let probe_wait = if fast_sim { 0.02 } else { 0.8 };
        self.wait_with_countdown_and_abort(fluke, "10 V pre-HV continuity check", probe_wait)?;

        let stop_ref = &self.emergency_stop;
        let rd = meter.read_burst_streaming_cancellable(
            1,
            1.0,
            || stop_ref.load(Ordering::SeqCst),
            |_, _, _| std::ops::ControlFlow::Continue(()),
        );
        let _ = fluke.standby();

        let v_meas = match rd {
            Ok(v) if !v.is_empty() => v[0],
            Err(PrimaryDmmReadError::Cancelled) => {
                return Err(CampaignAbort::EmergencyStop);
            }
            other => {
                return Err(CampaignAbort::Error(format!(
                    "Refused HV >100 V step: 10 V pre-HV continuity check failed ({other:?})"
                )));
            }
        };
        let tol = (expected_v.abs() * 0.05).max(0.02);
        if (v_meas - expected_v).abs() > tol {
            return Err(CampaignAbort::Error(format!(
                "Refused HV >100 V step: 10 V pre-HV continuity check read {v_meas:.5} V (expected {expected_v:.5} V ±{tol:.3} V); check leads/divider before energizing HV"
            )));
        }
        Ok(())
    }

    /// Low-current (`0.1 A DC`) shunt burden check executed before applying `> 1.05 A` through an external shunt.
    fn verify_external_shunt_continuity(
        &mut self,
        fluke: &mut Fluke5700Driver,
        meter: &mut PrimaryDmmSession,
        r_shunt: f64,
        cur_post_aux: bool,
        fast_sim: bool,
    ) -> Result<(), CampaignAbort> {
        let test_amps = 0.1;
        let expected_v = test_amps * r_shunt;
        fluke
            .standby()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        meter
            .configure_measurement_with_freq(CalFunction::DcVolts, expected_v.max(0.1), None)
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        fluke
            .program_and_verify_output(
                CalFunction::DcCurrent,
                test_amps,
                0.0,
                false,
                cur_post_aux,
                false,
            )
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        fluke
            .operate()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;

        let probe_wait = if fast_sim { 0.02 } else { 0.8 };
        self.wait_with_countdown_and_abort(fluke, "0.1 A shunt continuity check", probe_wait)?;

        let stop_ref = &self.emergency_stop;
        let rd = meter.read_burst_streaming_cancellable(
            1,
            1.0,
            || stop_ref.load(Ordering::SeqCst),
            |_, _, _| std::ops::ControlFlow::Continue(()),
        );
        let _ = fluke.standby();

        let v_meas = match rd {
            Ok(v) if !v.is_empty() => v[0],
            Err(PrimaryDmmReadError::Cancelled) => {
                return Err(CampaignAbort::EmergencyStop);
            }
            other => {
                return Err(CampaignAbort::Error(format!(
                    "Refused high-current >1.05 A step: 0.1 A external shunt check failed ({other:?})"
                )));
            }
        };
        let tol = (expected_v.abs() * 0.15).max(0.002);
        if (v_meas - expected_v).abs() > tol {
            return Err(CampaignAbort::Error(format!(
                "Refused high-current >1.05 A step: 0.1 A across {r_shunt} Ohm shunt read {v_meas:.6} V (expected {expected_v:.6} V ±{tol:.4} V); verify shunt wiring before energizing high current"
            )));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_manual_bus_command(
        &mut self,
        request_id: u64,
        endpoint: EndpointConfig,
        label: String,
        is_3458a: bool,
        op: ManualBusOp,
        payload: String,
        gate_mode: WriteGateMode,
    ) {
        let bus_target = endpoint.format_bus_target(&label, is_3458a);
        let reply_label = format!("{} [{}]", label.trim(), endpoint.bus_summary());
        if is_3458a
            && matches!(op, ManualBusOp::Write | ManualBusOp::Query)
            && payload.to_ascii_uppercase().contains("*IDN?")
        {
            let msg = "Refused `*IDN?` to HP 3458A (HPL instrument; use `ID?` instead)".to_string();
            self.log(LogLevel::Warn, msg.clone());
            let _ = self.ev_tx.send(EngineEvent::ManualQueryReply {
                request_id,
                target: reply_label,
                query: payload,
                reply: Err(msg),
            });
            return;
        }

        let bus_lock = self.hub.bus_lock_for(&endpoint);
        let _bus_guard = bus_lock.lock();
        let io_timeout = Duration::from_secs(8);
        let display_cmd = match op {
            ManualBusOp::Write => format!("WRITE: {}", payload.trim()),
            ManualBusOp::Read => "READ (to EOI)".to_string(),
            ManualBusOp::Query => payload.trim().to_string(),
        };

        let reply = match self.hub.open_session_with_timeout(
            &bus_target,
            endpoint.clone(),
            gate_mode,
            io_timeout,
        ) {
            Ok(mut sess) => {
                let q_trimmed = payload.trim();
                match op {
                    ManualBusOp::Write => sess
                        .write(q_trimmed, io_timeout)
                        .map(|()| format!("OK (wrote `{q_trimmed}`)"))
                        .map_err(|e| e.to_string()),
                    ManualBusOp::Read => sess
                        .read_to_eoi(io_timeout)
                        .map(|s| s.trim().to_string())
                        .map_err(|e| e.to_string()),
                    ManualBusOp::Query => {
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
                }
            }
            Err(e) => {
                let err_s = e.to_string();
                self.hub.monitor.broadcast(pandora_transport::BusEvent {
                    seq: 0,
                    timestamp: Utc::now(),
                    backend: endpoint.bus_summary(),
                    target: bus_target.clone(),
                    direction: pandora_transport::BusDirection::Error,
                    payload: format!("open session failed for `{display_cmd}`: {err_s}"),
                    eoi: false,
                    stb: None,
                    elapsed_us: 0,
                });
                Err(err_s)
            }
        };
        if let Err(ref err_s) = reply {
            self.log(
                LogLevel::Warn,
                format!("Manual bus command `{display_cmd}` to {reply_label} failed: {err_s}"),
            );
        }
        let _ = self.ev_tx.send(EngineEvent::ManualQueryReply {
            request_id,
            target: reply_label,
            query: display_cmd,
            reply,
        });
    }

    fn refresh_env_reading(&mut self, env_cfg: &EnvSensorConfig, simulated: bool) {
        let lab_sensors = &self.last_config.lab_config.sensors;
        if lab_sensors.topology != pandora_environmentals::SensorTopology::Disabled {
            match pandora_environmentals::poll_lab_sensors_monitored(
                lab_sensors,
                Some(&self.hub.monitor),
                simulated,
            ) {
                Ok(r) => {
                    if let (Some(t), Some(rh)) = (r.temp_c, r.rh_pct) {
                        self.latest_env = Some((t, rh, r.pressure_hpa));
                        self.latest_env_read_at = Some(Utc::now());
                    } else if let Some(t) = r.temp_c {
                        self.latest_env = Some((t, f64::NAN, r.pressure_hpa));
                        self.latest_env_read_at = Some(Utc::now());
                    }
                    return;
                }
                Err(e) => {
                    if self.latest_env.is_none() {
                        self.log(
                            LogLevel::Warn,
                            format!("Lab environmental sensor read warning: {e}"),
                        );
                    }
                    return;
                }
            }
        }
        if !env_cfg.enabled {
            self.latest_env = None;
            self.latest_env_read_at = None;
            return;
        }
        let cfg = ThpSensorConfig {
            enabled: true,
            host: env_cfg.host.clone(),
            port: env_cfg.port,
            timeout_ms: 1500,
        };
        match poll_thp_reading_monitored(&cfg, Some(&self.hub.monitor), simulated) {
            Ok(r) => {
                self.latest_env = Some((r.temp_c, r.rh_pct, r.pressure_hpa));
                self.latest_env_read_at = Some(Utc::now());
            }
            Err(e) => {
                if self.latest_env.is_none() {
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "LAN THP sensor ({}:{}) read warning: {e}",
                            env_cfg.host, env_cfg.port
                        ),
                    );
                }
            }
        }
    }

    fn execute_linearity_sweep(
        &mut self,
        config: &RunConfiguration,
        sweep: &LinearitySweepConfig,
    ) -> Result<Vec<LinearityPointRecord>, (Vec<LinearityPointRecord>, String)> {
        let use_5790a = sweep.ref_meter == LinearityRefMeter::Fluke5790A;
        let meter_is_sim = if use_5790a {
            config
                .meter_5790a_endpoint
                .as_ref()
                .is_some_and(|ep| matches!(ep, EndpointConfig::Simulated { .. }))
        } else {
            matches!(config.meter_endpoint, EndpointConfig::Simulated { .. })
        };
        let is_both_sim =
            matches!(config.calibrator_endpoint, EndpointConfig::Simulated { .. }) && meter_is_sim;
        let tmo = config.io_timeout();
        let fs = sweep.full_scale_value.abs().max(1e-9);
        let func_up = sweep.function.trim().to_ascii_uppercase();
        let max_pct_abs_hv = sweep.start_pct_fs.abs().max(sweep.stop_pct_fs.abs());
        let max_setpoint_hv = (max_pct_abs_hv / 100.0) * fs;
        let needs_hv = (func_up == "DCV" || func_up == "ACV") && max_setpoint_hv.max(fs) > 100.0;
        if needs_hv && !config.allow_hv_above_100v {
            return Err((
                Vec::new(),
                "Linearity sweep full-scale > 100 V requires HV >100 V safety unlock".to_string(),
            ));
        }
        if use_5790a && (func_up == "OHM" || func_up == "OHM2W" || func_up == "RES2W") {
            return Err((
                Vec::new(),
                "Fluke 5790A cannot measure resistance; select HP 3458A for OHM linearity"
                    .to_string(),
            ));
        }

        let cal_tgt = config
            .calibrator_endpoint
            .format_bus_target(config.calibrator_family.short_label(), false);
        let gate = WriteGateMode::VerificationOutput {
            allow_hv_above_100v: config.allow_hv_above_100v,
        };

        let mut cal_sess = self
            .hub
            .open_session_with_timeout(&cal_tgt, config.calibrator_endpoint.clone(), gate, tmo)
            .map_err(|e| (Vec::new(), format!("Calibrator open failed: {e}")))?;

        let cal_func = match func_up.as_str() {
            "ACV" => CalFunction::AcVolts,
            "DCI" => CalFunction::DcCurrent,
            "ACI" => CalFunction::AcCurrent,
            "OHM" => CalFunction::Resistance4W,
            "OHM2W" | "RES2W" => CalFunction::Resistance2W,
            _ => CalFunction::DcVolts,
        };
        let freq_opt = (sweep.freq_hz > 0.0).then_some(sweep.freq_hz);
        let max_pct_abs = sweep
            .start_pct_fs
            .abs()
            .max(sweep.stop_pct_fs.abs())
            .max(100.0);
        let max_sweep_setpoint = (max_pct_abs / 100.0) * sweep.full_scale_value.abs();

        let mut meter_3458: Option<PrimaryDmmSession> = None;
        let mut meter_5790: Option<pandora_instruments::Fluke5790ADriver> = None;
        let a40b_r = if use_5790a && (func_up == "ACI" || func_up == "DCI") {
            Some(
                config
                    .a40b_shunt_resistance_override_ohms
                    .or(config.external_shunt_ohms)
                    .unwrap_or_else(|| {
                        pandora_instruments::fluke5790a::default_a40b_shunt_ohms_for_current(
                            max_sweep_setpoint,
                        )
                    }),
            )
        } else {
            None
        };
        if is_both_sim && use_5790a {
            self.hub.sim_bench.lock().external_shunt_ohms = a40b_r;
        }

        let mut park_cfg = config.clone();
        park_cfg.meter_5790a_input = sweep.meter_5790a_input;
        let eff_5790_hires = sweep.meter_5790a_hires && config.meter_5790a_hires;
        let eff_5790_dfilt_mode =
            if sweep.meter_5790a_dfilt_mode != crate::protocol::Meter5790ADfiltMode::Auto {
                sweep.meter_5790a_dfilt_mode
            } else {
                config.meter_5790a_dfilt_mode
            };
        let eff_5790_dfilt_restart =
            if sweep.meter_5790a_dfilt_restart != crate::protocol::Meter5790ADfiltRestart::Auto {
                sweep.meter_5790a_dfilt_restart
            } else {
                config.meter_5790a_dfilt_restart
            };

        if use_5790a {
            let mut drv5790 = self
                .open_and_init_5790a(&park_cfg, Some(&sweep.pre_run_5790a_cmds), gate)
                .map_err(|msg| (Vec::new(), msg))?;
            let expected_v = match a40b_r {
                Some(rs) => max_sweep_setpoint * rs,
                None => max_sweep_setpoint,
            };
            let inp = sweep.meter_5790a_input.to_driver_input();
            let is_dc_5790 = func_up == "DCV" || func_up == "DCI" || sweep.freq_hz <= 0.0;
            if let Err(e) = drv5790.configure_measurement_with_options(
                inp,
                expected_v.abs().max(FLUKE_5790A_MIN_MEASURABLE_V),
                if is_dc_5790 { 0.0 } else { sweep.freq_hz },
                sweep.dmm_range_override,
                sweep.meter_5790a_ext_guard,
                eff_5790_hires,
                eff_5790_dfilt_mode.as_option_str(),
                eff_5790_dfilt_restart.as_option_str(),
            ) {
                let msg = format!("Fluke 5790A configure failed: {e}");
                self.emit_5790a_fault(msg.clone());
                self.emergency_reset_and_park_5790a(&park_cfg, Some(&mut drv5790));
                return Err((Vec::new(), msg));
            }
            if let Some(ref st5) = drv5790.live_state {
                let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
            }
            meter_5790 = Some(drv5790);
        } else {
            if !config.meter_3458a_enabled {
                return Err((
                    Vec::new(),
                    "HP 3458A is disabled in 1. Bench Connection; enable HP 3458A or switch Linearity Reference Meter to Fluke 5790A"
                        .to_string(),
                ));
            }
            let dmm_lbl = config.primary_dmm.label();
            let dmm_tgt = config
                .meter_endpoint
                .format_bus_target(config.primary_dmm.short_label(), true);
            let sess = self
                .hub
                .open_session_with_timeout(&dmm_tgt, config.meter_endpoint.clone(), gate, tmo)
                .map_err(|e| (Vec::new(), format!("{dmm_lbl} open failed: {e}")))?;
            let mut meter = PrimaryDmmSession::new(sess, config, tmo);
            self.meter_blank_display_flag
                .store(config.meter_3458a_blank_display, Ordering::SeqCst);
            meter
                .initialize_for_metrology(sweep.nplc)
                .map_err(|e| (Vec::new(), format!("{dmm_lbl} init failed: {e}")))?;
            for line in config
                .pre_run_meter_cmds
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                meter.write_raw(line, tmo).map_err(|e| {
                    (
                        Vec::new(),
                        format!("Pre-run {dmm_lbl} command `{line}` failed: {e}"),
                    )
                })?;
            }
            if self.meter_blank_display_flag.load(Ordering::SeqCst) {
                let _ = meter.set_display_blank(true);
            } else if let Some(m3458) = meter.as_3458a_mut() {
                let _ = m3458.query_display_state();
            }

            match sweep.pre_acal {
                crate::protocol::LinearityPreAcal::Off => {}
                crate::protocol::LinearityPreAcal::Dcv => {
                    if let Some(m3458) = meter.as_3458a_mut() {
                        self.emit_phase(None, "Primary 3458A: Running ACAL DCV...", 0.02, true);
                        let stop_ref = &self.emergency_stop;
                        m3458
                            .run_acal_cancellable(AcalKind::DcVolts, || {
                                stop_ref.load(Ordering::SeqCst)
                            })
                            .map_err(|e| {
                                (Vec::new(), format!("Primary 3458A ACAL DCV failed: {e}"))
                            })?;
                    }
                }
                crate::protocol::LinearityPreAcal::All => {
                    if let Some(m3458) = meter.as_3458a_mut() {
                        self.emit_phase(None, "Primary 3458A: Running ACAL ALL...", 0.02, true);
                        let stop_ref = &self.emergency_stop;
                        m3458
                            .run_acal_cancellable(AcalKind::All, || stop_ref.load(Ordering::SeqCst))
                            .map_err(|e| {
                                (Vec::new(), format!("Primary 3458A ACAL ALL failed: {e}"))
                            })?;
                    }
                }
            }
            meter
                .configure_measurement_with_range(
                    cal_func,
                    max_sweep_setpoint,
                    sweep.dmm_range_override,
                    freq_opt,
                    Some(sweep.nplc),
                )
                .map_err(|e| {
                    (
                        Vec::new(),
                        format!("{} range configure failed: {e}", meter.kind().label()),
                    )
                })?;
            let _ = meter.query_temp_c();
            meter.emit_live_state(&self.ev_tx);
            meter_3458 = Some(meter);
        }

        // Open and configure up to 7 auxiliary 3458A meters for multi-meter INL comparison
        let mut aux_drivers: Vec<(String, f64, Hp3458ADriver)> = Vec::new();
        for aux_cfg in sweep.aux_meters.iter().filter(|a| a.enabled).take(7) {
            let aux_tgt = aux_cfg.endpoint.format_bus_target(&aux_cfg.label, true);
            let aux_sess = self
                .hub
                .open_session_with_timeout(
                    &aux_tgt,
                    aux_cfg.endpoint.clone(),
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: config.allow_hv_above_100v,
                    },
                    tmo,
                )
                .map_err(|e| {
                    (
                        Vec::new(),
                        format!("Aux meter `{}` connect failed: {e}", aux_cfg.label),
                    )
                })?;
            let mut aux_dmm = Hp3458ADriver::new(aux_sess).with_io_timeout(tmo);
            let aux_nplc = aux_cfg.nplc.clamp(0.01, 1000.0);
            aux_dmm
                .identify()
                .and_then(|_| aux_dmm.initialize_for_metrology(aux_nplc))
                .map_err(|e| {
                    (
                        Vec::new(),
                        format!("Aux meter `{}` init failed: {e}", aux_cfg.label),
                    )
                })?;
            match aux_cfg.pre_acal {
                crate::protocol::LinearityPreAcal::Off => {}
                crate::protocol::LinearityPreAcal::Dcv => {
                    self.emit_phase(
                        None,
                        &format!("{}: Running ACAL DCV...", aux_cfg.label),
                        0.04,
                        true,
                    );
                    let stop_ref = &self.emergency_stop;
                    aux_dmm
                        .run_acal_cancellable(AcalKind::DcVolts, || stop_ref.load(Ordering::SeqCst))
                        .map_err(|e| {
                            (
                                Vec::new(),
                                format!("Aux meter `{}` ACAL DCV failed: {e}", aux_cfg.label),
                            )
                        })?;
                }
                crate::protocol::LinearityPreAcal::All => {
                    self.emit_phase(
                        None,
                        &format!("{}: Running ACAL ALL...", aux_cfg.label),
                        0.04,
                        true,
                    );
                    let stop_ref = &self.emergency_stop;
                    aux_dmm
                        .run_acal_cancellable(AcalKind::All, || stop_ref.load(Ordering::SeqCst))
                        .map_err(|e| {
                            (
                                Vec::new(),
                                format!("Aux meter `{}` ACAL ALL failed: {e}", aux_cfg.label),
                            )
                        })?;
                }
            }
            aux_dmm
                .configure_measurement_with_range(
                    cal_func,
                    max_sweep_setpoint,
                    aux_cfg.range_override.or(sweep.dmm_range_override),
                    freq_opt,
                )
                .map_err(|e| {
                    (
                        Vec::new(),
                        format!("Aux meter `{}` configure failed: {e}", aux_cfg.label),
                    )
                })?;
            let _ = aux_dmm.query_temp_c();
            aux_drivers.push((aux_cfg.label.clone(), aux_nplc, aux_dmm));
        }

        // Build sweep plan `(step_index, pct_fs, truncated_nominal)`
        // In randomized mode (#24), draw genuinely uniform random values across [start_pct_fs, stop_pct_fs]
        // and truncate to `sweep.source_digits` resolution!
        let step_n = sweep.step_count.clamp(2, 2001);
        let mut planned_steps: Vec<(usize, f64, f64)> = Vec::with_capacity(step_n);
        if sweep.randomized_order {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0xA5A5_5A5A_D1B5_4A32);
            let mut rng_state = nanos ^ 0xD1B5_4A32_D192_ED03;
            let lo_pct = sweep.start_pct_fs.min(sweep.stop_pct_fs);
            let hi_pct = sweep.start_pct_fs.max(sweep.stop_pct_fs);
            for idx in 0..step_n {
                let mut chosen_pct = lo_pct;
                let mut chosen_nom = 0.0;
                for _attempt in 0..16 {
                    let u01 = ((splitmix64_next(&mut rng_state) >> 11) as f64)
                        * (1.0 / ((1u64 << 53) as f64));
                    let p = lo_pct + (hi_pct - lo_pct) * u01;
                    let raw_nom = sweep.full_scale_value * (p / 100.0);
                    let trunc_nom = truncate_to_source_digits(
                        raw_nom,
                        sweep.full_scale_value,
                        sweep.source_digits,
                    );
                    let min_ac_ok = !(func_up == "ACV" || func_up == "ACI") || trunc_nom > 0.0;
                    let min_5790_ok = !use_5790a
                        || a40b_r.map_or(trunc_nom.abs(), |rs| (trunc_nom * rs).abs())
                            >= FLUKE_5790A_MIN_MEASURABLE_V;
                    chosen_pct = (trunc_nom / sweep.full_scale_value) * 100.0;
                    chosen_nom = trunc_nom;
                    if min_ac_ok && min_5790_ok {
                        break;
                    }
                }
                planned_steps.push((idx, chosen_pct, chosen_nom));
            }
        } else {
            for step_idx in 0..step_n {
                let frac = (step_idx as f64) / ((step_n - 1) as f64);
                let pct = sweep.start_pct_fs + (sweep.stop_pct_fs - sweep.start_pct_fs) * frac;
                let raw_nom = sweep.full_scale_value * (pct / 100.0);
                let nominal =
                    truncate_to_source_digits(raw_nom, sweep.full_scale_value, sweep.source_digits);
                let eff_pct = (nominal / sweep.full_scale_value) * 100.0;
                planned_steps.push((step_idx, eff_pct, nominal));
            }
        }

        let release_3458_and_aux =
            |m3458: &mut Option<PrimaryDmmSession>,
             auxs: &mut Vec<(String, f64, Hp3458ADriver)>| {
                if let Some(ref mut d) = m3458 {
                    d.release_to_free_run();
                }
                for (_, _, ad) in auxs.iter_mut() {
                    ad.release_to_free_run();
                }
            };

        let mut records: Vec<LinearityPointRecord> = Vec::with_capacity(step_n);
        let is_datron = config.calibrator_family.is_datron();

        if !is_datron {
            let mut fluke = Fluke5700Driver::new(cal_sess).with_io_timeout(tmo);
            let _ = fluke.standby();
            let _ = fluke.identify();
            for line in config
                .pre_run_calibrator_cmds
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                if let Err(e) = fluke.session_mut().write(line, tmo) {
                    let _ = fluke.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((
                        Vec::new(),
                        format!("Pre-run calibrator command `{line}` failed: {e}"),
                    ));
                }
            }
            let cur_aux = fs <= 2.2 && (func_up == "DCI" || func_up == "ACI");
            if sweep.range_lock {
                if let Err(e) = fluke.program_and_verify_output(
                    cal_func,
                    sweep.full_scale_value,
                    sweep.freq_hz,
                    false,
                    cur_aux,
                    true,
                ) {
                    let _ = fluke.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((Vec::new(), format!("Range lock setup failed: {e}")));
                }
            }

            for (order_idx, &(step_idx, pct, nominal)) in planned_steps.iter().enumerate() {
                if self.check_abort_no_stby().is_err() {
                    let _ = fluke.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((records, "Aborted by operator".to_string()));
                }
                if self.wait_if_paused().is_err() {
                    let _ = fluke.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((records, "Aborted by operator".to_string()));
                }
                if (func_up == "ACV" || func_up == "ACI") && nominal <= 0.0 {
                    continue;
                }
                if use_5790a {
                    let v5790 = a40b_r.map_or(nominal.abs(), |rs| (nominal * rs).abs());
                    if v5790 < FLUKE_5790A_MIN_MEASURABLE_V {
                        self.log(
                            LogLevel::Warn,
                            format!(
                                "Linearity skipped {nominal} {} (< 5790A 600 µV floor)",
                                sweep.unit
                            ),
                        );
                        continue;
                    }
                }

                self.emit_phase(
                    None,
                    &format!(
                        "Linearity {func_up}: {pct:+.2}% FS ({nominal:.7} {}) [{}/{}]",
                        sweep.unit,
                        order_idx + 1,
                        step_n
                    ),
                    (order_idx as f32) / (step_n as f32),
                    true,
                );

                if let Some(ref mut m5790) = meter_5790 {
                    if sweep.dmm_range_override.is_none() {
                        let expected_v = a40b_r.map_or(nominal, |rs| nominal * rs);
                        let inp = sweep.meter_5790a_input.to_driver_input();
                        let is_dc_step =
                            func_up == "DCV" || func_up == "DCI" || sweep.freq_hz <= 0.0;
                        if let Err(e) = m5790.configure_measurement_with_options(
                            inp,
                            expected_v.abs(),
                            if is_dc_step { 0.0 } else { sweep.freq_hz },
                            None,
                            sweep.meter_5790a_ext_guard,
                            eff_5790_hires,
                            eff_5790_dfilt_mode.as_option_str(),
                            eff_5790_dfilt_restart.as_option_str(),
                        ) {
                            let msg = format!("Fluke 5790A configure failed: {e}");
                            self.emit_5790a_fault(msg.clone());
                            let _ = fluke.standby();
                            let _ = fluke.drain_faults();
                            if config.dont_stop_on_faults {
                                self.log(
                                    LogLevel::Warn,
                                    format!("Linearity step {nominal} {} faulted (`Don't stop with faults` active): {msg}", sweep.unit),
                                );
                                continue;
                            }
                            release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            return Err((records, msg));
                        }
                    }
                }

                let out_res = if sweep.range_lock {
                    let cmd = format_out(nominal, &sweep.unit, sweep.freq_hz);
                    fluke
                        .session_mut()
                        .write(&format!("{cmd}; *WAI"), tmo.max(Duration::from_secs(15)))
                        .map_err(|e| e.to_string())
                        .and_then(|()| fluke.operate().map_err(|e| e.to_string()))
                } else {
                    fluke
                        .program_and_verify_output(
                            cal_func,
                            nominal,
                            sweep.freq_hz,
                            false,
                            cur_aux,
                            false,
                        )
                        .and_then(|_| fluke.operate())
                        .map_err(|e| e.to_string())
                };
                if let Err(e) = out_res {
                    let _ = fluke.standby();
                    let _ = fluke.drain_faults();
                    if config.dont_stop_on_faults {
                        self.log(
                            LogLevel::Warn,
                            format!("Linearity step {nominal} {} faulted (`Don't stop with faults` active): {e}", sweep.unit),
                        );
                        continue;
                    }
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((records, e));
                }
                if let Some(cs) = fluke.live_state() {
                    let _ = self.ev_tx.send(EngineEvent::CalibratorState(cs.clone()));
                }

                let eff_soak = effective_sweep_soak_secs(
                    sweep.soak_secs,
                    (is_both_sim && config.sim_fast_settle).then_some(0.01),
                );
                if self
                    .wait_with_countdown_and_abort(&mut fluke, "Linearity soak", eff_soak)
                    .is_err()
                {
                    let _ = fluke.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((records, "Aborted during soak".to_string()));
                }
                self.refresh_env_reading(&config.env_sensor, is_both_sim);
                let lbl = format!("Lin {pct:+.1}% FS");

                let (rds_vec, meter_temp_c) = if let Some(ref mut m5790) = meter_5790 {
                    let total_reads = sweep.samples_per_step.max(1) + sweep.reject_first_samples;
                    let mut v_out = Vec::with_capacity(total_reads);
                    let is_dc = func_up == "DCV" || func_up == "DCI" || sweep.freq_hz <= 0.0;
                    let mut abort_or_err: Option<String> = None;
                    for _ in 0..total_reads {
                        if self.check_abort_no_stby().is_err() {
                            abort_or_err = Some("Aborted by operator".to_string());
                            break;
                        }
                        match m5790.measure_settled(tmo.max(Duration::from_secs(12))) {
                            Ok(rdg) => {
                                let signed_v = if is_dc && rdg.volts >= 0.0 && nominal < 0.0 {
                                    -rdg.volts.abs()
                                } else if is_dc && rdg.volts >= 0.0 {
                                    rdg.volts.abs()
                                } else {
                                    rdg.volts
                                };
                                let scaled = match a40b_r {
                                    Some(rs) => signed_v / rs,
                                    None => signed_v,
                                };
                                if let Some(ref st5) = m5790.live_state {
                                    let _ =
                                        self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                                }
                                v_out.push(scaled);
                            }
                            Err(e) => {
                                let err_s = e.to_string();
                                self.emit_5790a_fault(format!(
                                    "Fluke 5790A linearity measurement ({lbl}): {err_s}"
                                ));
                                abort_or_err = Some(err_s);
                                break;
                            }
                        }
                    }
                    if let Some(msg) = abort_or_err {
                        let _ = fluke.standby();
                        let _ = fluke.drain_faults();
                        if config.dont_stop_on_faults && msg != "Aborted by operator" {
                            self.log(
                                LogLevel::Warn,
                                format!("Linearity step {nominal} {} faulted (`Don't stop with faults` active): {msg}", sweep.unit),
                            );
                            continue;
                        }
                        release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                        return Err((records, msg));
                    }
                    (v_out, None)
                } else {
                    let dmm = meter_3458.as_mut().unwrap();
                    let total_reads = sweep
                        .samples_per_step
                        .max(1)
                        .saturating_add(sweep.reject_first_samples);
                    let rds = match self.acquire_streaming_burst(
                        &mut fluke,
                        dmm,
                        total_reads,
                        sweep.reject_first_samples,
                        sweep.nplc,
                        1.0,
                        &lbl,
                        &func_up,
                        SampleStage::Pre,
                        nominal,
                        5.0,
                        None,
                    ) {
                        Ok(v) => v.0,
                        Err(e) => {
                            let _ = fluke.standby();
                            let _ = fluke.drain_faults();
                            if config.dont_stop_on_faults
                                && !matches!(
                                    e,
                                    CampaignAbort::EmergencyStop | CampaignAbort::GateAborted
                                )
                            {
                                self.log(
                                    LogLevel::Warn,
                                    format!("Linearity step {nominal} {} faulted (`Don't stop with faults` active): {e:?}", sweep.unit),
                                );
                                continue;
                            }
                            release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                            if use_5790a || meter_5790.is_some() {
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            }
                            return Err((records, format!("{e:?}")));
                        }
                    };
                    let _ = dmm.query_temp_c();
                    dmm.emit_live_state(&self.ev_tx);
                    let tc = dmm.internal_temp_c();
                    (rds, tc)
                };

                let st = SampleBurstStats::compute_with_discard(
                    nominal,
                    rds_vec,
                    sweep.reject_first_samples,
                    None,
                );
                let raw_err_ppm_fs = ((st.mean - nominal) / fs) * 1e6;
                let stdev_ppm_fs = if st.readings.len() >= 2 {
                    let m = st.mean;
                    let var = st.readings.iter().map(|&x| (x - m).powi(2)).sum::<f64>()
                        / ((st.readings.len() - 1) as f64);
                    (var.sqrt() / fs) * 1e6
                } else {
                    0.0
                };
                let (env_t, env_h, env_p) = match self.latest_env {
                    Some((t, h, p)) => (Some(t), Some(h), p),
                    None => (None, None, None),
                };

                let mut aux_readings = Vec::with_capacity(aux_drivers.len());
                let stop_ref_aux = &self.emergency_stop;
                for (aux_lbl, aux_nplc, aux_dmm) in &mut aux_drivers {
                    if let Ok(ards) = aux_dmm.read_burst_streaming_cancellable(
                        sweep.samples_per_step.max(1),
                        *aux_nplc,
                        || stop_ref_aux.load(Ordering::SeqCst),
                        |_, _, _| std::ops::ControlFlow::Continue(()),
                    ) {
                        let ast = SampleBurstStats::compute_with_discard(
                            nominal,
                            ards,
                            sweep.reject_first_samples,
                            None,
                        );
                        let a_err = ((ast.mean - nominal) / fs) * 1e6;
                        let a_std = if ast.readings.len() >= 2 {
                            let am = ast.mean;
                            let avar = ast.readings.iter().map(|&x| (x - am).powi(2)).sum::<f64>()
                                / ((ast.readings.len() - 1) as f64);
                            (avar.sqrt() / fs) * 1e6
                        } else {
                            0.0
                        };
                        let _ = aux_dmm.query_temp_c();
                        aux_readings.push(crate::protocol::LinearityMeterReading {
                            label: aux_lbl.clone(),
                            measured_mean: ast.mean,
                            raw_error_ppm_fs: a_err,
                            inl_residual_ppm_fs: a_err,
                            stdev_ppm_fs: a_std,
                            meter_temp_c: aux_dmm.live_state().internal_temp_c,
                            raw_readings: ast.all_raw_kept_readings().to_vec(),
                            discarded_readings: ast.all_raw_discarded_readings().to_vec(),
                        });
                    }
                }

                let rec = LinearityPointRecord {
                    step_index: step_idx,
                    sweep_order_index: order_idx,
                    completed_at: Utc::now(),
                    function: func_up.clone(),
                    range_token: sweep.range_token.clone(),
                    pct_full_scale: pct,
                    nominal,
                    unit: sweep.unit.clone(),
                    freq_hz: sweep.freq_hz,
                    measured_mean: st.mean,
                    measured_median: st.median,
                    raw_error_ppm_fs: raw_err_ppm_fs,
                    inl_residual_ppm_fs: raw_err_ppm_fs,
                    stdev_ppm_fs,
                    kept_samples: st.effective_kept_count(),
                    discarded_samples: st.effective_discarded_count(),
                    meter_temp_c,
                    env_temp_c: env_t,
                    env_rh_pct: env_h,
                    env_pressure_hpa: env_p,
                    aux_readings,
                    raw_readings: st.all_raw_kept_readings().to_vec(),
                    discarded_readings: st.all_raw_discarded_readings().to_vec(),
                    annotation: None,
                };
                let _ = self
                    .ev_tx
                    .send(EngineEvent::LinearityPointCompleted(rec.clone()));
                records.push(rec);
            }
            let _ = fluke.restore_safe_idle_state();
            if let Some(cs) = fluke.live_state() {
                let _ = self.ev_tx.send(EngineEvent::CalibratorState(cs.clone()));
            }
        } else {
            let mut datron = Datron4708Driver::with_timeout(&mut *cal_sess, tmo);
            let dat_id = datron.identify().ok();
            let _ = datron.standby();
            for line in config
                .pre_run_calibrator_cmds
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                if let Err(e) = datron.session_mut().write(line, tmo) {
                    let _ = datron.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((
                        Vec::new(),
                        format!("Pre-run Datron command `{line}` failed: {e}"),
                    ));
                }
            }
            for (order_idx, &(step_idx, pct, nominal)) in planned_steps.iter().enumerate() {
                if self.check_abort_no_stby().is_err() {
                    let _ = datron.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((records, "Aborted by operator".to_string()));
                }
                if self.wait_if_paused().is_err() {
                    let _ = datron.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((records, "Aborted by operator".to_string()));
                }
                if (func_up == "ACV" || func_up == "ACI") && nominal <= 0.0 {
                    continue;
                }
                if use_5790a {
                    let v5790 = a40b_r.map_or(nominal.abs(), |rs| (nominal * rs).abs());
                    if v5790 < FLUKE_5790A_MIN_MEASURABLE_V {
                        continue;
                    }
                }
                self.emit_phase(
                    None,
                    &format!(
                        "Linearity {func_up}: {pct:+.2}% FS ({nominal:.7} {}) [{}/{}]",
                        sweep.unit,
                        order_idx + 1,
                        step_n
                    ),
                    (order_idx as f32) / (step_n as f32),
                    true,
                );
                if let Some(ref mut m5790) = meter_5790 {
                    if sweep.dmm_range_override.is_none() {
                        let expected_v = a40b_r.map_or(nominal, |rs| nominal * rs);
                        let inp = sweep.meter_5790a_input.to_driver_input();
                        let is_dc_step =
                            func_up == "DCV" || func_up == "DCI" || sweep.freq_hz <= 0.0;
                        if let Err(e) = m5790.configure_measurement_with_options(
                            inp,
                            expected_v.abs(),
                            if is_dc_step { 0.0 } else { sweep.freq_hz },
                            None,
                            sweep.meter_5790a_ext_guard,
                            eff_5790_hires,
                            eff_5790_dfilt_mode.as_option_str(),
                            eff_5790_dfilt_restart.as_option_str(),
                        ) {
                            let msg = format!("Fluke 5790A configure failed: {e}");
                            self.emit_5790a_fault(msg.clone());
                            let _ = datron.standby();
                            release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            return Err((records, msg));
                        }
                    }
                }
                let locked_datron_r = sweep
                    .range_token
                    .trim()
                    .to_ascii_uppercase()
                    .strip_prefix('R')
                    .and_then(|s| s.parse::<u8>().ok());
                let req = match func_up.as_str() {
                    "ACV" => {
                        let r_code = locked_datron_r.filter(|&r| (2..=8).contains(&r)).unwrap_or(
                            if fs > 110.0 {
                                8
                            } else if fs > 11.0 {
                                7
                            } else if fs > 1.1 {
                                6
                            } else if fs > 0.11 {
                                5
                            } else if fs > 0.011 {
                                4
                            } else if fs > 0.0011 {
                                3
                            } else {
                                2
                            },
                        );
                        DatronOutputRequest::acv(
                            r_code,
                            nominal.abs(),
                            sweep.freq_hz.max(10.0),
                            false,
                            true,
                        )
                    }
                    "DCI" => DatronOutputRequest::dci(
                        if fs > 0.11 {
                            5
                        } else if fs > 0.011 {
                            4
                        } else if fs > 0.0011 {
                            3
                        } else if fs > 0.00011 {
                            2
                        } else {
                            1
                        },
                        nominal,
                        true,
                    ),
                    "ACI" => DatronOutputRequest::aci(
                        if fs > 0.11 {
                            5
                        } else if fs > 0.011 {
                            4
                        } else {
                            3
                        },
                        nominal.abs(),
                        sweep.freq_hz.max(10.0),
                        true,
                    ),
                    "DCV" => DatronOutputRequest::dcv(
                        if fs > 110.0 {
                            8
                        } else if fs > 11.0 {
                            7
                        } else if fs > 1.1 {
                            6
                        } else if fs > 0.11 {
                            5
                        } else if fs > 0.011 {
                            4
                        } else if fs > 0.0011 {
                            3
                        } else if fs > 0.00011 {
                            2
                        } else {
                            1
                        },
                        nominal,
                        false,
                        true,
                    ),
                    other => {
                        let _ = datron.standby();
                        release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                        if use_5790a || meter_5790.is_some() {
                            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                        }
                        return Err((
                            records,
                            format!(
                                "Unsupported Datron linearity sweep function `{other}` (only DCV, ACV, DCI, ACI are permitted)"
                            ),
                        ));
                    }
                };
                let verified = match datron.program_and_verify_output(&req) {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = datron.standby();
                        if config.dont_stop_on_faults {
                            self.log(
                                LogLevel::Warn,
                                format!("Datron Linearity step {nominal} {} faulted (`Don't stop with faults` active): {e}", sweep.unit),
                            );
                            continue;
                        }
                        release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                        if use_5790a || meter_5790.is_some() {
                            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                        }
                        return Err((records, e.to_string()));
                    }
                };
                let d_model = dat_id
                    .as_ref()
                    .map(|i| i.model)
                    .unwrap_or(DatronModel::Datron4808);
                let live_st = CalibratorLiveState {
                    state_certainty: pandora_instruments::HardwareStateCertainty::Verified,
                    live_uncert_ppm: None,
                    cur_post: "FRONT".to_string(),
                    updated_at: Utc::now(),
                    model: match d_model {
                        DatronModel::Datron4808 => CalibratorModel::Datron4808,
                        DatronModel::Datron4708 => CalibratorModel::Datron4708,
                    },
                    serial: d_model.display_name().to_string(),
                    firmware: dat_id
                        .as_ref()
                        .map(|i| i.firmware_v3.clone())
                        .unwrap_or_default(),
                    operate: verified.status.operate,
                    high_voltage_active: verified.stb.high_voltage_active,
                    function: Some(cal_func),
                    output_value: verified.readback_value,
                    output_unit: sweep.unit.clone(),
                    frequency_hz: sweep.freq_hz,
                    active_range: verified
                        .status
                        .function
                        .format_range_human(
                            verified.status.range_code,
                            verified.status.autorange,
                            datron.cached_resistance_base().unwrap_or_default(),
                        )
                        .split('(')
                        .next()
                        .unwrap()
                        .trim()
                        .to_string(),
                    range_locked: !verified.status.autorange,
                    ext_sense: verified.status.remote_sense,
                    ext_guard: verified.status.remote_guard,
                    boost_5725a: false,
                    cal_switch_enabled: Some(verified.status.cal_enabled_w1),
                    cal_temp_c: None,
                    last_fault: None,
                };
                let _ = self.ev_tx.send(EngineEvent::CalibratorState(live_st));

                let eff_soak = effective_sweep_soak_secs(
                    sweep.soak_secs,
                    (is_both_sim && config.sim_fast_settle).then_some(0.0),
                );
                if self
                    .wait_with_countdown_no_stby("Linearity soak", eff_soak)
                    .is_err()
                {
                    let _ = datron.standby();
                    release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((records, "Aborted during soak".to_string()));
                }
                self.refresh_env_reading(&config.env_sensor, is_both_sim);

                let (rds, meter_temp_c) = if let Some(ref mut m5790) = meter_5790 {
                    let total_reads = sweep.samples_per_step.max(1) + sweep.reject_first_samples;
                    let mut v_out = Vec::with_capacity(total_reads);
                    let is_dc = func_up == "DCV" || func_up == "DCI" || sweep.freq_hz <= 0.0;
                    let mut abort_or_err: Option<String> = None;
                    for _ in 0..total_reads {
                        if self.check_abort_no_stby().is_err() {
                            abort_or_err = Some("Aborted by operator".to_string());
                            break;
                        }
                        match m5790.measure_settled(tmo.max(Duration::from_secs(12))) {
                            Ok(rdg) => {
                                let signed_v = if is_dc && rdg.volts >= 0.0 && nominal < 0.0 {
                                    -rdg.volts.abs()
                                } else if is_dc && rdg.volts >= 0.0 {
                                    rdg.volts.abs()
                                } else {
                                    rdg.volts
                                };
                                let scaled = match a40b_r {
                                    Some(rs) => signed_v / rs,
                                    None => signed_v,
                                };
                                if let Some(ref st5) = m5790.live_state {
                                    let _ =
                                        self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                                }
                                v_out.push(scaled);
                            }
                            Err(e) => {
                                let err_s = e.to_string();
                                self.emit_5790a_fault(format!(
                                    "Fluke 5790A Datron linearity measurement: {err_s}"
                                ));
                                abort_or_err = Some(err_s);
                                break;
                            }
                        }
                    }
                    if let Some(msg) = abort_or_err {
                        let _ = datron.standby();
                        if config.dont_stop_on_faults && msg != "Aborted by operator" {
                            self.log(
                                LogLevel::Warn,
                                format!("Datron Linearity step {nominal} {} faulted (`Don't stop with faults` active): {msg}", sweep.unit),
                            );
                            continue;
                        }
                        release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                        return Err((records, msg));
                    }
                    (v_out, None)
                } else {
                    let dmm = meter_3458.as_mut().unwrap();
                    let stop_ref = &self.emergency_stop;
                    let ev_tx_ref = &self.ev_tx;
                    let v_rds = match dmm.read_burst_streaming_cancellable(
                        sweep.samples_per_step.max(1) + sweep.reject_first_samples,
                        sweep.nplc,
                        || stop_ref.load(Ordering::SeqCst),
                        |_, _, st| {
                            if let Some(st) = st {
                                let _ = ev_tx_ref.send(EngineEvent::MeterState(st.clone()));
                            }
                            std::ops::ControlFlow::Continue(())
                        },
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = datron.standby();
                            if config.dont_stop_on_faults
                                && !self.emergency_stop.load(Ordering::SeqCst)
                            {
                                self.log(
                                    LogLevel::Warn,
                                    format!("Datron Linearity step {nominal} {} faulted (`Don't stop with faults` active): {e}", sweep.unit),
                                );
                                continue;
                            }
                            release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
                            if use_5790a || meter_5790.is_some() {
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            }
                            return Err((records, e.to_string()));
                        }
                    };
                    let _ = dmm.query_temp_c();
                    dmm.emit_live_state(&self.ev_tx);
                    let tc = dmm.internal_temp_c();
                    (v_rds, tc)
                };

                let st = SampleBurstStats::compute_with_discard(
                    nominal,
                    rds,
                    sweep.reject_first_samples,
                    None,
                );
                let raw_err_ppm_fs = ((st.mean - nominal) / fs) * 1e6;
                let stdev_ppm_fs = if st.readings.len() >= 2 {
                    let m = st.mean;
                    let var = st.readings.iter().map(|&x| (x - m).powi(2)).sum::<f64>()
                        / ((st.readings.len() - 1) as f64);
                    (var.sqrt() / fs) * 1e6
                } else {
                    0.0
                };
                let (env_t, env_h, env_p) = match self.latest_env {
                    Some((t, h, p)) => (Some(t), Some(h), p),
                    None => (None, None, None),
                };

                let mut aux_readings = Vec::with_capacity(aux_drivers.len());
                let stop_ref_aux = &self.emergency_stop;
                for (aux_lbl, aux_nplc, aux_dmm) in &mut aux_drivers {
                    if let Ok(ards) = aux_dmm.read_burst_streaming_cancellable(
                        sweep.samples_per_step.max(1),
                        *aux_nplc,
                        || stop_ref_aux.load(Ordering::SeqCst),
                        |_, _, _| std::ops::ControlFlow::Continue(()),
                    ) {
                        let ast = SampleBurstStats::compute_with_discard(
                            nominal,
                            ards,
                            sweep.reject_first_samples,
                            None,
                        );
                        let a_err = ((ast.mean - nominal) / fs) * 1e6;
                        let a_std = if ast.readings.len() >= 2 {
                            let am = ast.mean;
                            let avar = ast.readings.iter().map(|&x| (x - am).powi(2)).sum::<f64>()
                                / ((ast.readings.len() - 1) as f64);
                            (avar.sqrt() / fs) * 1e6
                        } else {
                            0.0
                        };
                        let _ = aux_dmm.query_temp_c();
                        aux_readings.push(crate::protocol::LinearityMeterReading {
                            label: aux_lbl.clone(),
                            measured_mean: ast.mean,
                            raw_error_ppm_fs: a_err,
                            inl_residual_ppm_fs: a_err,
                            stdev_ppm_fs: a_std,
                            meter_temp_c: aux_dmm.live_state().internal_temp_c,
                            raw_readings: ast.all_raw_kept_readings().to_vec(),
                            discarded_readings: ast.all_raw_discarded_readings().to_vec(),
                        });
                    }
                }

                let rec = LinearityPointRecord {
                    step_index: step_idx,
                    sweep_order_index: order_idx,
                    completed_at: Utc::now(),
                    function: func_up.clone(),
                    range_token: sweep.range_token.clone(),
                    pct_full_scale: pct,
                    nominal,
                    unit: sweep.unit.clone(),
                    freq_hz: sweep.freq_hz,
                    measured_mean: st.mean,
                    measured_median: st.median,
                    raw_error_ppm_fs: raw_err_ppm_fs,
                    inl_residual_ppm_fs: raw_err_ppm_fs,
                    stdev_ppm_fs,
                    kept_samples: st.effective_kept_count(),
                    discarded_samples: st.effective_discarded_count(),
                    meter_temp_c,
                    env_temp_c: env_t,
                    env_rh_pct: env_h,
                    env_pressure_hpa: env_p,
                    aux_readings,
                    raw_readings: st.all_raw_kept_readings().to_vec(),
                    discarded_readings: st.all_raw_discarded_readings().to_vec(),
                    annotation: None,
                };
                let _ = self
                    .ev_tx
                    .send(EngineEvent::LinearityPointCompleted(rec.clone()));
                records.push(rec);
            }
            let _ = datron.restore_safe_idle_state();
            let final_st = CalibratorLiveState {
                state_certainty: pandora_instruments::HardwareStateCertainty::Verified,
                live_uncert_ppm: None,
                cur_post: "FRONT".to_string(),
                updated_at: Utc::now(),
                model: match dat_id
                    .as_ref()
                    .map(|i| i.model)
                    .unwrap_or(DatronModel::Datron4808)
                {
                    DatronModel::Datron4808 => CalibratorModel::Datron4808,
                    DatronModel::Datron4708 => CalibratorModel::Datron4708,
                },
                serial: dat_id
                    .as_ref()
                    .map(|i| i.model.display_name())
                    .unwrap_or("Datron")
                    .to_string(),
                firmware: dat_id
                    .as_ref()
                    .map(|i| i.firmware_v3.clone())
                    .unwrap_or_default(),
                operate: false,
                high_voltage_active: false,
                function: None,
                output_value: 0.0,
                output_unit: "V".to_string(),
                frequency_hz: 0.0,
                active_range: "10 V".to_string(),
                range_locked: false,
                ext_sense: false,
                ext_guard: false,
                boost_5725a: false,
                cal_switch_enabled: None,
                cal_temp_c: None,
                last_fault: None,
            };
            let _ = self.ev_tx.send(EngineEvent::CalibratorState(final_st));
        }

        release_3458_and_aux(&mut meter_3458, &mut aux_drivers);
        if use_5790a || meter_5790.is_some() {
            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
        }
        if !sweep.randomized_order {
            records.sort_by_key(|r| r.step_index);
        }
        compute_best_fit_inl_ppm_fs(&mut records, sweep.full_scale_value);
        let stamp = Utc::now().format("%Y%m%d_%H%M%S");
        let out_path = config.output_dir.join(format!(
            "linearity_{}_{stamp}.dsv",
            func_up.to_ascii_lowercase()
        ));
        match export_linearity_records(&records, &out_path, true) {
            Ok(()) => {
                self.log(
                    LogLevel::Success,
                    format!(
                        "Saved Linearity / Flatness sweep ({} points) -> {}",
                        records.len(),
                        out_path.display()
                    ),
                );
            }
            Err(e) => {
                let msg = format!(
                    "Failed to save Linearity / Flatness sweep to {}: {e}",
                    out_path.display()
                );
                self.log(LogLevel::Error, msg.clone());
                let _ = self.ev_tx.send(EngineEvent::StorageFault {
                    source: "Linearity Sweep DSV".to_string(),
                    message: Some(msg),
                });
            }
        }
        Ok(records)
    }

    fn execute_ac_flatness_sweep(
        &mut self,
        config: &RunConfiguration,
        sweep: &AcFlatnessSweepConfig,
    ) -> Result<Vec<AcFlatnessPointRecord>, (Vec<AcFlatnessPointRecord>, String)> {
        let use_5790a = sweep.ref_meter == LinearityRefMeter::Fluke5790A;
        let meter_is_sim = if use_5790a {
            config
                .meter_5790a_endpoint
                .as_ref()
                .is_some_and(|ep| matches!(ep, EndpointConfig::Simulated { .. }))
        } else {
            matches!(config.meter_endpoint, EndpointConfig::Simulated { .. })
        };
        let is_both_sim =
            matches!(config.calibrator_endpoint, EndpointConfig::Simulated { .. }) && meter_is_sim;
        let tmo = config.io_timeout();
        let func_up = sweep.function.trim().to_ascii_uppercase();
        let is_wbv = sweep.is_wideband();
        if is_wbv && !use_5790a {
            return Err((
                Vec::new(),
                "Wideband (WBV) flatness test only supports Fluke 5790A / 5790B AC Measurement Standards (Option 03 WBND); additional DMMs are not supported."
                    .to_string(),
            ));
        }
        let cal_func = if func_up == "ACI" {
            CalFunction::AcCurrent
        } else if is_wbv {
            CalFunction::WidebandAc
        } else {
            CalFunction::AcVolts
        };
        let amps = sweep.generate_amplitudes();
        let freqs = sweep.planned_frequencies_hz();
        if amps.is_empty() || freqs.is_empty() {
            return Err((
                Vec::new(),
                "AC Flatness grid has zero points; check Amplitude and Frequency start/stop/step"
                    .to_string(),
            ));
        }
        let max_amp = amps.iter().copied().fold(0.0_f64, |a, b| a.max(b.abs()));
        let mut hv_allowed = config.allow_hv_above_100v;
        if func_up == "ACV" && max_amp > 100.0 && !hv_allowed {
            let auto_gate = is_both_sim && config.auto_confirm_gates_in_sim;
            if auto_gate {
                return Err((
                    Vec::new(),
                    "AC Flatness amplitude > 100 V requires HV >100 V safety unlock".to_string(),
                ));
            }
            let gate_cal = if config.calibrator_family.is_datron() {
                GateCalibrator::Datron
            } else {
                GateCalibrator::Fluke57xx
            };
            match self.await_meter_only_gate(
                OperatorGate::ConfirmHighVoltage {
                    max_voltage_v: max_amp.max(1000.0),
                    function: func_up.clone(),
                },
                false,
                self.gate_context(gate_cal, true),
            ) {
                Ok(
                    GateDecision::Proceed
                    | GateDecision::ProceedWithHarness(_)
                    | GateDecision::RunAcalThenProceed,
                ) => {
                    hv_allowed = true;
                }
                _ => {
                    return Err((
                        Vec::new(),
                        "AC Flatness > 100 V cancelled or skipped at High-Voltage safety gate"
                            .to_string(),
                    ));
                }
            }
        }

        let gate = if use_5790a {
            WriteGateMode::ExtendedStandardOutput {
                allow_hv_above_100v: hv_allowed,
            }
        } else {
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: hv_allowed,
            }
        };
        let cal_tgt = config
            .calibrator_endpoint
            .format_bus_target(config.calibrator_family.short_label(), false);
        let mut cal_sess = self
            .hub
            .open_session_with_timeout(&cal_tgt, config.calibrator_endpoint.clone(), gate, tmo)
            .map_err(|e| (Vec::new(), format!("Calibrator open failed: {e}")))?;

        let mut park_cfg = config.clone();
        park_cfg.meter_5790a_input = sweep.meter_5790a_input;
        let eff_5790_hires = sweep.meter_5790a_hires && config.meter_5790a_hires;
        let eff_5790_dfilt_mode =
            if sweep.meter_5790a_dfilt_mode != crate::protocol::Meter5790ADfiltMode::Auto {
                sweep.meter_5790a_dfilt_mode
            } else {
                config.meter_5790a_dfilt_mode
            };
        let eff_5790_dfilt_restart =
            if sweep.meter_5790a_dfilt_restart != crate::protocol::Meter5790ADfiltRestart::Auto {
                sweep.meter_5790a_dfilt_restart
            } else {
                config.meter_5790a_dfilt_restart
            };

        let mut meter_3458: Option<PrimaryDmmSession> = None;
        let mut meter_5790: Option<pandora_instruments::Fluke5790ADriver> = None;
        if use_5790a {
            let drv5790 = self
                .open_and_init_5790a(&park_cfg, Some(&sweep.pre_run_5790a_cmds), gate)
                .map_err(|msg| (Vec::new(), msg))?;
            meter_5790 = Some(drv5790);
        } else {
            if !config.meter_3458a_enabled {
                return Err((
                    Vec::new(),
                    "HP 3458A is disabled in 1. Bench Connection; enable HP 3458A or select Fluke 5790A"
                        .to_string(),
                ));
            }
            let dmm_lbl = config.primary_dmm.label();
            let dmm_tgt = config
                .meter_endpoint
                .format_bus_target(config.primary_dmm.short_label(), true);
            let sess = self
                .hub
                .open_session_with_timeout(&dmm_tgt, config.meter_endpoint.clone(), gate, tmo)
                .map_err(|e| (Vec::new(), format!("{dmm_lbl} open failed: {e}")))?;
            let mut dmm = PrimaryDmmSession::new(sess, config, tmo);
            self.meter_blank_display_flag
                .store(config.meter_3458a_blank_display, Ordering::SeqCst);
            dmm.initialize_for_metrology(sweep.nplc)
                .map_err(|e| (Vec::new(), format!("{dmm_lbl} init failed: {e}")))?;
            for line in config
                .pre_run_meter_cmds
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                dmm.write_raw(line, tmo).map_err(|e| {
                    (
                        Vec::new(),
                        format!("Pre-run {dmm_lbl} command `{line}` failed: {e}"),
                    )
                })?;
            }
            dmm.set_ac_aperture_secs(sweep.ac_aperture_secs);
            if self.meter_blank_display_flag.load(Ordering::SeqCst) {
                let _ = dmm.set_display_blank(true);
            } else if let Some(m3458) = dmm.as_3458a_mut() {
                let _ = m3458.query_display_state();
            }
            let _ = dmm.query_temp_c();
            dmm.emit_live_state(&self.ev_tx);
            meter_3458 = Some(dmm);
        }

        let release_3458_only = |m3458: &mut Option<PrimaryDmmSession>| {
            if let Some(ref mut d) = m3458 {
                d.release_to_free_run();
            }
        };

        // Always measure the configured Reference Point (ref_amp, ref_freq_hz) FIRST,
        // regardless of whether it lies inside the configured (Start A..Stop B) x (Start C..Stop D) grid.
        let mut schedule: Vec<(usize, usize, f64, f64, bool)> =
            Vec::with_capacity(1 + amps.len() * freqs.len());
        let ref_amp_abs = if sweep.ref_amp.is_finite() && sweep.ref_amp.abs() > 1e-9 {
            sweep.ref_amp.abs()
        } else {
            amps.first().copied().unwrap_or(1.0).abs().max(1e-6)
        };
        let ref_freq_abs = if sweep.ref_freq_hz.is_finite() && sweep.ref_freq_hz >= 1.0 {
            sweep.ref_freq_hz.round().max(1.0)
        } else {
            1_000.0
        };
        schedule.push((usize::MAX, 0, ref_amp_abs, ref_freq_abs, true));
        for (amp_idx, &amp) in amps.iter().enumerate() {
            for (freq_idx, &raw_freq_hz) in freqs.iter().enumerate() {
                schedule.push((
                    amp_idx,
                    freq_idx,
                    amp.abs().max(1e-6),
                    raw_freq_hz.round().max(1.0),
                    false,
                ));
            }
        }
        let total_pts = schedule.len();
        let mut records: Vec<AcFlatnessPointRecord> = Vec::with_capacity(total_pts);
        let is_datron = config.calibrator_family.is_datron();

        if !is_datron {
            let mut fluke = Fluke5700Driver::new(cal_sess).with_io_timeout(tmo);
            let _ = fluke.standby();
            let _ = fluke.identify();
            for line in config
                .pre_run_calibrator_cmds
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                if let Err(e) = fluke.session_mut().write(line, tmo) {
                    let _ = fluke.standby();
                    release_3458_only(&mut meter_3458);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((
                        Vec::new(),
                        format!("Pre-run calibrator command `{line}` failed: {e}"),
                    ));
                }
            }

            let mut prev_amp_abs: Option<f64> = None;
            for (pt_idx, &(amp_idx, freq_idx, amp_abs, freq_hz, is_ref_pt)) in
                schedule.iter().enumerate()
            {
                let a40b_r = if use_5790a && func_up == "ACI" {
                    Some(
                        config
                            .a40b_shunt_resistance_override_ohms
                            .or(config.external_shunt_ohms)
                            .unwrap_or_else(|| {
                                pandora_instruments::fluke5790a::default_a40b_shunt_ohms_for_current(
                                    amp_abs,
                                )
                            }),
                    )
                } else {
                    None
                };
                if is_both_sim && use_5790a {
                    self.hub.sim_bench.lock().external_shunt_ohms = a40b_r;
                }
                {
                    if self.check_abort_no_stby().is_err() {
                        let _ = fluke.standby();
                        release_3458_only(&mut meter_3458);
                        if use_5790a || meter_5790.is_some() {
                            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                        }
                        recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                        return Err((records, "Aborted by operator".to_string()));
                    }
                    if self.wait_if_paused().is_err() {
                        let _ = fluke.standby();
                        release_3458_only(&mut meter_3458);
                        if use_5790a || meter_5790.is_some() {
                            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                        }
                        recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                        return Err((records, "Aborted by operator".to_string()));
                    }
                    let cur_aux = func_up == "ACI" && amp_abs <= 2.2;
                    let expected_v = a40b_r.map_or(amp_abs, |rs| amp_abs * rs);
                    if use_5790a && expected_v < FLUKE_5790A_MIN_MEASURABLE_V {
                        continue;
                    }

                    self.emit_phase(
                        None,
                        &format!(
                            "AC Flatness {func_up}{}: {amp_abs:.5} {} @ {freq_hz:.1} Hz [{}/{}]",
                            if is_ref_pt { " [REF]" } else { "" },
                            sweep.unit,
                            pt_idx + 1,
                            total_pts
                        ),
                        (pt_idx as f32) / (total_pts.max(1) as f32),
                        true,
                    );

                    let max_attempts: usize = if config.dont_stop_on_faults { 2 } else { 1 };
                    for attempt in 1..=max_attempts {
                        if attempt > 1
                            && (self.check_abort_no_stby().is_err()
                                || self.wait_if_paused().is_err())
                        {
                            let _ = fluke.standby();
                            release_3458_only(&mut meter_3458);
                            if use_5790a || meter_5790.is_some() {
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            }
                            recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                            return Err((records, "Aborted by operator".to_string()));
                        }

                        if let Some(ref mut m5790) = meter_5790 {
                            if let Err(e) = m5790.configure_measurement_with_options(
                                sweep.meter_5790a_input.to_driver_input(),
                                expected_v,
                                freq_hz,
                                sweep.dmm_range_override,
                                sweep.meter_5790a_ext_guard,
                                eff_5790_hires,
                                eff_5790_dfilt_mode.as_option_str(),
                                eff_5790_dfilt_restart.as_option_str(),
                            ) {
                                let err_s = e.to_string();
                                self.emit_5790a_fault(format!(
                                    "Fluke 5790A AC Flatness configure ({amp_abs} {} @ {freq_hz} Hz): {err_s}",
                                    sweep.unit
                                ));
                                let _ = fluke.standby();
                                let _ = fluke.drain_faults();
                                prev_amp_abs = None;
                                if config.dont_stop_on_faults {
                                    let _ = m5790.clear_and_resync();
                                    if attempt < max_attempts {
                                        self.log(
                                            LogLevel::Warn,
                                            format!(
                                                "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz configure faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — clearing link and retrying once: {err_s}",
                                                sweep.unit
                                            ),
                                        );
                                        continue;
                                    }
                                    self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz configure faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {err_s}",
                                            sweep.unit
                                        ),
                                    );
                                    break;
                                }
                                release_3458_only(&mut meter_3458);
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                                return Err((records, err_s));
                            }
                            if let Some(ref st5) = m5790.live_state {
                                let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                            }
                        } else if let Some(ref mut dmm) = meter_3458 {
                            if let Err(e) = dmm.configure_measurement_with_range(
                                cal_func,
                                amp_abs,
                                sweep.dmm_range_override,
                                Some(freq_hz),
                                Some(sweep.nplc),
                            ) {
                                let _ = fluke.standby();
                                let _ = fluke.drain_faults();
                                prev_amp_abs = None;
                                if config.dont_stop_on_faults {
                                    if attempt < max_attempts {
                                        self.log(
                                            LogLevel::Warn,
                                            format!(
                                                "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz DMM configure faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — retrying once: {e}",
                                                sweep.unit
                                            ),
                                        );
                                        continue;
                                    }
                                    self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz DMM configure faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {e}",
                                            sweep.unit
                                        ),
                                    );
                                    break;
                                }
                                release_3458_only(&mut meter_3458);
                                return Err((records, e.to_string()));
                            }
                            dmm.emit_live_state(&self.ev_tx);
                        }

                        let freq_only_change = prev_amp_abs
                            .is_some_and(|pa| (pa - amp_abs).abs() <= pa.abs().max(1e-9) * 1e-9);
                        let stay_live_57xx = sweep.keep_source_live
                            || config.keep_source_alive_5790a
                            || freq_only_change;
                        let prog_res = if stay_live_57xx {
                            fluke
                                .program_and_verify_output_live_if_same_range(
                                    cal_func,
                                    amp_abs,
                                    freq_hz,
                                    false,
                                    cur_aux,
                                    sweep.range_lock,
                                )
                                .map(|_| ())
                        } else {
                            fluke
                                .program_and_verify_output(
                                    cal_func,
                                    amp_abs,
                                    freq_hz,
                                    false,
                                    cur_aux,
                                    sweep.range_lock,
                                )
                                .and_then(|_| fluke.operate())
                        };
                        if prog_res.is_ok() {
                            prev_amp_abs = Some(amp_abs);
                        } else {
                            prev_amp_abs = None;
                        }
                        if let Err(e) = prog_res {
                            let _ = fluke.standby();
                            let _ = fluke.drain_faults();
                            if config.dont_stop_on_faults {
                                if attempt < max_attempts {
                                    self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — retrying once: {e}",
                                            sweep.unit
                                        ),
                                    );
                                    continue;
                                }
                                self.log(
                                    LogLevel::Warn,
                                    format!(
                                        "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {e}",
                                        sweep.unit
                                    ),
                                );
                                break;
                            }
                            release_3458_only(&mut meter_3458);
                            if use_5790a || meter_5790.is_some() {
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            }
                            return Err((records, e.to_string()));
                        }
                        let active_rng = fluke
                            .live_state()
                            .map(|s| s.active_range.clone())
                            .unwrap_or_else(|| sweep.range_token.clone());
                        if let Some(cs) = fluke.live_state() {
                            let _ = self.ev_tx.send(EngineEvent::CalibratorState(cs.clone()));
                        }
                        let uut_spec_ppm = fluke
                            .query_live_uncert(amp_abs)
                            .ok()
                            .map(|u| u.ppm.max(1e-6))
                            .or_else(|| {
                                manual_specs::fluke_model_uut_spec_ppm(
                                    config.calibrator_family,
                                    &func_up,
                                    amp_abs,
                                    freq_hz,
                                    config.ref_spec_interval,
                                )
                            });

                        let eff_soak = effective_sweep_soak_secs(
                            sweep.soak_secs,
                            (is_both_sim && config.sim_fast_settle).then_some(0.01),
                        );
                        if self
                            .wait_with_countdown_and_abort(&mut fluke, "AC Flatness soak", eff_soak)
                            .is_err()
                        {
                            let _ = fluke.standby();
                            release_3458_only(&mut meter_3458);
                            if use_5790a || meter_5790.is_some() {
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            }
                            recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                            return Err((records, "Aborted during soak".to_string()));
                        }
                        self.refresh_env_reading(&config.env_sensor, is_both_sim);

                        let total_reads =
                            sweep.samples_per_step.max(1) + sweep.reject_first_samples;
                        let mut meas_freq: Option<f64> = None;
                        let mut ref_u_ppm: Option<f64> = None;
                        let mut meter_tc: Option<f64> = None;
                        let rds_vec = if let Some(ref mut m5790) = meter_5790 {
                            let mut v_out = Vec::with_capacity(total_reads);
                            let lbl = format!("{amp_abs} {} @ {freq_hz:.0} Hz", sweep.unit);
                            let t0 = Instant::now();
                            let mut abort_or_err: Option<(bool, String)> = None;
                            for s_i in 0..total_reads {
                                if self.check_abort_no_stby().is_err() {
                                    abort_or_err = Some((true, "Aborted by operator".to_string()));
                                    break;
                                }
                                match m5790.measure_settled(tmo.max(Duration::from_secs(12))) {
                                    Ok(rdg) => {
                                        if rdg.uncert_ppm.is_some() {
                                            ref_u_ppm = rdg.uncert_ppm;
                                        }
                                        if rdg.freq_hz > 0.0 && rdg.freq_hz.is_finite() {
                                            meas_freq = Some(rdg.freq_hz);
                                        }
                                        if let Some(ref st5) = m5790.live_state {
                                            let _ = self
                                                .ev_tx
                                                .send(EngineEvent::Meter5790AState(st5.clone()));
                                        }
                                        let scaled = a40b_r.map_or(rdg.volts, |rs| rdg.volts / rs);
                                        let err_ppm =
                                            ((scaled - amp_abs) / amp_abs.abs().max(1e-12)) * 1e6;
                                        let _ = self.ev_tx.send(EngineEvent::LiveSample(
                                            LiveSampleEvent {
                                                point_label: lbl.clone(),
                                                function: func_up.clone(),
                                                stage: if s_i < sweep.reject_first_samples {
                                                    SampleStage::Settling
                                                } else {
                                                    SampleStage::Pre
                                                },
                                                sample_index: s_i + 1,
                                                target_samples: total_reads,
                                                elapsed_secs: t0.elapsed().as_secs_f64(),
                                                nominal: amp_abs,
                                                raw_reading: scaled,
                                                error_ppm: err_ppm,
                                                spec_ppm: uut_spec_ppm.unwrap_or(100.0),
                                                tur: None,
                                                meter_temp_c: None,
                                                env_temp_c: self.latest_env.map(|e| e.0),
                                                env_rh_pct: self.latest_env.map(|e| e.1),
                                                env_pressure_hpa: self.latest_env.and_then(|e| e.2),
                                                measured_freq_hz: meas_freq,
                                            },
                                        ));
                                        v_out.push(scaled);
                                    }
                                    Err(e) => {
                                        let err_s = e.to_string();
                                        self.emit_5790a_fault(format!(
                                            "Fluke 5790A AC Flatness measurement ({lbl}): {err_s}"
                                        ));
                                        abort_or_err = Some((false, err_s));
                                        break;
                                    }
                                }
                            }
                            if let Some((recomp, msg)) = abort_or_err {
                                let _ = fluke.standby();
                                let _ = fluke.drain_faults();
                                prev_amp_abs = None;
                                if config.dont_stop_on_faults && !recomp {
                                    let _ = m5790.clear_and_resync();
                                    if attempt < max_attempts {
                                        self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — clearing link and retrying once: {msg}",
                                            sweep.unit
                                        ),
                                    );
                                        continue;
                                    }
                                    self.log(
                                    LogLevel::Warn,
                                    format!(
                                        "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {msg}",
                                        sweep.unit
                                    ),
                                );
                                    break;
                                }
                                release_3458_only(&mut meter_3458);
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                                if recomp {
                                    recompute_ac_flatness_relative_metrics(
                                        &mut records,
                                        sweep.ref_freq_hz,
                                    );
                                }
                                return Err((records, msg));
                            }
                            if ref_u_ppm.is_none() {
                                ref_u_ppm = manual_specs::fluke_5790a_acv_uncert_ppm_on_range(
                                    sweep.dmm_range_override,
                                    expected_v,
                                    freq_hz,
                                    config.ref_spec_interval,
                                );
                            }
                            v_out
                        } else {
                            let dmm = meter_3458.as_mut().unwrap();
                            let lbl = format!("{amp_abs} {} @ {freq_hz:.0} Hz", sweep.unit);
                            let total_reads = sweep
                                .samples_per_step
                                .max(1)
                                .saturating_add(sweep.reject_first_samples);
                            let v_out = match self.acquire_streaming_burst(
                                &mut fluke,
                                dmm,
                                total_reads,
                                sweep.reject_first_samples,
                                sweep.nplc,
                                1.0,
                                &lbl,
                                &func_up,
                                SampleStage::Pre,
                                amp_abs,
                                uut_spec_ppm.unwrap_or(100.0),
                                None,
                            ) {
                                Ok(v) => v.0,
                                Err(e) => {
                                    let _ = fluke.standby();
                                    let _ = fluke.drain_faults();
                                    prev_amp_abs = None;
                                    if config.dont_stop_on_faults
                                        && !matches!(
                                            e,
                                            CampaignAbort::EmergencyStop
                                                | CampaignAbort::GateAborted
                                        )
                                    {
                                        if attempt < max_attempts {
                                            self.log(
                                            LogLevel::Warn,
                                            format!(
                                                "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — retrying once: {e:?}",
                                                sweep.unit
                                            ),
                                        );
                                            continue;
                                        }
                                        self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {e:?}",
                                            sweep.unit
                                        ),
                                    );
                                        break;
                                    }
                                    release_3458_only(&mut meter_3458);
                                    if use_5790a || meter_5790.is_some() {
                                        self.emergency_reset_and_park_5790a(
                                            &park_cfg,
                                            meter_5790.as_mut(),
                                        );
                                    }
                                    return Err((records, format!("{e:?}")));
                                }
                            };
                            let _ = dmm.query_temp_c();
                            meter_tc = dmm.internal_temp_c();
                            ref_u_ppm = manual_specs::meter_3458a_uncertainty_for_tier(
                                &func_up,
                                amp_abs,
                                freq_hz,
                                config.ref_spec_interval,
                                config.effective_meter_ref_tier(),
                                sweep.dmm_range_override,
                            );
                            v_out
                        };

                        let st = SampleBurstStats::compute_with_discard(
                            amp_abs,
                            rds_vec,
                            sweep.reject_first_samples,
                            ref_u_ppm,
                        );
                        let abs_err = st.mean - amp_abs;
                        let error_ppm = (abs_err / amp_abs) * 1e6;
                        let error_pct = error_ppm / 10_000.0;
                        let error_db = crate::protocol::flatness_gain_db(st.mean / amp_abs);
                        let pct_of_spec =
                            uut_spec_ppm.map(|sp| (error_ppm / sp.abs().max(1e-9)) * 100.0);
                        let (env_t, env_h, env_p) = match self.latest_env {
                            Some((t, h, p)) => (Some(t), Some(h), p),
                            None => (None, None, None),
                        };

                        let mut rec = AcFlatnessPointRecord {
                            point_index: pt_idx,
                            amp_index: amp_idx,
                            freq_index: freq_idx,
                            completed_at: Utc::now(),
                            function: func_up.clone(),
                            range_token: active_rng,
                            programmed_amplitude: amp_abs,
                            unit: sweep.unit.clone(),
                            programmed_freq_hz: freq_hz,
                            measured_freq_hz: meas_freq,
                            measured_mean: st.mean,
                            measured_median: st.median,
                            abs_error: abs_err,
                            error_ppm,
                            error_pct,
                            error_db,
                            flatness_vs_ref_ppm: None,
                            stdev_ppm: st.stdev_ppm,
                            ref_uncert_ppm: ref_u_ppm,
                            uut_spec_ppm,
                            pct_of_spec,
                            kept_samples: st.effective_kept_count(),
                            discarded_samples: st.effective_discarded_count(),
                            meter_temp_c: meter_tc,
                            env_temp_c: env_t,
                            env_rh_pct: env_h,
                            env_pressure_hpa: env_p,
                            raw_readings: st.all_raw_kept_readings().to_vec(),
                            discarded_readings: st.all_raw_discarded_readings().to_vec(),
                            is_reference_point: is_ref_pt,
                            annotation: is_ref_pt.then(|| "Reference Point".to_string()),
                        };
                        records.push(rec.clone());
                        recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                        if let Some(updated) = records.last() {
                            rec.flatness_vs_ref_ppm = updated.flatness_vs_ref_ppm;
                            rec.error_db = updated.error_db;
                        }
                        let _ = self.ev_tx.send(EngineEvent::AcFlatnessPointCompleted(rec));
                        break;
                    }
                }
            }
            let _ = fluke.restore_safe_idle_state();
            if let Some(cs) = fluke.live_state() {
                let _ = self.ev_tx.send(EngineEvent::CalibratorState(cs.clone()));
            }
        } else {
            let mut datron = Datron4708Driver::with_timeout(&mut *cal_sess, tmo);
            let id_opt = datron.identify().ok();
            let target_model = match config.calibrator_family {
                CalibratorFamily::Datron4708 => DatronModel::Datron4708,
                _ => DatronModel::Datron4808,
            };
            let fw_v3 = id_opt
                .as_ref()
                .map(|i| i.firmware_v3.clone())
                .unwrap_or_default();
            let d_intv = match config.ref_spec_interval {
                manual_specs::CalInterval::Hours24 => DatronSpecInterval::Hours24,
                manual_specs::CalInterval::Days90 => DatronSpecInterval::Days90,
                manual_specs::CalInterval::Year1 | manual_specs::CalInterval::Years2 => {
                    DatronSpecInterval::Year1
                }
            };
            let _ = datron.standby();
            for line in config
                .pre_run_calibrator_cmds
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                if let Err(e) = datron.session_mut().write(line, tmo) {
                    let _ = datron.standby();
                    release_3458_only(&mut meter_3458);
                    if use_5790a || meter_5790.is_some() {
                        self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                    }
                    return Err((
                        Vec::new(),
                        format!("Pre-run Datron command `{line}` failed: {e}"),
                    ));
                }
            }
            let mut prev_datron_amp_abs: Option<f64> = None;
            let locked_datron_ac_r = if sweep.range_lock {
                sweep
                    .range_token
                    .trim()
                    .to_ascii_uppercase()
                    .strip_prefix('R')
                    .and_then(|s| s.parse::<u8>().ok())
            } else {
                None
            };
            for (pt_idx, &(amp_idx, freq_idx, amp_abs, freq_hz, is_ref_pt)) in
                schedule.iter().enumerate()
            {
                let a40b_r = if use_5790a && func_up == "ACI" {
                    Some(
                        config
                            .a40b_shunt_resistance_override_ohms
                            .or(config.external_shunt_ohms)
                            .unwrap_or_else(|| {
                                pandora_instruments::fluke5790a::default_a40b_shunt_ohms_for_current(
                                    amp_abs,
                                )
                            }),
                    )
                } else {
                    None
                };
                if is_both_sim && use_5790a {
                    self.hub.sim_bench.lock().external_shunt_ohms = a40b_r;
                }
                {
                    if self.check_abort_no_stby().is_err() {
                        let _ = datron.standby();
                        release_3458_only(&mut meter_3458);
                        if use_5790a || meter_5790.is_some() {
                            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                        }
                        recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                        return Err((records, "Aborted by operator".to_string()));
                    }
                    if self.wait_if_paused().is_err() {
                        let _ = datron.standby();
                        release_3458_only(&mut meter_3458);
                        if use_5790a || meter_5790.is_some() {
                            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                        }
                        recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                        return Err((records, "Aborted by operator".to_string()));
                    }
                    let expected_v = a40b_r.map_or(amp_abs, |rs| amp_abs * rs);
                    if use_5790a && expected_v < FLUKE_5790A_MIN_MEASURABLE_V {
                        continue;
                    }
                    self.emit_phase(
                        None,
                        &format!(
                            "AC Flatness {func_up}{}: {amp_abs:.5} {} @ {freq_hz:.1} Hz [{}/{}]",
                            if is_ref_pt { " [REF]" } else { "" },
                            sweep.unit,
                            pt_idx + 1,
                            total_pts
                        ),
                        (pt_idx as f32) / (total_pts.max(1) as f32),
                        true,
                    );
                    let max_attempts: usize = if config.dont_stop_on_faults { 2 } else { 1 };
                    for attempt in 1..=max_attempts {
                        if attempt > 1
                            && (self.check_abort_no_stby().is_err()
                                || self.wait_if_paused().is_err())
                        {
                            let _ = datron.standby();
                            release_3458_only(&mut meter_3458);
                            if use_5790a || meter_5790.is_some() {
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            }
                            recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                            return Err((records, "Aborted by operator".to_string()));
                        }
                        if let Some(ref mut m5790) = meter_5790 {
                            if let Err(e) = m5790.configure_measurement_with_options(
                                sweep.meter_5790a_input.to_driver_input(),
                                expected_v,
                                freq_hz,
                                sweep.dmm_range_override,
                                sweep.meter_5790a_ext_guard,
                                eff_5790_hires,
                                eff_5790_dfilt_mode.as_option_str(),
                                eff_5790_dfilt_restart.as_option_str(),
                            ) {
                                let err_s = e.to_string();
                                self.emit_5790a_fault(format!(
                                    "Fluke 5790A Datron AC Flatness configure ({amp_abs} {} @ {freq_hz} Hz): {err_s}",
                                    sweep.unit
                                ));
                                let _ = datron.standby();
                                prev_datron_amp_abs = None;
                                if config.dont_stop_on_faults {
                                    let _ = m5790.clear_and_resync();
                                    if attempt < max_attempts {
                                        self.log(
                                            LogLevel::Warn,
                                            format!(
                                                "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz configure faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — clearing link and retrying once: {err_s}",
                                                sweep.unit
                                            ),
                                        );
                                        continue;
                                    }
                                    self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz configure faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {err_s}",
                                            sweep.unit
                                        ),
                                    );
                                    break;
                                }
                                release_3458_only(&mut meter_3458);
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                                return Err((records, err_s));
                            }
                            if let Some(ref st5) = m5790.live_state {
                                let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                            }
                        } else if let Some(ref mut dmm) = meter_3458 {
                            if let Err(e) = dmm.configure_measurement_with_range(
                                cal_func,
                                amp_abs,
                                sweep.dmm_range_override,
                                Some(freq_hz),
                                Some(sweep.nplc),
                            ) {
                                let _ = datron.standby();
                                prev_datron_amp_abs = None;
                                if config.dont_stop_on_faults {
                                    if attempt < max_attempts {
                                        self.log(
                                            LogLevel::Warn,
                                            format!(
                                                "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz DMM configure faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — retrying once: {e}",
                                                sweep.unit
                                            ),
                                        );
                                        continue;
                                    }
                                    self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz DMM configure faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {e}",
                                            sweep.unit
                                        ),
                                    );
                                    break;
                                }
                                release_3458_only(&mut meter_3458);
                                return Err((records, e.to_string()));
                            }
                            dmm.emit_live_state(&self.ev_tx);
                        }
                        let req = if func_up == "ACI" {
                            DatronOutputRequest::aci(
                                if amp_abs > 0.19 {
                                    5
                                } else if amp_abs > 0.019 {
                                    4
                                } else if amp_abs > 0.0019 {
                                    3
                                } else if amp_abs > 0.00019 {
                                    2
                                } else {
                                    1
                                },
                                amp_abs,
                                freq_hz,
                                true,
                            )
                        } else {
                            let r_code = locked_datron_ac_r
                                .filter(|&r| (2..=8).contains(&r))
                                .unwrap_or(if amp_abs > 190.0 {
                                    8
                                } else if amp_abs > 19.0 {
                                    7
                                } else if amp_abs > 1.9 {
                                    6
                                } else if amp_abs > 0.19 {
                                    5
                                } else if amp_abs > 0.019 {
                                    4
                                } else if amp_abs > 0.0019 {
                                    3
                                } else {
                                    2
                                });
                            DatronOutputRequest::acv(r_code, amp_abs, freq_hz, false, true)
                        };
                        let datron_freq_only = prev_datron_amp_abs
                            .is_some_and(|pa| (pa - amp_abs).abs() <= pa.abs().max(1e-9) * 1e-9);
                        let stay_live_datron = sweep.keep_source_live
                            || config.keep_source_alive_5790a
                            || datron_freq_only;
                        let verified = match if stay_live_datron {
                            datron.program_and_verify_output_live_if_same_range(&req)
                        } else {
                            datron.program_and_verify_output(&req)
                        } {
                            Ok(v) => {
                                prev_datron_amp_abs = Some(amp_abs);
                                v
                            }
                            Err(e) => {
                                prev_datron_amp_abs = None;
                                let _ = datron.standby();
                                if config.dont_stop_on_faults {
                                    if attempt < max_attempts {
                                        self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — retrying once: {e}",
                                            sweep.unit
                                        ),
                                    );
                                        continue;
                                    }
                                    self.log(
                                    LogLevel::Warn,
                                    format!(
                                        "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {e}",
                                        sweep.unit
                                    ),
                                );
                                    break;
                                }
                                release_3458_only(&mut meter_3458);
                                if use_5790a || meter_5790.is_some() {
                                    self.emergency_reset_and_park_5790a(
                                        &park_cfg,
                                        meter_5790.as_mut(),
                                    );
                                }
                                return Err((records, e.to_string()));
                            }
                        };
                        let uut_spec_ppm = crate::datron_specs::lookup_datron_spec(
                            target_model,
                            d_intv,
                            cal_func,
                            amp_abs,
                            Some(freq_hz),
                        )
                        .and_then(|s| s.total_ppm);
                        let _ =
                            self.ev_tx
                                .send(EngineEvent::CalibratorState(CalibratorLiveState {
                                    state_certainty:
                                        pandora_instruments::HardwareStateCertainty::Verified,
                                    live_uncert_ppm: uut_spec_ppm,
                                    cur_post: "FRONT".to_string(),
                                    updated_at: Utc::now(),
                                    model: match target_model {
                                        DatronModel::Datron4808 => CalibratorModel::Datron4808,
                                        DatronModel::Datron4708 => CalibratorModel::Datron4708,
                                    },
                                    serial: target_model.display_name().to_string(),
                                    firmware: fw_v3.clone(),
                                    operate: verified.status.operate,
                                    high_voltage_active: verified.stb.high_voltage_active,
                                    function: Some(cal_func),
                                    output_value: verified.readback_value,
                                    output_unit: sweep.unit.clone(),
                                    frequency_hz: freq_hz,
                                    active_range: format!("R{}", verified.status.range_code),
                                    range_locked: !verified.status.autorange,
                                    ext_sense: verified.status.remote_sense,
                                    ext_guard: verified.status.remote_guard,
                                    boost_5725a: false,
                                    cal_switch_enabled: Some(verified.status.cal_enabled_w1),
                                    cal_temp_c: None,
                                    last_fault: None,
                                }));
                        let eff_soak = effective_sweep_soak_secs(
                            sweep.soak_secs,
                            (is_both_sim && config.sim_fast_settle).then_some(0.0),
                        );
                        if self
                            .wait_with_countdown_no_stby(
                                &format!("R{} @ {freq_hz:.0} Hz", req.range_code),
                                eff_soak,
                            )
                            .is_err()
                        {
                            let _ = datron.standby();
                            release_3458_only(&mut meter_3458);
                            if use_5790a || meter_5790.is_some() {
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                            }
                            recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                            return Err((records, "Aborted during soak".to_string()));
                        }
                        self.refresh_env_reading(&config.env_sensor, is_both_sim);
                        let total_reads =
                            sweep.samples_per_step.max(1) + sweep.reject_first_samples;
                        let mut meas_freq: Option<f64> = None;
                        let mut ref_u_ppm: Option<f64> = None;
                        let mut meter_tc: Option<f64> = None;
                        let lbl = format!("{amp_abs} {} @ {freq_hz:.0} Hz", sweep.unit);
                        let t0 = Instant::now();
                        let rds_vec = if let Some(ref mut m5790) = meter_5790 {
                            let mut v_out = Vec::with_capacity(total_reads);
                            let mut abort_or_err: Option<(bool, String)> = None;
                            for s_i in 0..total_reads {
                                if self.check_abort_no_stby().is_err() {
                                    abort_or_err = Some((true, "Aborted by operator".to_string()));
                                    break;
                                }
                                match m5790.measure_settled(tmo.max(Duration::from_secs(12))) {
                                    Ok(rdg) => {
                                        if rdg.uncert_ppm.is_some() {
                                            ref_u_ppm = rdg.uncert_ppm;
                                        }
                                        if rdg.freq_hz > 0.0 && rdg.freq_hz.is_finite() {
                                            meas_freq = Some(rdg.freq_hz);
                                        }
                                        if let Some(ref st5) = m5790.live_state {
                                            let _ = self
                                                .ev_tx
                                                .send(EngineEvent::Meter5790AState(st5.clone()));
                                        }
                                        let scaled = a40b_r.map_or(rdg.volts, |rs| rdg.volts / rs);
                                        let err_ppm =
                                            ((scaled - amp_abs) / amp_abs.abs().max(1e-12)) * 1e6;
                                        let _ = self.ev_tx.send(EngineEvent::LiveSample(
                                            LiveSampleEvent {
                                                point_label: lbl.clone(),
                                                function: func_up.clone(),
                                                stage: if s_i < sweep.reject_first_samples {
                                                    SampleStage::Settling
                                                } else {
                                                    SampleStage::Pre
                                                },
                                                sample_index: s_i + 1,
                                                target_samples: total_reads,
                                                elapsed_secs: t0.elapsed().as_secs_f64(),
                                                nominal: amp_abs,
                                                raw_reading: scaled,
                                                error_ppm: err_ppm,
                                                spec_ppm: uut_spec_ppm.unwrap_or(100.0),
                                                tur: None,
                                                meter_temp_c: None,
                                                env_temp_c: self.latest_env.map(|e| e.0),
                                                env_rh_pct: self.latest_env.map(|e| e.1),
                                                env_pressure_hpa: self.latest_env.and_then(|e| e.2),
                                                measured_freq_hz: meas_freq,
                                            },
                                        ));
                                        v_out.push(scaled);
                                    }
                                    Err(e) => {
                                        let err_s = e.to_string();
                                        self.emit_5790a_fault(format!(
                                        "Fluke 5790A Datron AC Flatness measurement ({lbl}): {err_s}"
                                    ));
                                        abort_or_err = Some((false, err_s));
                                        break;
                                    }
                                }
                            }
                            if let Some((recomp, msg)) = abort_or_err {
                                let _ = datron.standby();
                                prev_datron_amp_abs = None;
                                if config.dont_stop_on_faults && !recomp {
                                    let _ = m5790.clear_and_resync();
                                    if attempt < max_attempts {
                                        self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — clearing link and retrying once: {msg}",
                                            sweep.unit
                                        ),
                                    );
                                        continue;
                                    }
                                    self.log(
                                    LogLevel::Warn,
                                    format!(
                                        "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {msg}",
                                        sweep.unit
                                    ),
                                );
                                    break;
                                }
                                release_3458_only(&mut meter_3458);
                                self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
                                if recomp {
                                    recompute_ac_flatness_relative_metrics(
                                        &mut records,
                                        sweep.ref_freq_hz,
                                    );
                                }
                                return Err((records, msg));
                            }
                            if ref_u_ppm.is_none() {
                                ref_u_ppm = manual_specs::fluke_5790a_acv_uncert_ppm_on_range(
                                    sweep.dmm_range_override,
                                    expected_v,
                                    freq_hz,
                                    config.ref_spec_interval,
                                );
                            }
                            v_out
                        } else {
                            let dmm = meter_3458.as_mut().unwrap();
                            let stop_ref = &self.emergency_stop;
                            let ev_tx_ref = &self.ev_tx;
                            let latest_env = self.latest_env;
                            let out_v = match dmm.read_burst_streaming_cancellable(
                                total_reads,
                                sweep.nplc,
                                || stop_ref.load(Ordering::SeqCst),
                                |i, val, st| {
                                    let err_ppm =
                                        ((val - amp_abs) / amp_abs.abs().max(1e-12)) * 1e6;
                                    let _ =
                                        ev_tx_ref.send(EngineEvent::LiveSample(LiveSampleEvent {
                                            point_label: lbl.clone(),
                                            function: func_up.clone(),
                                            stage: if i < sweep.reject_first_samples {
                                                SampleStage::Settling
                                            } else {
                                                SampleStage::Pre
                                            },
                                            sample_index: i + 1,
                                            target_samples: total_reads,
                                            elapsed_secs: t0.elapsed().as_secs_f64(),
                                            nominal: amp_abs,
                                            raw_reading: val,
                                            error_ppm: err_ppm,
                                            spec_ppm: uut_spec_ppm.unwrap_or(100.0),
                                            tur: None,
                                            meter_temp_c: st.and_then(|s| s.internal_temp_c),
                                            env_temp_c: latest_env.map(|e| e.0),
                                            env_rh_pct: latest_env.map(|e| e.1),
                                            env_pressure_hpa: latest_env.and_then(|e| e.2),
                                            measured_freq_hz: Some(freq_hz),
                                        }));
                                    if let Some(st) = st {
                                        let _ = ev_tx_ref.send(EngineEvent::MeterState(st.clone()));
                                    }
                                    std::ops::ControlFlow::Continue(())
                                },
                            ) {
                                Ok(v) => v,
                                Err(e) => {
                                    let _ = datron.standby();
                                    prev_datron_amp_abs = None;
                                    if config.dont_stop_on_faults
                                        && !self.emergency_stop.load(Ordering::SeqCst)
                                    {
                                        if attempt < max_attempts {
                                            self.log(
                                            LogLevel::Warn,
                                            format!(
                                                "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz DMM burst faulted on attempt {attempt}/{max_attempts} (`Don't stop with faults` active) — retrying once: {e}",
                                                sweep.unit
                                            ),
                                        );
                                            continue;
                                        }
                                        self.log(
                                        LogLevel::Warn,
                                        format!(
                                            "Datron AC Flatness step {amp_abs} {} @ {freq_hz:.0} Hz DMM burst faulted on retry (attempt {attempt}/{max_attempts}, `Don't stop with faults` active) — skipping point: {e}",
                                            sweep.unit
                                        ),
                                    );
                                        break;
                                    }
                                    release_3458_only(&mut meter_3458);
                                    if use_5790a || meter_5790.is_some() {
                                        self.emergency_reset_and_park_5790a(
                                            &park_cfg,
                                            meter_5790.as_mut(),
                                        );
                                    }
                                    return Err((records, e.to_string()));
                                }
                            };
                            let _ = dmm.query_temp_c();
                            meter_tc = dmm.internal_temp_c();
                            ref_u_ppm = manual_specs::meter_3458a_uncertainty_for_tier(
                                &func_up,
                                amp_abs,
                                freq_hz,
                                config.ref_spec_interval,
                                config.effective_meter_ref_tier(),
                                sweep.dmm_range_override,
                            );
                            out_v
                        };
                        let st = SampleBurstStats::compute_with_discard(
                            amp_abs,
                            rds_vec,
                            sweep.reject_first_samples,
                            ref_u_ppm,
                        );
                        let abs_err = st.mean - amp_abs;
                        let error_ppm = (abs_err / amp_abs) * 1e6;
                        let error_pct = error_ppm / 10_000.0;
                        let error_db = crate::protocol::flatness_gain_db(st.mean / amp_abs);
                        let pct_of_spec =
                            uut_spec_ppm.map(|sp| (error_ppm / sp.abs().max(1e-9)) * 100.0);
                        let mut rec = AcFlatnessPointRecord {
                            point_index: pt_idx,
                            amp_index: amp_idx,
                            freq_index: freq_idx,
                            completed_at: Utc::now(),
                            function: func_up.clone(),
                            range_token: format!("R{}", req.range_code),
                            programmed_amplitude: amp_abs,
                            unit: sweep.unit.clone(),
                            programmed_freq_hz: freq_hz,
                            measured_freq_hz: meas_freq,
                            measured_mean: st.mean,
                            measured_median: st.median,
                            abs_error: abs_err,
                            error_ppm,
                            error_pct,
                            error_db,
                            flatness_vs_ref_ppm: None,
                            stdev_ppm: st.stdev_ppm,
                            ref_uncert_ppm: ref_u_ppm,
                            uut_spec_ppm,
                            pct_of_spec,
                            kept_samples: st.effective_kept_count(),
                            discarded_samples: st.effective_discarded_count(),
                            meter_temp_c: meter_tc,
                            env_temp_c: self.latest_env.map(|e| e.0),
                            env_rh_pct: self.latest_env.map(|e| e.1),
                            env_pressure_hpa: self.latest_env.and_then(|e| e.2),
                            raw_readings: st.all_raw_kept_readings().to_vec(),
                            discarded_readings: st.all_raw_discarded_readings().to_vec(),
                            is_reference_point: is_ref_pt,
                            annotation: is_ref_pt.then(|| "Reference Point".to_string()),
                        };
                        records.push(rec.clone());
                        recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
                        if let Some(updated) = records.last() {
                            rec.flatness_vs_ref_ppm = updated.flatness_vs_ref_ppm;
                            rec.error_db = updated.error_db;
                        }
                        let _ = self.ev_tx.send(EngineEvent::AcFlatnessPointCompleted(rec));
                        break;
                    }
                }
            }
            let _ = datron.restore_safe_idle_state();
            let _ = self
                .ev_tx
                .send(EngineEvent::CalibratorState(datron_standby_state(
                    target_model,
                    &fw_v3,
                )));
        }

        release_3458_only(&mut meter_3458);
        if use_5790a || meter_5790.is_some() {
            self.emergency_reset_and_park_5790a(&park_cfg, meter_5790.as_mut());
        }
        recompute_ac_flatness_relative_metrics(&mut records, sweep.ref_freq_hz);
        let stamp = Utc::now().format("%Y%m%d_%H%M%S");
        let out_path = config.output_dir.join(format!(
            "ac_flatness_{}_{stamp}.dsv",
            func_up.to_ascii_lowercase()
        ));
        match export_ac_flatness_records(&records, &out_path, true) {
            Ok(()) => {
                self.log(
                    LogLevel::Success,
                    format!(
                        "Saved 2D AC Flatness sweep ({} points) -> {}",
                        records.len(),
                        out_path.display()
                    ),
                );
            }
            Err(e) => {
                let msg = format!(
                    "Failed to save 2D AC Flatness sweep to {}: {e}",
                    out_path.display()
                );
                self.log(LogLevel::Error, msg.clone());
                let _ = self.ev_tx.send(EngineEvent::StorageFault {
                    source: "AC Flatness Sweep DSV".to_string(),
                    message: Some(msg),
                });
            }
        }
        Ok(records)
    }

    fn run_datron_campaign(
        &mut self,
        config: &RunConfiguration,
        phases: &[CalibrationPhase],
        is_both_sim: bool,
    ) -> Result<String, CampaignAbort> {
        let tmo = config.io_timeout();
        let cal_tgt = config
            .calibrator_endpoint
            .format_bus_target(config.calibrator_family.short_label(), false);
        let auto_gate = is_both_sim && config.auto_confirm_gates_in_sim;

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
            }
        } else if config.operation_mode == crate::OperationMode::ExtendedCalibration {
            WriteGateMode::ExtendedStandardOutput {
                allow_hv_above_100v: config.allow_hv_above_100v,
            }
        } else {
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: config.allow_hv_above_100v,
            }
        };

        let mut eff_cfg = config.clone();
        if eff_cfg.point_profile == VerificationPointProfile::CustomTable {
            if eff_cfg.custom_points.is_empty() {
                let dm = match eff_cfg.calibrator_family {
                    CalibratorFamily::Datron4708 => DatronModel::Datron4708,
                    _ => DatronModel::Datron4808,
                };
                eff_cfg.custom_points = crate::protocol::default_editable_points_for_datron_profile(
                    dm,
                    DatronSpecInterval::Days90,
                    VerificationPointProfile::ServiceManual,
                    eff_cfg.use_5790a_for_acv,
                );
            } else {
                backfill_missing_custom_point_functions(
                    &mut eff_cfg.custom_points,
                    eff_cfg.point_profile,
                );
            }
        }
        if eff_cfg.point_profile == VerificationPointProfile::Fluke5790AAcv
            && !eff_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("ACV") || f.eq_ignore_ascii_case("ACI"))
        {
            eff_cfg.enabled_functions.push("ACV".to_string());
        }
        let config = &eff_cfg;

        let is_5790a_acv_profile = config.point_profile == VerificationPointProfile::Fluke5790AAcv;
        let has_custom_5790a = config.point_profile == VerificationPointProfile::CustomTable
            && config
                .custom_points
                .iter()
                .any(|p| p.enabled && p.detector_override == PointDetectorChoice::Fluke5790A);
        let needs_5790a = is_5790a_acv_profile
            || config.use_5790a_for_acv
            || config.use_5790a_for_aci
            || has_custom_5790a
            || (!config.meter_3458a_enabled && config.meter_5790a_endpoint.is_some());
        let needs_3458a = config.meter_3458a_enabled
            && (needs_unlock
                || (!is_5790a_acv_profile && !config.enabled_functions.is_empty())
                || (config.point_profile == VerificationPointProfile::CustomTable
                    && config.custom_points.iter().any(|p| {
                        p.enabled
                            && !matches!(
                                p.detector_override,
                                PointDetectorChoice::Auto | PointDetectorChoice::Fluke5790A
                            )
                    })));

        let mut cal_sess = self
            .hub
            .open_session_with_timeout(&cal_tgt, config.calibrator_endpoint.clone(), cal_gate, tmo)
            .map_err(|e| CampaignAbort::Error(format!("Datron connect failed: {e}")))?;
        let mut meter_5790a = if needs_5790a {
            let drv5790 = self
                .open_and_init_5790a(
                    config,
                    None,
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: true,
                    },
                )
                .map_err(CampaignAbort::Error)?;
            Some(drv5790)
        } else {
            None
        };
        let mut meter = if needs_3458a {
            let dmm_lbl = config.primary_dmm.label();
            let dmm_tgt = config
                .meter_endpoint
                .format_bus_target(config.primary_dmm.short_label(), true);
            let sess = self
                .hub
                .open_session_with_timeout(
                    &dmm_tgt,
                    config.meter_endpoint.clone(),
                    WriteGateMode::VerificationOutput {
                        allow_hv_above_100v: config.allow_hv_above_100v,
                    },
                    tmo,
                )
                .map_err(|e| {
                    self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                    CampaignAbort::Error(format!("{dmm_lbl} connect failed: {e}"))
                })?;
            Some(PrimaryDmmSession::new(sess, config, tmo))
        } else {
            None
        };

        let release_datron_3458 = |m3458: &mut Option<PrimaryDmmSession>| {
            if let Some(ref mut d) = m3458 {
                d.release_to_free_run();
            }
        };

        let mut datron = Datron4708Driver::with_timeout(&mut *cal_sess, tmo);
        let id = datron
            .identify()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        let _ = datron
            .standby()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;
        let res_base = datron
            .detect_resistance_range_base()
            .map_err(|e| CampaignAbort::Error(e.to_string()))?;

        let selected_model = match config.calibrator_family {
            CalibratorFamily::Datron4708 => DatronModel::Datron4708,
            _ => DatronModel::Datron4808,
        };
        if id.model_verified && id.model != selected_model {
            let msg = format!(
                "Selected model {} disagrees with connected Datron V3='{}' ({})",
                selected_model.display_name(),
                id.firmware_v3,
                id.model.display_name()
            );
            if needs_unlock {
                let _ = datron.standby();
                return Err(CampaignAbort::Error(format!(
                    "Refused Datron adjustment: {msg}"
                )));
            }
            self.log(LogLevel::Warn, msg);
        } else if !id.model_verified {
            let msg = format!(
                "Datron V3='{}' is not in the known 4708/4808 firmware table; verify physical chassis and installed options",
                id.firmware_v3
            );
            if needs_unlock && !is_both_sim {
                let _ = datron.standby();
                return Err(CampaignAbort::Error(format!(
                    "Refused automated Datron adjustment on unverified V3='{}': confirm firmware part number first",
                    id.firmware_v3
                )));
            }
            self.log(LogLevel::Warn, msg);
        }
        let target_model = selected_model;
        self.log(
            LogLevel::Info,
            format!(
                "Identified {} (V3='{}', X8='{}', F4 Resistance mapping: {:?})",
                target_model.display_name(),
                id.firmware_v3,
                id.cal_message_x8.trim(),
                res_base
            ),
        );

        self.meter_blank_display_flag
            .store(config.meter_3458a_blank_display, Ordering::SeqCst);
        if let Some(ref mut dmm) = meter {
            let dmm_lbl = dmm.kind().label();
            dmm.identify_with_timeout(tmo)
                .map_err(CampaignAbort::Error)?;
            dmm.initialize_for_metrology(config.nplc)
                .map_err(CampaignAbort::Error)?;
            dmm.set_ac_aperture_secs(config.ac_aperture_secs);
            if self.meter_blank_display_flag.load(Ordering::SeqCst) {
                let _ = dmm.set_display_blank(true);
            } else if let Some(m3458) = dmm.as_3458a_mut() {
                let _ = m3458.query_display_state();
            }
            if let Some(is_front) = dmm.query_terminals_front().map_err(|e| {
                CampaignAbort::Error(format!("{dmm_lbl} terminal check failed: {e}"))
            })? {
                if !is_front {
                    let _ = datron.standby();
                    release_datron_3458(&mut meter);
                    if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                        self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                    }
                    return Err(CampaignAbort::Error(format!(
                        "{dmm_lbl} Front/Rear switch is set to REAR; switch to FRONT"
                    )));
                }
            }
            let _ = dmm.query_temp_c();
            dmm.emit_live_state(&self.ev_tx);
        }

        for line in config
            .pre_run_calibrator_cmds
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            if let Err(e) = datron.session_mut().write(line, tmo) {
                let _ = datron.standby();
                release_datron_3458(&mut meter);
                if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                    self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                }
                return Err(CampaignAbort::Error(format!(
                    "Pre-run Datron command `{line}` failed: {e}"
                )));
            }
        }
        if let Some(ref mut dmm) = meter {
            let dmm_lbl = dmm.kind().label();
            for line in config
                .pre_run_meter_cmds
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                if let Err(e) = dmm.write_raw(line, tmo) {
                    let _ = datron.standby();
                    release_datron_3458(&mut meter);
                    if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                        self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                    }
                    return Err(CampaignAbort::Error(format!(
                        "Pre-run {dmm_lbl} command `{line}` failed: {e}"
                    )));
                }
            }
        }

        if phases.contains(&CalibrationPhase::PreflightAndBackup) {
            self.emit_phase(
                Some(CalibrationPhase::PreflightAndBackup),
                "Datron Preflight: Backing up X0..X8 calibration stores...",
                0.08,
                true,
            );
            let manifest = datron.backup_calibration_stores().map_err(|e| {
                let _ = datron.standby();
                CampaignAbort::Error(e.to_string())
            })?;
            std::fs::create_dir_all(&config.output_dir).map_err(|e| {
                let _ = datron.standby();
                CampaignAbort::Error(format!(
                    "Failed to create Datron backup directory ({}): {e}",
                    config.output_dir.display()
                ))
            })?;
            let stamp = Utc::now().format("%Y%m%d_%H%M%S");
            let path = config.output_dir.join(format!(
                "datron_{}_cal_stores_{stamp}.json",
                target_model.short_name()
            ));
            let tmp_path = path.with_extension("json.tmp");
            let json_s = serde_json::to_string_pretty(&manifest).map_err(|e| {
                let _ = datron.standby();
                CampaignAbort::Error(format!("Failed to serialize Datron X0..X8 backup: {e}"))
            })?;
            std::fs::write(&tmp_path, json_s.as_bytes()).map_err(|e| {
                let _ = datron.standby();
                CampaignAbort::Error(format!(
                    "Failed to write temporary Datron backup ({}): {e}",
                    tmp_path.display()
                ))
            })?;
            std::fs::rename(&tmp_path, &path).map_err(|e| {
                let _ = std::fs::remove_file(&tmp_path);
                let _ = datron.standby();
                CampaignAbort::Error(format!(
                    "Failed to commit Datron backup ({}): {e}",
                    path.display()
                ))
            })?;
            let readback = std::fs::read(&path).map_err(|e| {
                let _ = datron.standby();
                CampaignAbort::Error(format!(
                    "Failed to read back Datron backup ({}): {e}",
                    path.display()
                ))
            })?;
            if readback != json_s.as_bytes() {
                let _ = datron.standby();
                return Err(CampaignAbort::Error(format!(
                    "Datron backup read-back verification mismatch ({})",
                    path.display()
                )));
            }
            self.log(
                LogLevel::Success,
                format!(
                    "Saved & verified Datron X0..X8 store backup ({} entries) -> {}",
                    manifest.entries.len(),
                    path.display()
                ),
            );
        }

        let spec_interval = match config.ref_spec_interval {
            manual_specs::CalInterval::Hours24 => DatronSpecInterval::Hours24,
            manual_specs::CalInterval::Days90 => DatronSpecInterval::Days90,
            manual_specs::CalInterval::Year1 | manual_specs::CalInterval::Years2 => {
                DatronSpecInterval::Year1
            }
        };
        let options = config.effective_datron_options();

        if needs_unlock {
            let stamp_16 = format!("CAL {:<12}", Utc::now().format("%Y-%m-%d"));
            let all_autocal_rows = generate_datron_autocal_table(
                target_model,
                &options,
                res_base,
                config.allow_hv_above_100v,
                &stamp_16,
            );
            let want_zero = phases.contains(&CalibrationPhase::ZeroCalibration);
            let want_master = phases.contains(&CalibrationPhase::ExternalArtifactCal);
            let want_gain =
                phases.contains(&CalibrationPhase::RangeAdjustment) && config.perform_adjustment;
            let fn_enabled = |f: pandora_instruments::datron4708::DatronFunction| -> bool {
                if config.enabled_functions.is_empty() {
                    return true;
                }
                let code = match f {
                    pandora_instruments::datron4708::DatronFunction::DcVolts => "DCV",
                    pandora_instruments::datron4708::DatronFunction::AcVolts => "ACV",
                    pandora_instruments::datron4708::DatronFunction::DcCurrent => "DCI",
                    pandora_instruments::datron4708::DatronFunction::AcCurrent => "ACI",
                    pandora_instruments::datron4708::DatronFunction::Resistance => "OHM",
                };
                config
                    .enabled_functions
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(code))
            };
            let op_rows: Vec<_> = all_autocal_rows
                .iter()
                .filter(|row| match &row.request {
                    pandora_instruments::datron4708::DatronAutocalStepRequest::ZeroPrecal {
                        function,
                        ..
                    } => want_zero && fn_enabled(*function),
                    pandora_instruments::datron4708::DatronAutocalStepRequest::MasterStandardTransfer { .. } => {
                        want_master
                    }
                    pandora_instruments::datron4708::DatronAutocalStepRequest::GainCalibrate {
                        function,
                        ..
                    } => want_gain && fn_enabled(*function),
                    pandora_instruments::datron4708::DatronAutocalStepRequest::DcLinearity {
                        ..
                    } => {
                        want_gain
                            && fn_enabled(pandora_instruments::datron4708::DatronFunction::DcVolts)
                    }
                    _ => false,
                })
                .cloned()
                .collect();
            let autocal_rows: Vec<_> = if op_rows.is_empty() {
                Vec::new()
            } else {
                let mut filtered = Vec::with_capacity(op_rows.len() + 3);
                if let Some(en) = all_autocal_rows.iter().find(|r| {
                    matches!(
                        r.request,
                        pandora_instruments::datron4708::DatronAutocalStepRequest::EnableCalMode
                    )
                }) {
                    filtered.push(en.clone());
                }
                filtered.extend(op_rows);
                if let Some(st) = all_autocal_rows.iter().find(|r| {
                    matches!(
                        r.request,
                        pandora_instruments::datron4708::DatronAutocalStepRequest::StampAideMemoire { .. }
                    )
                }) {
                    filtered.push(st.clone());
                }
                if let Some(dis) = all_autocal_rows.iter().find(|r| {
                    matches!(
                        r.request,
                        pandora_instruments::datron4708::DatronAutocalStepRequest::DisableCalMode
                    )
                }) {
                    filtered.push(dis.clone());
                }
                filtered
            };
            let mut active_lead: Option<DatronLeadSetup> = None;
            for row in &autocal_rows {
                if self.check_abort_no_stby().is_err() {
                    let _ = datron.standby();
                    release_datron_3458(&mut meter);
                    if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                        self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                    }
                    return Err(CampaignAbort::EmergencyStop);
                }
                if active_lead != Some(row.lead_setup) || row.external_artifact_prompt.is_some() {
                    let standby_confirmed = datron.standby().is_ok();
                    if standby_confirmed {
                        let _ =
                            self.ev_tx
                                .send(EngineEvent::CalibratorState(datron_standby_state(
                                    target_model,
                                    &id.firmware_v3,
                                )));
                    }
                    let row_uses_4w = matches!(
                        row.request,
                        pandora_instruments::datron4708::DatronAutocalStepRequest::ZeroPrecal {
                            function: pandora_instruments::datron4708::DatronFunction::Resistance,
                            remote_sense: true,
                            ..
                        } | pandora_instruments::datron4708::DatronAutocalStepRequest::GainCalibrate {
                            function: pandora_instruments::datron4708::DatronFunction::Resistance,
                            remote_sense: true,
                            ..
                        }
                    );
                    let grp = match row.lead_setup {
                        DatronLeadSetup::Rs1KelvinSense => {
                            if row_uses_4w {
                                WiringGroup::DmmResistance4WLeads
                            } else {
                                WiringGroup::DmmVoltageLeads
                            }
                        }
                        DatronLeadSetup::Rs2HighVoltage => WiringGroup::DmmHighVoltage2WireLeads,
                        DatronLeadSetup::Rs3CurrentTerminals => WiringGroup::DmmCurrentLeads {
                            external_shunt_ohms: None,
                        },
                    };
                    let instructions = match &row.external_artifact_prompt {
                        Some(step) if active_lead != Some(row.lead_setup) => {
                            format!("{}\n{step}", row.lead_setup.operator_prompt())
                        }
                        Some(step) => step.clone(),
                        None => row.lead_setup.operator_prompt().to_string(),
                    };
                    match self.await_meter_only_gate(
                        OperatorGate::WiringChange {
                            group: grp,
                            title: format!("{} — {}", row.step_id, row.description),
                            instructions,
                        },
                        auto_gate,
                        self.gate_context(GateCalibrator::Datron, standby_confirmed),
                    )? {
                        GateDecision::AbortToStandby => {
                            let _ = datron.standby();
                            release_datron_3458(&mut meter);
                            if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                                self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                            }
                            return Err(CampaignAbort::GateAborted);
                        }
                        GateDecision::SkipStep => continue,
                        _ => active_lead = Some(row.lead_setup),
                    }
                }
                if let Err(e) = datron.run_autocal_step(&row.request) {
                    let _ = datron.standby();
                    release_datron_3458(&mut meter);
                    if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                        self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                    }
                    return Err(CampaignAbort::Error(e.to_string()));
                }
            }
        }

        #[derive(Clone, Default)]
        struct DatronRowOverrides {
            custom_ref_ppm: Option<f64>,
            samples_override: Option<usize>,
            reject_override: Option<usize>,
            nplc_override: Option<f64>,
            aper_override: Option<f64>,
            soak_delay_secs: Option<f64>,
            detector_override: PointDetectorChoice,
            gate_before: Option<String>,
            gate_wiring: Option<WiringGroup>,
        }

        let build_datron_point_from_editable = |cp: &crate::protocol::EditableTestPoint| -> Option<(
            crate::datron_specs::DatronVerificationPoint,
            DatronRowOverrides,
        )> {
            if !cp.enabled {
                return None;
            }
            let fc = cp.function.trim().to_ascii_uppercase();
            if !config
                .enabled_functions
                .iter()
                .any(|ef| ef.eq_ignore_ascii_case(&fc))
            {
                return None;
            }
            let cal_function = match fc.as_str() {
                "DCV" => CalFunction::DcVolts,
                "ACV" => CalFunction::AcVolts,
                "DCI" => CalFunction::DcCurrent,
                "ACI" => CalFunction::AcCurrent,
                "OHM2W" | "RES2W" => CalFunction::Resistance2W,
                "OHM" | "OHMF" | "RES4W" => {
                    if cp.sense_mode == crate::protocol::SenseModeChoice::TwoWire
                        || cp.value.abs() >= 10.0e6
                    {
                        CalFunction::Resistance2W
                    } else {
                        CalFunction::Resistance4W
                    }
                }
                _ => CalFunction::DcVolts,
            };

            let rt = cp.range_token.trim().to_ascii_uppercase();
            let range_code = if matches!(
                cal_function,
                CalFunction::Resistance4W | CalFunction::Resistance2W
            ) {
                if cp.value.abs() < 1e-6 {
                    res_base.range_code_for_decade_index(0).unwrap_or(2)
                } else if let Ok(rc) = res_base.range_code_for_nominal_ohms(cp.value.abs()) {
                    rc
                } else if let Some(rest) = rt.strip_prefix('R') {
                    rest.parse::<u8>().unwrap_or(5)
                } else {
                    res_base.range_code_for_decade_index(3).unwrap_or(5)
                }
            } else if let Some(rest) = rt.strip_prefix('R') {
                rest.parse::<u8>().unwrap_or(5)
            } else if matches!(
                cal_function,
                CalFunction::DcCurrent | CalFunction::AcCurrent
            ) {
                if rt.contains("100") && (rt.contains("UA") || rt.contains("µA")) {
                    1
                } else if rt.contains("100") && rt.contains("MA") {
                    4
                } else if rt.contains("10") && rt.contains("MA") {
                    3
                } else if rt.contains('1') && rt.contains("MA") {
                    2
                } else if rt.contains("10") && rt.contains('A') {
                    6
                } else {
                    5
                }
            } else if rt.contains("100") && (rt.contains("UV") || rt.contains("µV")) {
                1
            } else if rt.contains("100") && rt.contains("MV") {
                4
            } else if rt.contains("10") && rt.contains("MV") {
                3
            } else if rt.contains('1') && rt.contains("MV") {
                2
            } else if rt.contains("1000") && rt.contains('V') {
                8
            } else if rt.contains("100") && rt.contains('V') {
                7
            } else if rt.contains("10") && rt.contains('V') {
                6
            } else {
                5
            };

            // DCV and ACV both default to 2-wire Local Sense (`S0=`, `remote_sense = false`);
            // 4-wire Kelvin sense (`S1=`) is only used by default for 4W Resistance.
            let default_remote_sense = matches!(cal_function, CalFunction::Resistance4W);
            let remote_sense = match cp.sense_mode {
                crate::protocol::SenseModeChoice::Auto => default_remote_sense,
                crate::protocol::SenseModeChoice::TwoWire => false,
                crate::protocol::SenseModeChoice::FourWire => true,
            };

            let output_request = match cal_function {
                CalFunction::DcVolts => {
                    DatronOutputRequest::dcv(range_code, cp.value, remote_sense, true)
                }
                CalFunction::AcVolts | CalFunction::WidebandAc => DatronOutputRequest::acv(
                    range_code,
                    cp.value,
                    cp.freq_hz.max(10.0),
                    remote_sense,
                    true,
                ),
                CalFunction::DcCurrent => DatronOutputRequest::dci(range_code, cp.value, true),
                CalFunction::AcCurrent => {
                    DatronOutputRequest::aci(range_code, cp.value, cp.freq_hz.max(10.0), true)
                }
                CalFunction::Resistance4W | CalFunction::Resistance2W => {
                    DatronOutputRequest::resistance_cardinal(
                        range_code,
                        cp.value.abs() < 1e-6,
                        remote_sense,
                        true,
                    )
                }
            };

            let datron_function = match cal_function {
                CalFunction::DcVolts => pandora_instruments::datron4708::DatronFunction::DcVolts,
                CalFunction::AcVolts | CalFunction::WidebandAc => {
                    pandora_instruments::datron4708::DatronFunction::AcVolts
                }
                CalFunction::DcCurrent => {
                    pandora_instruments::datron4708::DatronFunction::DcCurrent
                }
                CalFunction::AcCurrent => {
                    pandora_instruments::datron4708::DatronFunction::AcCurrent
                }
                CalFunction::Resistance4W | CalFunction::Resistance2W => {
                    pandora_instruments::datron4708::DatronFunction::Resistance
                }
            };

            let lead_setup = if (range_code == 8
                && matches!(cal_function, CalFunction::DcVolts | CalFunction::AcVolts))
                || (cal_function == CalFunction::DcVolts && cp.value.abs() > 200.0)
                || (cal_function == CalFunction::AcVolts && cp.value.abs() > 140.0)
            {
                DatronLeadSetup::Rs2HighVoltage
            } else if cal_function == CalFunction::DcCurrent
                || cal_function == CalFunction::AcCurrent
            {
                DatronLeadSetup::Rs3CurrentTerminals
            } else {
                DatronLeadSetup::Rs1KelvinSense
            };

            let unit_st = match cp.unit.trim().to_ascii_uppercase().as_str() {
                "A" => "A",
                "OHM" => "OHM",
                _ => "V",
            };
            let freq_opt = (cp.freq_hz > 0.0).then_some(cp.freq_hz);
            let is_zero = cp.value.abs() <= 1e-15;
            let zero_fs = if is_zero {
                Some(match cal_function {
                    CalFunction::DcVolts => match range_code {
                        1 => 100.0e-6,
                        2 => 1.0e-3,
                        3 => 10.0e-3,
                        4 => 100.0e-3,
                        5 => 1.0,
                        6 => 10.0,
                        7 => 100.0,
                        _ => 1000.0,
                    },
                    CalFunction::DcCurrent => match range_code {
                        1 => 100.0e-6,
                        2 => 1.0e-3,
                        3 => 10.0e-3,
                        4 => 100.0e-3,
                        5 => 1.0,
                        _ => 10.0,
                    },
                    _ => 10.0,
                })
            } else {
                None
            };
            let spec = if let Some(fs_v) = zero_fs {
                crate::datron_specs::lookup_datron_zero_spec(
                    target_model,
                    spec_interval,
                    cal_function,
                    fs_v,
                )
                .or_else(|| {
                    crate::datron_specs::lookup_datron_spec(
                        target_model,
                        spec_interval,
                        cal_function,
                        0.0,
                        None,
                    )
                })
            } else {
                crate::datron_specs::lookup_datron_spec(
                    target_model,
                    spec_interval,
                    cal_function,
                    cp.value,
                    freq_opt,
                )
            }
            .unwrap_or(crate::datron_specs::DatronSpecTolerance {
                model: target_model,
                interval: spec_interval,
                gain_ppm: 10.0,
                floor_si: 0.0,
                total_abs_si: cp.value.abs().max(1.0) * 10.0e-6,
                total_ppm: Some(10.0),
            });

            Some((
                crate::datron_specs::DatronVerificationPoint {
                    point_id: format!("{fc}_R{range_code}_CUSTOM"),
                    model: target_model,
                    lead_setup,
                    datron_function,
                    cal_function,
                    range_code,
                    range_label: format!("R{range_code}"),
                    nominal_value: cp.value,
                    unit: unit_st,
                    frequency_hz: freq_opt,
                    remote_sense,
                    requires_hv_unlock: match cal_function {
                        CalFunction::DcVolts => range_code == 8 || cp.value.abs() > 100.0,
                        CalFunction::AcVolts => range_code == 8 || cp.value.abs() > 75.0,
                        _ => false,
                    },
                    requires_external_standard: (cal_function == CalFunction::AcVolts
                        && (cp.value.abs() > 700.0 || cp.value.abs() < 5.0e-3))
                        || (cal_function == CalFunction::DcVolts && cp.value.abs() > 1005.0)
                        || (matches!(
                            cal_function,
                            CalFunction::DcCurrent | CalFunction::AcCurrent
                        ) && cp.value.abs() > 1.05),
                    output_request,
                    spec,
                    suite_code: fc,
                    dmm_range_override: cp.dmm_range_override,
                    zero_ref_scale: zero_fs,
                },
                DatronRowOverrides {
                    custom_ref_ppm: cp.custom_ref_uncert_ppm,
                    samples_override: cp.samples_override,
                    reject_override: cp.reject_override,
                    nplc_override: cp.nplc_override,
                    aper_override: cp.aper_override,
                    soak_delay_secs: cp.soak_delay_secs,
                    detector_override: cp.detector_override,
                    gate_before: cp.gate_before.clone(),
                    gate_wiring: cp.wiring_group,
                },
            ))
        };

        let mut completed_pts = 0usize;
        let mut measured_pts = 0usize;
        let mut skipped_pts = 0usize;
        if phases.contains(&CalibrationPhase::PerformanceVerification)
            || (phases.contains(&CalibrationPhase::RangeAdjustment) && !config.perform_adjustment)
        {
            let mut filtered: Vec<(
                crate::datron_specs::DatronVerificationPoint,
                DatronRowOverrides,
            )> = Vec::new();
            if config.point_profile == VerificationPointProfile::CustomTable {
                let mut pending_gate: Option<(String, Option<WiringGroup>)> = None;
                for cp in &config.custom_points {
                    if !cp.enabled {
                        continue;
                    }
                    if cp.is_gate_row() {
                        let msg = cp
                            .gate_before
                            .clone()
                            .unwrap_or_else(|| "Verify wiring before continuing".to_string());
                        pending_gate = Some((msg, cp.wiring_group));
                        continue;
                    }
                    if let Some((pt, mut ov)) = build_datron_point_from_editable(cp) {
                        if let Some((g_msg, g_wire)) = pending_gate.take() {
                            ov.gate_before = Some(g_msg);
                            ov.gate_wiring = g_wire;
                        }
                        filtered.push((pt, ov));
                    }
                }
            } else if config.point_profile == VerificationPointProfile::Fluke5790AAcv {
                let use_inp1 =
                    config.meter_5790a_input == crate::protocol::Meter5790AInputChoice::Input1;
                let include_acv = config
                    .enabled_functions
                    .iter()
                    .any(|ef| ef.trim().eq_ignore_ascii_case("ACV"))
                    || !config
                        .enabled_functions
                        .iter()
                        .any(|ef| ef.trim().eq_ignore_ascii_case("ACI"));
                let include_aci = config
                    .enabled_functions
                    .iter()
                    .any(|ef| ef.trim().eq_ignore_ascii_case("ACI"));
                if include_acv {
                    for cp in
                        fluke_5790a_alternate_acv_points(config.calibrator_family, false, use_inp1)
                    {
                        if let Some(pair) = build_datron_point_from_editable(&cp) {
                            filtered.push(pair);
                        }
                    }
                }
                if include_aci {
                    for cp in fluke_5790a_granular_aci_points(true) {
                        if let Some(pair) = build_datron_point_from_editable(&cp) {
                            filtered.push(pair);
                        }
                    }
                }
            } else {
                let all_pts = generate_datron_verification_table_for_profile(
                    target_model,
                    spec_interval,
                    config.point_profile,
                    &options,
                    res_base,
                    config.use_5790a_for_acv,
                );
                for p in all_pts {
                    let sc = p.suite_code.as_str();
                    if !config
                        .enabled_functions
                        .iter()
                        .any(|ef| ef.trim().eq_ignore_ascii_case(sc))
                    {
                        continue;
                    }
                    filtered.push((p, DatronRowOverrides::default()));
                }
                // Independently append Alternate Fluke 5790A ACV / ACI suites so users can run
                // standard 3458A ACV/ACI alone, Alternate 5790A ACV/ACI alone, or BOTH together.
                if config.use_5790a_for_acv {
                    for cp in fluke_5790a_granular_acv_points(true, config.calibrator_family, false)
                    {
                        if let Some((pt, mut ovr)) = build_datron_point_from_editable(&cp) {
                            ovr.detector_override = PointDetectorChoice::Fluke5790A;
                            filtered.push((pt, ovr));
                        }
                    }
                }
                if config.use_5790a_for_aci {
                    for cp in fluke_5790a_granular_aci_points(true) {
                        if let Some((pt, mut ovr)) = build_datron_point_from_editable(&cp) {
                            ovr.detector_override = PointDetectorChoice::Fluke5790A;
                            filtered.push((pt, ovr));
                        }
                    }
                }
            }

            let total_pts = filtered.len().max(1);
            let total_filtered = filtered.len();
            let datron_next_is_freq_only: Vec<bool> = (0..total_filtered)
                .map(|i| {
                    let (cur_pt, cur_ovr) = &filtered[i];
                    let Some((nxt_pt, nxt_ovr)) = filtered.get(i + 1) else {
                        return false;
                    };
                    matches!(
                        cur_pt.cal_function,
                        CalFunction::AcVolts | CalFunction::AcCurrent
                    ) && cur_pt.cal_function == nxt_pt.cal_function
                        && cur_pt.range_code == nxt_pt.range_code
                        && (cur_pt.nominal_value - nxt_pt.nominal_value).abs()
                            <= cur_pt.nominal_value.abs().max(1e-9) * 1e-9
                        && cur_pt.remote_sense == nxt_pt.remote_sense
                        && cur_pt.lead_setup == nxt_pt.lead_setup
                        && cur_ovr.detector_override == nxt_ovr.detector_override
                })
                .collect();
            let mut prev_datron_kept_live = false;
            let mut active_lead: Option<(DatronLeadSetup, WiringGroup)> = None;
            let mut skipped_lead: Option<DatronLeadSetup> = None;
            let mut hv_unlocked_in_run = config.allow_hv_above_100v;
            let mut hv_declined_in_run = false;
            let active_sample_stage = if config.capture_stage == CaptureStageMode::AsReturned {
                SampleStage::Post
            } else {
                SampleStage::Pre
            };

            for (idx, (pt, row_ovr)) in filtered.into_iter().enumerate() {
                let cur_next_is_freq_only = datron_next_is_freq_only[idx];
                let has_more_datron_pts = idx + 1 < total_filtered;
                if self.check_abort_no_stby().is_err() {
                    let _ = datron.standby();
                    release_datron_3458(&mut meter);
                    if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                        self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                    }
                    return Err(CampaignAbort::EmergencyStop);
                }
                if self.wait_if_paused().is_err() {
                    let _ = datron.standby();
                    release_datron_3458(&mut meter);
                    if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                        self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                    }
                    return Err(CampaignAbort::EmergencyStop);
                }
                let fc = pt.suite_code.as_str();
                let freq_hz = pt.frequency_hz.unwrap_or(0.0);
                let range_tok = format!("R{}", pt.range_code);
                let point_label = if freq_hz > 0.0 {
                    format!("{} {} @ {:.0} Hz", pt.nominal_value, pt.unit, freq_hz)
                } else if pt.nominal_value.abs() <= 1e-15 {
                    format!("0 {} (Locked {})", pt.unit, range_tok)
                } else {
                    format!("{} {}", pt.nominal_value, pt.unit)
                };
                let spec_ppm = pt.spec.total_ppm.unwrap_or(10.0).max(1e-6);

                let use_live_5790a = match row_ovr.detector_override {
                    PointDetectorChoice::Fluke5790A => true,
                    PointDetectorChoice::Auto => !config.meter_3458a_enabled,
                    _ => false,
                };

                if pt.requires_hv_unlock && !hv_unlocked_in_run && !auto_gate && !hv_declined_in_run
                {
                    let standby_ok = datron.standby().is_ok();
                    if standby_ok {
                        let _ =
                            self.ev_tx
                                .send(EngineEvent::CalibratorState(datron_standby_state(
                                    target_model,
                                    &id.firmware_v3,
                                )));
                    }
                    match self.await_meter_only_gate(
                        OperatorGate::ConfirmHighVoltage {
                            max_voltage_v: 1000.0_f64.max(pt.nominal_value.abs()),
                            function: fc.to_string(),
                        },
                        false,
                        self.gate_context(GateCalibrator::Datron, standby_ok),
                    )? {
                        GateDecision::AbortToStandby => {
                            let _ = datron.standby();
                            release_datron_3458(&mut meter);
                            if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                                self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                            }
                            return Err(CampaignAbort::GateAborted);
                        }
                        GateDecision::SkipStep => {
                            hv_declined_in_run = true;
                        }
                        _ => {
                            hv_unlocked_in_run = true;
                            let new_gm =
                                upgrade_gate_mode_allow_hv(datron.session_mut().gate_mode());
                            datron.session_mut().set_gate_mode(new_gm);
                            if let Some(ref mut dmm_s) = meter {
                                dmm_s.set_gate_mode_allow_hv();
                            }
                            self.log(
                                LogLevel::Info,
                                format!(
                                    "Operator authorized High-Voltage (>100 V) interlock for Datron {fc} points."
                                ),
                            );
                        }
                    }
                }

                let ext_std_satisfied = if use_live_5790a {
                    true
                } else if matches!(
                    pt.cal_function,
                    CalFunction::DcCurrent | CalFunction::AcCurrent
                ) && pt.nominal_value.abs() > 1.05
                {
                    config.external_shunt_ohms.is_some()
                        || (config.operation_mode == crate::OperationMode::ExtendedCalibration
                            && config.extended_standards.use_fixed_current_shunts)
                } else if pt.cal_function == CalFunction::DcVolts && pt.nominal_value.abs() > 1005.0
                {
                    config.operation_mode == crate::OperationMode::ExtendedCalibration
                        && config.extended_standards.use_752a_hv_dcv
                } else {
                    !pt.requires_external_standard
                };

                if (pt.requires_hv_unlock && !hv_unlocked_in_run) || !ext_std_satisfied {
                    let reason = if pt.requires_hv_unlock && !hv_unlocked_in_run {
                        "HV >100 V safety lock is active".to_string()
                    } else {
                        "Exceeds direct HP 3458A input envelope (enable Fluke 5790A / external shunt)"
                            .to_string()
                    };
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "Verification: skipped {} {fc} {point_label} — {reason}",
                            target_model.display_name()
                        ),
                    );
                    self.emit_point(RangePointResult {
                        index: completed_pts,
                        completed_at: Utc::now(),
                        phase: CalibrationPhase::PerformanceVerification,
                        function: fc.to_string(),
                        range_token: range_tok,
                        point_label,
                        nominal_setpoint: Some(pt.nominal_value),
                        nominal: 0.0,
                        unit: pt.unit.to_string(),
                        freq_hz,
                        spec_ppm,
                        ref_uncert_ppm: None,
                        tur: None,
                        pre_stats: SampleBurstStats::compute_with_discard_and_scale(
                            pt.nominal_value,
                            pt.zero_ref_scale,
                            Vec::new(),
                            0,
                            None,
                        ),
                        post_stats: None,
                        applied_adjustment: None,
                        pre_grade: SpecGrade::Weak,
                        post_grade: None,
                        pct_of_spec_pre: 0.0,
                        pct_of_spec_post: None,
                        notes: format!("SKIPPED: {reason}"),
                        spec_source: format!("{} Section 7", target_model.display_name()),
                        skipped_reason: Some(reason),
                        env_temp_c: None,
                        env_rh_pct: None,
                        env_pressure_hpa: None,
                        env_temp_std_c: None,
                        env_rh_std_pct: None,
                        env_pressure_std_hpa: None,
                        env_sample_count: 0,
                        env_temp_samples_c: Vec::new(),
                        env_rh_samples_pct: Vec::new(),
                        env_pressure_samples_hpa: Vec::new(),
                        measured_freq_hz: None,
                        annotation: None,
                        dmm_range_label: None,
                        run_id: None,
                        attempt: None,
                        capture_stage: None,
                        units_basis: None,
                        readback_source: None,
                        instrument_roles: None,
                        post_run_id: None,
                        post_attempt: None,
                        superseded_post: Vec::new(),
                        point_id: String::new(),
                        readback_at: None,
                        failed_attempts: Vec::new(),
                        env_age_secs: None,
                    });
                    skipped_pts += 1;
                    completed_pts += 1;
                    continue;
                }

                if skipped_lead == Some(pt.lead_setup) {
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "Verification: skipped {} {fc} {point_label} — lead setup {} skipped by operator",
                            target_model.display_name(),
                            pt.lead_setup.code()
                        ),
                    );
                    skipped_pts += 1;
                    continue;
                }
                if skipped_lead.is_some_and(|l| l != pt.lead_setup) {
                    skipped_lead = None;
                }
                let grp = match pt.lead_setup {
                    DatronLeadSetup::Rs1KelvinSense => {
                        if pt.cal_function == CalFunction::Resistance4W && pt.remote_sense {
                            WiringGroup::DmmResistance4WLeads
                        } else {
                            WiringGroup::DmmVoltageLeads
                        }
                    }
                    DatronLeadSetup::Rs2HighVoltage => WiringGroup::DmmHighVoltage2WireLeads,
                    DatronLeadSetup::Rs3CurrentTerminals => WiringGroup::DmmCurrentLeads {
                        external_shunt_ohms: None,
                    },
                };
                if let Some(ref gate_msg) = row_ovr.gate_before {
                    if !gate_msg.trim().is_empty() {
                        let standby_confirmed = datron.standby().is_ok();
                        if standby_confirmed {
                            let _ = self.ev_tx.send(EngineEvent::CalibratorState(
                                datron_standby_state(target_model, &id.firmware_v3),
                            ));
                        }
                        match self.await_meter_only_gate(
                            OperatorGate::ProtocolStepGate {
                                point_label: point_label.clone(),
                                message: gate_msg.clone(),
                                wiring_group: row_ovr.gate_wiring,
                            },
                            auto_gate,
                            self.gate_context(GateCalibrator::Datron, standby_confirmed),
                        )? {
                            GateDecision::AbortToStandby => {
                                let _ = datron.standby();
                                release_datron_3458(&mut meter);
                                if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                                    self.emergency_reset_and_park_5790a(
                                        config,
                                        meter_5790a.as_mut(),
                                    );
                                }
                                return Err(CampaignAbort::GateAborted);
                            }
                            GateDecision::SkipStep => {
                                skipped_pts += 1;
                                continue;
                            }
                            _ => {
                                active_lead = Some((pt.lead_setup, grp));
                            }
                        }
                    }
                }
                let custom_protocol_mode =
                    config.point_profile == VerificationPointProfile::CustomTable;
                if !custom_protocol_mode && active_lead != Some((pt.lead_setup, grp)) {
                    let standby_confirmed = datron.standby().is_ok();
                    if standby_confirmed {
                        let _ =
                            self.ev_tx
                                .send(EngineEvent::CalibratorState(datron_standby_state(
                                    target_model,
                                    &id.firmware_v3,
                                )));
                    }
                    let wiring_instructions = if grp == WiringGroup::DmmVoltageLeads {
                        "Connect 2-wire shielded leads (S0= Local Sense): Datron OUTPUT HI -> meter INPUT HI, Datron OUTPUT LO -> meter INPUT LO, Guard -> GUARD (leave 4-wire SENSE HI/LO open).".to_string()
                    } else {
                        pt.lead_setup.operator_prompt().to_string()
                    };
                    match self.await_meter_only_gate(
                        OperatorGate::WiringChange {
                            group: grp,
                            title: format!(
                                "{} Lead Setup {}",
                                target_model.display_name(),
                                pt.lead_setup.code()
                            ),
                            instructions: wiring_instructions,
                        },
                        auto_gate,
                        self.gate_context(GateCalibrator::Datron, standby_confirmed),
                    )? {
                        GateDecision::AbortToStandby => {
                            let _ = datron.standby();
                            release_datron_3458(&mut meter);
                            if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                                self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                            }
                            return Err(CampaignAbort::GateAborted);
                        }
                        GateDecision::SkipStep => {
                            self.log(
                                LogLevel::Warn,
                                format!(
                                    "Verification: skipped {} {fc} {point_label} — lead setup {} skipped by operator",
                                    target_model.display_name(),
                                    pt.lead_setup.code()
                                ),
                            );
                            skipped_lead = Some(pt.lead_setup);
                            skipped_pts += 1;
                            continue;
                        }
                        _ => active_lead = Some((pt.lead_setup, grp)),
                    }
                }

                self.emit_phase(
                    Some(CalibrationPhase::PerformanceVerification),
                    &format!(
                        "{} {fc}: {point_label} [{}/{}]",
                        target_model.display_name(),
                        idx + 1,
                        total_pts
                    ),
                    (idx as f32) / (total_pts as f32),
                    true,
                );

                let eff_samples = row_ovr
                    .samples_override
                    .unwrap_or(config.readings_per_point)
                    .max(1);
                let eff_disc = row_ovr
                    .reject_override
                    .unwrap_or(config.discard_first_readings)
                    .min(eff_samples.saturating_sub(1));
                let total_reads = eff_samples + eff_disc;
                let eff_nplc = row_ovr
                    .nplc_override
                    .unwrap_or(config.nplc)
                    .clamp(0.001, 1000.0);
                let custom_dmm_range = pt.dmm_range_override;

                let handle_datron_point_err = |this: &mut Self,
                                               datron_drv: &mut Datron4708Driver<_>,
                                               cp_cnt: &mut usize,
                                               err_msg: String|
                 -> Result<(), CampaignAbort> {
                    let _ = datron_drv.standby();
                    if config.dont_stop_on_faults {
                        this.log(
                            LogLevel::Warn,
                            format!(
                                "Datron point {point_label} faulted (`Don't stop with faults` active): {err_msg}"
                            ),
                        );
                        this.emit_point(RangePointResult {
                            index: *cp_cnt,
                            completed_at: Utc::now(),
                            phase: CalibrationPhase::PerformanceVerification,
                            function: fc.to_string(),
                            range_token: range_tok.clone(),
                            point_label: point_label.clone(),
                            nominal_setpoint: Some(pt.nominal_value),
                            nominal: pt.nominal_value,
                            unit: pt.unit.to_string(),
                            freq_hz,
                            spec_ppm,
                            ref_uncert_ppm: None,
                            tur: None,
                            pre_stats: SampleBurstStats::compute_with_discard_and_scale(
                                pt.nominal_value,
                                pt.zero_ref_scale,
                                Vec::new(),
                                0,
                                None,
                            ),
                            post_stats: None,
                            applied_adjustment: None,
                            pre_grade: SpecGrade::Fail,
                            post_grade: None,
                            pct_of_spec_pre: 999.9,
                            pct_of_spec_post: None,
                            notes: format!("FAULT (continued): {err_msg}"),
                            spec_source: "Fault diagnostic capture".to_string(),
                            skipped_reason: Some(format!("FAULT (continued): {err_msg}")),
                            env_temp_c: None,
                            env_rh_pct: None,
                            env_pressure_hpa: None,
                            env_temp_std_c: None,
                            env_rh_std_pct: None,
                            env_pressure_std_hpa: None,
                            env_sample_count: 0,
                            env_temp_samples_c: Vec::new(),
                            env_rh_samples_pct: Vec::new(),
                            env_pressure_samples_hpa: Vec::new(),
                            measured_freq_hz: None,
                            annotation: None,
                            dmm_range_label: None,
                            run_id: None,
                            attempt: None,
                            capture_stage: None,
                            units_basis: None,
                            readback_source: None,
                            instrument_roles: None,
                            post_run_id: None,
                            post_attempt: None,
                            superseded_post: Vec::new(),
                            point_id: String::new(),
                            readback_at: None,
                            failed_attempts: Vec::new(),
                            env_age_secs: None,
                        });
                        *cp_cnt += 1;
                        Ok(())
                    } else {
                        Err(CampaignAbort::Error(err_msg))
                    }
                };

                // Configure reference standard BEFORE energizing Datron output (`O1=`) to prevent any input overload!
                let a40b_r = if use_live_5790a && (fc == "ACI" || fc == "DCI") {
                    Some(
                        config
                            .a40b_shunt_resistance_override_ohms
                            .or(config.external_shunt_ohms)
                            .unwrap_or_else(|| {
                                pandora_instruments::fluke5790a::default_a40b_shunt_ohms_for_current(
                                    pt.nominal_value,
                                )
                            }),
                    )
                } else {
                    None
                };
                if use_live_5790a {
                    let expected_v = a40b_r.map_or(pt.nominal_value, |rs| pt.nominal_value * rs);
                    if pt.nominal_value.abs() <= 1e-15
                        || expected_v.abs() < FLUKE_5790A_MIN_MEASURABLE_V
                    {
                        self.log(
                            LogLevel::Warn,
                            format!(
                                "Verification: skipped {} {fc} {point_label} — below Fluke 5790A minimum measurable voltage",
                                target_model.display_name()
                            ),
                        );
                        skipped_pts += 1;
                        completed_pts += 1;
                        continue;
                    }
                    if is_both_sim {
                        self.hub.sim_bench.lock().external_shunt_ohms = a40b_r;
                    }
                    let m5790 = meter_5790a.as_mut().ok_or_else(|| {
                        let _ = datron.standby();
                        let msg = "Fluke 5790A session is not open".to_string();
                        self.emit_5790a_fault(msg.clone());
                        CampaignAbort::Error(msg)
                    })?;
                    let is_dc_5790 = fc == "DCV" || fc == "DCI" || freq_hz <= 0.0;
                    let inp_5790 = config.meter_5790a_input.to_driver_input();
                    let cfg_res = m5790.configure_measurement_with_options(
                        inp_5790,
                        expected_v.abs(),
                        if is_dc_5790 { 0.0 } else { freq_hz },
                        custom_dmm_range,
                        config.meter_5790a_ext_guard,
                        config.meter_5790a_hires,
                        config.meter_5790a_dfilt_mode.as_option_str(),
                        config.meter_5790a_dfilt_restart.as_option_str(),
                    );
                    if let Err(e) = cfg_res {
                        let err_s = e.to_string();
                        self.emit_5790a_fault(format!(
                            "Fluke 5790A Datron configure ({point_label}): {err_s}"
                        ));
                        let _ = m5790.force_reset_and_park_1000v(inp_5790);
                        if let Some(ref st5) = m5790.live_state {
                            let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                        }
                        if let Err(ab) =
                            handle_datron_point_err(self, &mut datron, &mut completed_pts, err_s)
                        {
                            release_datron_3458(&mut meter);
                            self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                            return Err(ab);
                        }
                        continue;
                    }
                    if let Some(ref st5) = m5790.live_state {
                        let _ = self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                    }
                } else {
                    let dmm = meter.as_mut().ok_or_else(|| {
                        let _ = datron.standby();
                        CampaignAbort::Error("HP 3458A session is not open".into())
                    })?;
                    let is_zero = pt.nominal_value.abs() <= 1e-15;
                    let dmm_rng = if is_zero {
                        custom_dmm_range.unwrap_or(match pt.cal_function {
                            CalFunction::DcCurrent => 100.0e-9,
                            CalFunction::Resistance4W | CalFunction::Resistance2W => 10.0,
                            _ => 0.1,
                        })
                    } else {
                        custom_dmm_range
                            .map(|r| r.abs().max(pt.nominal_value.abs()))
                            .unwrap_or(pt.nominal_value)
                    };
                    let eff_cal_fn = match row_ovr.detector_override {
                        PointDetectorChoice::Hp3458AOhm2W => CalFunction::Resistance2W,
                        PointDetectorChoice::Hp3458AOhmf4W => CalFunction::Resistance4W,
                        _ => pt.cal_function,
                    };
                    self.sync_3458a_display_blank(dmm);
                    if let Err(e) =
                        dmm.configure_measurement_with_freq(eff_cal_fn, dmm_rng, pt.frequency_hz)
                    {
                        if let Err(ab) = handle_datron_point_err(
                            self,
                            &mut datron,
                            &mut completed_pts,
                            e.to_string(),
                        ) {
                            release_datron_3458(&mut meter);
                            if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                                self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                            }
                            return Err(ab);
                        }
                        continue;
                    }
                }

                let use_live_datron = matches!(
                    pt.cal_function,
                    CalFunction::AcVolts | CalFunction::AcCurrent
                ) && (prev_datron_kept_live
                    || config.keep_source_alive_5790a);
                let verified = match if use_live_datron {
                    datron.program_and_verify_output_live_if_same_range(&pt.output_request)
                } else {
                    datron.program_and_verify_output(&pt.output_request)
                } {
                    Ok(v) => v,
                    Err(e) => {
                        prev_datron_kept_live = false;
                        if use_live_5790a {
                            if let Some(ref mut m5) = meter_5790a {
                                let _ = m5.force_reset_and_park_1000v(
                                    config.meter_5790a_input.to_driver_input(),
                                );
                            }
                        }
                        if let Err(ab) = handle_datron_point_err(
                            self,
                            &mut datron,
                            &mut completed_pts,
                            e.to_string(),
                        ) {
                            release_datron_3458(&mut meter);
                            if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                                self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                            }
                            return Err(ab);
                        }
                        continue;
                    }
                };

                let ref_nominal = if matches!(
                    pt.cal_function,
                    CalFunction::Resistance4W | CalFunction::Resistance2W
                ) && pt.nominal_value.abs() > 1e-9
                {
                    verified.readback_value
                } else {
                    pt.nominal_value
                };
                let live_st = CalibratorLiveState {
                    state_certainty: pandora_instruments::HardwareStateCertainty::Verified,
                    live_uncert_ppm: Some(spec_ppm),
                    cur_post: "FRONT".to_string(),
                    updated_at: Utc::now(),
                    model: match target_model {
                        DatronModel::Datron4808 => CalibratorModel::Datron4808,
                        DatronModel::Datron4708 => CalibratorModel::Datron4708,
                    },
                    serial: target_model.display_name().to_string(),
                    firmware: id.firmware_v3.clone(),
                    operate: verified.status.operate,
                    high_voltage_active: verified.stb.high_voltage_active,
                    function: Some(pt.cal_function),
                    output_value: verified.readback_value,
                    output_unit: pt.unit.to_string(),
                    frequency_hz: freq_hz,
                    active_range: verified
                        .status
                        .function
                        .format_range_human(
                            verified.status.range_code,
                            verified.status.autorange,
                            res_base,
                        )
                        .split('(')
                        .next()
                        .unwrap()
                        .trim()
                        .to_string(),
                    range_locked: !verified.status.autorange,
                    ext_sense: verified.status.remote_sense,
                    ext_guard: verified.status.remote_guard,
                    boost_5725a: false,
                    cal_switch_enabled: Some(verified.status.cal_enabled_w1),
                    cal_temp_c: None,
                    last_fault: None,
                };
                let _ = self.ev_tx.send(EngineEvent::CalibratorState(live_st));

                if !(is_both_sim && config.sim_fast_settle) {
                    let settle_s = row_ovr
                        .soak_delay_secs
                        .or(config.global_soak_delay_secs)
                        .unwrap_or_else(|| {
                            if verified.used_two_step_hv {
                                8.0
                            } else {
                                default_soak_delay_secs_for_point(
                                    config.calibrator_family,
                                    fc,
                                    &range_tok,
                                    pt.nominal_value,
                                    freq_hz,
                                )
                            }
                        });
                    let soak_t0 = Instant::now();
                    while soak_t0.elapsed().as_secs_f64() < settle_s {
                        if self.check_abort_no_stby().is_err() {
                            let _ = datron.standby();
                            release_datron_3458(&mut meter);
                            if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                                self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                            }
                            return Err(CampaignAbort::EmergencyStop);
                        }
                        let rem = (settle_s - soak_t0.elapsed().as_secs_f64()).max(0.0);
                        let _ = self.ev_tx.send(EngineEvent::SettlingCountdown {
                            point_label: point_label.clone(),
                            remaining_secs: rem,
                            total_secs: settle_s,
                        });
                        thread::sleep(Duration::from_millis(100));
                    }
                }
                self.refresh_env_reading(&config.env_sensor, is_both_sim);
                let (env_t, env_h, env_p) = match self.latest_env {
                    Some((t, h, p)) => (Some(t), Some(h), p),
                    None => (None, None, None),
                };

                let burst_start = Instant::now();
                let mut rds = Vec::with_capacity(total_reads);
                let mut meas_freq = pt.frequency_hz;
                let ref_uncert_ppm: Option<f64>;

                if use_live_5790a {
                    let mut live_5790_u: Option<f64> = None;
                    let mut abort_5790 = false;
                    let mut burst_err: Option<String> = None;
                    for s_i in 0..total_reads {
                        if self.check_abort_no_stby().is_err() {
                            abort_5790 = true;
                            break;
                        }
                        let m5790_ref = meter_5790a.as_mut().unwrap();
                        match m5790_ref.measure_settled(tmo.max(Duration::from_secs(12))) {
                            Ok(rdg) => {
                                if rdg.uncert_ppm.is_some() {
                                    live_5790_u = rdg.uncert_ppm;
                                }
                                if rdg.freq_hz > 0.0 && rdg.freq_hz.is_finite() {
                                    meas_freq = Some(rdg.freq_hz);
                                }
                                if let Some(ref st5) = m5790_ref.live_state {
                                    let _ =
                                        self.ev_tx.send(EngineEvent::Meter5790AState(st5.clone()));
                                }
                                let scaled = a40b_r.map_or(rdg.volts, |rs| rdg.volts / rs);
                                let err_ppm = if ref_nominal.abs() > 0.0 {
                                    ((scaled - ref_nominal) / ref_nominal) * 1e6
                                } else {
                                    0.0
                                };
                                let _ = self.ev_tx.send(EngineEvent::LiveSample(LiveSampleEvent {
                                    point_label: point_label.clone(),
                                    function: fc.to_string(),
                                    stage: if s_i < eff_disc {
                                        SampleStage::Settling
                                    } else {
                                        active_sample_stage
                                    },
                                    sample_index: s_i + 1,
                                    target_samples: total_reads,
                                    elapsed_secs: burst_start.elapsed().as_secs_f64(),
                                    nominal: ref_nominal,
                                    raw_reading: scaled,
                                    error_ppm: err_ppm,
                                    spec_ppm,
                                    tur: None,
                                    meter_temp_c: None,
                                    env_temp_c: env_t,
                                    env_rh_pct: env_h,
                                    env_pressure_hpa: env_p,
                                    measured_freq_hz: meas_freq,
                                }));
                                rds.push(scaled);
                            }
                            Err(e) => {
                                burst_err = Some(e.to_string());
                                break;
                            }
                        }
                    }
                    if abort_5790 {
                        let _ = datron.standby();
                        release_datron_3458(&mut meter);
                        self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                        return Err(CampaignAbort::EmergencyStop);
                    }
                    if let Some(err_s) = burst_err {
                        let _ = datron.standby();
                        prev_datron_kept_live = false;
                        self.emit_5790a_fault(format!(
                            "Fluke 5790A Datron measurement ({point_label}): {err_s}"
                        ));
                        if let Some(ref mut m5) = meter_5790a {
                            let _ = m5.force_reset_and_park_1000v(
                                config.meter_5790a_input.to_driver_input(),
                            );
                        }
                        if let Err(ab) =
                            handle_datron_point_err(self, &mut datron, &mut completed_pts, err_s)
                        {
                            release_datron_3458(&mut meter);
                            self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
                            return Err(ab);
                        }
                        continue;
                    }
                    if cur_next_is_freq_only {
                        prev_datron_kept_live = true;
                    } else if has_more_datron_pts
                        && config.keep_source_alive_5790a
                        && pt.cal_function == CalFunction::AcVolts
                    {
                        let _ = datron.keep_alive_1mv_1khz_same_range();
                        prev_datron_kept_live = true;
                    } else {
                        let _ = datron.standby();
                        prev_datron_kept_live = false;
                    }
                    ref_uncert_ppm = row_ovr
                        .custom_ref_ppm
                        .or(config.custom_ref_uncert_ppm)
                        .or(live_5790_u)
                        .or_else(|| {
                            let exp_v =
                                a40b_r.map_or(ref_nominal.abs(), |rs| ref_nominal.abs() * rs);
                            manual_specs::fluke_5790a_acv_uncert_ppm_on_range(
                                custom_dmm_range,
                                exp_v,
                                freq_hz.max(10.0),
                                config.ref_spec_interval,
                            )
                        });
                } else {
                    let is_zero = pt.nominal_value.abs() <= 1e-15;
                    let zero_dmm_rng = custom_dmm_range.unwrap_or(match pt.cal_function {
                        CalFunction::DcCurrent => 100.0e-9,
                        CalFunction::Resistance4W | CalFunction::Resistance2W => 10.0,
                        _ => 0.1,
                    });
                    ref_uncert_ppm = row_ovr
                        .custom_ref_ppm
                        .or(config.custom_ref_uncert_ppm)
                        .or_else(|| {
                            if let Some(z_scale) = pt.zero_ref_scale.filter(|_| is_zero) {
                                manual_specs::meter_3458a_zero_uncertainty_ppm_fs(
                                    fc,
                                    zero_dmm_rng.abs(),
                                    z_scale,
                                    config.ref_spec_interval,
                                    config.effective_meter_ref_tier(),
                                )
                            } else {
                                manual_specs::meter_3458a_uncertainty_for_tier(
                                    fc,
                                    ref_nominal,
                                    freq_hz,
                                    config.ref_spec_interval,
                                    config.effective_meter_ref_tier(),
                                    custom_dmm_range,
                                )
                            }
                        });
                    let prelim_tur =
                        ref_uncert_ppm.and_then(|ru| manual_specs::compute_tur(spec_ppm, ru));
                    let dmm = meter.as_mut().unwrap();
                    let eff_aper = row_ovr
                        .aper_override
                        .unwrap_or(config.ac_aperture_secs)
                        .clamp(5.0e-7, 1.0);
                    dmm.set_ac_aperture_secs(eff_aper);
                    let stop_ref = &self.emergency_stop;
                    let ev_tx_ref = &self.ev_tx;
                    let rd_res = dmm.read_burst_streaming_cancellable(
                        total_reads,
                        eff_nplc,
                        || stop_ref.load(Ordering::SeqCst),
                        |i, val, st| {
                            rds.push(val);
                            let err_ppm = if ref_nominal.abs() > 0.0 {
                                ((val - ref_nominal) / ref_nominal) * 1e6
                            } else if let Some(zs) = pt.zero_ref_scale {
                                (val / zs.abs().max(1e-12)) * 1e6
                            } else {
                                0.0
                            };
                            let _ = ev_tx_ref.send(EngineEvent::LiveSample(LiveSampleEvent {
                                point_label: point_label.clone(),
                                function: fc.to_string(),
                                stage: if i < eff_disc {
                                    SampleStage::Settling
                                } else {
                                    active_sample_stage
                                },
                                sample_index: i + 1,
                                target_samples: total_reads,
                                elapsed_secs: burst_start.elapsed().as_secs_f64(),
                                nominal: ref_nominal,
                                raw_reading: val,
                                error_ppm: err_ppm,
                                spec_ppm,
                                tur: prelim_tur,
                                meter_temp_c: st.and_then(|s| s.internal_temp_c),
                                env_temp_c: env_t,
                                env_rh_pct: env_h,
                                env_pressure_hpa: env_p,
                                measured_freq_hz: pt.frequency_hz,
                            }));
                            if let Some(st) = st {
                                let _ = ev_tx_ref.send(EngineEvent::MeterState(st.clone()));
                            }
                            std::ops::ControlFlow::Continue(())
                        },
                    );
                    if let Err(e) = rd_res {
                        let _ = datron.standby();
                        prev_datron_kept_live = false;
                        match e {
                            PrimaryDmmReadError::Cancelled => {
                                release_datron_3458(&mut meter);
                                if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
                                    self.emergency_reset_and_park_5790a(
                                        config,
                                        meter_5790a.as_mut(),
                                    );
                                }
                                return Err(CampaignAbort::EmergencyStop);
                            }
                            other => {
                                if let Err(ab) = handle_datron_point_err(
                                    self,
                                    &mut datron,
                                    &mut completed_pts,
                                    other.to_string(),
                                ) {
                                    release_datron_3458(&mut meter);
                                    if meter_5790a.is_some()
                                        || config.meter_5790a_endpoint.is_some()
                                    {
                                        self.emergency_reset_and_park_5790a(
                                            config,
                                            meter_5790a.as_mut(),
                                        );
                                    }
                                    return Err(ab);
                                }
                                continue;
                            }
                        }
                    }
                    if cur_next_is_freq_only {
                        prev_datron_kept_live = true;
                    } else if has_more_datron_pts
                        && config.keep_source_alive_5790a
                        && pt.cal_function == CalFunction::AcVolts
                    {
                        let _ = datron.keep_alive_1mv_1khz_same_range();
                        prev_datron_kept_live = true;
                    } else {
                        let _ = datron.standby();
                        prev_datron_kept_live = false;
                    }
                }

                let pre_stats = SampleBurstStats::compute_with_discard_and_scale(
                    ref_nominal,
                    pt.zero_ref_scale,
                    rds,
                    eff_disc,
                    ref_uncert_ppm,
                );
                let tur = pre_stats
                    .full_meas_uncert_ppm
                    .and_then(|u| manual_specs::compute_tur(spec_ppm, u))
                    .or_else(|| {
                        ref_uncert_ppm.and_then(|ru| manual_specs::compute_tur(spec_ppm, ru))
                    });
                let pct_pre = (pre_stats.mean_ppm / spec_ppm.abs().max(1e-9)) * 100.0;
                let pre_grade = SpecGrade::from_pct_of_spec(pct_pre);
                let std_note = if use_live_5790a {
                    format!("Lead setup {} | Std: Fluke 5790A", pt.lead_setup.code())
                } else {
                    format!("Lead setup {}", pt.lead_setup.code())
                };

                self.emit_point(RangePointResult {
                    index: completed_pts,
                    completed_at: Utc::now(),
                    phase: CalibrationPhase::PerformanceVerification,
                    function: fc.to_string(),
                    range_token: range_tok,
                    point_label,
                    nominal_setpoint: Some(pt.nominal_value),
                    nominal: ref_nominal,
                    unit: pt.unit.to_string(),
                    freq_hz,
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
                    notes: std_note,
                    spec_source: format!(
                        "{} ({})",
                        target_model.display_name(),
                        spec_interval.label()
                    ),
                    skipped_reason: None,
                    env_temp_c: env_t,
                    env_rh_pct: env_h,
                    env_pressure_hpa: env_p,
                    env_temp_std_c: None,
                    env_rh_std_pct: None,
                    env_pressure_std_hpa: None,
                    env_sample_count: 0,
                    env_temp_samples_c: Vec::new(),
                    env_rh_samples_pct: Vec::new(),
                    env_pressure_samples_hpa: Vec::new(),
                    measured_freq_hz: meas_freq,
                    annotation: None,
                    dmm_range_label: Some(match custom_dmm_range {
                        Some(rng) => {
                            let meter_lbl = if use_live_5790a {
                                "5790A"
                            } else {
                                config.primary_dmm.short_label()
                            };
                            format!(
                                "{meter_lbl} {} {}",
                                pandora_instruments::units::format_trimmed_value(rng, 4),
                                pt.unit
                            )
                        }
                        None if use_live_5790a => "5790A Auto".to_string(),
                        None => meter
                            .as_ref()
                            .map(|d| d.active_range_label(pt.cal_function))
                            .unwrap_or_else(|| {
                                format!("{} Auto", config.primary_dmm.short_label())
                            }),
                    }),
                    run_id: None,
                    attempt: Some(1),
                    capture_stage: None,
                    units_basis: None,
                    readback_source: Some(if use_live_5790a {
                        readback_source_5790a(config)
                    } else {
                        readback_source_3458a(config)
                    }),
                    instrument_roles: None,
                    post_run_id: None,
                    post_attempt: None,
                    superseded_post: Vec::new(),
                    point_id: String::new(),
                    readback_at: Some(Utc::now()),
                    failed_attempts: Vec::new(),
                    env_age_secs: None,
                });
                measured_pts += 1;
                completed_pts += 1;
            }
        }

        let _ = datron.restore_safe_idle_state();
        let final_st = datron_standby_state(target_model, &id.firmware_v3);
        let _ = self.ev_tx.send(EngineEvent::CalibratorState(final_st));
        release_datron_3458(&mut meter);
        if meter_5790a.is_some() || config.meter_5790a_endpoint.is_some() {
            self.emergency_reset_and_park_5790a(config, meter_5790a.as_mut());
        }
        Ok(format!(
            "{} campaign completed ({measured_pts} measured, {skipped_pts} skipped; {completed_pts} verification points total)",
            target_model.display_name()
        ))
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

    /// Sends a finished point record, stamping the run id, capture stage and instrument roles of
    /// the current run and the units basis of its statistics.
    /// Every `PointCompleted` event from a campaign goes through here.
    fn emit_point(&self, mut result: RangePointResult) {
        result.run_id = self.current_run_id.clone();
        result.capture_stage = self.current_capture_stage;
        result.instrument_roles = self.current_instrument_roles.clone();
        result.units_basis = Some(result.pre_stats.units_basis());
        result.point_id = result.effective_point_id();
        if result.env_temp_c.is_some() {
            result.env_age_secs = self.latest_env_read_at.map(|read_at| {
                ((result.completed_at - read_at).num_milliseconds() as f64 / 1000.0).max(0.0)
            });
        }
        if result.post_stats.is_some() {
            // A record that carries its own post-trim statistics got them from this run.
            result.post_run_id = result.run_id.clone();
            result.post_attempt = result.attempt;
        }
        self.journal_point(&result);
        let _ = self.ev_tx.send(EngineEvent::PointCompleted(result));
    }

    fn journal_slot(&self) -> std::sync::MutexGuard<'_, Option<RecordJournal>> {
        self.journal.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Base folder of the automatic diagnostics bundle. `None` means the application folder, so the
    /// bundle lands in `<exe_dir>/diagnostics/` next to the flight logs. Unit tests may redirect a
    /// run (by its output folder) to prove the failure path without touching the shared folder.
    fn auto_bundle_base_dir(&self) -> Option<PathBuf> {
        #[cfg(test)]
        {
            let overrides = TEST_BUNDLE_BASE_OVERRIDES
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some((_, base)) = overrides
                .iter()
                .find(|(out, _)| *out == self.last_config.output_dir)
            {
                return Some(base.clone());
            }
        }
        None
    }

    /// Reports a record journal write failure: an Error entry in the activity log, the standing
    /// storage fault flag for the header, and (`pause`) a pause of the campaign, so no further
    /// point is taken until the record can be written. Resume retries the write.
    fn journal_fail(&self, path: &Path, error: &std::io::Error, pause: bool) {
        let message = format!("Record journal not written ({}): {error}", path.display());
        let unrecorded = self.journal_backlog.lock().map(|b| b.len()).unwrap_or(0);
        if pause {
            self.log(
                LogLevel::Error,
                format!(
                    "{message}. {unrecorded} point(s) are not recorded yet. The campaign is PAUSED: \
                     fix the folder or disk, then press Resume to retry the write."
                ),
            );
        } else {
            self.log(
                LogLevel::Error,
                format!(
                    "{message}. {unrecorded} point(s) of this run are NOT in the record journal."
                ),
            );
        }
        self.journal_fault_active.store(true, Ordering::SeqCst);
        let _ = self.ev_tx.send(EngineEvent::StorageFault {
            source: RECORD_JOURNAL_SOURCE.to_string(),
            message: Some(message),
        });
        if pause {
            self.paused.store(true, Ordering::SeqCst);
            let _ = self
                .ev_tx
                .send(EngineEvent::PausedStateChanged { paused: true });
        }
    }

    /// Clears the standing record journal fault after a write worked again.
    fn journal_recovered(&self) {
        if self.journal_fault_active.swap(false, Ordering::SeqCst) {
            self.log(
                LogLevel::Success,
                "Record journal is being written again.".to_string(),
            );
            let _ = self.ev_tx.send(EngineEvent::StorageFault {
                source: RECORD_JOURNAL_SOURCE.to_string(),
                message: None,
            });
        }
    }

    /// Opens the journal if it is not open (writing its `run_start` line) and writes every point
    /// still in the backlog. On failure the unwritten points stay in the backlog.
    fn journal_flush(&self) -> Result<(), (PathBuf, std::io::Error)> {
        let Some(want) = self.journal_want.lock().ok().and_then(|w| w.clone()) else {
            return Ok(());
        };
        let mut slot = self.journal_slot();
        if slot.is_none() {
            let path = want.dir.join(journal_file_name(&want.run_id));
            let mut journal =
                RecordJournal::open(&want.dir, &want.run_id).map_err(|e| (path, e))?;
            journal
                .write_run_start(want.capture_stage, &want.roles, Some(&want.resolved_plan))
                .map_err(|e| (journal.path().to_path_buf(), e))?;
            self.log(
                LogLevel::Info,
                format!("Record journal: {}", journal.path().display()),
            );
            *slot = Some(journal);
        }
        let mut backlog = self
            .journal_backlog
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        while let Some(record) = backlog.first() {
            let Some(journal) = slot.as_mut() else { break };
            journal
                .write_point(record)
                .map_err(|e| (journal.path().to_path_buf(), e))?;
            backlog.remove(0);
        }
        Ok(())
    }

    /// Prepares the record journal of the run that just started and writes its `run_start` line.
    /// No journal is kept when the run has no output folder. A folder or file that cannot be
    /// written pauses the campaign before its first point is recorded.
    fn journal_begin(
        &self,
        config: &RunConfiguration,
        run_id: &str,
        resolved_plan: crate::resolved_plan::ResolvedTestPlan,
    ) {
        *self.journal_slot() = None;
        if let Ok(mut b) = self.journal_backlog.lock() {
            b.clear();
        }
        if let Ok(mut w) = self.journal_want.lock() {
            *w = None;
        }
        if config.output_dir.as_os_str().is_empty() {
            return;
        }
        // Unit tests that run a campaign with the default folder must not leave journals in the
        // working directory; tests that want a journal pass a folder of their own.
        #[cfg(test)]
        if config.output_dir == RunConfiguration::default().output_dir {
            return;
        }
        if let Ok(mut w) = self.journal_want.lock() {
            *w = Some(JournalWant {
                dir: config.output_dir.clone(),
                run_id: run_id.to_string(),
                capture_stage: config.capture_stage,
                roles: config.instrument_roles(),
                resolved_plan,
            });
        }
        match self.journal_flush() {
            Ok(()) => self.journal_recovered(),
            Err((path, e)) => self.journal_fail(&path, &e, true),
        }
    }

    /// Appends one emitted point record to the journal of the current run, if there is one. A
    /// failed write keeps the record in memory, reports the failure and pauses the campaign.
    fn journal_point(&self, record: &RangePointResult) {
        if self
            .journal_want
            .lock()
            .map(|w| w.is_none())
            .unwrap_or(true)
        {
            return;
        }
        if let Ok(mut b) = self.journal_backlog.lock() {
            b.push(record.clone());
        }
        match self.journal_flush() {
            Ok(()) => self.journal_recovered(),
            Err((path, e)) => self.journal_fail(&path, &e, true),
        }
    }

    /// Writes the `run_end` line and closes the journal of the run that just ended. The run is
    /// over, so a failure here is reported but there is nothing left to pause.
    fn journal_end(&self, aborted: bool) {
        if let Err((path, e)) = self.journal_flush() {
            self.journal_fail(&path, &e, false);
        } else if let Some(mut journal) = self.journal_slot().take() {
            match journal.write_run_end(aborted) {
                Ok(()) => self.journal_recovered(),
                Err(e) => self.journal_fail(journal.path(), &e, false),
            }
        }
        *self.journal_slot() = None;
        if let Ok(mut w) = self.journal_want.lock() {
            *w = None;
        }
        if let Ok(mut b) = self.journal_backlog.lock() {
            b.clear();
        }
        if self.paused.swap(false, Ordering::SeqCst) {
            let _ = self
                .ev_tx
                .send(EngineEvent::PausedStateChanged { paused: false });
        }
    }

    fn emit_error(&self, context: &str, message: String) {
        self.emit_error_from(context, message, None);
    }

    /// Like `emit_error`, but `failed_target` (when known) names the instrument whose link failed
    /// and takes precedence over guessing it from the context text.
    fn emit_error_from(&self, context: &str, message: String, failed_target: Option<&str>) {
        self.log(LogLevel::Error, format!("{context}: {message}"));
        let _ = self.ev_tx.send(EngineEvent::Error {
            context: context.to_string(),
            message: message.clone(),
        });

        let l_msg = message.to_ascii_lowercase();
        if l_msg.contains("timeout") || l_msg.contains("desync") || l_msg.contains("failed stby") {
            let target = if let Some(t) = failed_target {
                t
            } else if context.contains("3458A") {
                "meter_3458a"
            } else if context.contains("5790A") {
                "meter_5790a"
            } else {
                "calibrator"
            };
            let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                target: target.into(),
                reason: message,
            });
        }
    }

    fn log(&self, level: LogLevel, message: String) {
        let _ = self.ev_tx.send(EngineEvent::Log {
            timestamp: Utc::now(),
            level,
            message,
        });
    }
    fn wait_if_paused(&self) -> Result<(), CampaignAbort> {
        if self.is_aborted_flag_or_epoch() {
            return Err(CampaignAbort::EmergencyStop);
        }
        if !self.paused.load(Ordering::SeqCst) && !self.journal_fault_active.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        if self.paused.load(Ordering::SeqCst) {
            self.emit_phase(None, "PAUSED — click RESUME to continue", 0.5, false);
        }
        loop {
            while self.paused.load(Ordering::SeqCst) {
                if self.is_aborted_flag_or_epoch() {
                    return Err(CampaignAbort::EmergencyStop);
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            if self.is_aborted_flag_or_epoch() {
                return Err(CampaignAbort::EmergencyStop);
            }
            // A pause caused by a failed record journal write ends only when the write works.
            if !self.journal_fault_active.load(Ordering::SeqCst) {
                return Ok(());
            }
            match self.journal_flush() {
                Ok(()) => {
                    self.journal_recovered();
                    return Ok(());
                }
                Err((path, e)) => {
                    self.journal_fail(&path, &e, true);
                    self.emit_phase(None, "PAUSED — click RESUME to continue", 0.5, false);
                }
            }
        }
    }
}
// Dedicated Concurrent Background Worker: Multi-Unit HP 3458A `CAL? 72` Monitor
// ============================================================================

pub(crate) fn compute_next_due_from_start(
    planned_start: chrono::DateTime<Utc>,
    now: chrono::DateTime<Utc>,
    effective_interval_secs: u64,
) -> chrono::DateTime<Utc> {
    let step_secs = (effective_interval_secs.max(1)) as i64;
    let candidate = planned_start + chrono::Duration::seconds(step_secs);
    if candidate > now {
        candidate
    } else {
        // Cycle (or system suspend) ran past the next slot: advance on the fixed planned grid
        // so periods stay aligned without firing back-to-back catch-up bursts.
        let elapsed_secs = (now - planned_start).num_seconds().max(0);
        let steps = (elapsed_secs / step_secs) + 1;
        planned_start + chrono::Duration::seconds(steps * step_secs)
    }
}

pub(crate) fn compute_rescheduled_next_due(
    now: chrono::DateTime<Utc>,
    last_cycle_utc: Option<chrono::DateTime<Utc>>,
    effective_interval_secs: u64,
) -> chrono::DateTime<Utc> {
    let delta = chrono::Duration::seconds(effective_interval_secs.max(1) as i64);
    match last_cycle_utc {
        Some(last) => {
            let candidate = last + delta;
            if candidate <= now {
                now
            } else {
                candidate
            }
        }
        None => now + delta,
    }
}

impl Cal72MonitorWorker {
    fn run(mut self) {
        loop {
            // Reset All (Esc) takes highest priority after Shutdown: abort immediately,
            // clear `monitoring_active`, reset connected 3458A hardware, and stay stopped.
            if self.emergency_flag.swap(false, Ordering::SeqCst)
                && !self.shutdown_flag.load(Ordering::SeqCst)
            {
                self.handle_emergency_standby();
                continue;
            }
            // App close raises the stop flag too. It must not run `handle_stop()`, which would
            // persist `monitoring_active = false` and lose auto-resume on the next launch.
            if self.active
                && self.stop_flag.load(Ordering::SeqCst)
                && !self.shutdown_flag.load(Ordering::SeqCst)
            {
                self.handle_stop();
                continue;
            }
            if let Some(cmd) = self.deferred_cmds.pop_front() {
                if matches!(cmd, EngineCommand::Shutdown) {
                    break;
                }
                self.handle_command(cmd);
                continue;
            }
            let next_cmd = if self.active || self.datalog_active {
                match self.cmd_rx.recv_timeout(Duration::from_millis(120)) {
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
            } else {
                // Priority 1: If ACAL schedule is due, pause datalogging (if running),
                // execute the full ACAL + constant capture cycle, then flag reconfigure & resume!
                if self.active && self.next_due_utc.map(|t| Utc::now() >= t).unwrap_or(true) {
                    if self.datalog_active {
                        let _ = self.ev_tx.send(EngineEvent::DataloggerStatus {
                            running: true,
                            paused_for_acal: true,
                            status:
                                "Paused for scheduled ACAL & constant capture — will auto-resume..."
                                    .to_string(),
                        });
                        self.log(
                            LogLevel::Info,
                            "Datalogger paused for scheduled 3458A ACAL & constant capture"
                                .to_string(),
                        );
                    }
                    self.execute_cycle();
                    if self.datalog_active
                        && !self.emergency_flag.load(Ordering::SeqCst)
                        && !self.stop_flag.load(Ordering::SeqCst)
                        && !self.shutdown_flag.load(Ordering::SeqCst)
                    {
                        self.datalog_needs_reconfigure = true;
                        self.datalog_just_resumed_after_acal = true;
                        self.datalog_next_tick = Some(Instant::now());
                        let _ = self.ev_tx.send(EngineEvent::DataloggerStatus {
                            running: true,
                            paused_for_acal: false,
                            status:
                                "ACAL complete — reconfiguring meters & resuming datalogging..."
                                    .to_string(),
                        });
                        self.log(
                            LogLevel::Success,
                            "Scheduled ACAL finished; reconfiguring meters and resuming Datalogger"
                                .to_string(),
                        );
                    }
                } else if self.datalog_active
                    && self
                        .datalog_next_tick
                        .map_or(true, |due| Instant::now() >= due)
                {
                    self.execute_datalog_tick();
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
            EngineCommand::StartDatalogger { config } => {
                self.handle_start_datalogger(config);
            }
            EngineCommand::StopDatalogger => {
                self.handle_stop_datalogger();
            }
            EngineCommand::EmergencyStandby => {
                self.handle_emergency_standby();
            }
            EngineCommand::UpdateCal72Schedule {
                interval_minutes,
                sim_accelerated_secs,
            } => {
                self.handle_update_schedule(interval_minutes, sim_accelerated_secs);
            }
            EngineCommand::SetCal72SlotDisplayBlank {
                slot_id,
                endpoint,
                label,
                blank_display,
            } => {
                self.handle_set_slot_display_blank(slot_id, endpoint, label, blank_display);
            }
            EngineCommand::TriggerCal72PollNow { config } => {
                if let Err(reason) = config.validate_unique_endpoints() {
                    self.log(LogLevel::Error, reason.clone());
                    let _ = self.ev_tx.send(EngineEvent::Cal72Status {
                        active: self.active,
                        polling_now: false,
                        status_text: reason,
                        last_cycle_utc: self.last_cycle_utc,
                        next_due_utc: self.next_due_utc,
                    });
                    return;
                }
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
            EngineCommand::SetCal72SampleAnnotation {
                slot_id,
                sample_index,
                annotation,
            } => {
                self.handle_set_sample_annotation(slot_id, sample_index, annotation);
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
            message: message.clone(),
        });

        let l_msg = message.to_ascii_lowercase();
        if l_msg.contains("timeout") || l_msg.contains("desync") || l_msg.contains("failed stby") {
            let target = if context.contains("3458A") {
                "meter_3458a"
            } else if context.contains("5790A") {
                "meter_5790a"
            } else {
                "calibrator"
            };
            let _ = self.ev_tx.send(EngineEvent::InstrumentStateUnknown {
                target: target.into(),
                reason: message,
            });
        }
    }

    fn reload_slot_histories(&mut self, config: &Cal72MonitorConfig) {
        for slot in &config.slots {
            let csv_path = slot.resolved_csv_path(&config.log_dir);
            match cal72_monitor::load_slot_csv_with_diagnostics(&csv_path, &slot.slot_id) {
                Ok((mut samples, warnings)) => {
                    for w in warnings {
                        self.log(LogLevel::Warn, w);
                    }
                    cal72_monitor::merge_slot_253_constants_dsv(
                        &mut samples,
                        &config.log_dir,
                        &slot.label,
                    );
                    self.histories.insert(slot.slot_id.clone(), samples);
                }
                Err(e) => {
                    self.emit_error(
                        &format!("{} CSV load", slot.label),
                        format!(
                            "Failed to load {} ({e}); preserving existing in-memory history",
                            csv_path.display()
                        ),
                    );
                }
            }
        }
    }

    fn handle_start_datalogger(&mut self, config: crate::datalogger::DatalogSessionConfig) {
        if let Err(reason) = config.validate_unique_endpoints() {
            self.log(LogLevel::Error, reason.clone());
            let _ = self.ev_tx.send(EngineEvent::DataloggerStatus {
                running: false,
                paused_for_acal: false,
                status: reason,
            });
            return;
        }
        let active_count = config.meters.iter().filter(|m| m.enabled).count();
        if active_count == 0 {
            let _ = self.ev_tx.send(EngineEvent::DataloggerStatus {
                running: false,
                paused_for_acal: false,
                status: "No active meters enabled for datalogging.".to_string(),
            });
            return;
        }
        self.datalog_config = Some(config);
        self.datalog_active = true;
        if self.datalog_started_utc.is_none() {
            self.datalog_started_utc = Some(Utc::now());
        }
        self.datalog_needs_reconfigure = true;
        self.datalog_just_resumed_after_acal = false;
        self.datalog_gaps.reset();
        self.datalog_next_tick = Some(Instant::now());
        let msg = format!(
            "Datalogger started ({active_count} active meter(s)) — configuring parameters..."
        );
        self.log(LogLevel::Info, msg.clone());
        let _ = self.ev_tx.send(EngineEvent::DataloggerStatus {
            running: true,
            paused_for_acal: false,
            status: msg,
        });
    }

    fn handle_stop_datalogger(&mut self) {
        self.datalog_active = false;
        self.datalog_next_tick = None;
        self.datalog_needs_reconfigure = false;
        self.datalog_just_resumed_after_acal = false;
        self.datalog_gaps.reset();
        let _ = self.ev_tx.send(EngineEvent::DataloggerStatus {
            running: false,
            paused_for_acal: false,
            status: "Datalogging stopped.".to_string(),
        });
        self.log(LogLevel::Info, "3458A Datalogger stopped".to_string());
    }

    fn execute_datalog_tick(&mut self) {
        let Some(cfg) = self.datalog_config.clone() else {
            self.datalog_active = false;
            return;
        };
        let io_timeout = Duration::from_secs(u64::from(cfg.io_timeout_secs.max(3)));
        let gate_mode = WriteGateMode::VerificationOutput {
            allow_hv_above_100v: false,
        };
        let leased = self
            .leased_campaign_meter
            .lock()
            .ok()
            .and_then(|g| g.clone());

        let active_meters: Vec<crate::datalogger::DatalogMeterConfig> = cfg
            .meters
            .iter()
            .filter(|m| {
                m.enabled
                    && !leased
                        .as_ref()
                        .is_some_and(|l| endpoints_refer_to_same_instrument(l, &m.endpoint))
            })
            .cloned()
            .collect();

        if active_meters.is_empty() {
            self.datalog_next_tick = Some(
                Instant::now()
                    + Duration::from_secs_f64(cfg.sample_interval_secs.clamp(0.2, 3600.0)),
            );
            return;
        }

        let all_sim = active_meters
            .iter()
            .all(|m| matches!(m.endpoint, EndpointConfig::Simulated { .. }));

        // Step 1: Configure each active meter ONCE (on start or after ACAL pause/resume)
        if self.datalog_needs_reconfigure {
            let mut config_ok_any = false;
            for m in &active_meters {
                if self.emergency_flag.load(Ordering::SeqCst)
                    || self.shutdown_flag.load(Ordering::SeqCst)
                {
                    return;
                }
                let bus_lock = self.hub.bus_lock_for(&m.endpoint);
                let _guard = bus_lock.lock();
                let tgt = m.endpoint.format_bus_target(&m.label, true);
                match self.hub.open_session_with_timeout(
                    &tgt,
                    m.endpoint.clone(),
                    gate_mode,
                    io_timeout,
                ) {
                    Ok(sess) => {
                        let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(io_timeout);
                        match dmm.configure_for_datalogger(
                            m.function.hpl_cmd(),
                            m.range,
                            m.nplc,
                            m.ocomp,
                            m.delay_on,
                            m.delay_secs,
                            m.input_impedance.is_fixed_10m(),
                            m.acv_mode.hpl_arg(),
                            m.aperture_secs,
                            m.acband_low_hz,
                            m.acband_high_hz,
                        ) {
                            Ok(()) => {
                                config_ok_any = true;
                            }
                            Err(e) => {
                                self.log(
                                    LogLevel::Warn,
                                    format!("Datalogger configure failed on {}: {e}", m.label),
                                );
                            }
                        }
                    }
                    Err(e) => {
                        self.log(
                            LogLevel::Warn,
                            format!("Datalogger connect failed on {}: {e}", m.label),
                        );
                    }
                }
            }
            if config_ok_any {
                self.datalog_needs_reconfigure = false;
            }
        }

        // Step 2: Send trigger command (`INBUF ON; TARM SGL`) to every active meter in parallel
        let mut armed_meters: Vec<crate::datalogger::DatalogMeterConfig> =
            Vec::with_capacity(active_meters.len());
        for m in &active_meters {
            if self.emergency_flag.load(Ordering::SeqCst)
                || self.shutdown_flag.load(Ordering::SeqCst)
            {
                return;
            }
            let bus_lock = self.hub.bus_lock_for(&m.endpoint);
            let _guard = bus_lock.lock();
            let tgt = m.endpoint.format_bus_target(&m.label, true);
            if let Ok(sess) =
                self.hub
                    .open_session_with_timeout(&tgt, m.endpoint.clone(), gate_mode, io_timeout)
            {
                let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(io_timeout);
                if let Err(e) = dmm.arm_datalogger_trigger() {
                    self.log(
                        LogLevel::Warn,
                        format!("Datalogger trigger failed on {}: {e}", m.label),
                    );
                } else {
                    armed_meters.push(m.clone());
                }
            }
        }

        // Step 3: Wait until every armed meter reports ready (STB bit 7 / bit 4),
        // respecting stop commands promptly.
        let mut ready_flags = vec![false; armed_meters.len()];
        let wait_deadline = Instant::now() + io_timeout.max(Duration::from_secs(20));
        while ready_flags.iter().any(|&r| !r) && Instant::now() < wait_deadline {
            if self.emergency_flag.load(Ordering::SeqCst)
                || self.shutdown_flag.load(Ordering::SeqCst)
            {
                return;
            }
            while let Ok(cmd) = self.cmd_rx.try_recv() {
                match cmd {
                    EngineCommand::EmergencyStandby => {
                        self.emergency_flag.store(true, Ordering::SeqCst);
                        self.stop_flag.store(true, Ordering::SeqCst);
                        return;
                    }
                    EngineCommand::StopDatalogger => {
                        self.handle_stop_datalogger();
                        return;
                    }
                    EngineCommand::Shutdown => {
                        self.shutdown_flag.store(true, Ordering::SeqCst);
                        return;
                    }
                    other => self.deferred_cmds.push_back(other),
                }
            }
            for (idx, m) in armed_meters.iter().enumerate() {
                if ready_flags[idx] {
                    continue;
                }
                let bus_lock = self.hub.bus_lock_for(&m.endpoint);
                let _guard = bus_lock.lock();
                let tgt = m.endpoint.format_bus_target(&m.label, true);
                if let Ok(sess) = self.hub.open_session_with_timeout(
                    &tgt,
                    m.endpoint.clone(),
                    gate_mode,
                    io_timeout,
                ) {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(io_timeout);
                    if dmm.is_datalogger_reading_ready().unwrap_or(false) {
                        ready_flags[idx] = true;
                    }
                }
            }
            if ready_flags.iter().any(|&r| !r) && !all_sim {
                std::thread::sleep(Duration::from_millis(40));
            }
        }

        // Step 4: Poll environmental THP sensor (if active in main config) for this sample tick
        let env_thp: (Option<f64>, Option<f64>, Option<f64>) = if cfg.thp_sensor.enabled {
            match poll_thp_reading_monitored(&cfg.thp_sensor, Some(&self.hub.monitor), all_sim) {
                Ok(r) => (Some(r.temp_c), Some(r.rh_pct), r.pressure_hpa),
                Err(_) => (None, None, None),
            }
        } else {
            (None, None, None)
        };

        // Step 5: Readback value from every armed meter
        let now_utc = Utc::now();
        let t0 = *self.datalog_started_utc.get_or_insert(now_utc);
        let elapsed_secs = ((now_utc - t0).num_milliseconds() as f64 / 1000.0).max(0.0);
        let resumed_after_acal = self.datalog_just_resumed_after_acal;
        let mut batch = Vec::with_capacity(armed_meters.len());

        for m in &armed_meters {
            if self.emergency_flag.load(Ordering::SeqCst)
                || self.shutdown_flag.load(Ordering::SeqCst)
            {
                return;
            }
            let bus_lock = self.hub.bus_lock_for(&m.endpoint);
            let _guard = bus_lock.lock();
            let tgt = m.endpoint.format_bus_target(&m.label, true);
            match self.hub.open_session_with_timeout(
                &tgt,
                m.endpoint.clone(),
                gate_mode,
                io_timeout,
            ) {
                Ok(sess) => {
                    let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(io_timeout);
                    match dmm.fetch_datalogger_reading(io_timeout) {
                        Ok(val) => {
                            batch.push(crate::datalogger::DatalogSample {
                                timestamp_utc: now_utc,
                                elapsed_secs,
                                slot_id: m.slot_id.clone(),
                                value: val,
                                unit: m.function.unit().to_string(),
                                function_label: m.function.short_label().to_string(),
                                env_temp_c: env_thp.0,
                                env_rh_pct: env_thp.1,
                                env_pressure_hpa: env_thp.2,
                                resumed_after_acal,
                                gap_before_s: None,
                                failed_reads_before: None,
                            });
                        }
                        Err(e) => {
                            self.log(
                                LogLevel::Warn,
                                format!("Datalogger readback failed on {}: {e}", m.label),
                            );
                        }
                    }
                }
                Err(e) => {
                    self.log(
                        LogLevel::Warn,
                        format!("Datalogger readback connect failed on {}: {e}", m.label),
                    );
                }
            }
        }

        // Mark the first good sample after failed reads; meters that gave no sample this tick
        // count one failed read. No placeholder samples are created.
        for s in &mut batch {
            let (gap, failed) = self.datalog_gaps.record_success(&s.slot_id, now_utc);
            s.gap_before_s = gap;
            s.failed_reads_before = failed;
        }
        for m in &active_meters {
            if !batch.iter().any(|s| s.slot_id == m.slot_id) {
                self.datalog_gaps.record_failure(&m.slot_id);
            }
        }

        if !batch.is_empty() {
            self.datalog_just_resumed_after_acal = false;
            let log_dir = pandora_transport::resolve_app_path(&self.config.log_dir);
            let datalog_path = log_dir.join(format!(
                "datalog_session_{}.log",
                t0.format("%Y%m%dT%H%M%SZ")
            ));
            let fault_src = format!("Datalogger log {}", datalog_path.display());
            match crate::datalogger::append_datalog_samples_pipe_log(&datalog_path, &batch) {
                Ok(()) => pandora_transport::clear_storage_fault(&fault_src),
                Err(e) => pandora_transport::report_storage_fault(
                    &fault_src,
                    format!(
                        "Datalogger log not written to {}: {e}",
                        datalog_path.display()
                    ),
                ),
            }
            let n = batch.len();
            let _ = self
                .ev_tx
                .send(EngineEvent::DataloggerSamples { samples: batch });
            let _ = self.ev_tx.send(EngineEvent::DataloggerStatus {
                running: true,
                paused_for_acal: false,
                status: format!(
                    "Sampling {n} meter(s) — last sample at {} UTC (t={elapsed_secs:.1} s)",
                    now_utc.format("%H:%M:%S")
                ),
            });
        }

        let interval = Duration::from_secs_f64(cfg.sample_interval_secs.clamp(0.2, 3600.0));
        self.datalog_next_tick = Some(Instant::now() + interval);
    }

    fn save_checkpoint(&self) {
        let ckpt = Cal72SessionCheckpoint {
            schema_version: crate::record_upgrade::CHECKPOINT_SCHEMA_VERSION,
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
        self.consecutive_comm_failures = 0;
        let prev_histories = std::mem::take(&mut self.histories);

        let mut slot_data = Vec::new();
        for slot in &effective_cfg.slots {
            let csv_path = slot.resolved_csv_path(&effective_cfg.log_dir);
            let mut samples =
                match cal72_monitor::load_slot_csv_with_diagnostics(&csv_path, &slot.slot_id) {
                    Ok((rows, warnings)) => {
                        for w in warnings {
                            self.log(LogLevel::Warn, w);
                        }
                        rows
                    }
                    Err(e) => {
                        self.emit_error(
                            &format!("{} CSV load", slot.label),
                            format!(
                                "Failed to load {} ({e}); history not overwritten",
                                csv_path.display()
                            ),
                        );
                        prev_histories
                            .get(&slot.slot_id)
                            .cloned()
                            .unwrap_or_default()
                    }
                };
            cal72_monitor::merge_slot_253_constants_dsv(
                &mut samples,
                &effective_cfg.log_dir,
                &slot.label,
            );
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

        let has_ckpt = loaded_ckpt.is_some();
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
            self.emit_status(false, "");
        } else {
            self.emit_status(false, "Loaded saved CAL? 72 histories (Idle)");
        }

        if has_ckpt {
            self.sync_enabled_slots_display_state_on_startup(should_resume);
        }
    }

    /// Synchronizes front-panel VFD state for every enabled 3458A slot on startup / auto-resume
    /// off the UI thread. When `apply_saved_blank` is true and a slot has `blank_display = true`,
    /// re-applies `DISP OFF,' '` and verifies via `DISP?`; otherwise polls `DISP?` non-destructively
    /// so the UI immediately reflects the physical meter's live VFD state.
    fn sync_enabled_slots_display_state_on_startup(&mut self, apply_saved_blank: bool) {
        let slots: Vec<_> = self
            .config
            .slots
            .iter()
            .filter(|s| s.enabled)
            .cloned()
            .collect();
        if slots.is_empty() {
            return;
        }
        let leased = self
            .leased_campaign_meter
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let quick_timeout = Duration::from_secs(3);

        for slot in slots {
            if leased
                .as_ref()
                .is_some_and(|l| endpoints_refer_to_same_instrument(l, &slot.endpoint))
            {
                continue;
            }
            let bus_lock = self.hub.bus_lock_for(&slot.endpoint);
            let Some(_bus_guard) = bus_lock.try_lock_for(Duration::from_millis(500)) else {
                self.log(
                    LogLevel::Warn,
                    format!(
                        "{}: startup VFD sync skipped — bus busy; hardware state UNKNOWN",
                        slot.label
                    ),
                );
                let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                    slot_id: slot.slot_id,
                    display_state: None,
                });
                continue;
            };
            let target_name = slot.endpoint.format_bus_target(&slot.label, true);
            let sess = match self.hub.open_session_with_timeout(
                &target_name,
                slot.endpoint.clone(),
                WriteGateMode::ReadOnly,
                quick_timeout,
            ) {
                Ok(s) => s,
                Err(e) => {
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "{}: startup VFD sync could not connect ({e}); hardware state UNKNOWN",
                            slot.label
                        ),
                    );
                    let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                        slot_id: slot.slot_id,
                        display_state: None,
                    });
                    continue;
                }
            };
            let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(quick_timeout);
            if let Err(e) = dmm.prepare_for_queries() {
                self.log(
                    LogLevel::Warn,
                    format!(
                        "{}: startup VFD sync bus prepare failed ({e}); hardware state UNKNOWN",
                        slot.label
                    ),
                );
                let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                    slot_id: slot.slot_id,
                    display_state: None,
                });
                continue;
            }
            if apply_saved_blank && slot.blank_display {
                if let Err(e) = dmm.set_display_blank(true) {
                    dmm.release_to_free_run_keeping_display();
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "{}: startup VFD blank restore failed ({e}); hardware state UNKNOWN",
                            slot.label
                        ),
                    );
                    let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                        slot_id: slot.slot_id,
                        display_state: None,
                    });
                    continue;
                }
            }
            match dmm.query_display_state() {
                Ok(verified) => {
                    dmm.release_to_free_run_keeping_display();
                    let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                        slot_id: slot.slot_id,
                        display_state: Some(verified),
                    });
                    self.log(
                        LogLevel::Info,
                        format!(
                            "{}: startup VFD state verified {}",
                            slot.label,
                            verified.short_label()
                        ),
                    );
                }
                Err(e) => {
                    dmm.release_to_free_run_keeping_display();
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "{}: startup VFD query (DISP?) failed ({e}); hardware state UNKNOWN",
                            slot.label
                        ),
                    );
                    let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                        slot_id: slot.slot_id,
                        display_state: None,
                    });
                }
            }
        }
    }

    fn handle_start(&mut self, config: Cal72MonitorConfig, capture_immediately: bool) {
        if let Err(reason) = config.validate_unique_endpoints() {
            self.log(LogLevel::Error, reason.clone());
            self.active = false;
            self.next_due_utc = None;
            let _ = self.ev_tx.send(EngineEvent::Cal72Status {
                active: false,
                polling_now: false,
                status_text: reason,
                last_cycle_utc: self.last_cycle_utc,
                next_due_utc: None,
            });
            return;
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        self.consecutive_comm_failures = 0;
        self.config = config.clone();
        self.active = true;
        let secs = self.config.effective_interval_secs() as i64;
        self.next_due_utc = Some(if capture_immediately {
            Utc::now()
        } else {
            Utc::now() + chrono::Duration::seconds(secs)
        });
        // Persist `monitoring_active = true` checkpoint immediately before loading large CSV/DSV histories.
        self.save_checkpoint();
        self.reload_slot_histories(&config);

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
            self.sync_enabled_slots_display_state_on_startup(true);
        }
    }

    fn handle_set_sample_annotation(
        &mut self,
        slot_id: String,
        sample_index: usize,
        annotation: Option<String>,
    ) {
        let cleaned = annotation
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let Some(slot) = self
            .config
            .slots
            .iter()
            .find(|s| s.slot_id == slot_id)
            .cloned()
        else {
            return;
        };
        let csv_path = slot.resolved_csv_path(&self.config.log_dir);
        let needs_load =
            self.histories.get(&slot_id).map_or(true, Vec::is_empty) && csv_path.exists();
        if needs_load {
            match cal72_monitor::load_slot_csv_with_diagnostics(&csv_path, &slot_id) {
                Ok((loaded, warnings)) => {
                    for w in warnings {
                        self.log(LogLevel::Warn, w);
                    }
                    self.histories.insert(slot_id.clone(), loaded);
                }
                Err(e) => {
                    self.emit_error(
                        &format!("{} CSV load", slot.label),
                        format!("Failed to load {} ({e})", csv_path.display()),
                    );
                    return;
                }
            }
        }
        let hist = self.histories.entry(slot_id.clone()).or_default();
        let Some(sample) = hist.get_mut(sample_index) else {
            return;
        };
        if sample.annotation == cleaned {
            return;
        }
        sample.annotation = cleaned;
        let samples_snapshot = hist.clone();
        if let Err(e) = cal72_monitor::write_all_samples_csv(&csv_path, &samples_snapshot) {
            self.emit_error(
                &format!("{} annotation save", slot.label),
                format!(
                    "Failed to persist annotation to {}: {e}",
                    csv_path.display()
                ),
            );
            return;
        }
        let analysis = cal72_monitor::analyze_slot_with_limit(
            &slot_id,
            &samples_snapshot,
            self.config.drift_limit_ppm_per_day,
        );
        let _ = self.ev_tx.send(EngineEvent::Cal72SlotUpdated {
            slot_id,
            csv_path,
            samples: samples_snapshot,
            analysis,
        });
    }

    fn handle_update_schedule(&mut self, interval_minutes: u32, sim_accelerated_secs: u32) {
        let clamped_interval = interval_minutes.max(1);
        if self.config.interval_minutes == clamped_interval
            && self.config.sim_accelerated_secs == sim_accelerated_secs
        {
            return;
        }
        self.config.interval_minutes = clamped_interval;
        self.config.sim_accelerated_secs = sim_accelerated_secs;
        if !self.active {
            self.save_checkpoint();
            return;
        }

        let now = Utc::now();
        let effective_secs = self.config.effective_interval_secs();
        let new_due = compute_rescheduled_next_due(now, self.last_cycle_utc, effective_secs);
        self.next_due_utc = Some(new_due);
        self.save_checkpoint();

        let status_msg = if new_due <= now {
            format!(
                "Rescheduled interval to {} min — next cycle due now",
                clamped_interval
            )
        } else {
            format!(
                "Rescheduled interval to {} min — next cycle at {} UTC",
                clamped_interval,
                new_due.format("%H:%M:%S")
            )
        };
        self.log(LogLevel::Info, status_msg.clone());
        self.emit_status(false, status_msg);
    }

    fn handle_set_slot_display_blank(
        &mut self,
        slot_id: String,
        endpoint: EndpointConfig,
        label: String,
        blank_display: bool,
    ) {
        if let Some(slot) = self.config.slots.iter_mut().find(|s| s.slot_id == slot_id) {
            slot.blank_display = blank_display;
            self.save_checkpoint();
        }
        let emit_unknown = |ev_tx: &Sender<EngineEvent>, sid: String| {
            let _ = ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                slot_id: sid,
                display_state: None,
            });
        };
        let leased = self
            .leased_campaign_meter
            .lock()
            .ok()
            .and_then(|g| g.clone());
        if leased.as_ref() == Some(&endpoint) {
            self.log(
                LogLevel::Warn,
                format!(
                    "{label}: front-panel VFD toggle skipped — meter is leased by an active calibration campaign; hardware state UNKNOWN"
                ),
            );
            emit_unknown(&self.ev_tx, slot_id);
            return;
        }
        let bus_lock = self.hub.bus_lock_for(&endpoint);
        let Some(_bus_guard) = bus_lock.try_lock_for(Duration::from_millis(500)) else {
            self.log(
                LogLevel::Warn,
                format!(
                    "{label}: front-panel VFD toggle skipped — bus busy (lock timeout); hardware state UNKNOWN"
                ),
            );
            emit_unknown(&self.ev_tx, slot_id);
            return;
        };
        let target_name = endpoint.format_bus_target(&label, true);
        let quick_timeout = Duration::from_secs(3);
        let sess = match self.hub.open_session_with_timeout(
            &target_name,
            endpoint,
            WriteGateMode::ReadOnly,
            quick_timeout,
        ) {
            Ok(s) => s,
            Err(e) => {
                self.log(
                    LogLevel::Warn,
                    format!(
                        "{label}: front-panel VFD toggle failed to connect: {e}; hardware state UNKNOWN"
                    ),
                );
                emit_unknown(&self.ev_tx, slot_id);
                return;
            }
        };
        let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(quick_timeout);
        if let Err(e) = dmm.prepare_for_queries() {
            self.log(
                LogLevel::Warn,
                format!(
                    "{label}: front-panel VFD toggle failed to prepare bus: {e}; hardware state UNKNOWN"
                ),
            );
            emit_unknown(&self.ev_tx, slot_id);
            return;
        }
        if let Err(e) = dmm.set_display_blank(blank_display) {
            dmm.release_to_free_run_keeping_display();
            self.log(
                LogLevel::Warn,
                format!("{label}: front-panel VFD write failed: {e}; hardware state UNKNOWN"),
            );
            emit_unknown(&self.ev_tx, slot_id);
            return;
        }
        match dmm.query_display_state() {
            Ok(verified) => {
                if verified == pandora_instruments::Hp3458ADisplayState::Off || blank_display {
                    dmm.release_to_free_run_keeping_display();
                } else {
                    dmm.release_to_free_run();
                }
                let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                    slot_id,
                    display_state: Some(verified),
                });
                let expected = if blank_display {
                    pandora_instruments::Hp3458ADisplayState::Off
                } else {
                    pandora_instruments::Hp3458ADisplayState::On
                };
                if verified == expected {
                    self.log(
                        LogLevel::Info,
                        format!(
                            "{label}: front-panel VFD verified {}",
                            verified.short_label()
                        ),
                    );
                } else {
                    self.log(
                        LogLevel::Warn,
                        format!(
                            "{label}: front-panel VFD requested {} but hardware DISP? reported {}",
                            expected.short_label(),
                            verified.short_label()
                        ),
                    );
                }
            }
            Err(e) => {
                dmm.release_to_free_run_keeping_display();
                self.log(
                    LogLevel::Warn,
                    format!(
                        "{label}: front-panel VFD verification (DISP?) failed: {e}; hardware state UNKNOWN"
                    ),
                );
                emit_unknown(&self.ev_tx, slot_id);
            }
        }
    }

    fn handle_emergency_standby(&mut self) {
        self.emergency_flag.store(false, Ordering::SeqCst);
        self.deferred_cmds.clear();
        // Drain any pending queued commands so nothing executes after Reset All,
        // preserving Shutdown if it was already queued.
        while let Ok(queued) = self.cmd_rx.try_recv() {
            if matches!(queued, EngineCommand::Shutdown) {
                self.shutdown_flag.store(true, Ordering::SeqCst);
            }
        }
        let was_active = self.active;
        let was_datalog = self.datalog_active;
        let was_cycling = self.cycle_in_progress;
        self.cycle_in_progress = false;

        if was_datalog {
            self.handle_stop_datalogger();
        }
        if was_active {
            self.active = false;
            self.next_due_utc = None;
            self.save_checkpoint();
            self.emit_status(false, "Reset All — 3458A monitoring stopped");
            self.log(
                LogLevel::Warn,
                "Reset All: stopped 3458A stability monitor and cleared auto-resume checkpoint"
                    .into(),
            );
        }

        if was_active || was_datalog || was_cycling {
            let mut reset_targets: Vec<(String, EndpointConfig)> = Vec::new();
            for slot in &self.config.slots {
                if slot.enabled
                    && !reset_targets
                        .iter()
                        .any(|(_, ep)| endpoints_refer_to_same_instrument(ep, &slot.endpoint))
                {
                    reset_targets.push((slot.label.clone(), slot.endpoint.clone()));
                }
            }
            if let Some(ref dl_cfg) = self.datalog_config {
                for m in &dl_cfg.meters {
                    if m.enabled
                        && !reset_targets
                            .iter()
                            .any(|(_, ep)| endpoints_refer_to_same_instrument(ep, &m.endpoint))
                    {
                        reset_targets.push((m.label.clone(), m.endpoint.clone()));
                    }
                }
            }
            for (label, endpoint) in reset_targets {
                let bus_lock = self.hub.bus_lock_for(&endpoint);
                let _bus_guard = bus_lock.try_lock_for(Duration::from_secs(2));
                let tgt = endpoint.format_bus_target(&label, true);
                if let Ok(sess) = self.hub.open_session_with_timeout(
                    &tgt,
                    endpoint,
                    WriteGateMode::ReadOnly,
                    Duration::from_secs(2),
                ) {
                    let mut drv = Hp3458ADriver::new(sess).with_io_timeout(Duration::from_secs(2));
                    let _ = drv.emergency_reset_all();
                }
            }
            if was_active {
                self.emit_status(
                    false,
                    "Reset All — monitoring stopped & 3458A hardware reset",
                );
            }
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
                let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                    slot_id: slot.slot_id.clone(),
                    display_state: Some(pandora_instruments::Hp3458ADisplayState::On),
                });
            }
        }
        self.emit_status(false, "Monitoring stopped (idle 3458As returned to LOCAL)");
    }

    #[allow(clippy::too_many_arguments)]
    fn record_slot_fault(
        &mut self,
        slot: &cal72_monitor::Cal72SlotConfig,
        stage: &str,
        err: &str,
        _id_hint: Option<&str>,
        _calstr_hint: &str,
        _env_thp: (Option<f64>, Option<f64>, Option<f64>),
    ) {
        let fault_text = format!("FAULT({stage}): {err}");
        self.log(
            LogLevel::Warn,
            format!(
                "{} [{}] — {fault_text} (not written to measurement CSV; continuing schedule)",
                slot.label,
                slot.endpoint.bus_summary(),
            ),
        );
        let _ = self.ev_tx.send(EngineEvent::Cal72SlotFault {
            slot_id: slot.slot_id.clone(),
            timestamp_utc: Utc::now(),
            stage: stage.to_string(),
            message: fault_text,
        });
    }

    #[allow(dead_code)]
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
        // Best-effort restore of VFD (`DISP ON`) and LOCAL control on all other healthy slots
        let quick_timeout = Duration::from_millis(1200);
        for other in &self.config.slots {
            if !other.enabled || other.slot_id == slot.slot_id {
                continue;
            }
            let bus_lock = self.hub.bus_lock_for(&other.endpoint);
            let Some(_bus_guard) = bus_lock.try_lock_for(Duration::from_millis(250)) else {
                continue;
            };
            let target_name = other.endpoint.format_bus_target(&other.label, true);
            if let Ok(sess) = self.hub.open_session_with_timeout(
                &target_name,
                other.endpoint.clone(),
                WriteGateMode::ReadOnly,
                quick_timeout,
            ) {
                let mut dmm = Hp3458ADriver::new(sess).with_io_timeout(quick_timeout);
                let _ = dmm.disconnect_local();
                let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                    slot_id: other.slot_id.clone(),
                    display_state: Some(pandora_instruments::Hp3458ADisplayState::On),
                });
            }
        }
        self.emit_error(
            &format!("Communication timeout — {}", slot.label),
            msg.clone(),
        );
        self.emit_status(false, format!("ABORTED: {msg}"));
    }

    /// Waits up to `wait_secs` in `200 ms` interruptible ticks, returning `false` immediately if
    /// `shutdown_flag`, `stop_flag`, or `StopCal72Monitor` / `Shutdown` is signaled.
    /// All other commands received during the ACAL wait are queued in `deferred_cmds` and run
    /// after the current cycle finishes so a second cycle or import can never run re-entrantly.
    fn wait_acal_interruptible(&mut self, wait_secs: u32, banner_prefix: &str) -> bool {
        if self.shutdown_flag.load(Ordering::SeqCst) || self.emergency_flag.load(Ordering::SeqCst) {
            return false;
        }
        if wait_secs == 0 {
            return !self.stop_flag.load(Ordering::SeqCst);
        }
        let total = Duration::from_secs(u64::from(wait_secs));
        let start = Instant::now();
        let mut last_ui_tick = Instant::now() - Duration::from_secs(2);
        while start.elapsed() < total {
            if self.shutdown_flag.load(Ordering::SeqCst) {
                // App close: preserve checkpoint as active for auto-resume on next launch.
                return false;
            }
            if self.emergency_flag.load(Ordering::SeqCst) {
                // Reset All (Esc): abort immediately so `run()` executes `handle_emergency_standby()`.
                return false;
            }
            if self.stop_flag.load(Ordering::SeqCst) {
                self.handle_stop();
                return false;
            }
            while let Ok(cmd) = self.cmd_rx.try_recv() {
                match cmd {
                    EngineCommand::Shutdown => {
                        self.shutdown_flag.store(true, Ordering::SeqCst);
                        return false;
                    }
                    EngineCommand::EmergencyStandby => {
                        self.emergency_flag.store(true, Ordering::SeqCst);
                        self.stop_flag.store(true, Ordering::SeqCst);
                        return false;
                    }
                    EngineCommand::StopCal72Monitor => {
                        self.stop_flag.store(true, Ordering::SeqCst);
                        self.handle_stop();
                        return false;
                    }
                    other => self.deferred_cmds.push_back(other),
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
                match cal72_monitor::backup_csv_before_overwrite(&target_csv) {
                    Ok(Some(archive_path)) => {
                        self.log(
                            LogLevel::Info,
                            format!(
                                "Archived existing {} CSV before import -> {}",
                                slot.label,
                                archive_path.display()
                            ),
                        );
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.emit_error(
                            "CAL72 import backup",
                            format!(
                                "Refused to overwrite {} because pre-import backup failed: {e}",
                                target_csv.display()
                            ),
                        );
                        return;
                    }
                }
                if merge_with_existing {
                    if let Some(existing) = self.histories.get(&slot.slot_id) {
                        imported.extend(existing.iter().cloned());
                    }
                    let removed_dups = cal72_monitor::deduplicate_samples(&mut imported);
                    if removed_dups > 0 {
                        self.log(
                            LogLevel::Info,
                            format!(
                                "Merged import for {}: dropped {removed_dups} duplicate row(s)",
                                slot.label
                            ),
                        );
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
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();

        for slot in &self.config.slots {
            let csv_path = slot.resolved_csv_path(&self.config.log_dir);
            if csv_path.exists() {
                let fname = csv_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("slot_cal72.csv");
                let dest = archive_dir.join(fname);
                if let Err(err) = Self::move_file_checked(&csv_path, &dest) {
                    // Roll back every file already moved so disk and in-memory histories stay in step.
                    let mut rollback_failed = Vec::new();
                    for (orig, archived) in moved.into_iter().rev() {
                        if let Err(rb_err) = Self::move_file_checked(&archived, &orig) {
                            rollback_failed.push(format!(
                                "{} -> {}: {rb_err}",
                                archived.display(),
                                orig.display()
                            ));
                        }
                    }
                    let _ = std::fs::remove_dir(&archive_dir);
                    let rollback_note = if rollback_failed.is_empty() {
                        " All previously moved CSVs were restored so memory and disk remain unchanged.".to_string()
                    } else {
                        format!(
                            " Warning: rollback could not restore: {}",
                            rollback_failed.join("; ")
                        )
                    };
                    self.emit_error(
                        "New Fresh Session",
                        format!(
                            "Aborted Fresh Session reset because '{}' could not be moved cleanly ({err}). Close Excel or any process locking the CSV and retry.{rollback_note}",
                            csv_path.display()
                        ),
                    );
                    return;
                }
                moved.push((csv_path, dest));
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
        let planned_start = self.next_due_utc.unwrap_or_else(Utc::now);
        let enabled_slots: Vec<_> = self
            .config
            .slots
            .iter()
            .filter(|s| s.enabled)
            .cloned()
            .collect();
        if enabled_slots.is_empty() {
            if self.active {
                self.active = false;
                self.next_due_utc = None;
                self.save_checkpoint();
            }
            self.emit_status(false, "No 3458A slots enabled — monitor paused");
            return;
        }

        self.cycle_in_progress = true;
        let poll_mode = self.config.poll_mode;
        let run_noise = self.config.run_noise_probe;
        let noise_nplc = self.config.noise_nplc;
        let noise_samples = self.config.noise_samples;
        let run_ap_lin = self.config.run_aperture_linearity_probe;
        let log_dir = self.config.log_dir.clone();
        let all_sim = self.config.all_enabled_are_simulated();
        let io_timeout = Duration::from_secs(u64::from(self.config.io_timeout_secs.max(2)));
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
                .is_some_and(|leased_ep| {
                    endpoints_refer_to_same_instrument(&leased_ep, &slot.endpoint)
                });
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

        // Poll optional lab environmental sensors (unified LabConfiguration or legacy LAN THP) once per cycle
        let cycle_thp: (Option<f64>, Option<f64>, Option<f64>) =
            if self.config.lab_config.sensors.topology
                != pandora_environmentals::SensorTopology::Disabled
            {
                match pandora_environmentals::poll_lab_sensors_monitored(
                    &self.config.lab_config.sensors,
                    Some(&self.hub.monitor),
                    all_sim,
                ) {
                    Ok(r) => (r.temp_c, r.rh_pct, r.pressure_hpa),
                    Err(e) => {
                        self.log(
                            LogLevel::Warn,
                            format!(
                                "Lab environmental sensor poll warning (continuing cycle): {e}"
                            ),
                        );
                        (None, None, None)
                    }
                }
            } else if self.config.thp_sensor.enabled {
                match poll_thp_reading_monitored(
                    &self.config.thp_sensor,
                    Some(&self.hub.monitor),
                    all_sim,
                ) {
                    Ok(r) => (Some(r.temp_c), Some(r.rh_pct), r.pressure_hpa),
                    Err(e) => {
                        self.log(
                            LogLevel::Warn,
                            format!("LAN THP sensor poll warning (continuing cycle): {e}"),
                        );
                        (None, None, None)
                    }
                }
            } else {
                (None, None, None)
            };

        if !ready_slots.is_empty() {
            // Phase 1: Connect, verify `ID?`, and (when ACAL is requested) trigger non-blocking
            // `INBUF ON` + `ACAL` across ALL enabled meters first so N meters run ACAL in parallel
            // instead of 5x slower sequentially!
            let mut prepared_units = Vec::with_capacity(ready_slots.len());
            for (idx, slot) in ready_slots.iter().enumerate() {
                if self.shutdown_flag.load(Ordering::SeqCst)
                    || self.emergency_flag.load(Ordering::SeqCst)
                {
                    return;
                }
                if self.stop_flag.load(Ordering::SeqCst) {
                    self.cycle_in_progress = false;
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
                        self.record_slot_fault(
                            slot,
                            "connect",
                            &e.to_string(),
                            None,
                            "",
                            cycle_thp,
                        );
                        self.emit_error(
                            &format!("Communication timeout — {}", slot.label),
                            format!(
                                "Check communication with '{}' on {} (connect failed / timed out after {}s: {e}). Measurement CSV untouched; schedule continues.",
                                slot.label,
                                slot.endpoint.bus_summary(),
                                self.config.io_timeout_secs.max(2),
                            ),
                        );
                        continue;
                    }
                };

                let mut dmm = Hp3458ADriver::new(sess);
                let (id_str, rev_str) = match dmm.identify_with_timeout(io_timeout) {
                    Ok(pair) => pair,
                    Err(e) => {
                        dmm.release_to_free_run();
                        drop(_bus_guard);
                        self.record_slot_fault(slot, "ID?", &e.to_string(), None, "", cycle_thp);
                        self.emit_error(
                            &format!("Communication timeout — {}", slot.label),
                            format!(
                                "Check communication with '{}' on {} (ID? failed / timed out after {}s: {e}). Measurement CSV untouched; schedule continues.",
                                slot.label,
                                slot.endpoint.bus_summary(),
                                self.config.io_timeout_secs.max(2),
                            ),
                        );
                        continue;
                    }
                };

                let pre_errs = dmm.drain_errors().unwrap_or_default();
                let calstr_val = dmm
                    .query_calstr_with_timeout(io_timeout)
                    .unwrap_or_default();
                let disp_state = if slot.blank_display {
                    dmm.set_display_blank(true)
                        .ok()
                        .and_then(|_| dmm.query_display_state().ok())
                } else {
                    dmm.query_display_state().ok()
                };
                let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                    slot_id: slot.slot_id.clone(),
                    display_state: disp_state,
                });
                if let Some(acal_kind) = match poll_mode {
                    Cal72PollMode::AcalDcvAndQuery => Some(AcalKind::DcVolts),
                    Cal72PollMode::AcalAllAndQuery => Some(AcalKind::All),
                    Cal72PollMode::PassiveReadOnly => None,
                } {
                    if let Err(e) = dmm.start_acal_nonblocking(acal_kind, io_timeout) {
                        let extra_errs = dmm.drain_errors().unwrap_or_default();
                        dmm.release_to_free_run();
                        drop(_bus_guard);
                        let id_full = format!("{id_str} REV {rev_str}");
                        let mut detail = e.to_string();
                        if !extra_errs.is_empty() {
                            let es = extra_errs
                                .iter()
                                .map(|(c, m)| format!("{c}:{m}"))
                                .collect::<Vec<_>>()
                                .join(" | ");
                            detail = format!("{detail} | {es}");
                        }
                        self.record_slot_fault(
                            slot,
                            poll_mode.event_tag(),
                            &detail,
                            Some(&id_full),
                            &calstr_val,
                            cycle_thp,
                        );
                        continue;
                    }
                }
                drop(_bus_guard);
                prepared_units.push((slot.clone(), id_str, rev_str, calstr_val, pre_errs));
            }

            // Phase 2: Shared interruptible parallel ACAL wait across all meters (`0s` on Simulated)
            if poll_mode.runs_acal() && !all_sim && !prepared_units.is_empty() {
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
            for (idx, (slot, id_str, rev_str, calstr_val, mut collected_errs)) in
                prepared_units.into_iter().enumerate()
            {
                if self.shutdown_flag.load(Ordering::SeqCst)
                    || self.emergency_flag.load(Ordering::SeqCst)
                {
                    return;
                }
                if self.stop_flag.load(Ordering::SeqCst) {
                    self.cycle_in_progress = false;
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
                let cur_meter_id_hint = format!("{id_str} REV {rev_str}");
                let sess = match self.hub.open_session_with_timeout(
                    &target_name,
                    slot.endpoint.clone(),
                    gate_mode,
                    io_timeout,
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        drop(_bus_guard);
                        self.record_slot_fault(
                            &slot,
                            "reconnect",
                            &e.to_string(),
                            Some(&cur_meter_id_hint),
                            &calstr_val,
                            cycle_thp,
                        );
                        continue;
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
                    let mut stb_failed: Option<(&str, String)> = None;
                    loop {
                        if self.shutdown_flag.load(Ordering::SeqCst) {
                            dmm.release_to_free_run();
                            drop(_bus_guard);
                            return;
                        }
                        if self.emergency_flag.load(Ordering::SeqCst) {
                            drop(_bus_guard);
                            return;
                        }
                        if self.stop_flag.load(Ordering::SeqCst) {
                            dmm.release_to_free_run();
                            drop(_bus_guard);
                            self.cycle_in_progress = false;
                            self.handle_stop();
                            return;
                        }
                        match dmm.is_ready_for_instructions() {
                            Ok(true) => {
                                let _ = dmm.session_mut().write("INBUF OFF", io_timeout);
                                break;
                            }
                            Ok(false) => {
                                if stb_start.elapsed() >= grace {
                                    stb_failed = Some((
                                        "ACAL completion STB ready",
                                        "meter did not assert Ready bit 0x10 within grace window"
                                            .to_string(),
                                    ));
                                    break;
                                }
                            }
                            Err(e) => {
                                stb_failed = Some(("IEEE-488 STB poll", e.to_string()));
                                break;
                            }
                        }
                        thread::sleep(Duration::from_millis(500));
                    }
                    if let Some((stage, detail)) = stb_failed {
                        let extra_errs = dmm.drain_errors().unwrap_or_default();
                        dmm.release_to_free_run();
                        drop(_bus_guard);
                        let detail_full = if extra_errs.is_empty() {
                            detail
                        } else {
                            let es = extra_errs
                                .iter()
                                .map(|(c, m)| format!("{c}:{m}"))
                                .collect::<Vec<_>>()
                                .join(" | ");
                            format!("{detail} | {es}")
                        };
                        self.record_slot_fault(
                            &slot,
                            stage,
                            &detail_full,
                            Some(&cur_meter_id_hint),
                            &calstr_val,
                            cycle_thp,
                        );
                        continue;
                    }
                } else if !poll_mode.runs_acal() {
                    if let Err(e) = dmm.prepare_for_queries_with_timeout(io_timeout) {
                        dmm.release_to_free_run();
                        drop(_bus_guard);
                        self.record_slot_fault(
                            &slot,
                            "prepare",
                            &e.to_string(),
                            Some(&cur_meter_id_hint),
                            &calstr_val,
                            cycle_thp,
                        );
                        continue;
                    }
                }

                let (
                    temp_c,
                    cal72,
                    cal73,
                    cal_40k_ohm,
                    cal_7v_ref,
                    calnum,
                    mut extra_constants,
                    post_acal_errs,
                ) = match dmm.read_post_acal_suite(io_timeout) {
                    Ok(suite) => suite,
                    Err(e) => {
                        let extra_errs = dmm.drain_errors().unwrap_or_default();
                        dmm.release_to_free_run();
                        drop(_bus_guard);
                        let detail_full = if extra_errs.is_empty() {
                            e.to_string()
                        } else {
                            let es = extra_errs
                                .iter()
                                .map(|(c, m)| format!("{c}:{m}"))
                                .collect::<Vec<_>>()
                                .join(" | ");
                            format!("{e} | {es}")
                        };
                        self.record_slot_fault(
                            &slot,
                            "CAL? suite readback",
                            &detail_full,
                            Some(&cur_meter_id_hint),
                            &calstr_val,
                            cycle_thp,
                        );
                        continue;
                    }
                };
                collected_errs.extend(post_acal_errs);

                let is_initial_baseline = self
                    .histories
                    .get(&slot.slot_id)
                    .map_or(true, |h| !h.iter().any(|s| s.has_valid_cal72()));
                if self.config.save_all_253_constants
                    && (poll_mode.runs_acal() || is_initial_baseline)
                {
                    let stop_ref = &self.stop_flag;
                    let shutdown_ref = &self.shutdown_flag;
                    match dmm.dump_and_save_all_cal_constants_dsv(
                        &log_dir,
                        &slot.label,
                        &id_str,
                        &rev_str,
                        Some(temp_c),
                        || stop_ref.load(Ordering::SeqCst) || shutdown_ref.load(Ordering::SeqCst),
                    ) {
                        Ok((snap_path, dumped_253)) => {
                            for (idx, raw_val) in &dumped_253 {
                                if let Ok(v) = raw_val.trim().parse::<f64>() {
                                    if v.is_finite() {
                                        extra_constants.insert(format!("CAL{idx}"), v);
                                    }
                                }
                            }
                            if poll_mode.runs_acal() || is_initial_baseline {
                                self.log(
                                    LogLevel::Info,
                                    format!(
                                        "Saved all 253 CAL? constants for {} -> {}",
                                        slot.label,
                                        snap_path.display()
                                    ),
                                );
                            }
                        }
                        Err(e) => {
                            self.log(
                                LogLevel::Warn,
                                format!(
                                    "{} optional 253-constant readback warning (valid CAL? 72 & TEMP? measurement kept): {e}",
                                    slot.label
                                ),
                            );
                        }
                    }
                } else if let Some(prev_last) =
                    self.histories.get(&slot.slot_id).and_then(|h| h.last())
                {
                    // Carry forward previously dumped non-ACAL constants so all 253 remain selectable on non-ACAL temperature polls
                    for (k, v) in &prev_last.extra_constants {
                        extra_constants.entry(k.clone()).or_insert(*v);
                    }
                }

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
                if slot.blank_display {
                    let _ = dmm.set_display_blank(true);
                    let post_disp = dmm.query_display_state().ok();
                    dmm.release_to_free_run_keeping_display();
                    let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                        slot_id: slot.slot_id.clone(),
                        display_state: post_disp,
                    });
                } else if slot.keep_display_name && !slot.label.trim().is_empty() {
                    let _ = dmm.set_display_label(&slot.label);
                    let post_disp = dmm.query_display_state().ok();
                    dmm.release_to_free_run_keeping_display();
                    let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                        slot_id: slot.slot_id.clone(),
                        display_state: post_disp,
                    });
                } else {
                    let post_disp = dmm.query_display_state().ok();
                    if post_disp == Some(pandora_instruments::Hp3458ADisplayState::Off) {
                        dmm.release_to_free_run_keeping_display();
                    } else {
                        dmm.release_to_free_run();
                    }
                    let _ = self.ev_tx.send(EngineEvent::Cal72SlotDisplayState {
                        slot_id: slot.slot_id.clone(),
                        display_state: post_disp,
                    });
                }
                drop(_bus_guard);

                let err_codes = collected_errs
                    .iter()
                    .map(|(c, m)| format!("{c}:{m}"))
                    .collect::<Vec<_>>()
                    .join(" | ");

                let cur_meter_id = format!("{id_str} REV {rev_str}");
                if let Some(prev_id) = self
                    .histories
                    .get(&slot.slot_id)
                    .and_then(|h| h.last())
                    .map(|s| s.meter_id.clone())
                {
                    if !prev_id.is_empty() && prev_id != cur_meter_id {
                        self.log(
                            LogLevel::Warn,
                            format!(
                                "Slot `{}` meter identity changed from `{prev_id}` to `{cur_meter_id}` — archive/reset slot if a different 3458A was connected",
                                slot.slot_id
                            ),
                        );
                    }
                }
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

                let (elapsed_hours, cal72_ppm) =
                    if let Some(first) = hist.iter().find(|s| s.has_valid_cal72()) {
                        let dt_h = ((sample_ts - first.timestamp_utc).num_milliseconds() as f64)
                            / 3_600_000.0;
                        let c0 = first.cal72;
                        (dt_h.max(0.0), ((cal72 - c0) / c0) * 1e6)
                    } else {
                        (0.0, 0.0)
                    };

                let sample = Cal72Sample {
                    timestamp_utc: sample_ts,
                    elapsed_hours,
                    slot_id: slot.slot_id.clone(),
                    meter_id: cur_meter_id,
                    event_kind: poll_mode.event_tag().to_string(),
                    temp_c,
                    temp_imputed: false,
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
                    env_pressure_hpa: cycle_thp.2,
                    env_rh_pct: cycle_thp.1,
                    env_temp_c: cycle_thp.0,
                    calstr: calstr_val,
                    annotation: None,
                };

                let csv_path = slot.resolved_csv_path(&log_dir);
                let mut csv_notes = Vec::new();
                let csv_res =
                    cal72_monitor::append_sample_csv_noted(&csv_path, &sample, &mut csv_notes);
                hist.push(sample);
                // Keep in-memory history bounded for multi-day 3458A sessions while preserving
                // index 0 (initial baseline) and all samples losslessly in the on-disk CSV.
                const MAX_IN_MEMORY_CAL72_SAMPLES: usize = 4_096;
                if hist.len() > MAX_IN_MEMORY_CAL72_SAMPLES {
                    let excess = hist.len() - MAX_IN_MEMORY_CAL72_SAMPLES;
                    hist.drain(1..=excess);
                }
                // Compact older samples' 253-constant maps in RAM beyond the newest 4 cycles
                // while preserving baseline index 0 (full 253-constant snapshots remain on disk
                // in the per-meter `.dsv` & CSV logs).
                const KEEP_FULL_253_IN_RAM: usize = 4;
                if hist.len() > KEEP_FULL_253_IN_RAM + 1 {
                    let compact_end = hist.len() - KEEP_FULL_253_IN_RAM;
                    for item in &mut hist[1..compact_end] {
                        if !item.extra_constants.is_empty() {
                            item.extra_constants = std::collections::BTreeMap::new();
                        }
                    }
                }
                let samples_snapshot = hist.clone();
                if let Err(e) = csv_res {
                    self.emit_error(&format!("{} CSV append", slot.label), e.to_string());
                }
                for note in csv_notes {
                    self.log(LogLevel::Warn, note);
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

        const MAX_CONSECUTIVE_COMM_FAILURES: u32 = 5;
        let now = Utc::now();
        self.last_cycle_utc = Some(now);
        let deferred_note = if deferred_busy_count > 0 {
            format!(" ({deferred_busy_count} busy calibration meter deferred)")
        } else {
            String::new()
        };
        if polled_count > 0 {
            self.consecutive_comm_failures = 0;
        } else if !ready_slots.is_empty() {
            self.consecutive_comm_failures = self.consecutive_comm_failures.saturating_add(1);
            if self.active && self.consecutive_comm_failures >= MAX_CONSECUTIVE_COMM_FAILURES {
                self.active = false;
                self.next_due_utc = None;
                self.save_checkpoint();
                let msg = format!(
                    "Stopped 3458A monitor after {} consecutive failed cycles in a row — check GPIB/LAN connections and restart when ready.",
                    self.consecutive_comm_failures
                );
                self.emit_error("3458A Monitor stopped (repeated faults)", msg.clone());
                self.emit_status(false, format!("STOPPED: {msg}"));
                return;
            }
        }
        if self.shutdown_flag.load(Ordering::SeqCst) || self.emergency_flag.load(Ordering::SeqCst) {
            return;
        }
        self.cycle_in_progress = false;
        if self.stop_flag.load(Ordering::SeqCst) {
            if self.active {
                self.handle_stop();
            }
            return;
        }
        if self.active {
            let secs = self.config.effective_interval_secs();
            self.next_due_utc = Some(compute_next_due_from_start(planned_start, now, secs));
            self.save_checkpoint();
            if polled_count == 0 && !ready_slots.is_empty() {
                self.emit_status(
                    false,
                    format!(
                        "Cycle failed ({}/{MAX_CONSECUTIVE_COMM_FAILURES} consecutive faults){deferred_note} — schedule preserved; retrying at next due time",
                        self.consecutive_comm_failures
                    ),
                );
            } else {
                self.emit_status(
                    false,
                    format!(
                        "Background active — polled {polled_count} unit(s){deferred_note}; next cycle scheduled"
                    ),
                );
            }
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
        let deadline_1 = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline_1 {
            if let Ok(EngineEvent::ManualQueryReply { reply, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(100))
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
        let deadline_2 = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline_2 {
            if let Ok(EngineEvent::ManualQueryReply { reply, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(100))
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
        let deadline_3 = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline_3 {
            if let Ok(EngineEvent::ManualQueryReply { reply, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(100))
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
            adjustments_unlocked: true,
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
        let mut saw_pre_sample = false;
        let mut saw_post_sample = false;
        let mut last_cal_operate = true;
        let mut finished = false;

        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(20)) {
            match ev {
                EngineEvent::CalibratorBackupSaved { .. } => {}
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
        assert!(saw_pre_sample && saw_post_sample);
        assert!(!last_cal_operate, "Calibrator must end in STBY");
        assert_eq!(adj_pts, 23); // 6 DCV + 17 OHM
        assert_eq!(ver_pts, 33); // 5 DCV zeros (DC1100V has no 0 V) + 10 DCV_3_18 + 1 OHM zero + 17 OHM_3_16
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn engine_emergency_standby_aborts_settling_immediately() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("cal5700_emerg_stby_test");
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
            adjustments_unlocked: true,
            allow_hv_above_100v: true,
            sim_fast_settle: false, // Full 10s settling on DC220MV
            auto_confirm_gates_in_sim: true,
            readings_per_point: 5,
            output_dir: out_dir.clone(),
            ..RunConfiguration::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config,
                phases: vec![CalibrationPhase::RangeAdjustment],
            })
            .unwrap();

        let mut triggered_at = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(15)) {
            if let EngineEvent::SettlingCountdown { .. } = ev {
                triggered_at = Some(Instant::now());
                ch.trigger_emergency_standby();
                break;
            }
        }
        let t0 = triggered_at.expect("Should enter SettlingCountdown");

        let mut aborted = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::CampaignFinished { aborted: a, .. } = ev {
                aborted = a;
                break;
            }
        }
        assert!(aborted);
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_secs(3),
            "Emergency standby should abort the 10s settling window immediately, took {elapsed:?}"
        );
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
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
                assert_eq!(
                    st.state_certainty,
                    pandora_instruments::HardwareStateCertainty::Verified,
                    "ConnectAndPoll must mark 3458A state_certainty as Verified, never Unknown(Init)"
                );
                assert!(st.internal_temp_c.is_some());
                assert!(st.last_acal_temp_c.is_some());
                assert_eq!(st.active_function, "DCV");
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

        // Run 30 cycles (= 174 simulated hours >= 168 h 7-day SN18A burn-in across 4 independent 3458A units!)
        for _ in 0..30 {
            ch.cmd_tx
                .send(EngineCommand::TriggerCal72PollNow {
                    config: cfg.clone(),
                })
                .unwrap();
            let mut updated_slots = 0usize;
            while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(15)) {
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
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            if let EngineEvent::Cal72Status { active: true, .. } = ev {
                break;
            }
        }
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

        let mut paused_gate_id = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(3)) {
            if let EngineEvent::GatePending { gate_id, .. } = ev {
                paused_gate_id = Some(gate_id);
                break;
            }
        }
        let paused_gate_id = paused_gate_id.expect("Campaign should pause at operator wiring gate");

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
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline {
            if let Ok(EngineEvent::Cal72SlotUpdated {
                slot_id, samples, ..
            }) = ch.event_rx.recv_timeout(Duration::from_millis(100))
            {
                if !samples.is_empty() && !during_campaign_slots.contains(&slot_id) {
                    during_campaign_slots.push(slot_id);
                    if during_campaign_slots.contains(&"slot_2".to_string())
                        && during_campaign_slots.contains(&"slot_3".to_string())
                        && during_campaign_slots.contains(&"slot_4".to_string())
                    {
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
                gate_id: paused_gate_id,
                decision: GateDecision::AbortToStandby,
            })
            .unwrap();

        let mut saw_slot1_after_campaign = false;
        let deadline2 = Instant::now() + Duration::from_secs(45);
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
            current_post: CurrentPostChoice::Boost5725A,
            perform_adjustment: true,
            adjustments_unlocked: true,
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
        let deadline = Instant::now() + Duration::from_secs(60);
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
            completed_pts
                .iter()
                .filter(|p| p.skipped_reason.is_none())
                .all(|p| p.nominal.abs() <= 700.0
                    && p.nominal_setpoint.unwrap_or(p.nominal).abs() <= 700.0),
            "No ACV point > 700 V RMS may ever execute"
        );
        assert!(
            completed_pts.iter().any(|p| {
                p.nominal_setpoint
                    .is_some_and(|v| (v.abs() - 1000.0).abs() < 1e-6)
                    && p.skipped_reason.is_some()
                    && p.stage_verdict(&p.pre_stats) == crate::ConformanceVerdict::NotTested
            }),
            "Skipped 1000 V AC verification rows must be recorded as NotTested"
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
            adjustments_unlocked: true,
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
            // DCV, all OHM ranges, and <= 1.05 A DCI/ACI share one harness group; ACV never uses
            // 4-wire sense leads so it always shows 2-wire voltage leads (`<= 200 V pk`) or HV 2W.
            assert_eq!(required_dmm_wiring_group(mode, "DCV", 100.0, None), unified);
            assert_eq!(required_dmm_wiring_group(mode, "DCV", 200.0, None), unified);
            assert_eq!(
                required_dmm_wiring_group(mode, "ACV", 100.0, None),
                WiringGroup::DmmVoltageLeads
            ); // ACV always uses 2-wire wiring (never 4-wire)
            assert_eq!(required_dmm_wiring_group(mode, "OHM", 100e6, None), unified);
            assert_eq!(required_dmm_wiring_group(mode, "DCI", 1.0, None), unified);
            assert_eq!(required_dmm_wiring_group(mode, "ACI", 1.0, None), unified);

            // DCV up to 1000 V stays on the unified harness because EXTSENSE OFF disconnects
            // the 57xx internal sense relays locally; ACV > 200 V pk breaks out to HV 2W leads
            // to prevent AC capacitive coupling into 3458A SENSE HI/LO.
            assert_eq!(
                required_dmm_wiring_group(mode, "ACV", 200.0, None),
                WiringGroup::DmmHighVoltage2WireLeads
            );
            assert_eq!(
                required_dmm_wiring_group(mode, "DCV", 1000.0, None),
                unified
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
    fn datron_gates_carry_their_own_standby_evidence_and_simulation_flag() {
        let ch = spawn_engine_with_hub(TransportHub::new());
        let out_dir = std::env::temp_dir().join(format!(
            "cal5700_datron_gate_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(105)
        ));
        let config = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "datron4808".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            calibrator_family: CalibratorFamily::Datron4808,
            enabled_functions: vec!["DCV".into()],
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: false,
            output_dir: out_dir.clone(),
            ..Default::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut seen = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            if let EngineEvent::GatePending {
                gate_id, context, ..
            } = ev
            {
                seen = Some(context);
                ch.cmd_tx
                    .send(EngineCommand::ResolveGate {
                        gate_id,
                        decision: GateDecision::AbortToStandby,
                    })
                    .unwrap();
            } else if matches!(ev, EngineEvent::CampaignFinished { .. }) {
                break;
            }
        }
        let context = seen.expect("Datron run raised no wiring gate");
        assert_eq!(context.calibrator, GateCalibrator::Datron);
        assert!(context.standby_confirmed);
        assert!(context.simulated);

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn every_dmm_wiring_step_states_the_guard_connection() {
        let groups = [
            WiringGroup::DmmVoltageLeads,
            WiringGroup::DmmHighVoltage2WireLeads,
            WiringGroup::DmmResistance4WLeads,
            WiringGroup::DmmHighResistance2WGuarded,
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: None,
            },
            WiringGroup::DmmCurrentLeads {
                external_shunt_ohms: Some(0.1),
            },
            WiringGroup::DmmPentahose5Wire,
            WiringGroup::DmmHexahose6Wire,
            WiringGroup::Extended752ADivider {
                ratio_100_to_1: false,
            },
            WiringGroup::Extended5790AAcv {
                high_voltage_input: false,
            },
            WiringGroup::Meter3458AZeroShort {
                rear_terminals: false,
            },
            WiringGroup::Meter3458AArtifact10V,
            WiringGroup::Meter3458AArtifact10k,
        ];
        for group in groups {
            let (_, steps) = describe_wiring_group(group);
            assert!(steps.contains("GUARD"), "{group:?}: {steps}");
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
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(200)) {
                match ev {
                    EngineEvent::GatePending {
                        gate_id,
                        gate: OperatorGate::WiringChange { group, .. },
                        context,
                    } => {
                        assert_eq!(context.standby_label(), "CALIBRATOR VERIFIED IN STANDBY");
                        assert!(context.simulated);
                        wiring_gates_seen += 1;
                        assert!(group.is_selectable_dmm_harness_group());
                        // Stale/wrong gate_id must be ignored without resolving the gate!
                        ch.cmd_tx
                            .send(EngineCommand::ResolveGate {
                                gate_id: gate_id.wrapping_add(999),
                                decision: GateDecision::AbortToStandby,
                            })
                            .unwrap();
                        // Operator picks 5-Wire Pentahose right inside the first gate!
                        ch.cmd_tx
                            .send(EngineCommand::ResolveGate {
                                gate_id,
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
        let deadline = Instant::now() + Duration::from_secs(30);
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
                request_id: 42,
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
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            if let EngineEvent::ManualQueryReply {
                request_id,
                target,
                reply,
                ..
            } = ev
            {
                assert_eq!(request_id, 42);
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
                std::thread::sleep(Duration::from_secs(10));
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
                sad: None,
            },
            csv_override: None,
            blank_display: false,
            keep_display_name: false,
        }];
        let t_abort = Instant::now();
        ch.cmd_tx
            .send(EngineCommand::StartCal72Monitor {
                config: bad_cfg,
                capture_immediately: true,
            })
            .unwrap();
        let mut saw_comm_err = false;
        let mut saw_scheduled_retry_status = false;
        while Instant::now() < t_abort + Duration::from_secs(15) {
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
                        active: true,
                        polling_now: false,
                        next_due_utc: Some(_),
                        status_text,
                        ..
                    } if status_text.contains("schedule preserved") => {
                        saw_scheduled_retry_status = true;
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
            saw_scheduled_retry_status,
            "Expected monitor to record fault and preserve schedule on single transient comm failure"
        );
        let abort_elapsed = t_abort.elapsed();
        assert!(
            abort_elapsed < Duration::from_secs(10),
            "Blackhole VXI-11 abort should complete promptly after 2s I/O timeout, took {abort_elapsed:?}"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    #[test]
    fn extended_calibration_and_3458a_artifact_adjustment_run_cleanly() {
        let out_dir =
            std::env::temp_dir().join(format!("cal5700_ext_3458a_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out_dir);

        let ch = spawn_engine();

        // 1. Extended Calibration (752A + 5790A + HV ACV 1000 V enabled)
        let mut ext_cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            operation_mode: crate::OperationMode::ExtendedCalibration,
            io_timeout_secs: 12,
            allow_hv_above_100v: true,
            enabled_functions: vec!["DCV".into(), "ACV".into()],
            readings_per_point: 2,
            nplc: 1.0,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: true,
            output_dir: out_dir.clone(),
            ..Default::default()
        };
        ext_cfg.extended_standards.use_752a_hv_dcv = true;
        ext_cfg.extended_standards.use_5790a_acv = true;

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: ext_cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut ext_pts = Vec::new();
        let mut ext_finished = false;
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                match ev {
                    EngineEvent::PointCompleted(pt) => ext_pts.push(pt),
                    EngineEvent::CampaignFinished { aborted, summary } => {
                        assert!(
                            !aborted,
                            "Extended Calibration should finish cleanly: {summary}"
                        );
                        ext_finished = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(
            ext_finished,
            "Extended Calibration campaign did not finish before deadline (collected {} points)",
            ext_pts.len()
        );
        assert!(
            ext_pts
                .iter()
                .any(|p| p.notes.contains("752A") && p.nominal.abs() >= 999.0),
            "Extended Calibration should annotate 752A 100:1 divider HV DCV points"
        );
        assert!(
            ext_pts.iter().any(|p| {
                p.function == "ACV"
                    && p.nominal_setpoint.is_some_and(|v| v.abs() >= 999.0)
                    && p.skipped_reason.is_some()
                    && p.notes.contains("5790A")
            }),
            "Extended Calibration without live 5790A driver must skip >700 V AC rows as NotTested and govern <=700 V AC with 3458A specs"
        );

        // 2. Artifact adjustment for 3458A (CAL 0, CAL 10, CAL 10E3, CALSTR)
        let mut cal3458_cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            operation_mode: crate::OperationMode::ArtifactAdjustment3458A,
            adjustments_unlocked: true,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: true,
            output_dir: out_dir.clone(),
            ..Default::default()
        };
        cal3458_cfg.artifact_3458a.cal_zero_front = true;
        cal3458_cfg.artifact_3458a.cal_10v_enabled = true;
        cal3458_cfg.artifact_3458a.exact_10v = 10.000_012;
        cal3458_cfg.artifact_3458a.cal_10k_enabled = true;
        cal3458_cfg.artifact_3458a.exact_10k_ohm = 10_000.045;
        cal3458_cfg.artifact_3458a.run_acal_all_after = false;
        cal3458_cfg.artifact_3458a.calstr_stamp = "2026-12-06 732B/742A".into();

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cal3458_cfg,
                phases: vec![CalibrationPhase::Meter3458AArtifactCal],
            })
            .unwrap();

        let mut saw_diff = false;
        let mut saw_done = false;
        let deadline2 = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline2 {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                match ev {
                    EngineEvent::VaultDiffReady(diff) => {
                        if diff.left_label.contains("Post-Adj") {
                            saw_diff = true;
                        }
                    }
                    EngineEvent::CampaignFinished { aborted, .. } => {
                        assert!(!aborted, "3458A Artifact Adjustment should finish cleanly");
                        saw_done = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_done, "3458A Artifact Adjustment campaign completed");
        assert!(saw_diff, "3458A Artifact Adjustment emitted constant diff");

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn pentahose_dcv_1000v_forces_local_sense_without_ohmf_probe() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join("cal5700_pentahose_dcv_hv_sense");
        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            cable_harness: CableHarnessMode::Pentahose5Wire,
            enabled_functions: vec!["DCV".into()],
            allow_hv_above_100v: true,
            readings_per_point: 2,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: false,
            output_dir: out_dir.clone(),
            ..Default::default()
        };

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut gate_count = 0usize;
        let mut finished_cleanly = false;
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                match ev {
                    EngineEvent::GatePending { gate_id, .. } => {
                        gate_count += 1;
                        let _ = ch.cmd_tx.send(EngineCommand::ResolveGate {
                            gate_id,
                            decision: GateDecision::Proceed,
                        });
                    }
                    EngineEvent::CampaignFinished { aborted, summary } => {
                        assert!(!aborted, "Pentahose DCV campaign aborted: {summary}");
                        finished_cleanly = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(finished_cleanly, "Pentahose DCV campaign did not finish");
        assert_eq!(
            gate_count, 1,
            "Pentahose DCV 0..1000 V should only prompt once at start"
        );
        let bus = hub.monitor.recent_events(5000);
        assert!(
            !bus.iter()
                .any(|b| b.direction == pandora_transport::BusDirection::Tx
                    && b.payload.contains("OHMF")),
            "DCV campaign must never switch 3458A into OHMF"
        );
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn regression_dcv_campaign_never_sends_ohmf_or_cal_clst() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join("cal5700_regr_1");
        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            cable_harness: CableHarnessMode::Pentahose5Wire,
            enabled_functions: vec!["DCV".into()],
            allow_hv_above_100v: true,
            readings_per_point: 2,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: true,
            output_dir: out_dir.clone(),
            ..Default::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if matches!(ev, EngineEvent::CampaignFinished { .. }) {
                break;
            }
        }

        let bus = hub.monitor.recent_events(5000);
        for b in bus {
            if b.direction == pandora_transport::BusDirection::Tx {
                assert!(
                    !b.payload.contains("OHMF"),
                    "Should not send OHMF in DCV campaign"
                );
                assert!(
                    !b.payload.contains("CAL_CLST?"),
                    "StartCampaign must not send CAL_CLST?"
                );
                assert!(
                    !b.payload.contains("X0="),
                    "StartCampaign must not send Datron X0="
                );
            }
        }
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn sweep_soak_is_the_full_requested_time_and_never_negative() {
        assert_eq!(effective_sweep_soak_secs(120.0, None), 120.0);
        assert_eq!(effective_sweep_soak_secs(600.0, None), 600.0);
        assert_eq!(effective_sweep_soak_secs(0.0, None), 0.0);
        assert_eq!(effective_sweep_soak_secs(-5.0, None), 0.0);
        assert_eq!(effective_sweep_soak_secs(f64::NAN, None), 0.0);
        assert_eq!(effective_sweep_soak_secs(f64::INFINITY, None), 0.0);
        // The simulator shortcut replaces the request whatever it was.
        assert_eq!(effective_sweep_soak_secs(120.0, Some(0.01)), 0.01);
        assert_eq!(effective_sweep_soak_secs(120.0, Some(0.0)), 0.0);
    }

    fn datron_sim_sweep_config(out_dir: &std::path::Path) -> RunConfiguration {
        RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "datron4808".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            calibrator_family: CalibratorFamily::Datron4808,
            enabled_functions: vec!["DCV".into()],
            readings_per_point: 1,
            sim_fast_settle: false,
            auto_confirm_gates_in_sim: true,
            output_dir: out_dir.to_path_buf(),
            ..Default::default()
        }
    }

    /// Waits for a settling countdown whose total is `total_secs`, returning the total it reported.
    fn first_countdown_total(ch: &EngineChannels, label_part: &str) -> Option<f64> {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(EngineEvent::SettlingCountdown {
                point_label,
                total_secs,
                ..
            }) = ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                if point_label.contains(label_part) {
                    return Some(total_secs);
                }
            }
        }
        None
    }

    #[test]
    fn datron_linearity_soak_beyond_the_old_cap_counts_down_in_full_and_aborts_promptly() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub);
        let out_dir = std::env::temp_dir().join("pandora_datron_lin_soak_test");
        let _ = std::fs::remove_dir_all(&out_dir);
        let sweep = LinearitySweepConfig {
            function: "DCV".into(),
            full_scale_value: 10.0,
            start_pct_fs: 10.0,
            stop_pct_fs: 20.0,
            step_count: 2,
            soak_secs: 120.0,
            source_digits: 4.5,
            dmm_range_override: Some(10.0),
            ..Default::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartLinearitySweep {
                config: datron_sim_sweep_config(&out_dir),
                sweep,
            })
            .unwrap();
        let total = first_countdown_total(&ch, "Linearity soak")
            .expect("the Datron linearity soak showed no countdown");
        assert_eq!(total, 120.0, "the soak must not be shortened");
        let t0 = Instant::now();
        ch.trigger_emergency_standby();
        let mut aborted = None;
        while t0.elapsed() < Duration::from_secs(5) && aborted.is_none() {
            if let Ok(EngineEvent::LinearitySweepCompleted { aborted: a, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                aborted = Some(a);
            }
        }
        assert_eq!(
            aborted,
            Some(true),
            "the sweep did not stop during the soak"
        );
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn datron_ac_flatness_soak_beyond_the_old_cap_counts_down_in_full_and_aborts_promptly() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub);
        let out_dir = std::env::temp_dir().join("pandora_datron_acflat_soak_test");
        let _ = std::fs::remove_dir_all(&out_dir);
        let sweep = AcFlatnessSweepConfig {
            function: "ACV".into(),
            range_token: "AUTO".into(),
            unit: "V".into(),
            amp_start: 1.0,
            amp_stop: 1.0,
            amp_step: 1.0,
            freq_start_hz: 1000.0,
            freq_stop_hz: 2000.0,
            freq_step_hz: 1000.0,
            ref_freq_hz: 1000.0,
            ref_meter: LinearityRefMeter::Fluke5790A,
            soak_secs: 120.0,
            samples_per_step: 1,
            reject_first_samples: 0,
            ..Default::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartAcFlatnessSweep {
                config: RunConfiguration {
                    meter_5790a_endpoint: Some(EndpointConfig::Simulated {
                        profile: "Sim5790A".into(),
                        pad: 6,
                    }),
                    ..datron_sim_sweep_config(&out_dir)
                },
                sweep,
            })
            .unwrap();
        let total = first_countdown_total(&ch, " Hz")
            .expect("the Datron AC flatness soak showed no countdown");
        assert_eq!(total, 120.0, "the soak must not be shortened");
        let t0 = Instant::now();
        ch.trigger_emergency_standby();
        let mut aborted = None;
        while t0.elapsed() < Duration::from_secs(5) && aborted.is_none() {
            if let Ok(EngineEvent::AcFlatnessSweepCompleted { aborted: a, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                aborted = Some(a);
            }
        }
        assert_eq!(
            aborted,
            Some(true),
            "the sweep did not stop during the soak"
        );
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn regression_datron_telemetry_and_linearity_sweep() {
        // Combines test 2 and 3 for brevity
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join("cal5700_regr_23");

        // 2. Datron Telemetry
        let mut cfg_datron = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "datron4808".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            calibrator_family: CalibratorFamily::Datron4808,
            enabled_functions: vec!["DCV".into()],
            readings_per_point: 1,
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: true,
            output_dir: out_dir.clone(),
            ..Default::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg_datron.clone(),
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut saw_datron_4808 = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::CalibratorState(ref st) = ev {
                if matches!(st.model, CalibratorModel::Datron4808) {
                    saw_datron_4808 = true;
                }
            }
            if matches!(ev, EngineEvent::CampaignFinished { .. }) {
                break;
            }
        }
        assert!(saw_datron_4808, "Should emit Datron4808 telemetry");

        // 3. Linearity Sweep
        cfg_datron.env_sensor.enabled = true;
        let sweep = LinearitySweepConfig {
            function: "DCV".into(),
            full_scale_value: 10.0,
            start_pct_fs: -10.0,
            stop_pct_fs: 10.0,
            step_count: 2,
            source_digits: 4.5,
            dmm_range_override: Some(10.0),
            ..Default::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartLinearitySweep {
                config: cfg_datron,
                sweep,
            })
            .unwrap();

        let mut saw_thp = false;
        let mut sweep_done = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::Bus(b) = &ev {
                if b.backend == "tcp-thp" {
                    saw_thp = true;
                }
            }
            if matches!(ev, EngineEvent::LinearitySweepCompleted { .. }) {
                sweep_done = true;
                if saw_thp {
                    break;
                }
            } else if sweep_done && saw_thp {
                break;
            }
            if sweep_done && !saw_thp {
                // Allow the async BusMonitor forwarder thread to deliver queued tcp-thp events.
                let drain_until = Instant::now() + Duration::from_millis(250);
                while Instant::now() < drain_until {
                    if let Ok(EngineEvent::Bus(b)) =
                        ch.event_rx.recv_timeout(Duration::from_millis(25))
                    {
                        if b.backend == "tcp-thp" {
                            saw_thp = true;
                            break;
                        }
                    }
                }
                break;
            }
        }
        assert!(sweep_done, "LinearitySweepCompleted must arrive");
        assert!(
            saw_thp,
            "Linearity sweep with env_sensor enabled should emit tcp-thp BusEvents"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn regression_pause_resume_and_calcheck_progress() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join("cal5700_regr_4");
        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            output_dir: out_dir.clone(),
            ..Default::default()
        };

        // Test SetPaused
        ch.cmd_tx
            .send(EngineCommand::SetPaused { paused: true })
            .unwrap();
        let mut saw_paused = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(500)) {
            if let EngineEvent::PausedStateChanged { paused } = ev {
                if paused {
                    saw_paused = true;
                    break;
                }
            }
        }
        assert!(saw_paused, "Should emit PausedStateChanged");

        // RunCalCheck
        ch.cmd_tx
            .send(EngineCommand::RunCalCheck { config: cfg })
            .unwrap();
        let mut saw_prog = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::ServiceOperationProgress { active, .. } = ev {
                if active {
                    saw_prog = true;
                }
            }
            if matches!(ev, EngineEvent::CalCheckCompleted(_)) {
                break;
            }
        }
        assert!(saw_prog, "RunCalCheck should emit ServiceOperationProgress");

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn regression_ohm2w_5790a_park_1000v_cal_rpt_cal_zero_and_console() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("cal5700_v056_service_and_5790a_test");
        let _ = std::fs::remove_dir_all(&out_dir);
        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            meter_5790a_endpoint: Some(EndpointConfig::Simulated {
                profile: "Sim5790A".into(),
                pad: 6,
            }),
            use_5790a_for_acv: true,
            meter_5790a_input: crate::protocol::Meter5790AInputChoice::Input1,
            meter_5790a_ext_guard: true,
            meter_5790a_hires: true,
            enabled_functions: vec!["OHM2W".into()],
            auto_confirm_gates_in_sim: true,
            sim_fast_settle: true,
            readings_per_point: 4,
            output_dir: out_dir.clone(),
            ..Default::default()
        };

        // 1. ConnectAndPoll parks 5790A on 1000V range
        ch.cmd_tx
            .send(EngineCommand::ConnectAndPoll {
                config: cfg.clone(),
            })
            .unwrap();
        let mut parked_range_v = 0.0_f64;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(3)) {
            if let EngineEvent::Error {
                ref context,
                ref message,
            } = ev
            {
                panic!("ConnectAndPoll emitted Error: {context}: {message}");
            }
            if let EngineEvent::Meter5790AState(st) = ev {
                parked_range_v = st.active_range_v;
                break;
            }
        }
        assert!(
            (parked_range_v - 1000.0).abs() < 1e-6,
            "Expected 5790A parked at 1000V on connect, got {parked_range_v}"
        );

        // 2. ReadCalReport (CAL_RPT? CHECK) & RunZeroAdjustment (CAL_ZERO without password)
        ch.cmd_tx
            .send(EngineCommand::ReadCalReport {
                config: cfg.clone(),
                check_set: true,
            })
            .unwrap();
        let mut got_rpt = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(4)) {
            if let EngineEvent::CalCheckCompleted(sum) = ev {
                assert!(sum.report_txt_path.as_ref().is_some_and(|p| p.is_file()));
                got_rpt = true;
                break;
            }
        }
        assert!(got_rpt, "Expected ReadCalReport to complete and save .txt");

        ch.cmd_tx
            .send(EngineCommand::RunZeroAdjustment {
                config: cfg.clone(),
            })
            .unwrap();
        let mut got_zero = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::CalCheckCompleted(sum) = ev {
                assert!(sum.report_title.contains("CAL_ZERO"));
                got_zero = true;
                break;
            }
        }
        assert!(got_zero, "Expected RunZeroAdjustment (CAL_ZERO) to succeed");

        // 3. InteractiveConsole allows arbitrary commands (e.g. EXTSENSE OFF) while blocking CAL_STORE
        ch.cmd_tx
            .send(EngineCommand::ManualBusCommand {
                endpoint: cfg.calibrator_endpoint.clone(),
                label: "Fluke 5720A".into(),
                is_3458a: false,
                op: crate::protocol::ManualBusOp::Write,
                payload: "EXTSENSE OFF".into(),
                allow_hv_above_100v: false,
            })
            .unwrap();
        let mut ok_write = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(2)) {
            if let EngineEvent::ManualQueryReply { reply, .. } = ev {
                assert!(
                    reply.is_ok(),
                    "InteractiveConsole should allow EXTSENSE OFF: {reply:?}"
                );
                ok_write = true;
                break;
            }
        }
        assert!(ok_write);

        ch.cmd_tx
            .send(EngineCommand::ManualBusCommand {
                endpoint: cfg.calibrator_endpoint.clone(),
                label: "Fluke 5720A".into(),
                is_3458a: false,
                op: crate::protocol::ManualBusOp::Write,
                payload: "CAL_STORE".into(),
                allow_hv_above_100v: false,
            })
            .unwrap();
        let mut blocked_nvm = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(2)) {
            if let EngineEvent::ManualQueryReply { reply, .. } = ev {
                assert!(
                    reply.is_err(),
                    "InteractiveConsole must still block CAL_STORE"
                );
                blocked_nvm = true;
                break;
            }
        }
        assert!(blocked_nvm);

        // 4. OHM2W verification campaign runs 0 Ohm 2W short + 17 cardinal 2W points (= 18 points)
        //    (disable independent Alternate 5790A ACV so only OHM2W executes in this step)
        let mut ohm2w_cfg = cfg.clone();
        ohm2w_cfg.use_5790a_for_acv = false;
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: ohm2w_cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();
        let mut ohm2w_pts = 0usize;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(15)) {
            match ev {
                EngineEvent::PointCompleted(r) => {
                    assert_eq!(r.function, "OHM2W");
                    assert_eq!(r.human_function_name(), "Resistance (2W)");
                    ohm2w_pts += 1;
                }
                EngineEvent::CampaignFinished { aborted, summary } => {
                    assert!(!aborted, "OHM2W campaign aborted: {summary}");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(ohm2w_pts, 18);

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    fn sim_config(out_dir: &Path) -> RunConfiguration {
        RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            auto_confirm_gates_in_sim: true,
            sim_fast_settle: true,
            output_dir: out_dir.to_path_buf(),
            ..Default::default()
        }
    }

    fn one_dcv_point() -> Vec<crate::protocol::EditableTestPoint> {
        vec![crate::protocol::EditableTestPoint {
            enabled: true,
            function: "DCV".into(),
            range_token: "DC11V".into(),
            value: 10.0,
            unit: "V".into(),
            freq_hz: 0.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: None,
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: None,
            detector_override: PointDetectorChoice::Auto,
            max_retries: crate::protocol::default_point_retries(),
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: crate::protocol::SenseModeChoice::Auto,
        }]
    }

    /// Runs one verification campaign on the engine and returns every point record it emitted.
    fn collect_points(ch: &EngineChannels, cfg: RunConfiguration) -> Vec<RangePointResult> {
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();
        let mut results = Vec::new();
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(30)) {
            match ev {
                EngineEvent::PointCompleted(r) => results.push(r),
                EngineEvent::CampaignFinished { aborted, summary } => {
                    assert!(!aborted, "campaign aborted: {summary}");
                    return results;
                }
                _ => {}
            }
        }
        panic!("campaign did not finish; got {} point(s)", results.len());
    }

    #[test]
    fn failed_attempt_numbers_from_one() {
        let f = failed_attempt(0, "timeout");
        assert_eq!((f.attempt, f.reason.as_str()), (1, "timeout"));
        assert_eq!(failed_attempt(2, "x").attempt, 3);
    }

    #[test]
    fn point_records_carry_point_id_and_readback_time_and_clean_points_have_no_failures() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_record_pointid_test");
        let _ = std::fs::remove_dir_all(&out_dir);
        let mut cfg = sim_config(&out_dir);
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.custom_points = one_dcv_point();
        cfg.enabled_functions = vec!["DCV".into()];
        let first = collect_points(&ch, cfg.clone());
        let second = collect_points(&ch, cfg);
        assert!(!first.is_empty() && first.len() == second.len());
        for (a, b) in first.iter().zip(&second) {
            assert!(!a.point_id.is_empty());
            assert_eq!(a.point_id, b.point_id, "same plan, same point id");
            assert_eq!(
                a.point_id,
                crate::protocol::point_id_for(
                    &a.function,
                    &a.range_token,
                    a.nominal_setpoint.unwrap_or(a.nominal),
                    a.freq_hz
                )
            );
            let at = a.readback_at.expect("readback time");
            assert!(at <= a.completed_at + chrono::Duration::seconds(5));
            assert!(a.failed_attempts.is_empty());
        }
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn point_records_carry_run_id_attempt_and_capture_stage() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_record_ids_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.custom_points = one_dcv_point();
        cfg.enabled_functions = vec!["DCV".into()];

        let mut found_cfg = cfg.clone();
        found_cfg.capture_stage = CaptureStageMode::AsFound;
        let first = collect_points(&ch, found_cfg);
        let mut returned_cfg = cfg.clone();
        returned_cfg.capture_stage = CaptureStageMode::AsReturned;
        let second = collect_points(&ch, returned_cfg);

        assert!(!first.is_empty() && !second.is_empty());
        let first_id = first[0].run_id.clone().expect("run id on first run");
        let second_id = second[0].run_id.clone().expect("run id on second run");
        assert_ne!(first_id, second_id, "two runs must not share a run id");
        for r in &first {
            assert_eq!(r.run_id.as_deref(), Some(first_id.as_str()));
            assert_eq!(r.capture_stage, Some(CaptureStageMode::AsFound));
            assert_eq!(r.attempt, Some(1));
        }
        for r in &second {
            assert_eq!(r.run_id.as_deref(), Some(second_id.as_str()));
            assert_eq!(r.capture_stage, Some(CaptureStageMode::AsReturned));
            assert_eq!(r.attempt, Some(1));
        }

        // The 5790A retry path reports which try produced the record; a clean point is try 1.
        let mut cfg5790 = cfg.clone();
        cfg5790.meter_3458a_enabled = false;
        cfg5790.meter_5790a_endpoint = Some(EndpointConfig::Simulated {
            profile: "Sim5790A".into(),
            pad: 6,
        });
        let third = collect_points(&ch, cfg5790);
        assert!(!third.is_empty());
        for r in &third {
            assert_eq!(r.attempt, Some(1));
            assert_eq!(r.run_id, third[0].run_id);
            assert!(r.run_id.is_some());
        }
        assert_ne!(third[0].run_id.as_deref(), Some(first_id.as_str()));

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn run_ids_are_unique_and_filename_safe() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..20_000 {
            let id = new_run_id();
            // 20261216T153000.123Z-0123abcd
            let (stamp, suffix) = id.split_once('-').expect("stamp-suffix");
            assert_eq!(stamp.len(), 20, "{id}");
            assert!(stamp.ends_with('Z') && stamp.as_bytes()[8] == b'T', "{id}");
            assert_eq!(stamp.as_bytes()[15], b'.', "{id}");
            assert!(
                stamp[..15].chars().all(|c| c.is_ascii_digit() || c == 'T'),
                "{id}"
            );
            assert_eq!(suffix.len(), 8, "{id}");
            assert!(
                suffix
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
                "{id}"
            );
            assert!(seen.insert(id.clone()), "duplicate run id {id}");
        }
    }

    #[test]
    fn point_records_carry_units_basis_readback_source_and_instrument_roles() {
        use crate::UnitsBasis;

        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_record_basis_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.custom_points = one_dcv_point();
        cfg.enabled_functions = vec!["DCV".into()];
        cfg.env_sensor.enabled = true;

        // Simulated 5720A and 3458A, a 10 V point: deviations are relative to the nominal value.
        let pts = collect_points(&ch, cfg.clone());
        assert!(!pts.is_empty());
        for r in &pts {
            assert_eq!(r.units_basis, Some(UnitsBasis::RelativeToNominal));
            assert_eq!(r.units_basis, Some(r.pre_stats.units_basis()));
            assert_eq!(r.readback_source, Some(ReadbackSource::SimulatedHp3458A));
            let roles = r.instrument_roles.as_ref().expect("instrument roles");
            assert_eq!(roles.source.as_deref(), Some("Fluke 5720A"));
            assert_eq!(roles.reference_meter.as_deref(), Some("HP 3458A"));
            assert_eq!(roles.ac_transfer_standard, None);
            assert_eq!(roles.environment_sensor.as_deref(), Some("LAN THP sensor"));
            // Only the four role labels are stored; nothing that identifies a unit or a link.
            let v = serde_json::to_value(roles).unwrap();
            let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "ac_transfer_standard",
                    "environment_sensor",
                    "reference_meter",
                    "source"
                ]
            );
        }

        // The Fluke 5790 as the only meter: its readings, and its roles.
        let mut cfg5790 = cfg.clone();
        cfg5790.meter_3458a_enabled = false;
        cfg5790.env_sensor.enabled = false;
        cfg5790.meter_5790a_endpoint = Some(EndpointConfig::Simulated {
            profile: "Sim5790A".into(),
            pad: 6,
        });
        let pts5790 = collect_points(&ch, cfg5790);
        assert!(!pts5790.is_empty());
        for r in &pts5790 {
            assert_eq!(r.readback_source, Some(ReadbackSource::SimulatedFluke5790A));
            let roles = r.instrument_roles.as_ref().expect("instrument roles");
            assert_eq!(roles.reference_meter.as_deref(), Some("Fluke 5790A"));
            assert_eq!(roles.ac_transfer_standard.as_deref(), Some("Fluke 5790A"));
            assert_eq!(roles.environment_sensor, None);
        }

        // A zero-volt point has no nominal to be relative to: the zero-reference scale is used.
        let mut zero_cfg = cfg.clone();
        zero_cfg.env_sensor.enabled = false;
        zero_cfg.custom_points = one_dcv_point();
        zero_cfg.custom_points[0].value = 0.0;
        let zero_pts = collect_points(&ch, zero_cfg);
        assert!(!zero_pts.is_empty());
        for r in &zero_pts {
            assert!(r.pre_stats.is_zero_nominal);
            assert_eq!(
                r.units_basis,
                Some(UnitsBasis::RelativeToZeroReferenceScale)
            );
            assert!(r.pre_stats.zero_ref_scale.is_some());
        }

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn point_records_carry_the_age_of_the_environment_reading() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_record_env_age_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.custom_points = one_dcv_point();
        cfg.enabled_functions = vec!["DCV".into()];

        let mut with_sensor = cfg.clone();
        with_sensor.env_sensor.enabled = true;
        let pts = collect_points(&ch, with_sensor);
        assert!(!pts.is_empty());
        for r in &pts {
            assert!(r.env_temp_c.is_some(), "simulated sensor value attached");
            let age = r.env_age_secs.expect("environment age");
            assert!((0.0..120.0).contains(&age), "age {age}");
        }

        let mut without_sensor = cfg.clone();
        without_sensor.env_sensor.enabled = false;
        let pts = collect_points(&ch, without_sensor);
        assert!(!pts.is_empty());
        for r in &pts {
            assert!(r.env_temp_c.is_none());
            assert_eq!(r.env_age_secs, None);
        }

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn a_point_that_fails_one_read_records_the_failed_attempt() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join("pandora_record_failed_attempt_retry_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.meter_3458a_enabled = false;
        cfg.meter_5790a_endpoint = Some(EndpointConfig::Simulated {
            profile: "Sim5790A".into(),
            pad: 6,
        });
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.enabled_functions = vec!["DCV".into(), "ACV".into()];
        let mut acv_point = one_dcv_point().pop().unwrap();
        acv_point.function = "ACV".into();
        acv_point.range_token = "AC2_2V".into();
        acv_point.value = 1.0;
        acv_point.freq_hz = 1000.0;
        cfg.custom_points = vec![one_dcv_point().pop().unwrap(), acv_point];

        let baseline = collect_points(&ch, cfg.clone());
        assert_eq!(baseline.len(), 2);

        hub.sim_bench.lock().fluke5790a.inject_read_failures = 1;
        let pts = collect_points(&ch, cfg);
        assert_eq!(pts.len(), 2);
        assert_eq!(hub.sim_bench.lock().fluke5790a.inject_read_failures, 0);

        let retried = &pts[0];
        assert_eq!(retried.point_id, baseline[0].point_id);
        assert_eq!(retried.attempt, Some(2));
        assert_eq!(retried.failed_attempts.len(), 1);
        assert_eq!(retried.failed_attempts[0].attempt, 1);
        let reason = &retried.failed_attempts[0].reason;
        assert!(
            reason.to_ascii_lowercase().contains("timeout"),
            "expected read timeout reason, got: {reason}"
        );
        assert!(
            (retried.pre_stats.mean - baseline[0].pre_stats.mean).abs() < 1e-12,
            "retried point reading changed: {} vs {}",
            retried.pre_stats.mean,
            baseline[0].pre_stats.mean
        );

        let clean = &pts[1];
        assert_eq!(clean.attempt, Some(1));
        assert!(clean.failed_attempts.is_empty());
        assert_eq!(clean.point_id, baseline[1].point_id);
        assert_eq!(clean.pre_grade, baseline[1].pre_grade);
        assert_eq!(clean.notes, baseline[1].notes);
        assert_eq!(clean.pre_stats.readings, baseline[1].pre_stats.readings);
        assert!(
            (clean.pre_stats.mean - baseline[1].pre_stats.mean).abs() < 1e-12,
            "clean point reading changed: {} vs {}",
            clean.pre_stats.mean,
            baseline[1].pre_stats.mean
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn as_returned_reruns_keep_earlier_results_named_by_their_runs() {
        use crate::protocol::merge_point_result_for_stage;

        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_record_rerun_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.custom_points = one_dcv_point();
        cfg.enabled_functions = vec!["DCV".into()];

        let mut rows = Vec::new();
        let mut found_cfg = cfg.clone();
        found_cfg.capture_stage = CaptureStageMode::AsFound;
        let found = collect_points(&ch, found_cfg);
        let n = found.len();
        assert!(n >= 1);
        for r in found.iter().cloned() {
            merge_point_result_for_stage(&mut rows, r, CaptureStageMode::AsFound);
        }
        let mut run_ids = Vec::new();
        for _ in 0..3 {
            let mut returned_cfg = cfg.clone();
            returned_cfg.capture_stage = CaptureStageMode::AsReturned;
            let pts = collect_points(&ch, returned_cfg);
            assert_eq!(pts.len(), n);
            run_ids.push(pts[0].run_id.clone().expect("run id"));
            for r in pts {
                merge_point_result_for_stage(&mut rows, r, CaptureStageMode::AsReturned);
            }
        }

        assert_eq!(rows.len(), n, "reruns must not add rows");
        assert_eq!(rows[0].run_id, found[0].run_id, "As-Found data stays");
        assert_eq!(rows[0].post_run_id.as_deref(), Some(run_ids[2].as_str()));
        let history: Vec<_> = rows[0]
            .superseded_post
            .iter()
            .map(|s| s.run_id.clone().unwrap())
            .collect();
        assert_eq!(history, vec![run_ids[0].clone(), run_ids[1].clone()]);
        assert!(rows[0]
            .superseded_post
            .iter()
            .all(|s| s.attempt == Some(1) && !s.stats.readings.is_empty()));

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    /// Every line of a run's journal file, parsed.
    fn read_journal(dir: &Path, run_id: &str) -> Vec<serde_json::Value> {
        let path = dir.join(crate::record_journal::journal_file_name(run_id));
        crate::record_upgrade::upgrade_journal_path(&path)
            .unwrap_or_else(|e| panic!("journal {} not readable: {e}", path.display()))
            .lines
    }

    fn journal_files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| n.starts_with("pandora_records_"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn three_dcv_points_config(out_dir: &Path) -> RunConfiguration {
        let mut cfg = sim_config(out_dir);
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.custom_points = vec![
            stage_a_dcv_point("DC11V", 1.0, None),
            stage_a_dcv_point("DC11V", 5.0, None),
            stage_a_dcv_point("DC11V", 10.0, None),
        ];
        cfg.enabled_functions = vec!["DCV".into()];
        cfg
    }

    #[test]
    fn campaign_journal_holds_start_every_point_and_end() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_record_journal_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let cfg = three_dcv_points_config(&out_dir);
        let points = collect_points(&ch, cfg.clone());
        assert!(points.len() >= 3, "got {} point(s)", points.len());
        let run_id = points[0].run_id.clone().expect("run id");

        let lines = read_journal(&out_dir, &run_id);
        assert_eq!(lines.len(), points.len() + 2);
        for line in &lines {
            assert_eq!(
                line["schema"],
                crate::record_upgrade::JOURNAL_SCHEMA_VERSION
            );
        }
        assert_eq!(lines[0]["kind"], "run_start");
        assert_eq!(
            lines[0]["schema_version"],
            crate::record_upgrade::JOURNAL_SCHEMA_VERSION
        );
        assert_eq!(lines[0]["run_id"], run_id.as_str());
        assert_eq!(lines[0]["capture_stage"], "as_found");
        assert_eq!(lines[0]["instrument_roles"]["source"], "Fluke 5720A");
        assert_eq!(lines[0]["app_version"], env!("CARGO_PKG_VERSION"));
        let persisted_plan: crate::resolved_plan::ResolvedTestPlan =
            serde_json::from_value(lines[0]["resolved_plan"].clone())
                .expect("run_start must persist immutable resolved_plan");
        assert_eq!(persisted_plan.run_id, run_id);
        assert!(persisted_plan.verify_sha256());
        assert_eq!(persisted_plan.points.len(), 3);
        assert_eq!(persisted_plan.ranges.len(), 1);
        assert_eq!(persisted_plan.ranges[0].range_token, "DC11V");
        assert_eq!(persisted_plan.settings.readings_per_point, 2);
        assert_eq!(
            persisted_plan.limits.hv_interlock_threshold_v,
            crate::resolved_plan::PLAN_HV_INTERLOCK_THRESHOLD_V
        );
        for (line, emitted) in lines[1..=points.len()].iter().zip(&points) {
            assert_eq!(line["kind"], "point");
            let record: RangePointResult =
                serde_json::from_value(line["record"].clone()).expect("record parses back");
            assert_eq!(record.run_id, emitted.run_id);
            assert_eq!(record.index, emitted.index);
            assert_eq!(record.point_label, emitted.point_label);
            assert_eq!(record.units_basis, emitted.units_basis);
            assert_eq!(
                record.pre_stats.readings.len(),
                emitted.pre_stats.readings.len()
            );
        }
        let last = lines.last().unwrap();
        assert_eq!(last["kind"], "run_end");
        assert_eq!(last["run_id"], run_id.as_str());
        assert_eq!(last["aborted"], false);
        assert_eq!(last["points_written"], points.len());
        assert_eq!(
            journal_files(&out_dir),
            vec![crate::record_journal::journal_file_name(&run_id)]
        );

        // A second run writes a file of its own and leaves the first one untouched.
        let again = collect_points(&ch, cfg);
        let second_id = again[0].run_id.clone().expect("run id");
        assert_ne!(second_id, run_id);
        assert_eq!(journal_files(&out_dir).len(), 2);
        assert_eq!(read_journal(&out_dir, &run_id).len(), lines.len());
        assert_eq!(read_journal(&out_dir, &second_id).len(), again.len() + 2);

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn aborted_campaign_journal_ends_with_aborted_true() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_record_journal_abort_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.sim_fast_settle = false;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.point_profile = VerificationPointProfile::CustomTable;
        let mut quick = stage_a_dcv_point("DC11V", 1.0, None);
        quick.soak_delay_secs = Some(0.0);
        let mut slow = stage_a_dcv_point("DC11V", 5.0, None);
        slow.soak_delay_secs = Some(20.0);
        cfg.custom_points = vec![quick, slow];
        cfg.enabled_functions = vec!["DCV".into()];

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        // Interrupt while the second point is energised and settling.
        let mut kept = Vec::new();
        let mut interrupted = false;
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match ch.event_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(EngineEvent::PointCompleted(r)) => kept.push(r),
                Ok(EngineEvent::SettlingCountdown { total_secs, .. })
                    if total_secs >= 5.0 && kept.len() == 1 =>
                {
                    ch.trigger_emergency_standby();
                    interrupted = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(interrupted, "second point never reached its settling wait");
        let mut finished = None;
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline && finished.is_none() {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::PointCompleted(r)) => kept.push(r),
                Ok(EngineEvent::CampaignFinished { aborted, .. }) => finished = Some(aborted),
                _ => {}
            }
        }
        assert_eq!(finished, Some(true), "campaign did not finish as aborted");

        let run_id = kept[0].run_id.clone().expect("run id");
        let lines = read_journal(&out_dir, &run_id);
        assert_eq!(lines.first().unwrap()["kind"], "run_start");
        assert_eq!(lines.len(), kept.len() + 2);
        let last = lines.last().unwrap();
        assert_eq!(last["kind"], "run_end");
        assert_eq!(last["aborted"], true);
        assert_eq!(last["points_written"], kept.len());

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    /// Reads engine events until `pred` accepts one; fails the test after 30 s.
    fn wait_for_event(ch: &EngineChannels, what: &str, mut pred: impl FnMut(&EngineEvent) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                if pred(&ev) {
                    return;
                }
            }
        }
        panic!("timed out waiting for {what}");
    }

    #[test]
    fn unwritable_journal_folder_pauses_the_campaign_until_the_record_can_be_written() {
        let ch = spawn_engine();
        let blocker = std::env::temp_dir().join("pandora_record_journal_blocker");
        let _ = std::fs::remove_dir_all(&blocker);
        let _ = std::fs::remove_file(&blocker);
        std::fs::write(&blocker, b"a regular file, not a folder").unwrap();
        // The folder cannot be created because its parent is a file.
        let out_dir = blocker.join("results");

        let cfg = three_dcv_points_config(&out_dir);
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        // The failure is an Error entry, a standing storage fault, and a pause.
        let mut saw_error = false;
        let mut saw_fault = false;
        let mut points = 0usize;
        wait_for_event(&ch, "the campaign pausing", |ev| {
            match ev {
                EngineEvent::Log { level, message, .. }
                    if *level == LogLevel::Error
                        && message.contains("Record journal not written")
                        && message.contains("PAUSED") =>
                {
                    saw_error = true
                }
                EngineEvent::StorageFault { source, message } => {
                    assert_eq!(source, "Record journal");
                    saw_fault = message.is_some();
                }
                EngineEvent::PointCompleted(_) => points += 1,
                EngineEvent::PausedStateChanged { paused: true } => return true,
                _ => {}
            }
            false
        });
        assert!(saw_error && saw_fault);
        assert_eq!(points, 0, "no point may be taken before the journal works");

        // Resume without fixing anything: the write is retried, fails again, and the run stays
        // paused instead of carrying on unrecorded.
        ch.cmd_tx
            .send(EngineCommand::SetPaused { paused: false })
            .unwrap();
        wait_for_event(&ch, "the second failure to pause again", |ev| {
            if let EngineEvent::PointCompleted(_) = ev {
                points += 1;
            }
            matches!(ev, EngineEvent::PausedStateChanged { paused: true })
        });
        assert_eq!(points, 0);

        // Fix the folder and resume: the campaign completes and every point is in the journal.
        std::fs::remove_file(&blocker).unwrap();
        ch.cmd_tx
            .send(EngineCommand::SetPaused { paused: false })
            .unwrap();
        let mut run_id = None;
        let mut recovered = false;
        let mut finished = None;
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline && finished.is_none() {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::PointCompleted(r)) => {
                    points += 1;
                    run_id = r.run_id.clone();
                }
                Ok(EngineEvent::StorageFault { message: None, .. }) => recovered = true,
                Ok(EngineEvent::CampaignFinished { aborted, summary }) => {
                    finished = Some((aborted, summary))
                }
                _ => {}
            }
        }
        let (aborted, summary) = finished.expect("campaign did not finish");
        assert!(!aborted, "{summary}");
        assert!(
            recovered,
            "the fault must clear once the journal is written"
        );
        assert!(points >= 3, "got {points} point(s)");
        let lines = read_journal(&out_dir, &run_id.expect("run id"));
        assert_eq!(lines.first().unwrap()["kind"], "run_start");
        assert_eq!(lines.len(), points + 2);
        assert_eq!(lines.last().unwrap()["kind"], "run_end");

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&blocker);
    }

    #[test]
    fn a_journal_failure_mid_run_pauses_and_resume_writes_held_points() {
        use crate::record_journal::JournalWriteFaultGuard;

        // Part 1: Real 5-point simulated campaign failing mid-run after 2 recorded points.
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join(format!(
            "pandora_record_journal_midrun_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.custom_points = vec![
            stage_a_dcv_point("DC11V", 1.0, None),
            stage_a_dcv_point("DC11V", 2.0, None),
            stage_a_dcv_point("DC11V", 5.0, None),
            stage_a_dcv_point("DC11V", 8.0, None),
            stage_a_dcv_point("DC11V", 10.0, None),
        ];
        cfg.enabled_functions = vec!["DCV".into()];

        // Allow `run_start` + first 2 points (3 writes), then fail starting at point index 2.
        let fault = JournalWriteFaultGuard::arm(&out_dir, 3);
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg.clone(),
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut emitted: Vec<RangePointResult> = Vec::new();
        let mut saw_error = false;
        let mut saw_fault = false;
        let mut saw_paused = false;
        let mut saw_paused_phase = false;
        wait_for_event(
            &ch,
            "mid-run journal failure to pause at next point",
            |ev| {
                match ev {
                    EngineEvent::PointCompleted(r) => emitted.push(r.clone()),
                    EngineEvent::Log { level, message, .. }
                        if *level == LogLevel::Error
                            && message.contains("Record journal not written")
                            && message.contains("1 point(s) are not recorded yet")
                            && message.contains("PAUSED") =>
                    {
                        saw_error = true;
                    }
                    EngineEvent::StorageFault { source, message } if source == "Record journal" => {
                        saw_fault = message.is_some();
                    }
                    EngineEvent::PausedStateChanged { paused: true } => {
                        saw_paused = true;
                    }
                    EngineEvent::PhaseStatus { step_title, .. }
                        if step_title.contains("PAUSED") =>
                    {
                        saw_paused_phase = true;
                    }
                    _ => {}
                }
                saw_paused && saw_paused_phase
            },
        );
        assert!(saw_error, "expected Error log for mid-run journal failure");
        assert!(
            saw_fault,
            "expected StorageFault for mid-run journal failure"
        );
        assert_eq!(
            emitted.len(),
            3,
            "campaign must pause at point 3 after point 2 fails to write, got {:?}",
            emitted.iter().map(|p| &p.point_label).collect::<Vec<_>>()
        );
        let run_id = emitted[0].run_id.clone().expect("run id");
        let mid_lines = read_journal(&out_dir, &run_id);
        assert_eq!(
            mid_lines.len(),
            3,
            "on-disk journal must hold only run_start + first 2 points before Resume"
        );
        assert_eq!(mid_lines[0]["kind"], "run_start");
        assert_eq!(mid_lines[1]["record"]["index"], 0);
        assert_eq!(mid_lines[2]["record"]["index"], 1);
        assert_eq!(fault.failed_attempts(), 1);

        // Resume while the fault is still armed: retry fails, held point stays held, and point 3
        // must not execute.
        ch.cmd_tx
            .send(EngineCommand::SetPaused { paused: false })
            .unwrap();
        wait_for_event(&ch, "failed Resume to stay paused", |ev| {
            if let EngineEvent::PointCompleted(r) = ev {
                emitted.push(r.clone());
            }
            matches!(ev, EngineEvent::PausedStateChanged { paused: true })
        });
        assert_eq!(emitted.len(), 3, "point 3 must not run while journal fails");
        assert!(fault.failed_attempts() >= 2);
        assert_eq!(read_journal(&out_dir, &run_id).len(), 3);

        // Clear the fault and Resume: held point 2 is written in order, points 3..4 complete,
        // and run_end records all 5 points.
        fault.clear();
        ch.cmd_tx
            .send(EngineCommand::SetPaused { paused: false })
            .unwrap();
        let mut recovered = false;
        let mut finished = None;
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline && finished.is_none() {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::PointCompleted(r)) => emitted.push(r),
                Ok(EngineEvent::StorageFault {
                    source,
                    message: None,
                }) if source == "Record journal" => {
                    recovered = true;
                }
                Ok(EngineEvent::CampaignFinished { aborted, summary }) => {
                    finished = Some((aborted, summary));
                }
                _ => {}
            }
        }
        let (aborted, summary) = finished.expect("campaign did not finish after Resume");
        assert!(!aborted, "{summary}");
        assert!(
            recovered,
            "StorageFault must clear once held point is written"
        );
        assert_eq!(emitted.len(), 5);

        let lines = read_journal(&out_dir, &run_id);
        assert_eq!(lines.len(), 7);
        assert_eq!(lines[0]["kind"], "run_start");
        for (idx, (line, pt)) in lines[1..=5].iter().zip(&emitted).enumerate() {
            assert_eq!(line["kind"], "point");
            let rec: RangePointResult =
                serde_json::from_value(line["record"].clone()).expect("point record parses");
            assert_eq!(rec.index, idx);
            assert_eq!(rec.index, pt.index);
            assert_eq!(rec.point_label, pt.point_label);
            assert!((rec.nominal - pt.nominal).abs() < 1e-12);
            assert_eq!(rec.run_id.as_deref(), Some(run_id.as_str()));
        }
        let last = lines.last().unwrap();
        assert_eq!(last["kind"], "run_end");
        assert_eq!(last["aborted"], false);
        assert_eq!(last["points_written"], 5);

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        drop(fault);
        let _ = std::fs::remove_dir_all(&out_dir);

        // Part 2: Verify multiple held points in the backlog are kept and written in FIFO order on Resume.
        let out_dir2 = std::env::temp_dir().join(format!(
            "pandora_record_journal_multi_held_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&out_dir2);
        let mut cfg2 = three_dcv_points_config(&out_dir2);
        cfg2.custom_points
            .push(stage_a_dcv_point("DC11V", 2.0, None));
        let run_id2 = new_run_id();
        let plan2 = crate::resolved_plan::resolve_test_plan(
            &cfg2,
            &[CalibrationPhase::PerformanceVerification],
            &run_id2,
        );
        let (_cmd_tx2, cmd_rx2) = crossbeam_channel::unbounded();
        let (ev_tx2, ev_rx2) = crossbeam_channel::unbounded();
        let paused2 = Arc::new(AtomicBool::new(false));
        let worker = EngineWorker {
            hub: TransportHub::new(),
            cmd_rx: cmd_rx2,
            ev_tx: ev_tx2,
            emergency_stop: Arc::new(AtomicBool::new(false)),
            reset_epoch: Arc::new(AtomicU64::new(0)),
            active_epoch: 0,
            last_fault_standby_confirmed: true,
            failed_link_target: None,
            leased_campaign_meter: Arc::new(std::sync::Mutex::new(None)),
            active_calibrator_ep: Arc::new(std::sync::Mutex::new(None)),
            active_wiring: None,
            skipped_wiring_group: None,
            latest_env: None,
            last_real_env_poll: None,
            latest_env_read_at: None,
            active_campaign_harness: CableHarnessMode::IndividualLeads,
            hv_continuity_verified_for_wiring: false,
            shunt_continuity_verified_for_wiring: false,
            next_gate_id: 0,
            current_run_id: Some(run_id2.clone()),
            current_capture_stage: Some(cfg2.capture_stage),
            current_instrument_roles: Some(cfg2.instrument_roles()),
            resolved_plans: Vec::new(),
            journal: std::sync::Mutex::new(None),
            journal_want: std::sync::Mutex::new(None),
            journal_backlog: std::sync::Mutex::new(Vec::new()),
            journal_fault_active: AtomicBool::new(false),
            diag_bundle_fault_active: AtomicBool::new(false),
            last_calibrator_ep: None,
            last_config: cfg2.clone(),
            last_phase_status: Arc::new(std::sync::Mutex::new((None, 0.0, false))),
            paused: paused2.clone(),
            parked_5790a_in_run: false,
            meter_blank_display_flag: Arc::new(AtomicBool::new(false)),
            deferred_cmds: std::collections::VecDeque::new(),
        };

        let make_pt = |index: usize, nominal: f64| RangePointResult {
            index,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            point_label: format!("{nominal} V"),
            nominal_setpoint: Some(nominal),
            nominal,
            unit: "V".to_string(),
            freq_hz: 0.0,
            spec_ppm: 10.0,
            ref_uncert_ppm: None,
            tur: None,
            pre_stats: SampleBurstStats::compute_with_discard(nominal, vec![nominal], 0, None),
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Pass,
            post_grade: None,
            pct_of_spec_pre: 0.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "test".to_string(),
            skipped_reason: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 0,
            env_temp_samples_c: Vec::new(),
            env_rh_samples_pct: Vec::new(),
            env_pressure_samples_hpa: Vec::new(),
            measured_freq_hz: None,
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
        };

        let fault2 = JournalWriteFaultGuard::arm(&out_dir2, 2);
        worker.journal_begin(&cfg2, &run_id2, plan2);
        worker.emit_point(make_pt(0, 1.0));
        // Point 1 and Point 2 both fail to write and stay in the backlog in order.
        worker.emit_point(make_pt(1, 5.0));
        worker.emit_point(make_pt(2, 10.0));
        assert!(paused2.load(Ordering::SeqCst));
        assert_eq!(read_journal(&out_dir2, &run_id2).len(), 2);

        // Simulate an early Resume arriving before wait_if_paused while the fault is still active:
        // wait_if_paused must still retry, fail, re-pause, and only proceed after fault recovery
        // and a subsequent Resume.
        paused2.store(false, Ordering::SeqCst);
        let paused_trigger = paused2.clone();
        let fault_armed = fault2.clone_armed_handle();
        let resumer = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !paused_trigger.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                paused_trigger.load(Ordering::SeqCst),
                "wait_if_paused must re-pause when early Resume still fails to write"
            );
            fault_armed.store(false, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(20));
            paused_trigger.store(false, Ordering::SeqCst);
        });
        worker
            .wait_if_paused()
            .expect("Resume must flush held points");
        resumer.join().unwrap();
        assert!(fault2.failed_attempts() >= 3);

        assert!(!worker.journal_fault_active.load(Ordering::SeqCst));
        let after_resume = read_journal(&out_dir2, &run_id2);
        assert_eq!(after_resume.len(), 4);
        assert_eq!(after_resume[1]["record"]["index"], 0);
        assert_eq!(after_resume[2]["record"]["index"], 1);
        assert_eq!(after_resume[3]["record"]["index"], 2);

        worker.emit_point(make_pt(3, 2.0));
        worker.journal_end(false);
        let final_lines = read_journal(&out_dir2, &run_id2);
        assert_eq!(final_lines.len(), 6);
        assert_eq!(final_lines[4]["record"]["index"], 3);
        assert_eq!(final_lines[5]["kind"], "run_end");
        assert_eq!(final_lines[5]["points_written"], 4);

        // Drain unused receiver to ensure events were emitted without dropping early.
        let _ = ev_rx2.try_iter().count();
        drop(fault2);
        let _ = std::fs::remove_dir_all(&out_dir2);
    }

    #[test]
    fn failed_automatic_diagnostics_bundle_is_reported_as_an_error_and_a_fault() {
        let ch = spawn_engine();
        // The bundle folder cannot be created: its parent is a regular file.
        let out_dir = std::env::temp_dir().join("pandora_diag_bundle_fault_test");
        let _ = std::fs::remove_dir_all(&out_dir);
        let blocker = std::env::temp_dir().join("pandora_diag_bundle_fault_blocker");
        let _ = std::fs::remove_dir_all(&blocker);
        std::fs::write(&blocker, b"a regular file, not a folder").unwrap();
        TEST_BUNDLE_BASE_OVERRIDES
            .lock()
            .unwrap()
            .push((out_dir.clone(), blocker.clone()));
        let mut cfg = sim_config(&out_dir);
        cfg.sim_fast_settle = false;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.point_profile = VerificationPointProfile::CustomTable;
        let mut slow = stage_a_dcv_point("DC11V", 5.0, None);
        slow.soak_delay_secs = Some(20.0);
        cfg.custom_points = vec![slow];
        cfg.enabled_functions = vec!["DCV".into()];
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();
        wait_for_event(
            &ch,
            "the settling wait",
            |ev| matches!(ev, EngineEvent::SettlingCountdown { total_secs, .. } if *total_secs >= 5.0),
        );
        ch.trigger_emergency_standby();

        let mut saw_error = false;
        let mut saw_fault = false;
        let mut aborted_without_bundle = false;
        wait_for_event(&ch, "the abort", |ev| {
            match ev {
                EngineEvent::Log { level, message, .. }
                    if *level == LogLevel::Error
                        && message.contains("Diagnostics bundle not written") =>
                {
                    saw_error = true
                }
                EngineEvent::StorageFault { source, message } => {
                    saw_fault = source == "Diagnostics bundle" && message.is_some()
                }
                EngineEvent::CampaignAborted {
                    auto_bundle_path, ..
                } => aborted_without_bundle = auto_bundle_path.is_none(),
                EngineEvent::CampaignFinished { .. } => return true,
                _ => {}
            }
            false
        });

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_file(&blocker);
        let _ = std::fs::remove_dir_all(&out_dir);
        assert!(saw_error, "no Error entry for the failed bundle");
        assert!(saw_fault, "no standing storage fault for the failed bundle");
        assert!(aborted_without_bundle);
    }

    #[test]
    fn automatic_diagnostics_bundle_goes_next_to_the_executable() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_diag_bundle_location_test");
        let _ = std::fs::remove_dir_all(&out_dir);
        let mut cfg = sim_config(&out_dir);
        cfg.sim_fast_settle = false;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.point_profile = VerificationPointProfile::CustomTable;
        let mut slow = stage_a_dcv_point("DC11V", 5.0, None);
        slow.soak_delay_secs = Some(20.0);
        cfg.custom_points = vec![slow];
        cfg.enabled_functions = vec!["DCV".into()];
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();
        wait_for_event(
            &ch,
            "the settling wait",
            |ev| matches!(ev, EngineEvent::SettlingCountdown { total_secs, .. } if *total_secs >= 5.0),
        );
        ch.trigger_emergency_standby();
        let mut bundle = None;
        wait_for_event(&ch, "the abort", |ev| match ev {
            EngineEvent::CampaignAborted {
                auto_bundle_path, ..
            } => {
                bundle = auto_bundle_path.clone();
                true
            }
            _ => false,
        });
        let bundle = bundle.expect("an aborted run leaves a bundle");
        let expected = pandora_transport::resolve_app_path(Path::new("diagnostics"));
        assert_eq!(bundle.parent().unwrap(), expected.as_path());
        assert!(!out_dir.join("diagnostics").exists());
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn run_without_an_output_folder_writes_no_journal() {
        let ch = spawn_engine();
        let scratch = std::env::temp_dir().join("pandora_record_journal_no_folder_test");
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();

        let mut cfg = three_dcv_points_config(&scratch);
        cfg.output_dir = PathBuf::new();
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();
        let mut points = 0usize;
        let mut warnings = 0usize;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(30)) {
            match ev {
                EngineEvent::PointCompleted(_) => points += 1,
                EngineEvent::Log { level, message, .. }
                    if level == LogLevel::Warn && message.contains("Record journal") =>
                {
                    warnings += 1
                }
                EngineEvent::CampaignFinished { aborted, summary } => {
                    assert!(!aborted, "{summary}");
                    break;
                }
                _ => {}
            }
        }
        assert!(points >= 3);
        assert_eq!(warnings, 0, "no folder is not a journal failure");
        assert!(journal_files(&scratch).is_empty());
        assert!(journal_files(Path::new(".")).is_empty());

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn v062_optional_3458a_5790a_only_dcv_acv_and_strict_adjustment_lock() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_v062_5790a_only_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.meter_3458a_enabled = false;
        cfg.meter_5790a_endpoint = Some(EndpointConfig::Simulated {
            profile: "Sim5790A".into(),
            pad: 6,
        });
        cfg.use_5790a_for_acv = true;
        cfg.readings_per_point = 3;
        cfg.discard_first_readings = 0;
        cfg.env_sensor.enabled = true;
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.custom_points = vec![
            crate::protocol::EditableTestPoint {
                enabled: true,
                function: "DCV".into(),
                range_token: "DC220MV".into(),
                value: 0.0,
                unit: "V".into(),
                freq_hz: 0.0,
                range_lock_from: Some(0.22),
                custom_ref_uncert_ppm: None,
                dmm_range_override: None,
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Auto,
                max_retries: crate::protocol::default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: crate::protocol::SenseModeChoice::Auto,
            },
            crate::protocol::EditableTestPoint {
                enabled: true,
                function: "DCV".into(),
                range_token: "DC11V".into(),
                value: -10.0,
                unit: "V".into(),
                freq_hz: 0.0,
                range_lock_from: None,
                custom_ref_uncert_ppm: None,
                dmm_range_override: None,
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Auto,
                max_retries: crate::protocol::default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: crate::protocol::SenseModeChoice::Auto,
            },
            crate::protocol::EditableTestPoint {
                enabled: true,
                function: "ACV".into(),
                range_token: "AC2_2V".into(),
                value: 1.0,
                unit: "V".into(),
                freq_hz: 1000.0,
                range_lock_from: None,
                custom_ref_uncert_ppm: None,
                dmm_range_override: None,
                samples_override: None,
                reject_override: None,
                nplc_override: None,
                aper_override: None,
                soak_delay_secs: None,
                detector_override: PointDetectorChoice::Auto,
                max_retries: crate::protocol::default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: crate::protocol::SenseModeChoice::Auto,
            },
        ];
        cfg.enabled_functions = vec!["DCV".into(), "ACV".into()];

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg.clone(),
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut results = Vec::new();
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(15)) {
            match ev {
                EngineEvent::PointCompleted(r) => results.push(r),
                EngineEvent::CampaignFinished { aborted, summary } => {
                    assert!(!aborted, "5790A-only campaign aborted: {summary}");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(results.len(), 3);
        assert!(results[0].skipped_reason.is_some()); // 0 V skipped (< 600 uV 5790A floor)
        assert!(results[1].skipped_reason.is_none()); // -10 V DCV measured via 5790A preserving negative sign
        assert!((results[1].pre_stats.mean + 10.0).abs() < 0.05);
        assert!(results[1].env_sample_count >= 2);
        assert!(results[1].env_temp_std_c.is_some());
        assert!(results[2].skipped_reason.is_none()); // 1 V @ 1 kHz ACV via 5790A

        // #8: Adjustments MUST STILL refuse to run when `adjustments_unlocked == false`,
        // even after a verification campaign has completed!
        let mut adj_cfg = sim_config(&out_dir);
        adj_cfg.adjustments_unlocked = false;
        adj_cfg.perform_adjustment = true;
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: adj_cfg,
                phases: vec![CalibrationPhase::RangeAdjustment],
            })
            .unwrap();
        let mut got_locked_abort = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::CampaignAborted { reason, .. } = ev {
                assert!(
                    reason.to_ascii_lowercase().contains("lock")
                        || reason.to_ascii_lowercase().contains("password"),
                    "unexpected abort reason: {reason}"
                );
                got_locked_abort = true;
                break;
            }
        }
        assert!(
            got_locked_abort,
            "Adjustment must remain locked after verification run"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn v062_custom_table_missing_ohm2w_backfills_and_runs_plus_flatness_and_random_inl() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join("pandora_v062_ohm2w_flatness_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        // #29: CustomTable migrated without any OHM2W rows backfills OHM2W and runs!
        let mut cfg = sim_config(&out_dir);
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.custom_points = vec![crate::protocol::EditableTestPoint {
            enabled: true,
            function: "DCV".into(),
            range_token: "DC11V".into(),
            value: 10.0,
            unit: "V".into(),
            freq_hz: 0.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: None,
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: None,
            detector_override: PointDetectorChoice::Auto,
            max_retries: crate::protocol::default_point_retries(),
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: crate::protocol::SenseModeChoice::Auto,
        }];
        cfg.enabled_functions = vec!["OHM2W".into()];

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg.clone(),
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();
        let mut ohm2w_completed = 0usize;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(15)) {
            match ev {
                EngineEvent::PointCompleted(r) => {
                    assert_eq!(r.function, "OHM2W");
                    ohm2w_completed += 1;
                }
                EngineEvent::CampaignFinished { aborted, summary } => {
                    assert!(!aborted, "backfilled OHM2W aborted: {summary}");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(ohm2w_completed, 18);

        // #24 & #9: Randomized INL sweep at 5.5 digits + 5790A ACV linearity
        let mut lin_cfg = sim_config(&out_dir);
        lin_cfg.meter_5790a_endpoint = Some(EndpointConfig::Simulated {
            profile: "Sim5790A".into(),
            pad: 6,
        });
        let rand_sweep = LinearitySweepConfig {
            function: "DCV".into(),
            range_token: "DC11V".into(),
            full_scale_value: 10.0,
            unit: "V".into(),
            freq_hz: 0.0,
            start_pct_fs: -100.0,
            stop_pct_fs: 100.0,
            step_count: 6,
            randomized_order: true,
            range_lock: true,
            soak_secs: 0.0,
            samples_per_step: 2,
            reject_first_samples: 0,
            nplc: 1.0,
            source_digits: 5.5,
            ref_meter: LinearityRefMeter::Hp3458A,
            ..Default::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartLinearitySweep {
                config: lin_cfg.clone(),
                sweep: rand_sweep,
            })
            .unwrap();
        let mut lin_recs = Vec::new();
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            if let EngineEvent::LinearitySweepCompleted { records, aborted } = ev {
                assert!(!aborted);
                lin_recs = records;
                break;
            }
        }
        assert_eq!(lin_recs.len(), 6);
        for r in &lin_recs {
            // Every 5.5-digit setpoint on 10 V FS must be an exact multiple of 0.0001 V (#24)
            let rem = (r.nominal * 10_000.0) - (r.nominal * 10_000.0).round();
            assert!(
                rem.abs() < 1e-7,
                "non-truncated 5.5d nominal: {}",
                r.nominal
            );
        }

        // #10: 2D AC Flatness sweep against Sim5790A
        let flat_sweep = AcFlatnessSweepConfig {
            function: "ACV".into(),
            range_token: "AUTO".into(),
            unit: "V".into(),
            amp_start: 1.0,
            amp_stop: 2.0,
            amp_step: 1.0,
            freq_start_hz: 1000.0,
            freq_stop_hz: 2000.0,
            freq_step_hz: 1000.0,
            ref_freq_hz: 1000.0,
            ref_meter: LinearityRefMeter::Fluke5790A,
            range_lock: false,
            soak_secs: 0.0,
            samples_per_step: 2,
            reject_first_samples: 0,
            nplc: 1.0,
            ..Default::default()
        };
        ch.cmd_tx
            .send(EngineCommand::StartAcFlatnessSweep {
                config: lin_cfg.clone(),
                sweep: flat_sweep,
            })
            .unwrap();
        let mut flat_recs = Vec::new();
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            if let EngineEvent::AcFlatnessSweepCompleted { records, aborted } = ev {
                assert!(!aborted);
                flat_recs = records;
                break;
            }
        }
        // 1 reference point measured first + 2x2 grid = 5 points total
        assert_eq!(flat_recs.len(), 5);
        assert!(flat_recs[0].is_reference_point);
        assert!(flat_recs[0].flatness_vs_ref_ppm.unwrap().abs() < 1e-6);
        assert!(flat_recs.iter().all(|r| r.flatness_vs_ref_ppm.is_some()));

        // #11: RunSelfTest executes full diagnostics (`*TST?` + `DIAG` + `STATE?`)
        ch.cmd_tx
            .send(EngineCommand::RunSelfTest { config: lin_cfg })
            .unwrap();
        let mut diag_done = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            if let EngineEvent::SelfTestCompleted { status_code, .. } = ev {
                assert_eq!(status_code, 0);
                diag_done = true;
                break;
            }
        }
        assert!(diag_done, "Expected SelfTestCompleted after DIAG sequence");

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn precheck_and_connect_verify_certainty_across_fluke_datron_3458a_and_5790a() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());

        // 1. Pandora-57xx: PrecheckBench ("Test Bench Connection") verifies Fluke 5720A + HP 3458A + Fluke 5790A
        let mut cfg_fluke = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            meter_3458a_enabled: true,
            meter_5790a_endpoint: Some(EndpointConfig::Simulated {
                profile: "fluke5790a".into(),
                pad: 6,
            }),
            ..RunConfiguration::default()
        };
        let _ = &mut cfg_fluke;
        hub.sim_bench.lock().meter.emulate_cold_power_on();

        ch.cmd_tx
            .send(EngineCommand::PrecheckBench {
                config: cfg_fluke.clone(),
            })
            .unwrap();

        let mut got_cal = None;
        let mut got_3458a = None;
        let mut got_5790a = None;
        let mut precheck_ok = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            match ev {
                EngineEvent::CalibratorState(s) => got_cal = Some(s),
                EngineEvent::MeterState(s) => got_3458a = Some(s),
                EngineEvent::Meter5790AState(s) => got_5790a = Some(s),
                EngineEvent::PrecheckCompleted { ok, .. } => {
                    precheck_ok = Some(ok);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(precheck_ok, Some(true));
        assert_eq!(
            got_cal.expect("Fluke CalibratorState").state_certainty,
            pandora_instruments::HardwareStateCertainty::Verified
        );
        let m3458 = got_3458a.expect("HP 3458A MeterState");
        assert_eq!(
            m3458.state_certainty,
            pandora_instruments::HardwareStateCertainty::Verified
        );
        assert_eq!(m3458.active_function, "DCV");
        assert!(m3458.internal_temp_c.is_some());
        assert_eq!(
            got_5790a
                .expect("Fluke 5790A Meter5790AState")
                .state_certainty,
            pandora_instruments::HardwareStateCertainty::Verified
        );

        // 2. Pandora-Datron: PrecheckBench AND ConnectAndPoll verify Datron 4708 + HP 3458A
        let mut cfg_datron = RunConfiguration {
            calibrator_family: CalibratorFamily::Datron4708,
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "datron4708".into(),
                pad: 16,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            meter_3458a_enabled: true,
            ..RunConfiguration::default()
        };
        let _ = &mut cfg_datron;
        hub.sim_bench.lock().meter.emulate_cold_power_on();

        ch.cmd_tx
            .send(EngineCommand::PrecheckBench {
                config: cfg_datron.clone(),
            })
            .unwrap();

        let mut datron_cal = None;
        let mut datron_3458 = None;
        let mut datron_precheck_ok = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            match ev {
                EngineEvent::CalibratorState(s) => datron_cal = Some(s),
                EngineEvent::MeterState(s) => datron_3458 = Some(s),
                EngineEvent::PrecheckCompleted { ok, .. } => {
                    datron_precheck_ok = Some(ok);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(datron_precheck_ok, Some(true));
        let dc = datron_cal.expect("Datron CalibratorState on PrecheckBench");
        assert_eq!(
            dc.state_certainty,
            pandora_instruments::HardwareStateCertainty::Verified
        );
        assert_eq!(dc.model, CalibratorModel::Datron4708);
        assert_eq!(
            datron_3458
                .expect("Datron-bench 3458A MeterState")
                .state_certainty,
            pandora_instruments::HardwareStateCertainty::Verified
        );

        // 3. GPIB Bus Scanner across all 3 tools identifies cold/free-running 3458A cleanly without sending `*IDN?`
        hub.sim_bench.lock().meter.emulate_cold_power_on();
        ch.cmd_tx
            .send(EngineCommand::ScanGpibBus {
                template_endpoint: EndpointConfig::Simulated {
                    profile: "hp3458a".into(),
                    pad: 22,
                },
                start_pad: 22,
                end_pad: 22,
                probe_idn: true,
                timeout_ms: 500,
            })
            .unwrap();

        let mut scan_hits = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::GpibScanCompleted { hits, .. } = ev {
                scan_hits = Some(hits);
                break;
            }
        }
        let hits = scan_hits.expect("GpibScanCompleted");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, pandora_instruments::GpibScannedKind::Hp3458A);
        assert_eq!(hits[0].id_string, "HP3458A");
        assert!(
            hub.sim_bench.lock().meter.errors.is_empty(),
            "GPIB scanner must never leave *IDN? syntax error 103 in HP 3458A error queue"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn v067_5790a_safety_park_1000v_clear_interfaces_dfilt_and_fault_channel() {
        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join("pandora_v067_5790a_safety_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        // 1. Campaign on low 5790A range (22 mV) with pre-run 5790A commands & DFILT options
        //    must park 5790A on locked 1000 V range upon completion!
        let mut cfg = sim_config(&out_dir);
        cfg.meter_3458a_enabled = false;
        cfg.meter_5790a_endpoint = Some(EndpointConfig::Simulated {
            profile: "fluke5790a".into(),
            pad: 6,
        });
        cfg.use_5790a_for_acv = true;
        cfg.meter_5790a_hires = true;
        cfg.meter_5790a_dfilt_mode = crate::protocol::Meter5790ADfiltMode::Fast;
        cfg.meter_5790a_dfilt_restart = crate::protocol::Meter5790ADfiltRestart::Coarse;
        cfg.pre_run_5790a_cmds = "EXTRIG ON; HIRES ON".to_string();
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.point_profile = VerificationPointProfile::CustomTable;
        cfg.enabled_functions = vec!["ACV".into()];
        cfg.custom_points = vec![crate::protocol::EditableTestPoint {
            enabled: true,
            function: "ACV".into(),
            range_token: "AC22MV".into(),
            value: 0.010,
            unit: "V".into(),
            freq_hz: 1_000.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: Some(0.022),
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: None,
            detector_override: PointDetectorChoice::Fluke5790A,
            max_retries: crate::protocol::default_point_retries(),
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: crate::protocol::SenseModeChoice::Auto,
        }];

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg.clone(),
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut latest_5790 = None;
        let mut saw_22mv_during_run = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            match ev {
                EngineEvent::Meter5790AState(st) => {
                    if (st.active_range_v - 0.022).abs() < 1e-6 {
                        saw_22mv_during_run = true;
                    }
                    latest_5790 = Some(st);
                }
                EngineEvent::CampaignFinished { aborted, summary } => {
                    assert!(!aborted, "5790A campaign should finish cleanly: {summary}");
                    break;
                }
                _ => {}
            }
        }
        assert!(saw_22mv_during_run, "5790A must measure on 22 mV range");
        let parked_st = latest_5790.expect("final Meter5790AState");
        assert!(
            (parked_st.active_range_v - 1000.0).abs() < 1e-3 && parked_st.range_locked,
            "5790A must park on locked 1000 V range at campaign end, got {:?}",
            parked_st
        );

        // 2. Campaign error (out-of-envelope 5790A range override / voltage) emits Detector5790AFault,
        //    never pollutes CalibratorState.last_fault, leaves calibrator in STBY, and parks 5790A on 1000 V!
        let mut err_cfg = cfg.clone();
        err_cfg.allow_hv_above_100v = true;
        err_cfg.dont_stop_on_faults = false;
        err_cfg.custom_points[0].value = 2_000.0; // Exceeds 5790A 1050 V ceiling -> configure error!

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: err_cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let mut saw_5790_fault_event = false;
        let mut latest_cal_st = None;
        let mut post_err_5790 = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(10)) {
            match ev {
                EngineEvent::Detector5790AFault { message } => {
                    assert!(
                        message.contains("5790A"),
                        "expected 5790A fault message, got {message}"
                    );
                    saw_5790_fault_event = true;
                }
                EngineEvent::CalibratorState(cs) => latest_cal_st = Some(cs),
                EngineEvent::Meter5790AState(st) => post_err_5790 = Some(st),
                EngineEvent::CampaignFinished { aborted, .. } => {
                    assert!(aborted, "Campaign should abort on 2000 V 5790A fault");
                    break;
                }
                _ => {}
            }
        }
        assert!(saw_5790_fault_event, "Expected Detector5790AFault event");
        let cal_st = latest_cal_st.expect("CalibratorState after 5790A fault");
        assert!(!cal_st.operate, "Calibrator must be in STBY after fault");
        assert!(
            cal_st.last_fault.is_none(),
            "5790A error must NEVER pollute CalibratorLiveState.last_fault: {:?}",
            cal_st.last_fault
        );
        let err_5790_st = post_err_5790.expect("Meter5790AState after fault");
        assert!(
            (err_5790_st.active_range_v - 1000.0).abs() < 1e-3 && err_5790_st.range_locked,
            "5790A must be emergency-parked on 1000 V after fault"
        );

        // 3. ClearBusInterfaces clears bus endpoints AND parks 5790A on 1000 V
        ch.cmd_tx
            .send(EngineCommand::ManualBusCommand {
                endpoint: EndpointConfig::Simulated {
                    profile: "fluke5790a".into(),
                    pad: 6,
                },
                label: "Fluke 5790A".into(),
                is_3458a: false,
                op: crate::protocol::ManualBusOp::Write,
                payload: "RANGE 0.0022".into(),
                allow_hv_above_100v: false,
            })
            .unwrap();
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(3)) {
            if matches!(ev, EngineEvent::ManualQueryReply { .. }) {
                break;
            }
        }

        ch.cmd_tx
            .send(EngineCommand::ClearBusInterfaces {
                config: cfg.clone(),
                extra_endpoint: None,
            })
            .unwrap();
        let mut cleared_ev = None;
        let mut cleared_5790 = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            match ev {
                EngineEvent::Meter5790AState(st) => cleared_5790 = Some(st),
                EngineEvent::BusInterfacesCleared { count, summary } => {
                    cleared_ev = Some((count, summary));
                    break;
                }
                _ => {}
            }
        }
        let (cnt, _sum) = cleared_ev.expect("BusInterfacesCleared event");
        assert!(cnt >= 2, "Expected >=2 cleared endpoints, got {cnt}");
        let st_after_clear = cleared_5790.expect("Meter5790AState on ClearBusInterfaces");
        assert!((st_after_clear.active_range_v - 1000.0).abs() < 1e-3);
        assert!(st_after_clear.range_locked);

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn cal72_reschedule_computes_next_due_from_last_cycle_or_now() {
        let now = Utc::now();
        // Last cycle 30 min ago; interval shortened from 4h to 1h -> due 30 min from now
        let last_30m = now - chrono::Duration::minutes(30);
        let due_1h = compute_rescheduled_next_due(now, Some(last_30m), 3600);
        assert_eq!(due_1h, last_30m + chrono::Duration::seconds(3600));

        // Last cycle 90 min ago; interval shortened to 1h -> already past due -> run now
        let last_90m = now - chrono::Duration::minutes(90);
        let due_past = compute_rescheduled_next_due(now, Some(last_90m), 3600);
        assert_eq!(due_past, now);

        // No completed cycle yet -> schedule relative to now
        let due_none = compute_rescheduled_next_due(now, None, 1800);
        assert_eq!(due_none, now + chrono::Duration::seconds(1800));
    }

    #[test]
    fn cal72_startup_resume_restores_and_polls_vfd_display_state() {
        let log_dir = std::env::temp_dir().join(format!(
            "pandora_cal72_vfd_resume_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&log_dir).unwrap();

        let mut cfg = Cal72MonitorConfig::new_with_mode(true);
        cfg.log_dir = log_dir.clone();
        cfg.auto_resume_on_launch = true;
        // Slot 1: persisted blank_display = true (must restore OFF and verify)
        cfg.slots[0].enabled = true;
        cfg.slots[0].blank_display = true;
        // Slot 2: persisted blank_display = false (must poll DISP? -> ON)
        cfg.slots[1].enabled = true;
        cfg.slots[1].blank_display = false;
        cfg.slots[2].enabled = false;
        cfg.slots[3].enabled = false;

        let ckpt = Cal72SessionCheckpoint {
            schema_version: 1,
            updated_at_utc: Utc::now(),
            monitoring_active: true,
            last_cycle_utc: Some(Utc::now()),
            next_due_utc: Some(Utc::now() + chrono::Duration::hours(4)),
            config: cfg,
        };
        ckpt.save(&log_dir).unwrap();

        let ch = spawn_engine();
        ch.cmd_tx
            .send(EngineCommand::LoadOrResumeCal72Session {
                log_dir: log_dir.clone(),
                allow_auto_resume: true,
            })
            .unwrap();

        let mut seen = std::collections::HashMap::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while seen.len() < 2 && std::time::Instant::now() < deadline {
            if let Ok(EngineEvent::Cal72SlotDisplayState {
                slot_id,
                display_state,
            }) = ch.event_rx.recv_timeout(Duration::from_millis(500))
            {
                seen.insert(slot_id, display_state);
            }
        }
        assert_eq!(
            seen.get("slot_1").copied().flatten(),
            Some(pandora_instruments::Hp3458ADisplayState::Off),
            "slot_1 with blank_display=true must restore and verify VFD OFF on startup"
        );
        assert_eq!(
            seen.get("slot_2").copied().flatten(),
            Some(pandora_instruments::Hp3458ADisplayState::On),
            "slot_2 with blank_display=false must poll DISP? and report VFD ON on startup"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    #[test]
    fn reset_all_while_paused_never_energizes_next_point_and_resets_hardware() {
        let hub = TransportHub::new();
        let bus_rx = hub.monitor.subscribe();
        let ch = spawn_engine_with_hub(hub.clone());

        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "fluke5720a".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            auto_confirm_gates_in_sim: true,
            sim_fast_settle: true,
            output_dir: std::env::temp_dir().join("cal5700_reset_all_paused_test"),
            ..Default::default()
        };

        // Start verification, then pause as soon as the campaign begins running
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut sent_pause = false;
        let mut saw_paused = false;
        while Instant::now() < deadline {
            if let Ok(EngineEvent::PhaseStatus {
                step_title,
                running,
                ..
            }) = ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                if running && !sent_pause {
                    ch.cmd_tx
                        .send(EngineCommand::SetPaused { paused: true })
                        .unwrap();
                    sent_pause = true;
                }
                if step_title.to_ascii_uppercase().contains("PAUSED") {
                    saw_paused = true;
                    break;
                }
            }
        }
        assert!(saw_paused, "expected worker to pause during campaign");

        // Drain all bus events seen prior to Reset All
        while bus_rx.try_recv().is_ok() {}

        // Press Reset All while paused
        ch.trigger_emergency_standby();

        // Wait for ResetAllCompleted and CampaignFinished(aborted=true)
        let mut saw_reset_completed = false;
        let mut saw_aborted = false;
        let deadline2 = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline2 && !(saw_reset_completed && saw_aborted) {
            if let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_millis(150)) {
                match ev {
                    EngineEvent::ResetAllCompleted { .. } => saw_reset_completed = true,
                    EngineEvent::CampaignFinished { aborted: true, .. } => {
                        saw_aborted = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_reset_completed, "expected ResetAllCompleted event");
        assert!(
            saw_aborted,
            "expected paused campaign to abort on Reset All"
        );

        // Collect all bus events sent after Reset All
        let mut post_events = Vec::new();
        while let Ok(ev) = bus_rx.try_recv() {
            post_events.push(ev);
        }

        // CRITICAL SAFETY INVARIANT: ZERO `OPER` may ever reach the calibrator after Reset All!
        let saw_oper = post_events.iter().any(|e| {
            e.direction == pandora_transport::BusDirection::Tx
                && e.payload.trim().to_ascii_uppercase().starts_with("OPER")
        });
        assert!(
            !saw_oper,
            "OPER must NEVER be sent after Reset All while paused; events={post_events:?}"
        );

        // Verify dialect-specific reset commands: Fluke STBY+*RST+*CLS and 3458A RESET (never *RST on 3458A)
        let saw_57xx_stby = post_events.iter().any(|e| {
            e.direction == pandora_transport::BusDirection::Tx
                && e.payload.trim().eq_ignore_ascii_case("STBY")
        });
        let saw_3458_reset = post_events.iter().any(|e| {
            e.target.to_ascii_uppercase().contains("3458")
                && e.direction == pandora_transport::BusDirection::Tx
                && e.payload.trim().eq_ignore_ascii_case("RESET")
        });
        let saw_3458_scpi_rst = post_events.iter().any(|e| {
            e.target.to_ascii_uppercase().contains("3458")
                && e.direction == pandora_transport::BusDirection::Tx
                && e.payload.trim().eq_ignore_ascii_case("*RST")
        });
        assert!(
            saw_57xx_stby,
            "expected STBY on Fluke calibrator during Reset All"
        );
        assert!(
            saw_3458_reset,
            "expected HPL RESET on HP 3458A during Reset All"
        );
        assert!(!saw_3458_scpi_rst, "must NEVER send SCPI *RST to HP 3458A");

        // Verify zero subsequent bus traffic once Reset All has settled
        std::thread::sleep(Duration::from_millis(150));
        while bus_rx.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(200));
        let trailing = bus_rx.try_recv();
        assert!(
            trailing.is_err(),
            "expected zero subsequent bus traffic after Reset All returned to Idle, got: {trailing:?}"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
    }

    /// Builds a minimal custom-table DCV point for the stage A regression reproductions.
    fn stage_a_dcv_point(
        range_token: &str,
        value: f64,
        gate_before: Option<&str>,
    ) -> crate::protocol::EditableTestPoint {
        crate::protocol::EditableTestPoint {
            enabled: true,
            function: "DCV".into(),
            range_token: range_token.into(),
            value,
            unit: "V".into(),
            freq_hz: 0.0,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: None,
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: None,
            detector_override: PointDetectorChoice::Auto,
            max_retries: crate::protocol::default_point_retries(),
            gate_before: gate_before.map(str::to_string),
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: crate::protocol::SenseModeChoice::Auto,
        }
    }

    /// Design 5.1: a saved but unselected reference receives zero traffic. The engine treats
    /// `meter_5790a_endpoint == None` as "not selected" (the GUI only fills it when the 5790A is
    /// enabled or required), so connect, precheck and a run on an HP 3458A bench must leave the
    /// 5790A address completely silent, while the same flow with the endpoint set does talk to it.
    #[test]
    fn inactive_5790a_reference_receives_no_bus_traffic_on_connect_precheck_or_run() {
        let out_dir = std::env::temp_dir().join("cal5700_stage_a_inactive_5790a_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut traffic_counts = Vec::new();
        for ref_selected in [false, true] {
            let hub = TransportHub::new();
            let ch = spawn_engine_with_hub(hub.clone());
            let mut cfg = sim_config(&out_dir);
            cfg.meter_3458a_enabled = true;
            cfg.use_5790a_for_acv = false;
            cfg.use_5790a_for_aci = false;
            cfg.meter_5790a_endpoint = ref_selected.then(|| EndpointConfig::Simulated {
                profile: "Sim5790A".into(),
                pad: 6,
            });
            cfg.readings_per_point = 2;
            cfg.discard_first_readings = 0;
            cfg.point_profile = VerificationPointProfile::CustomTable;
            cfg.custom_points = vec![
                stage_a_dcv_point("DC11V", 1.0, None),
                stage_a_dcv_point("DC11V", 10.0, None),
            ];
            cfg.enabled_functions = vec!["DCV".into()];

            // Connect
            ch.cmd_tx
                .send(EngineCommand::ConnectAndPoll {
                    config: cfg.clone(),
                })
                .unwrap();
            let mut got_meter = false;
            while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(3)) {
                match ev {
                    EngineEvent::MeterState(_) => {
                        got_meter = true;
                        break;
                    }
                    EngineEvent::Error { context, message } => {
                        panic!("ConnectAndPoll failed in {context}: {message}");
                    }
                    _ => {}
                }
            }
            assert!(got_meter, "ConnectAndPoll must report the HP 3458A state");
            std::thread::sleep(Duration::from_millis(100));

            // Precheck
            ch.cmd_tx
                .send(EngineCommand::PrecheckBench {
                    config: cfg.clone(),
                })
                .unwrap();
            let mut precheck_ok = None;
            while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
                if let EngineEvent::PrecheckCompleted { ok, .. } = ev {
                    precheck_ok = Some(ok);
                    break;
                }
            }
            assert_eq!(precheck_ok, Some(true));

            // Short run
            ch.cmd_tx
                .send(EngineCommand::StartCampaign {
                    config: cfg.clone(),
                    phases: vec![CalibrationPhase::PerformanceVerification],
                })
                .unwrap();
            let mut completed = 0usize;
            let mut finished = false;
            while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(15)) {
                match ev {
                    EngineEvent::PointCompleted(r) => {
                        assert!(r.skipped_reason.is_none(), "unexpected skip: {r:?}");
                        completed += 1;
                    }
                    EngineEvent::CampaignFinished { aborted, summary } => {
                        assert!(!aborted, "campaign aborted: {summary}");
                        finished = true;
                        break;
                    }
                    _ => {}
                }
            }
            assert!(finished, "short run did not finish");
            assert_eq!(completed, 2);

            let events = hub.monitor.all_events_chronological();
            assert!(
                events.iter().any(|e| e.target.contains("3458")),
                "the active HP 3458A must have been used"
            );
            traffic_counts.push(events.iter().filter(|e| e.target.contains("5790")).count());
            let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        }

        assert_eq!(
            traffic_counts[0], 0,
            "an unselected 5790A endpoint must receive no bus traffic at all"
        );
        assert!(
            traffic_counts[1] > 0,
            "control: a selected 5790A endpoint is expected to see bus traffic"
        );
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    /// Design 1.4 and 5.3: an operator interruption in the middle of a run stops it at once, the
    /// source is left in standby, points that already completed are kept, and the abort is recorded.
    #[test]
    fn emergency_standby_mid_point_keeps_completed_points_parks_source_and_records_abort() {
        let hub = TransportHub::new();
        let bus_rx = hub.monitor.subscribe();
        let ch = spawn_engine_with_hub(hub.clone());
        let out_dir = std::env::temp_dir().join("cal5700_stage_a_interrupt_operator_test");
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.sim_fast_settle = false;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.point_profile = VerificationPointProfile::CustomTable;
        let mut quick = stage_a_dcv_point("DC11V", 1.0, None);
        quick.soak_delay_secs = Some(0.0);
        let mut slow = stage_a_dcv_point("DC11V", 5.0, None);
        slow.soak_delay_secs = Some(20.0);
        let mut never_reached = stage_a_dcv_point("DC11V", 10.0, None);
        never_reached.soak_delay_secs = Some(0.0);
        cfg.custom_points = vec![quick, slow, never_reached];
        cfg.enabled_functions = vec!["DCV".into()];

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        // Interrupt while the second point is energised and settling.
        let mut kept = Vec::new();
        let mut interrupted = false;
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            match ch.event_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(EngineEvent::PointCompleted(r)) => kept.push(r),
                Ok(EngineEvent::SettlingCountdown { total_secs, .. })
                    if total_secs >= 5.0 && kept.len() == 1 =>
                {
                    while bus_rx.try_recv().is_ok() {}
                    ch.trigger_emergency_standby();
                    interrupted = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(interrupted, "second point never reached its settling wait");

        let mut abort_reason = None;
        let mut bundle_path = None;
        let mut finished = None;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline && finished.is_none() {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::PointCompleted(r)) => kept.push(r),
                Ok(EngineEvent::CampaignAborted {
                    reason,
                    auto_bundle_path,
                }) => {
                    abort_reason = Some(reason);
                    bundle_path = auto_bundle_path;
                }
                Ok(EngineEvent::CampaignFinished { aborted, summary }) => {
                    finished = Some((aborted, summary));
                }
                _ => {}
            }
        }

        // The run ended as an abort and the record says why.
        let (aborted, summary) = finished.expect("interrupted run must finish");
        assert!(aborted, "interrupted run must be reported as aborted");
        assert!(
            summary.contains("STANDBY") && !summary.contains("UNKNOWN"),
            "summary must confirm the source is in standby: {summary}"
        );
        assert_eq!(abort_reason.as_deref(), Some("Reset All"));
        let bundle = bundle_path.expect("an interrupted run must leave a diagnostic bundle");
        assert!(bundle.is_file(), "diagnostic bundle missing: {bundle:?}");

        // The completed point is kept; the interrupted and later points are not recorded.
        assert_eq!(kept.len(), 1, "only the completed point may be kept");
        assert!(kept[0].skipped_reason.is_none());
        assert!((kept[0].nominal - 1.0).abs() < 1e-6);

        // The source ends in standby and is never re-energised after the interruption.
        let post: Vec<_> = std::iter::from_fn(|| bus_rx.try_recv().ok()).collect();
        assert!(
            !post.iter().any(|e| {
                e.direction == pandora_transport::BusDirection::Tx
                    && e.payload.trim().to_ascii_uppercase().starts_with("OPER")
            }),
            "OPER must not be sent after the interruption; events={post:?}"
        );
        assert!(
            post.iter().any(|e| {
                e.direction == pandora_transport::BusDirection::Tx
                    && e.payload.trim().eq_ignore_ascii_case("STBY")
            }),
            "the source must be sent to STBY after the interruption"
        );
        assert!(
            !hub.sim_bench.lock().calibrator.operate,
            "the simulated source must be left in standby"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    /// What a run that loses its HP 3458A link while the second point settles left behind.
    struct StageALinkLossRun {
        kept: Vec<RangePointResult>,
        errors: Vec<(String, String)>,
        unknown_targets: Vec<String>,
        finished: Option<(bool, String)>,
        abort_reason: Option<String>,
        bundle_path: Option<PathBuf>,
        bundle_exists: bool,
        bus_after_loss: Vec<pandora_transport::BusEvent>,
        source_operating: bool,
    }

    /// Runs three DCV points; while the second one is energised and settling the simulated HP 3458A
    /// starts answering without EOI, which the transport reports as a read timeout.
    fn stage_a_run_with_meter_link_loss() -> StageALinkLossRun {
        let hub = TransportHub::new();
        let bus_rx = hub.monitor.subscribe();
        let ch = spawn_engine_with_hub(hub.clone());
        static RUN_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let out_dir = std::env::temp_dir().join(format!(
            "cal5700_stage_a_interrupt_transport_test_{}_{}",
            std::process::id(),
            RUN_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&out_dir);

        let mut cfg = sim_config(&out_dir);
        cfg.sim_fast_settle = false;
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;
        cfg.io_timeout_secs = 1;
        cfg.point_profile = VerificationPointProfile::CustomTable;
        let mut quick = stage_a_dcv_point("DC11V", 1.0, None);
        quick.soak_delay_secs = Some(0.0);
        let mut lossy = stage_a_dcv_point("DC11V", 5.0, None);
        lossy.soak_delay_secs = Some(2.0);
        let mut never_reached = stage_a_dcv_point("DC11V", 10.0, None);
        never_reached.soak_delay_secs = Some(0.0);
        cfg.custom_points = vec![quick, lossy, never_reached];
        cfg.enabled_functions = vec!["DCV".into()];

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let link_down = Arc::new(AtomicBool::new(false));
        let saboteur = {
            let bench = hub.sim_bench.clone();
            let link_down = link_down.clone();
            std::thread::spawn(move || {
                while !link_down.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let t0 = Instant::now();
                while t0.elapsed() < Duration::from_secs(20) && link_down.load(Ordering::SeqCst) {
                    {
                        let mut b = bench.lock();
                        b.meter.end_mode = "OFF".to_string();
                        b.meter.strict_eoi_framing = true;
                    }
                    std::thread::sleep(Duration::from_micros(200));
                }
            })
        };

        let mut run = StageALinkLossRun {
            kept: Vec::new(),
            errors: Vec::new(),
            unknown_targets: Vec::new(),
            finished: None,
            abort_reason: None,
            bundle_path: None,
            bundle_exists: false,
            bus_after_loss: Vec::new(),
            source_operating: true,
        };
        let mut cut = false;
        let deadline = Instant::now() + Duration::from_secs(25);
        while Instant::now() < deadline && run.finished.is_none() {
            match ch.event_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(EngineEvent::PointCompleted(r)) => run.kept.push(r),
                Ok(EngineEvent::SettlingCountdown { total_secs, .. })
                    if total_secs >= 1.0 && run.kept.len() == 1 && !cut =>
                {
                    while bus_rx.try_recv().is_ok() {}
                    cut = true;
                    link_down.store(true, Ordering::SeqCst);
                }
                Ok(EngineEvent::Error { context, message }) => run.errors.push((context, message)),
                Ok(EngineEvent::InstrumentStateUnknown { target, .. }) => {
                    run.unknown_targets.push(target)
                }
                Ok(EngineEvent::CampaignAborted {
                    reason,
                    auto_bundle_path,
                }) => {
                    run.abort_reason = Some(reason);
                    run.bundle_path = auto_bundle_path;
                }
                Ok(EngineEvent::CampaignFinished { aborted, summary }) => {
                    run.finished = Some((aborted, summary));
                }
                _ => {}
            }
        }
        // Allow trailing shutdown traffic, then release the saboteur.
        std::thread::sleep(Duration::from_millis(200));
        while let Ok(ev) = ch.event_rx.try_recv() {
            if let EngineEvent::InstrumentStateUnknown { target, .. } = ev {
                run.unknown_targets.push(target);
            }
        }
        run.bus_after_loss = std::iter::from_fn(|| bus_rx.try_recv().ok()).collect();
        run.source_operating = hub.sim_bench.lock().calibrator.operate;
        link_down.store(false, Ordering::SeqCst);
        saboteur.join().unwrap();
        assert!(cut, "second point never reached its settling wait");
        run.bundle_exists = run.bundle_path.as_ref().is_some_and(|p| p.is_file());

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
        run
    }

    /// Design 5.3: a transport failure in the middle of a point stops the campaign, keeps the
    /// points that already completed, never energises the source again, leaves it in standby, and
    /// reports the fault instead of continuing with later points.
    #[test]
    fn transport_loss_mid_point_aborts_run_keeps_completed_points_and_parks_source() {
        let run = stage_a_run_with_meter_link_loss();

        let (aborted, summary) = run
            .finished
            .clone()
            .expect("a run that loses its meter must finish");
        assert!(aborted, "transport loss must abort the run: {summary}");
        assert!(
            !run.errors.is_empty(),
            "the transport fault must be reported as an error"
        );
        let reason = run
            .abort_reason
            .clone()
            .expect("the abort must be recorded");
        assert!(!reason.is_empty());
        assert!(
            run.bundle_exists,
            "an aborted run must leave a diagnostic bundle; got {:?}",
            run.bundle_path
        );

        // Only the point that finished before the loss is kept.
        assert_eq!(run.kept.len(), 1, "only the completed point may be kept");
        assert!(run.kept[0].skipped_reason.is_none());
        assert!((run.kept[0].nominal - 1.0).abs() < 1e-6);

        // The source is not energised again and ends in standby.
        assert!(
            !run.bus_after_loss.iter().any(|e| {
                e.direction == pandora_transport::BusDirection::Tx
                    && e.payload.trim().to_ascii_uppercase().starts_with("OPER")
            }),
            "OPER must not be sent after the transport loss; events={:?}",
            run.bus_after_loss
        );
        assert!(
            !run.source_operating,
            "the simulated source must be left in standby"
        );
    }

    /// Design 5.3: when communication with a device is lost, that device is marked `STATE UNKNOWN`
    /// while a calibrator that was parked and verified is not.
    #[test]
    fn transport_loss_mid_point_marks_the_lost_meter_state_unknown() {
        let run = stage_a_run_with_meter_link_loss();
        assert!(
            run.unknown_targets.iter().any(|t| t == "meter_3458a"),
            "the lost HP 3458A must be reported STATE UNKNOWN; got targets {:?}",
            run.unknown_targets
        );
        assert!(
            !run.unknown_targets.iter().any(|t| t == "calibrator"),
            "a calibrator that was parked in standby must not be reported STATE UNKNOWN; got targets {:?}",
            run.unknown_targets
        );
    }

    /// A failed read does not prove the HP 3458A is unreachable (a timeout looks the same), so the
    /// engine still tries to put the meter on its highest range and hold its trigger, and the
    /// source is still driven to standby.
    #[test]
    fn transport_loss_mid_point_still_tries_to_make_the_meter_safe() {
        let run = stage_a_run_with_meter_link_loss();
        let loss_at = run
            .bus_after_loss
            .iter()
            .position(|e| {
                e.direction == pandora_transport::BusDirection::Error && e.target.contains("3458A")
            })
            .expect("the meter link failure must appear on the bus");
        assert!(
            run.bus_after_loss[loss_at..].iter().any(|e| {
                e.direction == pandora_transport::BusDirection::Tx
                    && e.target.contains("3458A")
                    && e.payload.contains("TARM HOLD")
                    && e.payload.contains("DCV 1000")
            }),
            "the meter must still be sent its safe state after the failure"
        );
        assert!(
            run.bus_after_loss[loss_at..].iter().any(|e| {
                e.direction == pandora_transport::BusDirection::Tx
                    && e.payload.trim().to_ascii_uppercase().starts_with("STBY")
            }),
            "the source must still be sent to standby after the failure"
        );
        assert!(!run.source_operating);
    }

    #[test]
    fn emergency_standby_stops_cal72_monitor_clears_auto_resume_resets_hardware_and_stays_stopped()
    {
        let log_dir =
            std::env::temp_dir().join(format!("pandora_cal72_estby_stop_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&log_dir);
        std::fs::create_dir_all(&log_dir).unwrap();

        let ch = spawn_engine();
        let mut cfg = Cal72MonitorConfig::new_with_mode(true);
        cfg.log_dir = log_dir.clone();
        cfg.interval_minutes = 60;
        // Fast simulated cadence so any unintended auto-resume / cycling would fire immediately.
        cfg.sim_accelerated_secs = 1;
        ch.cmd_tx
            .send(EngineCommand::StartCal72Monitor {
                config: cfg,
                capture_immediately: true,
            })
            .unwrap();

        // Wait for at least one initial cycle and active status before pressing Reset All (Esc).
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_initial_sample = false;
        while Instant::now() < deadline {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::Cal72SlotUpdated { .. }) => {
                    saw_initial_sample = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => {}
            }
        }
        assert!(
            saw_initial_sample,
            "expected initial 3458A monitor cycle before Reset All"
        );
        // Drain pre-reset events so we inspect strictly what happens after Reset All (Esc).
        while ch.event_rx.try_recv().is_ok() {}

        ch.trigger_emergency_standby();

        // Wait for Cal72Status { active: false, .. } and HPL RESET on the bus.
        let mut saw_stopped_status = false;
        let mut saw_hpl_reset = false;
        let reset_deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < reset_deadline {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::Cal72Status { active: false, .. }) => {
                    saw_stopped_status = true;
                }
                Ok(EngineEvent::Bus(ev)) => {
                    if ev.direction == pandora_transport::BusDirection::Tx
                        && ev.payload.trim().eq_ignore_ascii_case("RESET")
                    {
                        saw_hpl_reset = true;
                    }
                }
                Ok(_) => {}
                Err(_) => {
                    if saw_stopped_status && saw_hpl_reset {
                        break;
                    }
                }
            }
        }
        assert!(
            saw_stopped_status,
            "Reset All (Esc) must emit Cal72Status {{ active: false }}"
        );
        assert!(
            saw_hpl_reset,
            "Reset All (Esc) must send HPL RESET to enabled 3458A slot(s)"
        );

        // On-disk checkpoint must persist monitoring_active = false so it stays stopped.
        let ckpt = cal72_monitor::Cal72SessionCheckpoint::load(&log_dir)
            .unwrap()
            .expect("checkpoint should exist");
        assert!(
            !ckpt.monitoring_active,
            "Reset All (Esc) must persist monitoring_active = false so 3458A monitor stays stopped"
        );

        // Wait longer than sim_accelerated_secs (1s) and verify ZERO further hardware traffic
        // and ZERO new ACAL cycles occur.
        while ch.event_rx.try_recv().is_ok() {}
        let quiet_until = Instant::now() + Duration::from_millis(1500);
        let mut stray_bus = Vec::new();
        let mut stray_cycles = 0usize;
        while Instant::now() < quiet_until {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::Bus(ev)) => {
                    stray_bus.push(format!("{}: {}", ev.target, ev.payload))
                }
                Ok(EngineEvent::Cal72SlotUpdated { .. }) => stray_cycles += 1,
                Ok(_) => {}
                Err(_) => {}
            }
        }
        assert_eq!(
            stray_cycles, 0,
            "3458A monitor must stay stopped after Reset All (Esc)"
        );
        assert!(
            stray_bus.is_empty(),
            "zero hardware traffic may occur after Reset All (Esc) settles, got: {stray_bus:?}"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    #[test]
    fn calibrator_only_mode_connect_precheck_backup_and_no_meter_traffic() {
        let out_dir = std::env::temp_dir().join(format!(
            "pandora_calibrator_only_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&out_dir);
        std::fs::create_dir_all(&out_dir).unwrap();

        let hub = TransportHub::new();
        let ch = spawn_engine_with_hub(hub.clone());
        let mut cfg = sim_config(&out_dir);
        cfg.meter_3458a_enabled = false;
        cfg.meter_5790a_endpoint = None;
        cfg.use_5790a_for_acv = false;
        cfg.use_5790a_for_aci = false;

        // 1. ConnectAndPoll succeeds with calibrator only and zero meter traffic.
        ch.cmd_tx
            .send(EngineCommand::ConnectAndPoll {
                config: cfg.clone(),
            })
            .unwrap();
        let mut got_cal = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(3)) {
            match ev {
                EngineEvent::CalibratorState(_) => {
                    got_cal = true;
                    break;
                }
                EngineEvent::Error { context, message } => {
                    panic!("Calibrator-only ConnectAndPoll failed in {context}: {message}");
                }
                _ => {}
            }
        }
        assert!(got_cal, "ConnectAndPoll must report calibrator state");
        std::thread::sleep(Duration::from_millis(80));

        // 2. PrecheckBench succeeds in calibrator-only mode.
        ch.cmd_tx
            .send(EngineCommand::PrecheckBench {
                config: cfg.clone(),
            })
            .unwrap();
        let mut precheck_ok = None;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(5)) {
            if let EngineEvent::PrecheckCompleted { ok, .. } = ev {
                precheck_ok = Some(ok);
                break;
            }
        }
        assert_eq!(
            precheck_ok,
            Some(true),
            "PrecheckBench must succeed in calibrator-only mode"
        );

        // 3. CaptureCalibratorBackup succeeds with both reference meters disabled.
        ch.cmd_tx
            .send(EngineCommand::CaptureCalibratorBackup {
                config: cfg.clone(),
            })
            .unwrap();
        let mut backup_ok = false;
        while let Ok(ev) = ch.event_rx.recv_timeout(Duration::from_secs(8)) {
            match ev {
                EngineEvent::CalibratorBackupSaved { .. } => {
                    backup_ok = true;
                    break;
                }
                EngineEvent::Error { context, message } => {
                    panic!(
                        "Calibrator-only CaptureCalibratorBackup failed in {context}: {message}"
                    );
                }
                _ => {}
            }
        }
        assert!(
            backup_ok,
            "CaptureCalibratorBackup must succeed in calibrator-only mode"
        );

        // 4. Zero bus traffic to either HP 3458A or Fluke 5790A.
        let bus_events = hub.monitor.all_events_chronological();
        let meter_traffic: Vec<_> = bus_events
            .iter()
            .filter(|e| {
                let t = e.target.to_ascii_uppercase();
                t.contains("3458") || t.contains("5790")
            })
            .collect();
        assert!(
            meter_traffic.is_empty(),
            "calibrator-only mode must generate zero 3458A/5790A traffic, got: {meter_traffic:?}"
        );

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn cal72_next_due_schedules_from_planned_start_without_drift() {
        let planned = chrono::DateTime::parse_from_rfc3339("2026-12-16T16:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        // Cycle took 2.5 minutes (finished 16:02:30): hourly schedule must target 17:00:00, not 17:02:30.
        let finished = planned + chrono::Duration::seconds(150);
        let next = compute_next_due_from_start(planned, finished, 3600);
        assert_eq!(next, planned + chrono::Duration::seconds(3600));

        // Cycle overran a 15-minute interval (took 18 minutes): advance onto the 30-minute grid mark.
        let overrun = planned + chrono::Duration::seconds(18 * 60);
        let next_overrun = compute_next_due_from_start(planned, overrun, 900);
        assert_eq!(next_overrun, planned + chrono::Duration::seconds(1800));
    }

    #[test]
    fn cal72_no_enabled_slots_pauses_monitor_instead_of_spinning() {
        let ch = spawn_engine();
        let dir = std::env::temp_dir().join(format!(
            "pandora_cal72_no_slots_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let mut cfg = Cal72MonitorConfig::new_with_mode(true);
        cfg.log_dir = dir.clone();
        for s in &mut cfg.slots {
            s.enabled = false;
        }
        ch.cmd_tx
            .send(EngineCommand::StartCal72Monitor {
                config: cfg,
                capture_immediately: true,
            })
            .unwrap();

        let mut status_msgs = Vec::new();
        // Wait for the initial status event with a generous startup deadline so slow CI runners
        // do not time out before the worker thread finishes routing and checkpoint I/O.
        let first_deadline = Instant::now() + Duration::from_secs(10);
        while status_msgs.is_empty() && Instant::now() < first_deadline {
            if let Ok(EngineEvent::Cal72Status {
                active,
                next_due_utc,
                status_text,
                ..
            }) = ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                status_msgs.push((active, next_due_utc, status_text));
            }
        }
        // After receiving the initial paused status, observe a quiet window to ensure the
        // worker does not spin emitting repeated status events.
        let quiet_deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < quiet_deadline {
            if let Ok(EngineEvent::Cal72Status {
                active,
                next_due_utc,
                status_text,
                ..
            }) = ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                status_msgs.push((active, next_due_utc, status_text));
            }
        }
        assert!(
            status_msgs.len() <= 2,
            "monitor with no enabled slots must pause instead of spinning 4x/sec, got {} status events",
            status_msgs.len()
        );
        let last = status_msgs.last().expect("at least one status event");
        assert!(!last.0, "monitor should be paused (active=false)");
        assert!(last.1.is_none(), "next_due_utc should be cleared");

        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cal72_shutdown_during_acal_wait_preserves_monitoring_active_checkpoint() {
        let ch = spawn_engine();
        let dir = std::env::temp_dir().join(format!(
            "pandora_cal72_shutdown_acal_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(2)
        ));
        let mut cfg = Cal72MonitorConfig::new_with_mode(true);
        cfg.log_dir = dir.clone();
        cfg.acal_dcv_wait_secs = 20;
        for (i, s) in cfg.slots.iter_mut().enumerate() {
            s.enabled = i == 0;
        }
        ch.cmd_tx
            .send(EngineCommand::StartCal72Monitor {
                config: cfg,
                capture_immediately: true,
            })
            .unwrap();

        // Wait deterministically for the worker to persist its active checkpoint and enter
        // the ACAL cycle rather than relying on a fixed sleep that can race on busy CI hosts.
        let mut saw_active_status = false;
        let start_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < start_deadline {
            if let Ok(EngineEvent::Cal72Status { active: true, .. }) =
                ch.event_rx.recv_timeout(Duration::from_millis(50))
            {
                saw_active_status = true;
                break;
            }
        }
        assert!(
            saw_active_status,
            "expected active Cal72Status before sending Shutdown"
        );
        let t0 = Instant::now();
        ch.cmd_tx.send(EngineCommand::Shutdown).unwrap();
        // Give the worker thread a moment to exit cleanly.
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "shutdown during ACAL wait must exit promptly"
        );

        let ckpt = cal72_monitor::Cal72SessionCheckpoint::load(&dir)
            .expect("checkpoint load ok")
            .expect("checkpoint should exist after StartCal72Monitor");
        assert!(
            ckpt.monitoring_active,
            "Shutdown during ACAL wait must preserve monitoring_active=true for auto-resume"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn emergency_stop_aborts_paused_campaign_cleanly() {
        let ch = spawn_engine();
        let out_dir = std::env::temp_dir().join(format!(
            "pandora_estop_paused_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(3)
        ));
        let mut cfg = sim_config(&out_dir);
        cfg.readings_per_point = 2;
        cfg.discard_first_readings = 0;

        // Pause before starting the campaign so the worker enters the pause wait immediately.
        ch.set_paused(true);
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        std::thread::sleep(Duration::from_millis(200));
        ch.trigger_emergency_standby();
        ch.set_paused(false);

        let mut saw_finished_or_aborted = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::CampaignAborted { .. })
                | Ok(EngineEvent::CampaignFinished { .. }) => {
                    saw_finished_or_aborted = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(
            saw_finished_or_aborted,
            "EmergencyStandby while paused must abort the campaign cleanly"
        );
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn cal72_record_slot_fault_emits_event_without_writing_nan_csv_row() {
        let dir = std::env::temp_dir().join(format!(
            "pandora_cal72_fault_no_csv_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(11)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        let hub = TransportHub::new();
        let cfg = cal72_monitor::Cal72MonitorConfig {
            log_dir: dir.clone(),
            ..Default::default()
        };
        let slot = cfg.slots[0].clone();
        let csv_path = slot.resolved_csv_path(&dir);

        let mut worker = Cal72MonitorWorker {
            hub,
            cmd_rx,
            ev_tx,
            stop_flag: Arc::new(AtomicBool::new(false)),
            emergency_flag: Arc::new(AtomicBool::new(false)),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
            leased_campaign_meter: Arc::new(std::sync::Mutex::new(None)),
            active: true,
            cycle_in_progress: false,
            config: cfg,
            last_cycle_utc: None,
            next_due_utc: None,
            histories: std::collections::BTreeMap::new(),
            consecutive_comm_failures: 0,
            deferred_cmds: std::collections::VecDeque::new(),
            datalog_active: false,
            datalog_config: None,
            datalog_started_utc: None,
            datalog_next_tick: None,
            datalog_needs_reconfigure: false,
            datalog_just_resumed_after_acal: false,
            datalog_gaps: crate::datalogger::DatalogGapTracker::default(),
        };
        drop(cmd_tx);

        for (stage, err) in [
            ("connect", "timeout after 10s"),
            ("ID?", "socket reset by peer"),
            ("IEEE-488 STB poll", "gateway unreachable"),
        ] {
            worker.record_slot_fault(&slot, stage, err, None, "", (None, None, None));
        }

        // No CSV file should be created for pure transport/connection faults, and histories stay empty.
        assert!(
            !csv_path.exists(),
            "transport FAULT must not create or append blank NaN rows to {}",
            csv_path.display()
        );
        assert!(
            worker
                .histories
                .get(&slot.slot_id)
                .map_or(true, |h| h.is_empty()),
            "transport FAULT must not append NaN samples to in-memory slot history"
        );

        let mut fault_events = Vec::new();
        let mut warn_logs = Vec::new();
        let mut slot_updates = 0usize;
        while let Ok(ev) = ev_rx.try_recv() {
            match ev {
                EngineEvent::Cal72SlotFault {
                    slot_id,
                    stage,
                    message,
                    ..
                } => fault_events.push((slot_id, stage, message)),
                EngineEvent::Log {
                    level: LogLevel::Warn,
                    message,
                    ..
                } => warn_logs.push(message),
                EngineEvent::Cal72SlotUpdated { .. } => slot_updates += 1,
                _ => {}
            }
        }
        assert_eq!(fault_events.len(), 3);
        assert_eq!(fault_events[0].0, slot.slot_id);
        assert_eq!(fault_events[0].1, "connect");
        assert!(fault_events[0].2.contains("timeout after 10s"));
        assert_eq!(fault_events[1].1, "ID?");
        assert_eq!(fault_events[2].1, "IEEE-488 STB poll");
        assert_eq!(warn_logs.len(), 3);
        assert_eq!(slot_updates, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_rejects_duplicate_physical_endpoints_across_configs_and_commands() {
        // 1. RunConfiguration rejects duplicate VISA endpoints (case/whitespace normalized)
        let run_cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Visa {
                resource: "GPIB1::22::INSTR".to_string(),
            },
            meter_endpoint: EndpointConfig::Visa {
                resource: " gpib1::22::instr ".to_string(),
            },
            ..Default::default()
        };
        let err = run_cfg.validate_unique_endpoints().unwrap_err();
        assert!(err.contains("Source Calibrator"));
        assert!(err.contains("Reference Meter"));

        // 2. Cal72MonitorConfig rejects two enabled slots on the same VXI-11 gateway + PAD,
        //    while allowing different PADs on the same gateway.
        let mut cal72_cfg = Cal72MonitorConfig::new_with_mode(false);
        cal72_cfg.slots[0].enabled = true;
        cal72_cfg.slots[0].endpoint = EndpointConfig::Vxi11Lan {
            host: "192.0.2.10".to_string(),
            interface: "gpib0".to_string(),
            pad: 22,
            sad: None,
        };
        cal72_cfg.slots[1].enabled = true;
        cal72_cfg.slots[1].endpoint = EndpointConfig::Vxi11Lan {
            host: "192.0.2.10".to_string(),
            interface: "GPIB0".to_string(),
            pad: 22,
            sad: None,
        };
        assert!(cal72_cfg.validate_unique_endpoints().is_err());

        cal72_cfg.slots[1].endpoint = EndpointConfig::Vxi11Lan {
            host: "192.0.2.10".to_string(),
            interface: "gpib0".to_string(),
            pad: 23,
            sad: None,
        };
        assert!(cal72_cfg.validate_unique_endpoints().is_ok());

        // 3. ViTracerConfig::validate flags duplicate SMU + Delta Detector endpoint
        let mut ppa_cfg = crate::vi_tracer::ViTracerConfig {
            endpoint: EndpointConfig::PrologixEthernet {
                host: "192.0.2.30".to_string(),
                port: 1234,
                pad: 14,
                sad: None,
            },
            ..Default::default()
        };
        ppa_cfg.delta_mode.enabled = true;
        ppa_cfg.delta_mode.detector_endpoint = EndpointConfig::PrologixEthernet {
            host: "192.0.2.30".to_string(),
            port: 1234,
            pad: 14,
            sad: None,
        };
        assert!(ppa_cfg.validate().iter().any(|i| i.is_error
            && i.message
                .contains("Duplicate instrument connection endpoint")));

        // 4. Engine refuses StartCampaign with duplicate physical endpoints
        let ch = spawn_engine();
        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: run_cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut saw_abort = false;
        while std::time::Instant::now() < deadline {
            if let Ok(EngineEvent::CampaignAborted { reason, .. }) = ch
                .event_rx
                .recv_timeout(std::time::Duration::from_millis(100))
            {
                assert!(reason.contains("Duplicate instrument connection endpoint"));
                saw_abort = true;
                break;
            }
        }
        assert!(saw_abort, "expected CampaignAborted on duplicate endpoint");
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
    }

    #[test]
    fn datron_campaign_logs_each_skipped_point_and_separates_measured_and_skipped_counts() {
        let ch = spawn_engine_with_hub(TransportHub::new());
        let out_dir = std::env::temp_dir().join(format!(
            "cal5700_datron_skip_log_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(205)
        ));
        let cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::Simulated {
                profile: "datron4808".into(),
                pad: 4,
            },
            meter_endpoint: EndpointConfig::Simulated {
                profile: "hp3458a".into(),
                pad: 22,
            },
            calibrator_family: CalibratorFamily::Datron4808,
            enabled_functions: vec!["DCV".to_string()],
            allow_hv_above_100v: false,
            auto_confirm_gates_in_sim: true,
            sim_fast_settle: true,
            readings_per_point: 2,
            discard_first_readings: 0,
            output_dir: out_dir.clone(),
            ..Default::default()
        };

        ch.cmd_tx
            .send(EngineCommand::StartCampaign {
                config: cfg,
                phases: vec![CalibrationPhase::PerformanceVerification],
            })
            .unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut skipped_warns = Vec::new();
        let mut skipped_points = 0usize;
        let mut measured_points = 0usize;
        let mut done_summary: Option<String> = None;

        while std::time::Instant::now() < deadline {
            match ch
                .event_rx
                .recv_timeout(std::time::Duration::from_millis(100))
            {
                Ok(EngineEvent::Log {
                    level: LogLevel::Warn,
                    message,
                    ..
                }) if message.starts_with("Verification: skipped ") => {
                    skipped_warns.push(message);
                }
                Ok(EngineEvent::PointCompleted(pt)) => {
                    if pt.skipped_reason.is_some() {
                        skipped_points += 1;
                    } else {
                        measured_points += 1;
                    }
                }
                Ok(EngineEvent::CampaignFinished { summary, .. }) => {
                    done_summary = Some(summary);
                    break;
                }
                Ok(EngineEvent::CampaignAborted { reason, .. }) => {
                    panic!("unexpected Datron campaign abort: {reason}");
                }
                _ => {}
            }
        }
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        let _ = std::fs::remove_dir_all(&out_dir);

        let summary = done_summary.expect("Datron campaign should complete");
        assert!(skipped_points > 0, "expected HV points to be skipped");
        assert!(measured_points > 0, "expected LV points to be measured");
        assert_eq!(
            skipped_warns.len(),
            skipped_points,
            "expected one Warn log line per skipped Datron point; got {skipped_warns:?}"
        );
        let expected_counts = format!("{measured_points} measured, {skipped_points} skipped");
        assert!(
            summary.contains(&expected_counts),
            "closing summary `{summary}` must contain `{expected_counts}`"
        );
    }

    #[test]
    fn wideband_flatness_rejects_non_5790a_reference_dmm() {
        let cfg = RunConfiguration {
            meter_5790a_endpoint: Some(EndpointConfig::Simulated {
                profile: "fluke5790a".to_string(),
                pad: 6,
            }),
            ..RunConfiguration::default()
        };
        let sweep = AcFlatnessSweepConfig {
            ref_meter: LinearityRefMeter::Hp3458A,
            ..AcFlatnessSweepConfig::default_wbv()
        };

        let ch = spawn_engine();
        ch.cmd_tx
            .send(EngineCommand::StartAcFlatnessSweep { config: cfg, sweep })
            .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut rejected_msg = None;
        let mut saw_aborted = false;
        while std::time::Instant::now() < deadline {
            match ch.event_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(EngineEvent::Log {
                    level: LogLevel::Warn,
                    message,
                    ..
                }) if message.contains("AC Flatness sweep stopped:") => {
                    rejected_msg = Some(message);
                }
                Ok(EngineEvent::AcFlatnessSweepCompleted { aborted, .. }) => {
                    assert!(
                        aborted,
                        "Wideband (WBV) sweep must abort for non-5790A DMMs"
                    );
                    saw_aborted = true;
                    break;
                }
                _ => {}
            }
        }
        let _ = ch.cmd_tx.send(EngineCommand::Shutdown);
        assert!(
            saw_aborted,
            "expected AcFlatnessSweepCompleted(aborted=true)"
        );
        let msg = rejected_msg.expect("expected Warn log for non-5790A WBV sweep");
        assert!(
            msg.contains("5790A") && msg.contains("Wideband"),
            "expected clear 5790A-only Wideband error, got: {msg}"
        );
    }
}
