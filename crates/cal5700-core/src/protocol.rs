//! Shared command, telemetry event, result, and vault diff contracts between
//! `cal5700-core` (`engine`, `vault`, `report`) and `cal5700-gui`.

use crate::{
    cal72_monitor::{Cal72MonitorConfig, Cal72Sample, Cal72SlotAnalysis},
    manual_specs::CalInterval,
    CableHarnessMode, CalibrationPhase, CalibratorBackupManifest, SampleBurstStats, SpecGrade,
    WiringGroup,
};
use cal5700_instruments::{
    hp3458a::Meter3458ABackup, CalFunction, CalibratorLiveState, CalibratorModel,
    Meter3458ALiveState,
};
use cal5700_transport::{BusEvent, EndpointConfig};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Bench connection & calibration campaign configuration sent from the UI to the engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfiguration {
    pub calibrator_endpoint: EndpointConfig,
    pub meter_endpoint: EndpointConfig,
    pub serial_override: Option<String>,
    pub ambient_temp_c: f64,
    pub nplc: f64,
    pub readings_per_point: usize,
    /// When `false`, Range Adjustment runs in Measure-Only (As-Found) mode without storing constants.
    pub perform_adjustment: bool,
    /// Explicit operator authorization to source > 100 V (`220 V`, `750 V`, `1000 V` points).
    pub allow_hv_above_100v: bool,
    /// True calibrated values of the external artifacts used in Phase 2 (`732B`, `742A-10k`, `742A-1`).
    pub artifact_10v_pos: f64,
    pub artifact_10v_neg: f64,
    pub artifact_10k_ohm: f64,
    pub artifact_1_ohm: f64,
    /// Functions enabled for Phase 4 (`RangeAdjustment`) and Phase 5 (`PerformanceVerification`):
    /// e.g. `["DCV", "ACV", "OHM", "DCI", "ACI"]`.
    pub enabled_functions: Vec<String>,
    /// Optional external shunt resistance (Ohms, e.g. `0.1`) for current points > 1.05 A.
    pub external_shunt_ohms: Option<f64>,
    /// Physical lead/umbilical harness mode (`individual_leads`, `pentahose5_wire`, `hexahose6_wire_guard`).
    #[serde(default)]
    pub cable_harness: CableHarnessMode,
    /// Reference specification interval for 3458A TUR calculations.
    pub ref_spec_interval: CalInterval,
    pub meter_has_opt002: bool,
    /// Output directory for backups, `.jsonl` journals, CSV exports, and PDF reports.
    pub output_dir: PathBuf,
    /// When running against `EndpointConfig::Simulated`, shortens multi-second settling delays
    /// and auto-confirms operator wiring gates when `auto_confirm_gates_in_sim` is set.
    pub sim_fast_settle: bool,
    pub auto_confirm_gates_in_sim: bool,
}

impl Default for RunConfiguration {
    fn default() -> Self {
        Self {
            calibrator_endpoint: EndpointConfig::default_calibrator_visa(),
            meter_endpoint: EndpointConfig::default_meter_3458a_visa(),
            serial_override: None,
            ambient_temp_c: 23.0,
            nplc: 10.0,
            readings_per_point: 10,
            perform_adjustment: false,
            allow_hv_above_100v: false,
            artifact_10v_pos: 10.000_000,
            artifact_10v_neg: -10.000_000,
            artifact_10k_ohm: 10_000.000,
            artifact_1_ohm: 1.000_000,
            enabled_functions: vec!["DCV".to_string()],
            external_shunt_ohms: None,
            cable_harness: CableHarnessMode::IndividualLeads,
            ref_spec_interval: CalInterval::Days90,
            meter_has_opt002: false,
            output_dir: PathBuf::from("reports"),
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: false,
        }
    }
}

/// Interactive operator confirmation prompt emitted whenever physical leads must change,
/// `3458A ACAL` is recommended, or `CAL_STORE` is about to commit new constants.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum OperatorGate {
    /// Physical test-lead reconfiguration required before energizing the next function group.
    WiringChange {
        group: WiringGroup,
        title: String,
        instructions: String,
    },
    /// HP 3458A internal temperature drifted >= 1.0 C from last `ACAL`.
    AcalRecommended {
        current_temp_c: f64,
        last_acal_temp_c: Option<f64>,
    },
    /// Review `CAL_RPT? CHECK` / `CAL_SHIFT?` output shifts before `CAL_STORE` overwrites `PREVIOUS`
    /// and resets `TW1..TW60` range constants to `1.0`.
    ConfirmCalStore { shift_report: String },
}

