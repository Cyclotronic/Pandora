//! Shared command, telemetry event, result, and vault diff contracts between
//! `cal5700-core` (`engine`, `vault`, `report`) and `cal5700-gui`.

use crate::{
    cal72_monitor::{Cal72MonitorConfig, Cal72Sample, Cal72SlotAnalysis},
    manual_specs::{CalInterval, Meter3458ARefTier},
    CableHarnessMode, CalibrationPhase, CalibratorBackupManifest, OperationMode, SampleBurstStats,
    SpecGrade, WiringGroup,
};
use cal5700_instruments::{
    hp3458a::Meter3458ABackup, CalFunction, CalibratorLiveState, CalibratorModel,
    Meter3458ALiveState, MeterOcompMode,
};
use cal5700_transport::{BusEvent, EndpointConfig};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_io_timeout_secs() -> u64 {
    12
}

fn default_ocomp_delay_secs() -> f64 {
    0.2
}

/// External standards & transfer setup uncertainties used in `OperationMode::ExtendedCalibration`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtendedStandardsConfig {
    /// Use Fluke 752A Reference Divider (`10:1` at 100 V, `100:1` at 1000 V) + 3458A / null-meter for HV DCV.
    pub use_752a_hv_dcv: bool,
    /// Combined reference uncertainty (ppm) of `752A` + `10 V` standard on 100 V / 1000 V DCV.
    pub dcv_752a_uncert_ppm: f64,
    /// Use Fluke 5790A AC Measurement Standard for ACV verification (enables up to `1000 V` ACV).
    pub use_5790a_acv: bool,
    /// Reference transfer uncertainty (ppm) of `5790A` at midband ACV (1 kHz).
    pub acv_5790a_uncert_ppm: f64,
    /// Use characterized fixed standard resistors / current shunts (`A40B` / `742A`) for DCI & ACI.
    pub use_fixed_current_shunts: bool,
    /// Shunt resistance (Ohms) for high-current ranges (`> 1 A` / `5725A`).
    pub high_current_shunt_ohms: f64,
    /// Reference uncertainty (ppm) of the fixed current standard / shunt.
    pub current_shunt_uncert_ppm: f64,
}

impl Default for ExtendedStandardsConfig {
    fn default() -> Self {
        Self {
            use_752a_hv_dcv: true,
            dcv_752a_uncert_ppm: 0.8,
            use_5790a_acv: true,
            acv_5790a_uncert_ppm: 24.0,
            use_fixed_current_shunts: true,
            high_current_shunt_ohms: 0.1,
            current_shunt_uncert_ppm: 15.0,
        }
    }
}

/// Parameters for `OperationMode::ArtifactAdjustment3458A` (`CAL 0`, `CAL <10V>`, `CAL <10k>`, `CALSTR`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact3458AConfig {
    pub cal_zero_front: bool,
    pub cal_zero_rear: bool,
    pub cal_10v_enabled: bool,
    pub exact_10v: f64,
    pub cal_10k_enabled: bool,
    pub exact_10k_ohm: f64,
    pub run_acal_all_after: bool,
    pub security_code: String,
    pub calstr_stamp: String,
}

impl Default for Artifact3458AConfig {
    fn default() -> Self {
        Self {
            cal_zero_front: true,
            cal_zero_rear: false,
            cal_10v_enabled: true,
            exact_10v: 10.000_000,
            cal_10k_enabled: true,
            exact_10k_ohm: 10_000.000,
            run_acal_all_after: true,
            security_code: "3458".to_string(),
            calstr_stamp: String::new(),
        }
    }
}