/// Operator response to a pending [`OperatorGate`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum GateDecision {
    Proceed,
    /// Confirms leads AND updates the running campaign's [`CableHarnessMode`] on the fly.
    ProceedWithHarness(CableHarnessMode),
    /// Used on `AcalRecommended` to run `ACAL ALL` first and then proceed.
    RunAcalThenProceed,
    SkipStep,
    AbortToStandby,
}

/// Measurement stage of a single streaming sample (`Pre` adjustment/verification vs `Post` adjustment).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SampleStage {
    Settling,
    Pre,
    Post,
}

/// Real-time individual reading emitted immediately after each `TARM SGL` completes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveSampleEvent {
    pub point_label: String,
    pub function: String,
    pub stage: SampleStage,
    pub sample_index: usize,
    pub target_samples: usize,
    pub elapsed_secs: f64,
    pub nominal: f64,
    pub raw_reading: f64,
    pub error_ppm: f64,
    pub spec_ppm: f64,
    pub tur: Option<f64>,
    pub meter_temp_c: Option<f64>,
}

/// Completed Pre/Post (or Verification-only) point record for the Results Matrix and PDF Certificate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RangePointResult {
    pub index: usize,
    pub completed_at: DateTime<Utc>,
    pub phase: CalibrationPhase,
    pub function: String,
    pub range_token: String,
    pub point_label: String,
    pub nominal: f64,
    pub unit: String,
    pub freq_hz: f64,
    pub spec_ppm: f64,
    pub ref_uncert_ppm: Option<f64>,
    pub tur: Option<f64>,
    pub pre_stats: SampleBurstStats,
    pub post_stats: Option<SampleBurstStats>,
    pub applied_adjustment: Option<f64>,
    pub pre_grade: SpecGrade,
    pub post_grade: Option<SpecGrade>,
    pub pct_of_spec_pre: f64,
    pub pct_of_spec_post: Option<f64>,
    pub notes: String,
}

impl RangePointResult {
    pub fn effective_grade(&self) -> SpecGrade {
        self.post_grade.unwrap_or(self.pre_grade)
    }

    pub fn effective_ppm(&self) -> f64 {
        self.post_stats
            .as_ref()
            .map(|s| s.mean_ppm)
            .unwrap_or(self.pre_stats.mean_ppm)
    }

    pub fn effective_pct_of_spec(&self) -> f64 {
        self.pct_of_spec_post.unwrap_or(self.pct_of_spec_pre)
    }
}

/// Logical grouping of a 5700/5720A calibration constant for Vault filtering and plotting.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ConstantCategory {
    Mainframe,
    RangeTweakTw,
    ExternalArtifactRef,
    Wideband,
    Boost5725A,
}

/// One row of a side-by-side calibration constant comparison in the Cal Data Vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConstantDiffRow {
    pub id: Option<u16>,
    pub name: String,
    pub category: ConstantCategory,
    pub left_value: Option<f64>,
    pub right_value: Option<f64>,
    pub abs_delta: Option<f64>,
    pub ppm_delta: Option<f64>,
    pub changed: bool,
}

/// Complete comparison result between two constant sets (e.g. `Active EEPROM` vs `PREVIOUS`,
/// `Active` vs `ROM Default`, or `Backup A` vs `Backup B`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultComparison {
    pub left_label: String,
    pub right_label: String,
    pub total_compared: usize,
    pub changed_count: usize,
    pub rows: Vec<ConstantDiffRow>,
}

/// Summary returned after a guarded `WIZARD` + `SETCCO` restore operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreSummary {
    pub pre_restore_backup_path: PathBuf,
    pub constants_inspected: usize,
    pub constants_written: usize,
    pub constants_verified: usize,
    pub wizard_relocked: bool,
}

/// Simulation impairment knobs adjustable live from the GUI when running on `Simulated`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SimKnobs {
    pub fast_settle: bool,
    pub cal_switch_enabled: bool,
    pub ambient_temp_c: f64,
    pub inject_linear_drift_ppm_per_read: f64,
    pub inject_outlier_every_n: Option<usize>,
}

impl Default for SimKnobs {
    fn default() -> Self {
        Self {
            fast_settle: true,
            cal_switch_enabled: true,
            ambient_temp_c: 23.0,
            inject_linear_drift_ppm_per_read: 0.0,
            inject_outlier_every_n: None,
        }
    }
}