/// Bench connection & calibration procedure configuration sent from the UI to the engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfiguration {
    pub calibrator_endpoint: EndpointConfig,
    pub meter_endpoint: EndpointConfig,
    #[serde(default)]
    pub operation_mode: OperationMode,
    #[serde(default = "default_io_timeout_secs")]
    pub io_timeout_secs: u64,
    pub serial_override: Option<String>,
    pub ambient_temp_c: f64,
    pub nplc: f64,
    pub readings_per_point: usize,
    /// Number of initial readings rejected at each test point to discard thermal/dielectric soak transients.
    #[serde(default)]
    pub discard_first_readings: usize,
    /// When `false`, Range Adjustment runs in As-Found (Read-Only) mode without storing constants.
    pub perform_adjustment: bool,
    /// Explicit operator authorization to source > 100 V (`220 V`, `750 V`, `1000 V` points).
    pub allow_hv_above_100v: bool,
    /// True calibrated values of the external artifacts used in 57xx Artifact Adjustment (`732B`, `742A-10k`, `742A-1`).
    pub artifact_10v_pos: f64,
    pub artifact_10v_neg: f64,
    pub artifact_10k_ohm: f64,
    pub artifact_1_ohm: f64,
    #[serde(default)]
    pub extended_standards: ExtendedStandardsConfig,
    #[serde(default)]
    pub artifact_3458a: Artifact3458AConfig,
    /// Functions enabled for Range Adjustment and Performance Verification:
    /// e.g. `["DCV", "ACV", "OHM", "DCI", "ACI"]`.
    pub enabled_functions: Vec<String>,
    /// Optional external shunt resistance (Ohms, e.g. `0.1`) for current points > 1.05 A.
    pub external_shunt_ohms: Option<f64>,
    /// Physical lead/harness mode (`individual_leads`, `pentahose5_wire`, `hexahose6_wire_guard`).
    #[serde(default)]
    pub cable_harness: CableHarnessMode,
    /// Reference specification interval for 3458A TUR calculations.
    pub ref_spec_interval: CalInterval,
    pub meter_has_opt002: bool,
    /// 3458A A9 reference stability tier (`Standard` 8 ppm/yr, `Opt002` 4 ppm/yr, or `Hfl` 2 ppm/yr).
    #[serde(default)]
    pub meter_ref_tier: Meter3458ARefTier,
    /// 3458A offset-compensated ohms (`OCOMP`) mode and settling `DELAY` (seconds).
    #[serde(default)]
    pub meter_ocomp_mode: MeterOcompMode,
    #[serde(default = "default_ocomp_delay_secs")]
    pub meter_ocomp_delay_secs: f64,
    /// Output directory for backups, `.jsonl` journals, debug `.log` files, CSV exports, and PDF reports.
    pub output_dir: PathBuf,
    /// When running against `EndpointConfig::Simulated`, shortens multi-second settling delays
    /// and auto-confirms operator connection gates when `auto_confirm_gates_in_sim` is set.
    pub sim_fast_settle: bool,
    pub auto_confirm_gates_in_sim: bool,
}

impl Default for RunConfiguration {
    fn default() -> Self {
        Self {
            calibrator_endpoint: EndpointConfig::default_calibrator_visa(),
            meter_endpoint: EndpointConfig::default_meter_3458a_visa(),
            operation_mode: OperationMode::BasicCalibration,
            io_timeout_secs: default_io_timeout_secs(),
            serial_override: None,
            ambient_temp_c: 23.0,
            nplc: 10.0,
            readings_per_point: 10,
            discard_first_readings: 0,
            perform_adjustment: false,
            allow_hv_above_100v: false,
            artifact_10v_pos: 10.000_000,
            artifact_10v_neg: -10.000_000,
            artifact_10k_ohm: 10_000.000,
            artifact_1_ohm: 1.000_000,
            extended_standards: ExtendedStandardsConfig::default(),
            artifact_3458a: Artifact3458AConfig::default(),
            enabled_functions: vec!["DCV".to_string()],
            external_shunt_ohms: None,
            cable_harness: CableHarnessMode::IndividualLeads,
            ref_spec_interval: CalInterval::Days90,
            meter_has_opt002: false,
            meter_ref_tier: Meter3458ARefTier::Standard,
            meter_ocomp_mode: MeterOcompMode::OnUpTo100k,
            meter_ocomp_delay_secs: default_ocomp_delay_secs(),
            output_dir: PathBuf::from("reports"),
            sim_fast_settle: true,
            auto_confirm_gates_in_sim: false,
        }
    }
}

impl RunConfiguration {
    pub fn io_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.io_timeout_secs.clamp(3, 120))
    }

    pub fn effective_meter_ref_tier(&self) -> Meter3458ARefTier {
        if self.meter_ref_tier == Meter3458ARefTier::Standard && self.meter_has_opt002 {
            Meter3458ARefTier::Opt002
        } else {
            self.meter_ref_tier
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
    /// Nominal test point target (e.g. `1900.0` Ω for the `1.9 kΩ` resistance step); falls back to `nominal`.
    #[serde(default)]
    pub nominal_setpoint: Option<f64>,
    /// Actual UUT output value (`OUT?` true resistance on Ohms, or programmed output on V/A).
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
    #[serde(default)]
    pub spec_source: String,
    #[serde(default)]
    pub skipped_reason: Option<String>,
}

fn format_si_nominal(val: f64, unit: &str, ascii_units: bool) -> String {
    let abs = val.abs();
    let ohm = if ascii_units { "Ohm" } else { "Ω" };
    let u_up = unit.trim().to_ascii_uppercase();
    let (scale, prefix, base_u) = if u_up == "OHM" || u_up == "Ω" {
        if abs >= 1e6 {
            (1e6, "M", ohm)
        } else if abs >= 1e3 {
            (1e3, "k", ohm)
        } else {
            (1.0, "", ohm)
        }
    } else if u_up == "A" {
        if abs < 1e-3 && abs > 0.0 {
            (1e-6, if ascii_units { "u" } else { "µ" }, "A")
        } else if abs < 1.0 && abs > 0.0 {
            (1e-3, "m", "A")
        } else {
            (1.0, "", "A")
        }
    } else if abs < 1.0 && abs > 0.0 {
        (1e-3, "m", "V")
    } else {
        (1.0, "", "V")
    };
    let scaled = val / scale;
    let rounded = (scaled * 1e6).round() / 1e6;
    let mut s = format!("{rounded:.4}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    format!("{s} {prefix}{base_u}")
}

fn format_freq_compact(freq_hz: f64) -> String {
    if freq_hz >= 1e6 {
        let m = freq_hz / 1e6;
        if (m - m.round()).abs() < 1e-6 {
            format!("{:.0} MHz", m)
        } else {
            format!("{m:.2} MHz")
        }
    } else if freq_hz >= 1e3 {
        let k = freq_hz / 1e3;
        if (k - k.round()).abs() < 1e-6 {
            format!("{:.0} kHz", k)
        } else {
            format!("{k:.2} kHz")
        }
    } else {
        format!("{freq_hz:.0} Hz")
    }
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

    /// Standard metrology function name (`Resistance`, `DC Voltage`, `AC Voltage`, `DC Current`, `AC Current`).
    pub fn human_function_name(&self) -> &'static str {
        match self.function.trim().to_ascii_uppercase().as_str() {
            "DCV" => "DC Voltage",
            "ACV" => "AC Voltage",
            "OHM" | "OHMF" | "RES4W" | "RES2W" => "Resistance",
            "DCI" => "DC Current",
            "ACI" => "AC Current",
            _ => "Measurement",
        }
    }

    /// Clean nominal test point label (e.g. `1.9 kΩ`, `100 MΩ`, `10 V`, `200 mV @ 1 kHz`).
    pub fn clean_test_point(&self, ascii_units: bool) -> String {
        let target = self.nominal_setpoint.unwrap_or(self.nominal);
        let base = format_si_nominal(target, &self.unit, ascii_units);
        if self.freq_hz > 0.0 {
            format!("{base} @ {}", format_freq_compact(self.freq_hz))
        } else if self.point_label.contains("Locked") {
            format!("{base} ({})", self.range_token)
        } else {
            base
        }
    }

    /// Formats `(uut_output, standard_reading)` in identical SI prefix & 7.5/8.5-digit precision
    /// so UUT actual output and DMM standard reading compare directly digit-for-digit.
    pub fn format_uut_and_standard(
        &self,
        stats: &SampleBurstStats,
        ascii_units: bool,
    ) -> (String, String) {
        let uut_nom = if stats.nominal.is_finite() && stats.nominal != 0.0 {
            stats.nominal
        } else {
            self.nominal
        };
        let ref_abs = uut_nom.abs().max(stats.mean.abs());
        let ohm = if ascii_units { "Ohm" } else { "Ω" };
        let u_up = self.unit.trim().to_ascii_uppercase();
        let (scale, u_lbl, decimals, signed) = if u_up == "OHM" || u_up == "Ω" {
            if ref_abs >= 1e6 {
                let dec = if ref_abs >= 50e6 { 5 } else { 6 };
                (1e6, format!("M{ohm}"), dec, false)
            } else if ref_abs >= 1e3 {
                let dec = if ref_abs >= 50e3 { 5 } else { 6 };
                (1e3, format!("k{ohm}"), dec, false)
            } else if ref_abs >= 50.0 {
                (1.0, ohm.to_string(), 5, false)
            } else {
                (1.0, ohm.to_string(), 7, false)
            }
        } else if u_up == "A" {
            let is_dc = self.freq_hz <= 0.0;
            if ref_abs < 1e-3 && ref_abs > 0.0 {
                let mu = if ascii_units { "uA" } else { "µA" };
                (1e-6, mu.to_string(), 4, is_dc)
            } else if ref_abs < 1.0 && ref_abs > 0.0 {
                (1e-3, "mA".to_string(), 5, is_dc)
            } else {
                (1.0, "A".to_string(), 7, is_dc)
            }
        } else {
            let is_dc = self.freq_hz <= 0.0;
            if ref_abs < 1.0 && ref_abs > 0.0 {
                (1e-3, "mV".to_string(), 5, is_dc)
            } else if ref_abs >= 500.0 {
                (1.0, "V".to_string(), 4, is_dc)
            } else if ref_abs >= 50.0 {
                (1.0, "V".to_string(), 5, is_dc)
            } else {
                (1.0, "V".to_string(), 7, is_dc)
            }
        };

        let uut_s = uut_nom / scale;
        let std_s = stats.mean / scale;
        if signed {
            (
                format!("{uut_s:+.decimals$} {u_lbl}"),
                format!("{std_s:+.decimals$} {u_lbl}"),
            )
        } else {
            (
                format!("{uut_s:.decimals$} {u_lbl}"),
                format!("{std_s:.decimals$} {u_lbl}"),
            )
        }
    }

    /// Expanded ($k=2$, 95%) measurement uncertainty in ppm combining the reference DMM/standard
    /// specification uncertainty and Type A repeatability of the mean.
    pub fn measurement_uncert_ppm(&self, stats: &SampleBurstStats) -> Option<f64> {
        if let Some(u) = stats.full_meas_uncert_ppm {
            return Some(u);
        }
        let u_a = stats.expanded_u_k2_ppm;
        match self.ref_uncert_ppm {
            Some(u_ref) if u_ref.is_finite() && u_ref >= 0.0 => {
                Some((u_ref * u_ref + u_a * u_a).sqrt())
            }
            _ => (stats.readings.len() >= 2).then_some(u_a),
        }
    }

    /// RSS-combined Total Uncertainty (`sqrt(UUT_Spec^2 + DMM_Meas_Uncert^2)`) in ppm,
    /// used as the expanded conformance limit (`|En| <= 1.0`) for pass/fail grading.
    pub fn total_uncertainty_ppm(&self, stats: &SampleBurstStats) -> f64 {
        let u_uut = self.spec_ppm.abs();
        match self.measurement_uncert_ppm(stats) {
            Some(u_dmm) if u_dmm.is_finite() && u_dmm > 0.0 => u_uut.hypot(u_dmm),
            _ => u_uut,
        }
    }

    /// Relative deviation expressed as signed percentage of UUT specification (`mean_ppm / spec_ppm * 100%`).
    pub fn stage_pct_of_uut_spec(&self, stats: &SampleBurstStats) -> f64 {
        let denom = self.spec_ppm.abs().max(1e-9);
        (stats.mean_ppm / denom) * 100.0
    }

    pub fn stage_pct_of_total_uncert(&self, stats: &SampleBurstStats) -> f64 {
        let tot = self.total_uncertainty_ppm(stats).max(1e-9);
        (stats.mean_ppm / tot) * 100.0
    }

    /// Quality grade evaluated against RSS Total Uncertainty (`<=30% Good`, `<=60% Pass`, `<=100% Weak`).
    pub fn stage_verdict(&self, stats: &SampleBurstStats) -> crate::ConformanceVerdict {
        if self.skipped_reason.is_some() {
            return crate::ConformanceVerdict::NotTested;
        }
        let err = stats.mean_ppm.abs();
        let spec = self.spec_ppm.abs();
        if let Some(u) = self.measurement_uncert_ppm(stats) {
            if u >= spec {
                if err <= spec.hypot(u) {
                    crate::ConformanceVerdict::IndeterminateLowTur
                } else {
                    crate::ConformanceVerdict::Fail
                }
            } else if err <= spec - u {
                crate::ConformanceVerdict::Pass
            } else if err <= spec {
                crate::ConformanceVerdict::ConditionalPass
            } else if err <= spec + u {
                crate::ConformanceVerdict::ConditionalFail
            } else {
                crate::ConformanceVerdict::Fail
            }
        } else {
            if err <= spec {
                crate::ConformanceVerdict::IndeterminateLowTur
            } else {
                crate::ConformanceVerdict::Fail
            }
        }
    }

    pub fn stage_grade_by_total_uncert(&self, stats: &SampleBurstStats) -> SpecGrade {
        SpecGrade::from_pct_of_spec(self.stage_pct_of_total_uncert(stats))
    }

    /// TUR (`UUT Spec / DMM Measurement Uncertainty`) for the given stage.
    pub fn stage_tur(&self, stats: &SampleBurstStats) -> Option<f64> {
        let u_meas = self.measurement_uncert_ppm(stats)?;
        crate::manual_specs::compute_tur(self.spec_ppm, u_meas)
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
    #[serde(default)]
    pub applied_constants: Vec<String>,
    #[serde(default)]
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
    /// Respond to a pending `OperatorGate` modal matched by its monotonic `gate_id`.
    ResolveGate {
        gate_id: u64,
        decision: GateDecision,
    },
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
    GatePending {
        gate_id: u64,
        gate: OperatorGate,
    },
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
        additional_paths: Vec<PathBuf>,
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