/// Commands sent from the `egui` UI thread (or headless integration tests) to the Engine worker.
#[derive(Debug, Clone)]
pub enum EngineCommand {
    /// Scan Host VISA resources (`?*::INSTR`).
    ScanVisaResources,
    /// Connect and run non-invasive identification + status poll on both endpoints.
    ConnectAndPoll { config: RunConfiguration },
    /// Safely place calibrator in `STBY`, return 3458A to `TARM AUTO`, send IEEE-488 `GTL`
    /// (Go-To-Local) to unlock physical front panels, and close pooled gateway handles.
    DisconnectBench { config: RunConfiguration },
    /// Immediately send `STBY` to the calibrator and abort any active sequence.
    EmergencyStandby,
    /// Run a single phase or an ordered multi-phase campaign.
    StartCampaign {
        config: RunConfiguration,
        phases: Vec<CalibrationPhase>,
    },
    /// Respond to a pending `OperatorGate` modal.
    ResolveGate { decision: GateDecision },
    /// Issue a safe `WriteGateMode::ReadOnly` query from the GPIB Console (`target_is_meter`: false=5700, true=3458A).
    ManualReadOnlyQuery {
        config: RunConfiguration,
        target_is_meter: bool,
        query: String,
    },
    /// Issue a safe `WriteGateMode::ReadOnly` query directly to an explicit endpoint (e.g. a configured
    /// `3458aStudy` slot or ad-hoc gateway/PAD from the GPIB Bus Monitor console).
    ManualEndpointQuery {
        endpoint: EndpointConfig,
        label: String,
        is_3458a: bool,
        query: String,
    },
    /// Enable or disable `.jsonl` bus journaling on disk.
    SetJournalPath { path: Option<PathBuf> },
    /// Capture a SHA-256-verified 5700/5720/5730A backup to `output_dir`.
    CaptureCalibratorBackup { config: RunConfiguration },
    /// Capture a 3458A `CAL?` + optional 2 KB `U132` `MREAD` NVRAM backup to `output_dir`.
    CaptureMeter3458ABackup {
        config: RunConfiguration,
        include_u132_nvram: bool,
    },
    /// Reset `TW1..TW60` range constants to `1.0` via `FORMAT RNG` (captures backup first).
    ResetRangeConstants { config: RunConfiguration },
    /// Restore constants from a `.cal5700.json` manifest via guarded `WIZARD` + `SETCCO`.
    RestoreCalibratorBackup {
        config: RunConfiguration,
        backup_path: PathBuf,
        range_tweaks_only: bool,
        force_cross_serial: bool,
    },
    /// Compare a saved `.cal5700.json` backup against another file (or against ROM defaults when `right_path` is `None`).
    DiffBackups {
        left_path: PathBuf,
        right_path: Option<PathBuf>,
    },
    /// Generate a Landscape A4 PDF calibration/verification certificate on the worker thread.
    GeneratePdfReport {
        results: Vec<RangePointResult>,
        config: RunConfiguration,
        calibrator_id: String,
        meter_id: String,
        output_path: PathBuf,
    },
    /// Export completed `RangePointResult` records to CSV and JSON files.
    ExportCsvJson {
        results: Vec<RangePointResult>,
        csv_path: PathBuf,
        json_path: PathBuf,
    },
    /// Update `SimBench` knobs live during simulated runs.
    UpdateSimKnobs { knobs: SimKnobs },
    /// Reload saved `CAL? 72` monitor checkpoint and CSV histories from `log_dir`, optionally
    /// auto-resuming scheduled monitoring if active prior to app restart / OS patching.
    LoadOrResumeCal72Session {
        log_dir: PathBuf,
        allow_auto_resume: bool,
    },
    /// Start or resume continuous multi-3458A `CAL? 72` / `U180` drift monitoring.
    StartCal72Monitor {
        config: Cal72MonitorConfig,
        capture_immediately: bool,
    },
    /// Stop continuous `CAL? 72` monitoring, unlock front panels (`GTL`), and mark checkpoint inactive.
    StopCal72Monitor,
    /// Execute a single immediate `CAL? 72` capture cycle across enabled 3458A slots.
    TriggerCal72PollNow { config: Cal72MonitorConfig },
    /// Import an external CSV/DSV/TSV/LOG 3458A file (e.g. Ian Johnston WinGPIB, `tin-/3458a_diag`,
    /// xDevs X18, Python, or TestController) into `slot_index` to analyze or start a live session.
    ImportExternalCal72Log {
        config: Cal72MonitorConfig,
        slot_index: usize,
        external_path: PathBuf,
        format: crate::cal72_monitor::ExternalLogFormat,
        merge_with_existing: bool,
        start_session_after_import: bool,
    },
    /// Archive and reset the tracked CSV baseline for `slot_index`.
    ArchiveAndResetCal72Slot {
        config: Cal72MonitorConfig,
        slot_index: usize,
    },
    /// Archive all existing slot CSV logs into a timestamped `archive_<UTC>/` subfolder,
    /// clear baselines to a fresh Day-0 session, and optionally start polling immediately.
    ArchiveAndResetAllCal72 {
        config: Cal72MonitorConfig,
        start_immediately: bool,
    },
    /// Shut down the worker thread cleanly.
    Shutdown,
}

/// Asynchronous telemetry, progress, and result events streamed from the Engine worker to the UI.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    VisaResourcesDiscovered(Result<Vec<cal5700_transport::DiscoveredResource>, String>),
    Bus(BusEvent),
    Log {
        timestamp: DateTime<Utc>,
        level: LogLevel,
        message: String,
    },
    CalibratorState(CalibratorLiveState),
    MeterState(Meter3458ALiveState),
    BenchDisconnected,
    PhaseStatus {
        phase: Option<CalibrationPhase>,
        step_title: String,
        progress_0_to_1: f32,
        running: bool,
    },
    SettlingCountdown {
        point_label: String,
        remaining_secs: f64,
        total_secs: f64,
    },
    GatePending(OperatorGate),
    LiveSample(LiveSampleEvent),
    PointCompleted(RangePointResult),
    ManualQueryReply {
        target: String,
        query: String,
        reply: Result<String, String>,
    },
    CalibratorBackupSaved {
        path: PathBuf,
        manifest: CalibratorBackupManifest,
        active_vs_prev_diff: VaultComparison,
        active_vs_default_diff: VaultComparison,
    },
    MeterBackupSaved {
        json_path: PathBuf,
        nvram_bin_path: Option<PathBuf>,
        backup: Meter3458ABackup,
    },
    RestoreCompleted(RestoreSummary),
    VaultDiffReady(VaultComparison),
    ReportGenerated {
        path: PathBuf,
    },
    ExportCompleted {
        csv_path: PathBuf,
        json_path: PathBuf,
    },
    CampaignFinished {
        aborted: bool,
        summary: String,
    },
    Cal72SessionLoaded {
        config: Option<Cal72MonitorConfig>,
        active: bool,
        next_due_utc: Option<DateTime<Utc>>,
        slot_data: Vec<(String, PathBuf, Vec<Cal72Sample>, Cal72SlotAnalysis)>,
    },
    Cal72SlotUpdated {
        slot_id: String,
        csv_path: PathBuf,
        samples: Vec<Cal72Sample>,
        analysis: Cal72SlotAnalysis,
    },
    Cal72Status {
        active: bool,
        polling_now: bool,
        status_text: String,
        last_cycle_utc: Option<DateTime<Utc>>,
        next_due_utc: Option<DateTime<Utc>>,
    },
    Error {
        context: String,
        message: String,
    },
}

/// Asynchronous handle linking `cal5700-gui` (or headless test harnesses) to the background engine thread.
#[derive(Clone)]
pub struct EngineChannels {
    pub cmd_tx: crossbeam_channel::Sender<EngineCommand>,
    pub event_rx: crossbeam_channel::Receiver<EngineEvent>,
    pub emergency_stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl EngineChannels {
    /// Blocking receive with timeout; returns `Ok(Some(ev))` on event, `Ok(None)` on timeout,
    /// or `Err` when the engine event channel has disconnected.
    pub fn recv_event_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Option<EngineEvent>, &'static str> {
        match self.event_rx.recv_timeout(timeout) {
            Ok(ev) => Ok(Some(ev)),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => Ok(None),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Err("engine event channel disconnected")
            }
        }
    }
    /// Creates an in-memory inert loopback pair (useful for UI `--smoke` rendering tests).
    pub fn dummy() -> (
        Self,
        crossbeam_channel::Receiver<EngineCommand>,
        crossbeam_channel::Sender<EngineEvent>,
    ) {
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (ev_tx, event_rx) = crossbeam_channel::unbounded();
        let emergency_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        (
            Self {
                cmd_tx,
                event_rx,
                emergency_stop,
            },
            cmd_rx,
            ev_tx,
        )
    }

    /// Triggers the atomic emergency stop flag AND enqueues `EngineCommand::EmergencyStandby`.
    pub fn trigger_emergency_standby(&self) {
        self.emergency_stop
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.cmd_tx.send(EngineCommand::EmergencyStandby);
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Success,
    Warn,
    Error,
}

/// Convenient helper describing a `CalFunction` label.
pub fn function_code_str(func: CalFunction) -> &'static str {
    match func {
        CalFunction::DcVolts => "DCV",
        CalFunction::AcVolts => "ACV",
        CalFunction::DcCurrent => "DCI",
        CalFunction::AcCurrent => "ACI",
        CalFunction::Resistance2W | CalFunction::Resistance4W => "OHM",
        CalFunction::WidebandAc => "WB",
    }
}

/// Model display name helper.
pub fn model_display_str(model: CalibratorModel) -> &'static str {
    match model {
        CalibratorModel::Fluke5700A => "Fluke 5700A",
        CalibratorModel::Fluke5720A => "Fluke 5720A",
        CalibratorModel::Fluke5730A => "Fluke 5730A",
    }
}
