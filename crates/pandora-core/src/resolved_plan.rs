//! Immutable resolved test plan captured at campaign start (`DESIGN.md` Section 5.2).
//!
//! Before a campaign executes its first instrument command, the engine resolves the effective
//! test points, ranges, metrology settings, and safety/parameter limits into a single immutable
//! [`ResolvedTestPlan`] sealed with a canonical SHA-256 digest (`plan_sha256`).
//!
//! Privacy invariant: a resolved plan holds model/family labels, points, ranges, settings, and
//! limits only. It never stores serial numbers, VISA/IP addresses, host/user names, or
//! calibration passcodes/security codes.

use crate::datron_specs::{generate_datron_verification_table_for_profile, DatronSpecInterval};
use crate::manual_specs::{
    self, CalInterval, ManualVerificationRow, Meter3458ARefTier, VerificationPointProfile,
};
use crate::protocol::{
    backfill_missing_custom_point_functions, default_editable_points_for_datron_profile,
    default_point_retries, default_soak_delay_secs_for_point, fluke_5790a_alternate_acv_points,
    fluke_5790a_granular_aci_points, fluke_5790a_granular_acv_points, point_id_for,
    CalibratorFamily, CaptureStageMode, CurrentPostChoice, EditableTestPoint, InstrumentRoles,
    Meter5790ADfiltMode, Meter5790AInputChoice, PointDetectorChoice, RunConfiguration,
    MAX_POINT_RETRIES,
};
use crate::{CableHarnessMode, CalibrationPhase, OperationMode};
use chrono::{DateTime, Utc};
use pandora_instruments::{
    datron4708::DatronResistanceRangeBase, DatronModel, Fluke5790Model, MeterOcompMode,
};
use pandora_transport::gate::{
    HP3458A_MAX_DIRECT_AMPS, HP3458A_MAX_PEAK_VOLTS, HP3458A_MAX_VOLT_HZ,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Minimum allowed NPLC setting enforced by the engine.
pub const PLAN_NPLC_MIN: f64 = 0.001;
/// Maximum allowed NPLC setting enforced by the engine.
pub const PLAN_NPLC_MAX: f64 = 1000.0;
/// Minimum allowed soak delay (seconds).
pub const PLAN_SOAK_MIN_SECS: f64 = 0.0;
/// Maximum allowed soak delay (seconds).
pub const PLAN_SOAK_MAX_SECS: f64 = 600.0;
/// Minimum allowed I/O timeout (milliseconds).
pub const PLAN_IO_TIMEOUT_MIN_MS: u32 = 1_000;
/// High-voltage safety interlock threshold (volts).
pub const PLAN_HV_INTERLOCK_THRESHOLD_V: f64 = 42.0;
/// Maximum external current-shunt burden voltage allowed on the HP 3458A input (volts).
pub const PLAN_MAX_SHUNT_BURDEN_VOLTS: f64 = 10.0;

/// One fully resolved step (measurement point or explicit operator `GATE` row) in a run plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedTestPoint {
    /// 0-based execution order within this resolved plan.
    pub step_index: usize,
    /// Campaign phase that owns this step (`RangeAdjustment` or `PerformanceVerification`).
    pub phase: CalibrationPhase,
    /// Stable point identity (`point_id_for(...)` for measurement points; `GATE_<step_index>` for gates).
    pub point_id: String,
    /// `true` when this step is a standalone explicit operator `GATE` row.
    #[serde(default)]
    pub is_gate: bool,
    /// Normalized uppercase function code (`DCV`, `ACV`, `OHM`, `OHM2W`, `DCI`, `ACI`, `WB`, `GATE`).
    pub function: String,
    /// Calibrator range token (`R10V`, `R11V`, `10V`, `R8`, etc.).
    pub range_token: String,
    /// Planned nominal setpoint in dimensional units (`0.0` for zero checks or gates).
    pub nominal: f64,
    /// Dimensional unit (`V`, `A`, `OHM`, or empty for gates).
    pub unit: String,
    /// Planned frequency in Hz (`0.0` for DC/OHM/gates).
    #[serde(default)]
    pub freq_hz: f64,
    /// Optional range-lock pre-step value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_lock_from: Option<f64>,
    /// Resolved reference detector route (`HP 3458A`, `Fluke 5790A`, `Fluke 5790B`, or `None` for gates).
    pub detector: String,
    /// Optional fixed DMM range override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmm_range: Option<f64>,
    /// Effective clamped NPLC for this point.
    pub effective_nplc: f64,
    /// Effective total readings taken at this point (`>= 1`, or `0` for gates).
    pub effective_samples: usize,
    /// Effective initial readings rejected at this point (`< effective_samples`).
    pub effective_reject: usize,
    /// Effective thermal/dielectric soak delay in seconds before sampling begins.
    pub effective_soak_secs: f64,
    /// Effective bounded read-retry limit (`0..=MAX_POINT_RETRIES`).
    pub max_retries: usize,
    /// Resolved UUT specification limit in ppm (if applicable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_limit_ppm: Option<f64>,
    /// Resolved reference uncertainty override in ppm (per-point or global, if configured).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_uncert_override_ppm: Option<f64>,
    /// Whether this point exceeds the `> 100 V` high-voltage safety interlock threshold.
    #[serde(default)]
    pub requires_hv_unlock: bool,
    /// Explicit operator confirmation gate prompt shown in `STBY` before this step (if any).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_before: Option<String>,
    /// Optional parallel trigger targets coordinated on this step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parallel_triggers: Vec<String>,
    /// Optional human-readable point note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Summary of one distinct `(function, range_token)` covered by a [`ResolvedTestPlan`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedRangeSummary {
    pub function: String,
    pub range_token: String,
    pub unit: String,
    pub point_count: usize,
    pub min_nominal: f64,
    pub max_nominal: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frequencies_hz: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detectors: Vec<String>,
    #[serde(default)]
    pub requires_hv_unlock: bool,
}

/// Effective metrology and procedure settings frozen at campaign start.
///
/// Contains no endpoints, serial numbers, passcodes, or host/user identifiers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedRunSettings {
    pub io_timeout_ms: u32,
    pub ambient_temp_c: f64,
    pub nplc: f64,
    pub readings_per_point: usize,
    pub discard_first_readings: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_soak_delay_secs: Option<f64>,
    pub perform_adjustment: bool,
    pub allow_hv_above_100v: bool,
    pub reference_dmm_enabled: bool,
    pub use_5790a_for_acv: bool,
    pub use_5790a_for_aci: bool,
    pub keep_source_alive_5790a: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluke_5790_model: Option<Fluke5790Model>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_5790a_input: Option<Meter5790AInputChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_5790a_hires: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_5790a_dfilt_mode: Option<Meter5790ADfiltMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_5790a_ext_guard: Option<bool>,
    #[serde(default)]
    pub cal_spec_interval: CalInterval,
    pub ref_spec_interval: CalInterval,
    pub meter_ref_tier: Meter3458ARefTier,
    pub meter_ocomp_mode: MeterOcompMode,
    pub meter_ocomp_delay_secs: f64,
    pub meter_3458a_blank_display: bool,
    pub cable_harness: CableHarnessMode,
    pub current_post: CurrentPostChoice,
    pub ext_guard_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_shunt_ohms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a40b_shunt_resistance_override_ohms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_ref_uncert_ppm: Option<f64>,
    pub dont_stop_on_faults: bool,
    pub sim_fast_settle: bool,
    pub auto_confirm_gates_in_sim: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datron_options: Vec<String>,
    pub env_sensor_enabled: bool,
}

/// Active hardware limits, safety interlocks, and parameter bounds enforced for this run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedRunLimits {
    pub hv_interlock_threshold_v: f64,
    pub hv_unlocked: bool,
    pub adjustments_unlocked: bool,
    #[serde(default)]
    pub adjustment_dry_run: bool,
    pub hp3458a_max_direct_amps: f64,
    pub hp3458a_max_peak_volts: f64,
    pub hp3458a_max_volt_hz: f64,
    pub max_shunt_burden_volts: f64,
    pub nplc_min: f64,
    pub nplc_max: f64,
    pub max_point_retries: usize,
    pub io_timeout_min_ms: u32,
    pub soak_delay_min_secs: f64,
    pub soak_delay_max_secs: f64,
}

/// Complete immutable resolved test plan stored alongside each campaign run record
/// (`DESIGN.md` Section 5.2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedTestPlan {
    pub run_id: String,
    pub resolved_at_utc: DateTime<Utc>,
    pub app_version: String,
    pub calibrator_family: CalibratorFamily,
    pub operation_mode: OperationMode,
    pub capture_stage: CaptureStageMode,
    pub phases: Vec<CalibrationPhase>,
    pub point_profile: VerificationPointProfile,
    pub enabled_functions: Vec<String>,
    pub instrument_roles: InstrumentRoles,
    pub points: Vec<ResolvedTestPoint>,
    pub ranges: Vec<ResolvedRangeSummary>,
    pub settings: ResolvedRunSettings,
    pub limits: ResolvedRunLimits,
    /// Canonical SHA-256 hex digest over this plan's fields (excluding `plan_sha256` itself).
    pub plan_sha256: String,
    /// Canonical SHA-256 hex digest over the *physical execution plan only* (setpoints, ranges,
    /// NPLC, soak, samples, safety limits), excluding post-capture evaluation fields
    /// (`spec_limit_ppm`, `ref_uncert_override_ppm`, `cal_spec_interval`, `ref_spec_interval`,
    /// `custom_ref_uncert_ppm`) so live spec profile changes do not invalidate the physical seal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_plan_sha256: Option<String>,
}

#[derive(Serialize)]
struct PlanSealView<'a> {
    run_id: &'a str,
    resolved_at_utc: &'a DateTime<Utc>,
    app_version: &'a str,
    calibrator_family: CalibratorFamily,
    operation_mode: OperationMode,
    capture_stage: CaptureStageMode,
    phases: &'a [CalibrationPhase],
    point_profile: VerificationPointProfile,
    enabled_functions: &'a [String],
    instrument_roles: &'a InstrumentRoles,
    points: &'a [ResolvedTestPoint],
    ranges: &'a [ResolvedRangeSummary],
    settings: &'a ResolvedRunSettings,
    limits: &'a ResolvedRunLimits,
}

#[derive(Serialize)]
struct PhysicalPointSealView<'a> {
    step_index: usize,
    phase: CalibrationPhase,
    point_id: &'a str,
    is_gate: bool,
    function: &'a str,
    range_token: &'a str,
    nominal: f64,
    unit: &'a str,
    freq_hz: f64,
    range_lock_from: Option<f64>,
    detector: &'a str,
    dmm_range: Option<f64>,
    effective_nplc: f64,
    effective_samples: usize,
    effective_reject: usize,
    effective_soak_secs: f64,
    max_retries: usize,
    requires_hv_unlock: bool,
    gate_before: Option<&'a str>,
    parallel_triggers: &'a [String],
}

#[derive(Serialize)]
struct PhysicalSettingsSealView<'a> {
    io_timeout_ms: u32,
    ambient_temp_c: f64,
    nplc: f64,
    readings_per_point: usize,
    discard_first_readings: usize,
    global_soak_delay_secs: Option<f64>,
    perform_adjustment: bool,
    allow_hv_above_100v: bool,
    reference_dmm_enabled: bool,
    use_5790a_for_acv: bool,
    use_5790a_for_aci: bool,
    keep_source_alive_5790a: bool,
    fluke_5790_model: Option<Fluke5790Model>,
    meter_5790a_input: Option<Meter5790AInputChoice>,
    meter_5790a_hires: Option<bool>,
    meter_5790a_dfilt_mode: Option<Meter5790ADfiltMode>,
    meter_5790a_ext_guard: Option<bool>,
    meter_ref_tier: Meter3458ARefTier,
    meter_ocomp_mode: MeterOcompMode,
    meter_ocomp_delay_secs: f64,
    meter_3458a_blank_display: bool,
    cable_harness: CableHarnessMode,
    current_post: CurrentPostChoice,
    ext_guard_enabled: bool,
    external_shunt_ohms: Option<f64>,
    a40b_shunt_resistance_override_ohms: Option<f64>,
    dont_stop_on_faults: bool,
    sim_fast_settle: bool,
    auto_confirm_gates_in_sim: bool,
    datron_options: &'a [String],
    env_sensor_enabled: bool,
}

#[derive(Serialize)]
struct PhysicalPlanSealView<'a> {
    run_id: &'a str,
    resolved_at_utc: &'a DateTime<Utc>,
    app_version: &'a str,
    calibrator_family: CalibratorFamily,
    operation_mode: OperationMode,
    capture_stage: CaptureStageMode,
    phases: &'a [CalibrationPhase],
    point_profile: VerificationPointProfile,
    enabled_functions: &'a [String],
    instrument_roles: &'a InstrumentRoles,
    points: Vec<PhysicalPointSealView<'a>>,
    ranges: &'a [ResolvedRangeSummary],
    settings: PhysicalSettingsSealView<'a>,
    limits: &'a ResolvedRunLimits,
}

impl ResolvedTestPlan {
    /// Computes the canonical SHA-256 hex digest for this resolved test plan.
    pub fn compute_sha256(&self) -> String {
        let view = PlanSealView {
            run_id: &self.run_id,
            resolved_at_utc: &self.resolved_at_utc,
            app_version: &self.app_version,
            calibrator_family: self.calibrator_family,
            operation_mode: self.operation_mode,
            capture_stage: self.capture_stage,
            phases: &self.phases,
            point_profile: self.point_profile,
            enabled_functions: &self.enabled_functions,
            instrument_roles: &self.instrument_roles,
            points: &self.points,
            ranges: &self.ranges,
            settings: &self.settings,
            limits: &self.limits,
        };
        let bytes = serde_json::to_vec(&view).unwrap_or_default();
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        hex::encode(hasher.finalize())
    }

    /// Computes the SHA-256 hex digest over only the physical execution plan (excluding
    /// spec limits, spec intervals, and uncertainty overrides).
    pub fn compute_physical_sha256(&self) -> String {
        let points: Vec<PhysicalPointSealView<'_>> = self
            .points
            .iter()
            .map(|p| PhysicalPointSealView {
                step_index: p.step_index,
                phase: p.phase,
                point_id: &p.point_id,
                is_gate: p.is_gate,
                function: &p.function,
                range_token: &p.range_token,
                nominal: p.nominal,
                unit: &p.unit,
                freq_hz: p.freq_hz,
                range_lock_from: p.range_lock_from,
                detector: &p.detector,
                dmm_range: p.dmm_range,
                effective_nplc: p.effective_nplc,
                effective_samples: p.effective_samples,
                effective_reject: p.effective_reject,
                effective_soak_secs: p.effective_soak_secs,
                max_retries: p.max_retries,
                requires_hv_unlock: p.requires_hv_unlock,
                gate_before: p.gate_before.as_deref(),
                parallel_triggers: &p.parallel_triggers,
            })
            .collect();
        let settings = PhysicalSettingsSealView {
            io_timeout_ms: self.settings.io_timeout_ms,
            ambient_temp_c: self.settings.ambient_temp_c,
            nplc: self.settings.nplc,
            readings_per_point: self.settings.readings_per_point,
            discard_first_readings: self.settings.discard_first_readings,
            global_soak_delay_secs: self.settings.global_soak_delay_secs,
            perform_adjustment: self.settings.perform_adjustment,
            allow_hv_above_100v: self.settings.allow_hv_above_100v,
            reference_dmm_enabled: self.settings.reference_dmm_enabled,
            use_5790a_for_acv: self.settings.use_5790a_for_acv,
            use_5790a_for_aci: self.settings.use_5790a_for_aci,
            keep_source_alive_5790a: self.settings.keep_source_alive_5790a,
            fluke_5790_model: self.settings.fluke_5790_model,
            meter_5790a_input: self.settings.meter_5790a_input,
            meter_5790a_hires: self.settings.meter_5790a_hires,
            meter_5790a_dfilt_mode: self.settings.meter_5790a_dfilt_mode,
            meter_5790a_ext_guard: self.settings.meter_5790a_ext_guard,
            meter_ref_tier: self.settings.meter_ref_tier,
            meter_ocomp_mode: self.settings.meter_ocomp_mode,
            meter_ocomp_delay_secs: self.settings.meter_ocomp_delay_secs,
            meter_3458a_blank_display: self.settings.meter_3458a_blank_display,
            cable_harness: self.settings.cable_harness,
            current_post: self.settings.current_post,
            ext_guard_enabled: self.settings.ext_guard_enabled,
            external_shunt_ohms: self.settings.external_shunt_ohms,
            a40b_shunt_resistance_override_ohms: self.settings.a40b_shunt_resistance_override_ohms,
            dont_stop_on_faults: self.settings.dont_stop_on_faults,
            sim_fast_settle: self.settings.sim_fast_settle,
            auto_confirm_gates_in_sim: self.settings.auto_confirm_gates_in_sim,
            datron_options: &self.settings.datron_options,
            env_sensor_enabled: self.settings.env_sensor_enabled,
        };
        let view = PhysicalPlanSealView {
            run_id: &self.run_id,
            resolved_at_utc: &self.resolved_at_utc,
            app_version: &self.app_version,
            calibrator_family: self.calibrator_family,
            operation_mode: self.operation_mode,
            capture_stage: self.capture_stage,
            phases: &self.phases,
            point_profile: self.point_profile,
            enabled_functions: &self.enabled_functions,
            instrument_roles: &self.instrument_roles,
            points,
            ranges: &self.ranges,
            settings,
            limits: &self.limits,
        };
        let bytes = serde_json::to_vec(&view).unwrap_or_default();
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        hex::encode(hasher.finalize())
    }

    /// Returns `true` when `plan_sha256` matches the recomputed canonical digest of this plan.
    pub fn verify_sha256(&self) -> bool {
        !self.plan_sha256.is_empty() && self.plan_sha256 == self.compute_sha256()
    }

    /// Returns `true` when `physical_plan_sha256` is present and matches the physical seal.
    pub fn verify_physical_sha256(&self) -> bool {
        self.physical_plan_sha256
            .as_deref()
            .is_some_and(|h| !h.is_empty() && h == self.compute_physical_sha256())
    }

    /// Number of non-gate measurement points in this resolved plan.
    pub fn measurement_point_count(&self) -> usize {
        self.points.iter().filter(|p| !p.is_gate).count()
    }
}

fn clamp_nplc(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(PLAN_NPLC_MIN, PLAN_NPLC_MAX)
    } else {
        10.0
    }
}

fn clamp_soak(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(PLAN_SOAK_MIN_SECS, PLAN_SOAK_MAX_SECS)
    } else {
        5.0
    }
}

fn detector_label(
    config: &RunConfiguration,
    choice: PointDetectorChoice,
    func_code: &str,
) -> String {
    let model_5790 = match config.fluke_5790_model {
        Fluke5790Model::Fluke5790A => "Fluke 5790A",
        Fluke5790Model::Fluke5790B => "Fluke 5790B",
    };
    let primary_dmm_label = {
        let lbl = config.primary_dmm.label().trim();
        if lbl.is_empty() {
            "Unknown DMM"
        } else {
            lbl
        }
    };
    match choice {
        PointDetectorChoice::Fluke5790A => model_5790.to_string(),
        PointDetectorChoice::Mil6010bDcc => "MIL 6010B DCC".to_string(),
        PointDetectorChoice::Hp3458ADcv
        | PointDetectorChoice::Hp3458AAcv
        | PointDetectorChoice::Hp3458AOhmf4W
        | PointDetectorChoice::Hp3458AOhm2W
        | PointDetectorChoice::Hp3458ADci
        | PointDetectorChoice::Hp3458AAci => primary_dmm_label.to_string(),
        PointDetectorChoice::Auto => {
            if (!config.has_reference_dmm() && config.has_ac_transfer_standard())
                || (config.point_profile == VerificationPointProfile::Fluke5790AAcv
                    && (func_code == "ACV" || func_code == "ACI"))
            {
                model_5790.to_string()
            } else {
                primary_dmm_label.to_string()
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn make_resolved_point(
    step_index: usize,
    phase: CalibrationPhase,
    config: &RunConfiguration,
    func_code: String,
    unit: String,
    range_token: String,
    nominal: f64,
    freq_hz: f64,
    range_lock_from: Option<f64>,
    detector_override: PointDetectorChoice,
    dmm_range: Option<f64>,
    samples_override: Option<usize>,
    reject_override: Option<usize>,
    nplc_override: Option<f64>,
    soak_override: Option<f64>,
    default_settle_secs: Option<f64>,
    max_retries: usize,
    spec_limit_ppm: Option<f64>,
    _ref_uncert_override_ppm: Option<f64>,
    requires_hv_unlock: bool,
    gate_before: Option<String>,
    parallel_triggers: Vec<String>,
    note: Option<String>,
) -> ResolvedTestPoint {
    let is_gate = func_code.eq_ignore_ascii_case("GATE");
    if is_gate {
        return ResolvedTestPoint {
            step_index,
            phase,
            point_id: format!("GATE_{step_index}"),
            is_gate: true,
            function: "GATE".to_string(),
            range_token: if range_token.is_empty() {
                "GATE".to_string()
            } else {
                range_token
            },
            nominal: 0.0,
            unit: String::new(),
            freq_hz: 0.0,
            range_lock_from: None,
            detector: "None".to_string(),
            dmm_range: None,
            effective_nplc: 0.0,
            effective_samples: 0,
            effective_reject: 0,
            effective_soak_secs: 0.0,
            max_retries: 0,
            spec_limit_ppm: None,
            ref_uncert_override_ppm: None,
            requires_hv_unlock: false,
            gate_before,
            parallel_triggers,
            note,
        };
    }

    let eff_samples = samples_override.unwrap_or(config.readings_per_point).max(1);
    let eff_reject = reject_override
        .unwrap_or(config.discard_first_readings)
        .min(eff_samples.saturating_sub(1));
    let eff_nplc = clamp_nplc(nplc_override.unwrap_or(config.nplc));
    let eff_soak = clamp_soak(
        soak_override
            .or(config.global_soak_delay_secs)
            .or(default_settle_secs)
            .unwrap_or_else(|| {
                default_soak_delay_secs_for_point(
                    config.calibrator_family,
                    &func_code,
                    &range_token,
                    nominal,
                    freq_hz,
                )
            }),
    );
    let hv = requires_hv_unlock
        || ((func_code == "DCV" || func_code == "ACV" || func_code == "WB")
            && nominal.abs() > PLAN_HV_INTERLOCK_THRESHOLD_V);
    let point_id = point_id_for(&func_code, &range_token, nominal, freq_hz);
    let detector = detector_label(config, detector_override, &func_code);

    ResolvedTestPoint {
        step_index,
        phase,
        point_id,
        is_gate: false,
        function: func_code,
        range_token,
        nominal,
        unit,
        freq_hz,
        range_lock_from,
        detector,
        dmm_range,
        effective_nplc: eff_nplc,
        effective_samples: eff_samples,
        effective_reject: eff_reject,
        effective_soak_secs: eff_soak,
        max_retries: max_retries.min(MAX_POINT_RETRIES),
        spec_limit_ppm: spec_limit_ppm
            .filter(|v| v.is_finite())
            .map(|v| (v * 1e6).round() / 1e6),
        ref_uncert_override_ppm: None,
        requires_hv_unlock: hv,
        gate_before,
        parallel_triggers,
        note,
    }
}

fn build_range_summaries(points: &[ResolvedTestPoint]) -> Vec<ResolvedRangeSummary> {
    let mut ranges: Vec<ResolvedRangeSummary> = Vec::new();
    for pt in points {
        if pt.is_gate {
            continue;
        }
        if let Some(existing) = ranges.iter_mut().find(|r| {
            r.function.eq_ignore_ascii_case(&pt.function)
                && r.range_token.eq_ignore_ascii_case(&pt.range_token)
        }) {
            existing.point_count += 1;
            if pt.nominal < existing.min_nominal {
                existing.min_nominal = pt.nominal;
            }
            if pt.nominal > existing.max_nominal {
                existing.max_nominal = pt.nominal;
            }
            if !existing
                .frequencies_hz
                .iter()
                .any(|f| (*f - pt.freq_hz).abs() < 1e-9)
            {
                existing.frequencies_hz.push(pt.freq_hz);
                existing
                    .frequencies_hz
                    .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            }
            if !existing.detectors.contains(&pt.detector) {
                existing.detectors.push(pt.detector.clone());
            }
            existing.requires_hv_unlock |= pt.requires_hv_unlock;
        } else {
            ranges.push(ResolvedRangeSummary {
                function: pt.function.clone(),
                range_token: pt.range_token.clone(),
                unit: pt.unit.clone(),
                point_count: 1,
                min_nominal: pt.nominal,
                max_nominal: pt.nominal,
                frequencies_hz: vec![pt.freq_hz],
                detectors: vec![pt.detector.clone()],
                requires_hv_unlock: pt.requires_hv_unlock,
            });
        }
    }
    ranges
}

fn prune_orphaned_gates(points: Vec<ResolvedTestPoint>) -> Vec<ResolvedTestPoint> {
    let mut pruned: Vec<ResolvedTestPoint> = Vec::with_capacity(points.len());
    for pt in points {
        if pt.is_gate && pruned.last().is_some_and(|prev| prev.is_gate) {
            pruned.pop();
        }
        pruned.push(pt);
    }
    while pruned.last().is_some_and(|p| p.is_gate) {
        pruned.pop();
    }
    for (idx, pt) in pruned.iter_mut().enumerate() {
        pt.step_index = idx;
        if pt.is_gate {
            pt.point_id = format!("GATE_{idx}");
        }
    }
    pruned
}

fn resolve_fluke_verification_points(
    config: &RunConfiguration,
    start_index: usize,
) -> Vec<ResolvedTestPoint> {
    let mut out: Vec<ResolvedTestPoint> = Vec::new();
    let phase = CalibrationPhase::PerformanceVerification;
    let has_5725a = config.current_post == crate::protocol::CurrentPostChoice::Boost5725A;

    match config.point_profile {
        VerificationPointProfile::ServiceManual => {
            for f in &config.enabled_functions {
                let fu = f.trim().to_ascii_uppercase();
                let zeroes = manual_specs::zero_verify_points_for_function(&fu);
                let push_zero =
                    |out: &mut Vec<ResolvedTestPoint>, zp: manual_specs::AlignedVerifyPoint| {
                        let spec_fb = match config.cal_spec_interval {
                            CalInterval::Hours24 | CalInterval::Days90 => zp.spec_90d_ppm,
                            CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                                zp.spec_1y_ppm
                            }
                        };
                        let idx = start_index + out.len();
                        out.push(make_resolved_point(
                            idx,
                            phase,
                            config,
                            zp.function.to_string(),
                            zp.unit.to_string(),
                            zp.range_token.to_string(),
                            zp.nominal,
                            zp.freq_hz,
                            zp.range_lock_from,
                            PointDetectorChoice::Auto,
                            zp.meter_fixed_range,
                            None,
                            None,
                            None,
                            None,
                            Some(zp.settle_secs),
                            default_point_retries(),
                            Some(spec_fb.max(1e-6)),
                            None,
                            false,
                            None,
                            Vec::new(),
                            (!zp.note.is_empty()).then(|| zp.note.to_string()),
                        ));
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
                        push_zero(&mut out, *zp);
                    }
                }
                let mut emitted_zero_ranges: Vec<&str> = Vec::new();
                for r in tbl {
                    if (fc == "DCV" || fc == "DCI") && !emitted_zero_ranges.contains(&r.range_token)
                    {
                        emitted_zero_ranges.push(r.range_token);
                        if let Some(zp) = zeroes.iter().find(|z| z.range_token == r.range_token) {
                            push_zero(&mut out, *zp);
                        }
                    }
                    let fallback = manual_specs::fluke_model_uut_spec_ppm_for_point(
                        config.calibrator_family,
                        fc,
                        r.nominal,
                        r.freq_hz,
                        config.cal_spec_interval,
                        has_5725a,
                        r.range_lock_from,
                    )
                    .unwrap_or_else(|| r.effective_spec_90d_ppm())
                    .max(1e-6);
                    let ref_ov = if fc == "OHM2W" { None } else { r.ref_spec_ppm };
                    let idx = start_index + out.len();
                    out.push(make_resolved_point(
                        idx,
                        phase,
                        config,
                        fc.to_string(),
                        u.to_string(),
                        r.range_token.to_string(),
                        r.nominal,
                        r.freq_hz,
                        r.range_lock_from,
                        PointDetectorChoice::Auto,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        default_point_retries(),
                        Some(fallback),
                        ref_ov,
                        false,
                        None,
                        Vec::new(),
                        r.manual_note.map(str::to_string),
                    ));
                }
            }
        }
        VerificationPointProfile::Dmm3458AAligned => {
            for f in &config.enabled_functions {
                let fc = f.trim().to_ascii_uppercase();
                for ap in manual_specs::dmm_3458a_aligned_verify_points_for_function(&fc) {
                    let fallback_aligned = match config.cal_spec_interval {
                        CalInterval::Hours24 | CalInterval::Days90 => ap.spec_90d_ppm,
                        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                            ap.spec_1y_ppm
                        }
                    };
                    let spec_fb = if ap.nominal.abs() > 1e-15 {
                        manual_specs::fluke_model_uut_spec_ppm_for_point(
                            config.calibrator_family,
                            ap.function,
                            ap.nominal,
                            ap.freq_hz,
                            config.cal_spec_interval,
                            has_5725a,
                            ap.range_lock_from,
                        )
                        .unwrap_or(fallback_aligned)
                    } else {
                        fallback_aligned
                    };
                    let idx = start_index + out.len();
                    out.push(make_resolved_point(
                        idx,
                        phase,
                        config,
                        ap.function.to_string(),
                        ap.unit.to_string(),
                        ap.range_token.to_string(),
                        ap.nominal,
                        ap.freq_hz,
                        ap.range_lock_from,
                        PointDetectorChoice::Auto,
                        ap.meter_fixed_range,
                        None,
                        None,
                        None,
                        None,
                        Some(ap.settle_secs),
                        default_point_retries(),
                        Some(spec_fb.max(1e-6)),
                        None,
                        false,
                        None,
                        Vec::new(),
                        (!ap.note.is_empty()).then(|| ap.note.to_string()),
                    ));
                }
            }
        }
        VerificationPointProfile::Fluke5790AAcv => {
            let use_inp1 = config.meter_5790a_input == Meter5790AInputChoice::Input1;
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
                for cp in
                    fluke_5790a_alternate_acv_points(config.calibrator_family, has_5725a, use_inp1)
                {
                    let fallback = manual_specs::fluke_model_uut_spec_ppm_for_point(
                        config.calibrator_family,
                        "ACV",
                        cp.value,
                        cp.freq_hz,
                        config.cal_spec_interval,
                        has_5725a,
                        cp.range_lock_from,
                    )
                    .unwrap_or(100.0);
                    let idx = start_index + out.len();
                    out.push(make_resolved_point(
                        idx,
                        phase,
                        config,
                        cp.function,
                        cp.unit,
                        cp.range_token,
                        cp.value,
                        cp.freq_hz,
                        cp.range_lock_from,
                        PointDetectorChoice::Fluke5790A,
                        cp.dmm_range_override,
                        cp.samples_override,
                        cp.reject_override,
                        cp.nplc_override,
                        cp.soak_delay_secs,
                        None,
                        default_point_retries(),
                        Some(fallback),
                        cp.custom_ref_uncert_ppm,
                        false,
                        None,
                        Vec::new(),
                        Some("Fluke 5790A ACV matrix point".to_string()),
                    ));
                }
            }
            if include_aci {
                for cp in fluke_5790a_granular_aci_points(false) {
                    let fallback = manual_specs::fluke_model_uut_spec_ppm_for_point(
                        config.calibrator_family,
                        "ACI",
                        cp.value,
                        cp.freq_hz,
                        config.cal_spec_interval,
                        has_5725a,
                        cp.range_lock_from,
                    )
                    .unwrap_or(150.0);
                    let idx = start_index + out.len();
                    out.push(make_resolved_point(
                        idx,
                        phase,
                        config,
                        cp.function,
                        cp.unit,
                        cp.range_token,
                        cp.value,
                        cp.freq_hz,
                        cp.range_lock_from,
                        PointDetectorChoice::Fluke5790A,
                        cp.dmm_range_override,
                        cp.samples_override,
                        cp.reject_override,
                        cp.nplc_override,
                        cp.soak_delay_secs,
                        None,
                        default_point_retries(),
                        Some(fallback),
                        cp.custom_ref_uncert_ppm,
                        false,
                        None,
                        Vec::new(),
                        Some("Fluke 5790A + A40B ACI point".to_string()),
                    ));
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
                let fallback = if fc == "GATE" {
                    None
                } else if cp.value.abs() <= 1e-15 {
                    Some(
                        manual_specs::zero_verify_points_for_function(&fc)
                            .into_iter()
                            .find(|z| z.range_token.eq_ignore_ascii_case(cp.range_token.trim()))
                            .map(|z| z.spec_90d_ppm)
                            .unwrap_or(10.0),
                    )
                } else {
                    Some(
                        manual_specs::fluke_model_uut_spec_ppm_for_point(
                            config.calibrator_family,
                            &fc,
                            cp.value,
                            cp.freq_hz,
                            config.cal_spec_interval,
                            has_5725a,
                            cp.range_lock_from,
                        )
                        .unwrap_or(10.0),
                    )
                };
                let idx = start_index + out.len();
                out.push(make_resolved_point(
                    idx,
                    phase,
                    config,
                    fc,
                    cp.unit.trim().to_string(),
                    cp.range_token.trim().to_string(),
                    cp.value,
                    cp.freq_hz,
                    cp.range_lock_from,
                    cp.detector_override,
                    cp.dmm_range_override,
                    cp.samples_override,
                    cp.reject_override,
                    cp.nplc_override,
                    cp.soak_delay_secs,
                    None,
                    cp.max_retries,
                    fallback,
                    cp.custom_ref_uncert_ppm,
                    false,
                    cp.gate_before.clone(),
                    cp.parallel_triggers.clone(),
                    None,
                ));
            }
            if dropped_by_fn_filter {
                out = prune_orphaned_gates(out);
            }
        }
    }

    if matches!(
        config.point_profile,
        VerificationPointProfile::ServiceManual | VerificationPointProfile::Dmm3458AAligned
    ) {
        if config.use_5790a_for_acv {
            for cp in fluke_5790a_granular_acv_points(false, config.calibrator_family, has_5725a) {
                let fallback = manual_specs::fluke_model_uut_spec_ppm_for_point(
                    config.calibrator_family,
                    "ACV",
                    cp.value,
                    cp.freq_hz,
                    config.cal_spec_interval,
                    has_5725a,
                    cp.range_lock_from,
                )
                .unwrap_or(100.0);
                let idx = start_index + out.len();
                out.push(make_resolved_point(
                    idx,
                    phase,
                    config,
                    "ACV".to_string(),
                    cp.unit,
                    cp.range_token,
                    cp.value,
                    cp.freq_hz,
                    cp.range_lock_from,
                    PointDetectorChoice::Fluke5790A,
                    cp.dmm_range_override,
                    cp.samples_override,
                    cp.reject_override,
                    cp.nplc_override,
                    cp.soak_delay_secs,
                    None,
                    default_point_retries(),
                    Some(fallback),
                    cp.custom_ref_uncert_ppm,
                    false,
                    None,
                    Vec::new(),
                    Some("Fluke 5790A Alternate ACV suite".to_string()),
                ));
            }
        }
        if config.use_5790a_for_aci {
            for cp in fluke_5790a_granular_aci_points(false) {
                let fallback = manual_specs::fluke_model_uut_spec_ppm_for_point(
                    config.calibrator_family,
                    "ACI",
                    cp.value,
                    cp.freq_hz,
                    config.cal_spec_interval,
                    has_5725a,
                    cp.range_lock_from,
                )
                .unwrap_or(150.0);
                let idx = start_index + out.len();
                out.push(make_resolved_point(
                    idx,
                    phase,
                    config,
                    "ACI".to_string(),
                    cp.unit,
                    cp.range_token,
                    cp.value,
                    cp.freq_hz,
                    cp.range_lock_from,
                    PointDetectorChoice::Fluke5790A,
                    cp.dmm_range_override,
                    cp.samples_override,
                    cp.reject_override,
                    cp.nplc_override,
                    cp.soak_delay_secs,
                    None,
                    default_point_retries(),
                    Some(fallback),
                    cp.custom_ref_uncert_ppm,
                    false,
                    None,
                    Vec::new(),
                    Some("Fluke 5790A + A40B Alternate ACI suite".to_string()),
                ));
            }
        }
    }

    out
}

fn resolve_datron_editable_point(
    step_index: usize,
    phase: CalibrationPhase,
    config: &RunConfiguration,
    cp: &EditableTestPoint,
    detector_override: PointDetectorChoice,
    note: Option<String>,
) -> ResolvedTestPoint {
    let fc = cp.function.trim().to_ascii_uppercase();
    make_resolved_point(
        step_index,
        phase,
        config,
        fc,
        cp.unit.trim().to_string(),
        cp.range_token.trim().to_string(),
        cp.value,
        cp.freq_hz,
        cp.range_lock_from,
        detector_override,
        cp.dmm_range_override,
        cp.samples_override,
        cp.reject_override,
        cp.nplc_override,
        cp.soak_delay_secs,
        None,
        cp.max_retries,
        None,
        cp.custom_ref_uncert_ppm,
        false,
        cp.gate_before.clone(),
        cp.parallel_triggers.clone(),
        note,
    )
}

fn resolve_datron_verification_points(
    config: &RunConfiguration,
    start_index: usize,
) -> Vec<ResolvedTestPoint> {
    let mut out: Vec<ResolvedTestPoint> = Vec::new();
    let phase = CalibrationPhase::PerformanceVerification;

    let target_model = match config.calibrator_family {
        CalibratorFamily::Datron4708 => DatronModel::Datron4708,
        _ => DatronModel::Datron4808,
    };
    let spec_interval = match config.cal_spec_interval {
        CalInterval::Hours24 => DatronSpecInterval::Hours24,
        CalInterval::Days90 => DatronSpecInterval::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
            DatronSpecInterval::Year1
        }
    };
    let options = config.effective_datron_options();
    let res_base = DatronResistanceRangeBase::R2ToR9;

    if config.point_profile == VerificationPointProfile::CustomTable {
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
                    .any(|ef| ef.trim().eq_ignore_ascii_case(&fc))
            {
                dropped_by_fn_filter = true;
                continue;
            }
            let idx = start_index + out.len();
            out.push(resolve_datron_editable_point(
                idx,
                phase,
                config,
                cp,
                cp.detector_override,
                None,
            ));
        }
        if dropped_by_fn_filter {
            out = prune_orphaned_gates(out);
        }
    } else if config.point_profile == VerificationPointProfile::Fluke5790AAcv {
        let use_inp1 = config.meter_5790a_input == Meter5790AInputChoice::Input1;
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
            for cp in fluke_5790a_alternate_acv_points(config.calibrator_family, false, use_inp1) {
                let idx = start_index + out.len();
                out.push(resolve_datron_editable_point(
                    idx,
                    phase,
                    config,
                    &cp,
                    PointDetectorChoice::Fluke5790A,
                    Some("Fluke 5790A ACV matrix point".to_string()),
                ));
            }
        }
        if include_aci {
            for cp in fluke_5790a_granular_aci_points(true) {
                let idx = start_index + out.len();
                out.push(resolve_datron_editable_point(
                    idx,
                    phase,
                    config,
                    &cp,
                    PointDetectorChoice::Fluke5790A,
                    Some("Fluke 5790A + A40B ACI point".to_string()),
                ));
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
            let idx = start_index + out.len();
            out.push(make_resolved_point(
                idx,
                phase,
                config,
                sc.to_ascii_uppercase(),
                p.unit.to_string(),
                format!("R{}", p.range_code),
                p.nominal_value,
                p.frequency_hz.unwrap_or(0.0),
                None,
                PointDetectorChoice::Auto,
                None,
                None,
                None,
                None,
                None,
                None,
                default_point_retries(),
                p.spec.total_ppm.or(Some(p.spec.gain_ppm)),
                None,
                p.requires_hv_unlock,
                None,
                Vec::new(),
                None,
            ));
        }
        if config.use_5790a_for_acv {
            for cp in fluke_5790a_granular_acv_points(true, config.calibrator_family, false) {
                let idx = start_index + out.len();
                out.push(resolve_datron_editable_point(
                    idx,
                    phase,
                    config,
                    &cp,
                    PointDetectorChoice::Fluke5790A,
                    Some("Fluke 5790A Alternate ACV suite".to_string()),
                ));
            }
        }
        if config.use_5790a_for_aci {
            for cp in fluke_5790a_granular_aci_points(true) {
                let idx = start_index + out.len();
                out.push(resolve_datron_editable_point(
                    idx,
                    phase,
                    config,
                    &cp,
                    PointDetectorChoice::Fluke5790A,
                    Some("Fluke 5790A + A40B Alternate ACI suite".to_string()),
                ));
            }
        }
    }

    out
}

/// Resolves and seals the complete immutable test plan for a campaign run.
///
/// Mirrors the engine's exact function filtering, profile expansion, custom-table backfilling,
/// parameter clamping, detector routing, and safety limit definitions.
pub fn resolve_test_plan(
    config: &RunConfiguration,
    phases: &[CalibrationPhase],
    run_id: &str,
) -> ResolvedTestPlan {
    let mut eff_cfg = config.clone();
    if eff_cfg.calibrator_family.is_datron() {
        if eff_cfg.point_profile == VerificationPointProfile::CustomTable {
            if eff_cfg.custom_points.is_empty() {
                let dm = match eff_cfg.calibrator_family {
                    CalibratorFamily::Datron4708 => DatronModel::Datron4708,
                    _ => DatronModel::Datron4808,
                };
                eff_cfg.custom_points = default_editable_points_for_datron_profile(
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
    } else if eff_cfg.point_profile == VerificationPointProfile::CustomTable {
        backfill_missing_custom_point_functions(&mut eff_cfg.custom_points, eff_cfg.point_profile);
    }

    if eff_cfg.point_profile == VerificationPointProfile::Fluke5790AAcv
        && !eff_cfg
            .enabled_functions
            .iter()
            .any(|f| f.eq_ignore_ascii_case("ACV") || f.eq_ignore_ascii_case("ACI"))
    {
        eff_cfg.enabled_functions.push("ACV".to_string());
    }
    if !eff_cfg.has_reference_dmm() {
        eff_cfg.enabled_functions.retain(|f| {
            !matches!(
                f.trim().to_ascii_uppercase().as_str(),
                "OHM" | "OHM2W" | "RES2W" | "OHMF" | "RES4W"
            )
        });
    }

    let mut points: Vec<ResolvedTestPoint> = Vec::new();
    let is_3458a_artifact = eff_cfg.operation_mode == OperationMode::ArtifactAdjustment3458A
        || phases == [CalibrationPhase::Meter3458AArtifactCal];

    if !is_3458a_artifact {
        if eff_cfg.calibrator_family.is_datron() {
            if phases.contains(&CalibrationPhase::PerformanceVerification)
                || (phases.contains(&CalibrationPhase::RangeAdjustment)
                    && !eff_cfg.perform_adjustment)
            {
                let start_idx = points.len();
                points.extend(resolve_datron_verification_points(&eff_cfg, start_idx));
            }
        } else {
            for &phase in phases {
                match phase {
                    CalibrationPhase::RangeAdjustment => {
                        for pt in manual_specs::RANGE_ADJUST_POINTS.iter().filter(|pt| {
                            eff_cfg
                                .enabled_functions
                                .iter()
                                .any(|f| f.eq_ignore_ascii_case(pt.function))
                        }) {
                            let idx = points.len();
                            points.push(make_resolved_point(
                                idx,
                                CalibrationPhase::RangeAdjustment,
                                &eff_cfg,
                                pt.function.to_string(),
                                pt.unit.to_string(),
                                pt.range_token.to_string(),
                                pt.cal_value,
                                pt.freq_hz,
                                None,
                                PointDetectorChoice::Auto,
                                None,
                                None,
                                None,
                                None,
                                None,
                                Some(pt.settle_secs),
                                default_point_retries(),
                                Some(pt.spec_24h_ppm),
                                None,
                                pt.requires_hv_unlock,
                                None,
                                Vec::new(),
                                Some(format!("Range adjust point {}", pt.range_token)),
                            ));
                        }
                    }
                    CalibrationPhase::PerformanceVerification => {
                        let start_idx = points.len();
                        points.extend(resolve_fluke_verification_points(&eff_cfg, start_idx));
                    }
                    _ => {}
                }
            }
        }
    }

    for (idx, pt) in points.iter_mut().enumerate() {
        pt.step_index = idx;
        if pt.is_gate {
            pt.point_id = format!("GATE_{idx}");
        }
    }

    let ranges = build_range_summaries(&points);
    let has_5790 = eff_cfg.meter_5790a_endpoint.is_some()
        || eff_cfg.use_5790a_for_acv
        || eff_cfg.use_5790a_for_aci
        || eff_cfg.point_profile == VerificationPointProfile::Fluke5790AAcv;
    let datron_options = if eff_cfg.calibrator_family.is_datron() {
        eff_cfg
            .effective_datron_options()
            .into_iter()
            .map(|o| format!("{o:?}"))
            .collect()
    } else {
        Vec::new()
    };

    let eff_reads = eff_cfg.readings_per_point.max(1);
    let eff_discard = eff_cfg
        .discard_first_readings
        .min(eff_reads.saturating_sub(1));

    let settings = ResolvedRunSettings {
        io_timeout_ms: eff_cfg.effective_io_timeout_ms(),
        ambient_temp_c: eff_cfg.ambient_temp_c,
        nplc: clamp_nplc(eff_cfg.nplc),
        readings_per_point: eff_reads,
        discard_first_readings: eff_discard,
        global_soak_delay_secs: eff_cfg.global_soak_delay_secs.map(clamp_soak),
        perform_adjustment: eff_cfg.perform_adjustment,
        allow_hv_above_100v: eff_cfg.allow_hv_above_100v,
        reference_dmm_enabled: eff_cfg.has_reference_dmm(),
        use_5790a_for_acv: eff_cfg.use_5790a_for_acv,
        use_5790a_for_aci: eff_cfg.use_5790a_for_aci,
        keep_source_alive_5790a: eff_cfg.keep_source_alive_5790a,
        fluke_5790_model: has_5790.then_some(eff_cfg.fluke_5790_model),
        meter_5790a_input: has_5790.then_some(eff_cfg.meter_5790a_input),
        meter_5790a_hires: has_5790.then_some(eff_cfg.meter_5790a_hires),
        meter_5790a_dfilt_mode: has_5790.then_some(eff_cfg.meter_5790a_dfilt_mode),
        meter_5790a_ext_guard: has_5790.then_some(eff_cfg.meter_5790a_ext_guard),
        cal_spec_interval: eff_cfg.cal_spec_interval,
        ref_spec_interval: eff_cfg.ref_spec_interval,
        meter_ref_tier: eff_cfg.effective_meter_ref_tier(),
        meter_ocomp_mode: eff_cfg.meter_ocomp_mode,
        meter_ocomp_delay_secs: eff_cfg.meter_ocomp_delay_secs,
        meter_3458a_blank_display: eff_cfg.meter_3458a_blank_display,
        cable_harness: eff_cfg.cable_harness,
        current_post: eff_cfg.current_post,
        ext_guard_enabled: eff_cfg.ext_guard_enabled,
        external_shunt_ohms: eff_cfg.external_shunt_ohms,
        a40b_shunt_resistance_override_ohms: eff_cfg.a40b_shunt_resistance_override_ohms,
        custom_ref_uncert_ppm: None,
        dont_stop_on_faults: eff_cfg.dont_stop_on_faults,
        sim_fast_settle: eff_cfg.sim_fast_settle,
        auto_confirm_gates_in_sim: eff_cfg.auto_confirm_gates_in_sim,
        datron_options,
        env_sensor_enabled: eff_cfg.env_sensor.enabled
            || eff_cfg.lab_config.sensors.topology
                != pandora_environmentals::SensorTopology::Disabled,
    };

    let limits = ResolvedRunLimits {
        hv_interlock_threshold_v: PLAN_HV_INTERLOCK_THRESHOLD_V,
        hv_unlocked: eff_cfg.allow_hv_above_100v,
        adjustments_unlocked: eff_cfg.adjustments_unlocked,
        adjustment_dry_run: eff_cfg.adjustment_dry_run,
        hp3458a_max_direct_amps: HP3458A_MAX_DIRECT_AMPS,
        hp3458a_max_peak_volts: HP3458A_MAX_PEAK_VOLTS,
        hp3458a_max_volt_hz: HP3458A_MAX_VOLT_HZ,
        max_shunt_burden_volts: PLAN_MAX_SHUNT_BURDEN_VOLTS,
        nplc_min: PLAN_NPLC_MIN,
        nplc_max: PLAN_NPLC_MAX,
        max_point_retries: MAX_POINT_RETRIES,
        io_timeout_min_ms: PLAN_IO_TIMEOUT_MIN_MS,
        soak_delay_min_secs: PLAN_SOAK_MIN_SECS,
        soak_delay_max_secs: PLAN_SOAK_MAX_SECS,
    };

    let instrument_roles = eff_cfg.instrument_roles();
    let mut plan = ResolvedTestPlan {
        run_id: run_id.to_string(),
        resolved_at_utc: Utc::now(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        calibrator_family: eff_cfg.calibrator_family,
        operation_mode: eff_cfg.operation_mode,
        capture_stage: eff_cfg.capture_stage,
        phases: phases.to_vec(),
        point_profile: eff_cfg.point_profile,
        enabled_functions: eff_cfg.enabled_functions,
        instrument_roles,
        points,
        ranges,
        settings,
        limits,
        plan_sha256: String::new(),
        physical_plan_sha256: None,
    };
    plan.plan_sha256 = plan.compute_sha256();
    plan.physical_plan_sha256 = Some(plan.compute_physical_sha256());
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        load_calibration_results_file, save_calibration_results_file_with_plans, InstrumentUserTags,
    };
    use pandora_transport::EndpointConfig;

    #[test]
    fn resolves_fluke_service_manual_and_verifies_sha256() {
        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5720A,
            enabled_functions: vec!["DCV".to_string(), "ACV".to_string()],
            point_profile: VerificationPointProfile::ServiceManual,
            nplc: 20.0,
            readings_per_point: 8,
            discard_first_readings: 2,
            ..Default::default()
        };

        let plan = resolve_test_plan(
            &cfg,
            &[CalibrationPhase::PerformanceVerification],
            "20261217T150000.000Z-deadbeef",
        );

        assert_eq!(plan.run_id, "20261217T150000.000Z-deadbeef");
        assert!(plan.verify_sha256());
        assert!(plan.measurement_point_count() > 10);
        assert!(!plan.ranges.is_empty());
        assert!(plan.ranges.iter().any(|r| r.function == "DCV"));
        assert!(plan.ranges.iter().any(|r| r.function == "ACV"));
        assert_eq!(plan.settings.nplc, 20.0);
        assert_eq!(plan.settings.readings_per_point, 8);
        assert_eq!(plan.settings.discard_first_readings, 2);
        assert_eq!(plan.limits.hv_interlock_threshold_v, 42.0);
        assert_eq!(plan.limits.hp3458a_max_direct_amps, HP3458A_MAX_DIRECT_AMPS);

        // Tampering with any field invalidates the canonical SHA-256 digest.
        let mut tampered = plan.clone();
        tampered.settings.nplc = 1.0;
        assert!(!tampered.verify_sha256());
    }

    #[test]
    fn custom_table_prunes_orphaned_gates_and_clamps_limits() {
        let cfg = RunConfiguration {
            point_profile: VerificationPointProfile::CustomTable,
            enabled_functions: vec!["DCV".to_string()],
            nplc: 5000.0, // above PLAN_NPLC_MAX
            readings_per_point: 3,
            discard_first_readings: 10, // must clamp to readings_per_point - 1 = 2
            custom_points: vec![
                EditableTestPoint::new_gate("Connect DCV leads"),
                EditableTestPoint {
                    enabled: true,
                    function: "DCV".to_string(),
                    range_token: "DC11V".to_string(),
                    value: 10.0,
                    unit: "V".to_string(),
                    freq_hz: 0.0,
                    range_lock_from: None,
                    custom_ref_uncert_ppm: Some(0.5),
                    dmm_range_override: Some(10.0),
                    samples_override: Some(5),
                    reject_override: Some(99),   // clamps to 4
                    nplc_override: Some(0.0001), // clamps to 0.001
                    aper_override: None,
                    soak_delay_secs: Some(9999.0), // clamps to 600.0
                    detector_override: PointDetectorChoice::Hp3458ADcv,
                    max_retries: 99, // clamps to MAX_POINT_RETRIES
                    gate_before: None,
                    wiring_group: None,
                    parallel_triggers: vec!["3458A".to_string()],
                    sense_mode: crate::protocol::SenseModeChoice::Auto,
                    mil6010b_override: None,
                    source_footprint_id: None,
                    zero_null_action: Default::default(),
                },
                EditableTestPoint::new_gate("Orphaned gate for disabled OHM"),
                EditableTestPoint {
                    enabled: true,
                    function: "OHM".to_string(),
                    range_token: "OHM10K".to_string(),
                    value: 10_000.0,
                    unit: "OHM".to_string(),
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
                    max_retries: 2,
                    gate_before: None,
                    wiring_group: None,
                    parallel_triggers: Vec::new(),
                    sense_mode: crate::protocol::SenseModeChoice::Auto,
                    mil6010b_override: None,
                    source_footprint_id: None,
                    zero_null_action: Default::default(),
                },
            ],
            ..Default::default()
        };

        let plan = resolve_test_plan(
            &cfg,
            &[CalibrationPhase::PerformanceVerification],
            "run-custom-1",
        );

        assert!(plan.verify_sha256());
        assert_eq!(plan.settings.nplc, PLAN_NPLC_MAX);
        assert_eq!(plan.settings.discard_first_readings, 2);
        // Orphaned trailing gate for filtered-out OHM must be pruned, leaving [GATE, DCV 10V].
        assert_eq!(plan.points.len(), 2);
        assert!(plan.points[0].is_gate);
        assert_eq!(plan.points[0].point_id, "GATE_0");
        assert!(!plan.points[1].is_gate);
        assert_eq!(plan.points[1].effective_nplc, PLAN_NPLC_MIN);
        assert_eq!(plan.points[1].effective_samples, 5);
        assert_eq!(plan.points[1].effective_reject, 4);
        assert_eq!(plan.points[1].effective_soak_secs, PLAN_SOAK_MAX_SECS);
        assert_eq!(plan.points[1].max_retries, MAX_POINT_RETRIES);
        assert_eq!(plan.ranges.len(), 1);
        assert_eq!(plan.ranges[0].range_token, "DC11V");
    }

    #[test]
    fn resolved_plan_never_leaks_endpoints_serials_or_passcodes() {
        let mut cfg = RunConfiguration {
            calibrator_endpoint: EndpointConfig::PrologixEthernet {
                host: "192.0.2.55".to_string(),
                port: 1234,
                pad: 4,
                sad: None,
            },
            meter_endpoint: EndpointConfig::Vxi11Lan {
                host: "192.0.2.77".to_string(),
                interface: "gpib0".to_string(),
                pad: 22,
                sad: None,
            },
            meter_5790a_endpoint: Some(EndpointConfig::LxiRaw {
                host: "192.0.2.88".to_string(),
                port: 5025,
                terminator: pandora_transport::LxiTerminator::Lf,
            }),
            serial_override: Some("SN-SECRET-99999".to_string()),
            cal_secure_5730a_passcode: "PASSCODE-5730".to_string(),
            ..Default::default()
        };
        cfg.artifact_3458a.security_code = "3458A-SECRET".to_string();

        let plan = resolve_test_plan(
            &cfg,
            &[CalibrationPhase::PerformanceVerification],
            "run-privacy-1",
        );
        let serialized = serde_json::to_string(&plan).expect("serialize plan");
        for forbidden in [
            "192.0.2.55",
            "192.0.2.77",
            "192.0.2.88",
            "SN-SECRET-99999",
            "PASSCODE-5730",
            "3458A-SECRET",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "resolved plan leaked sensitive value: {forbidden}"
            );
        }
    }

    #[test]
    fn resolves_datron_4808_plan_and_roundtrips_in_dataset_file() {
        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Datron4808,
            enabled_functions: vec!["DCV".to_string(), "OHM".to_string()],
            point_profile: VerificationPointProfile::ServiceManual,
            datron_opt_60_current_10a: true,
            ..Default::default()
        };

        let plan = resolve_test_plan(
            &cfg,
            &[CalibrationPhase::PerformanceVerification],
            "run-datron-1",
        );
        assert!(plan.verify_sha256());
        assert!(plan.measurement_point_count() > 0);
        assert!(!plan.settings.datron_options.is_empty());

        let dir = std::env::temp_dir().join("pandora_resolved_plan_dataset_test");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("dataset_with_plan.json");
        save_calibration_results_file_with_plans(
            &[],
            "Datron 4808",
            "HP 3458A",
            &InstrumentUserTags::default(),
            std::slice::from_ref(&plan),
            &path,
        )
        .expect("save dataset with plan");

        let loaded = load_calibration_results_file(&path).expect("reload dataset");
        assert_eq!(
            loaded.schema_version,
            crate::record_upgrade::DATASET_SCHEMA_VERSION
        );
        assert_eq!(loaded.resolved_plans.len(), 1);
        let lp = &loaded.resolved_plans[0];
        assert_eq!(lp.run_id, plan.run_id);
        assert_eq!(lp.resolved_at_utc, plan.resolved_at_utc);
        assert_eq!(lp.points.len(), plan.points.len());
        for (i, (a, b)) in lp.points.iter().zip(&plan.points).enumerate() {
            assert_eq!(a, b, "point {i} differed");
        }
        assert_eq!(lp.ranges, plan.ranges);
        assert_eq!(lp.settings, plan.settings);
        assert_eq!(lp.limits, plan.limits);
        assert_eq!(lp.plan_sha256, plan.plan_sha256);
        assert!(lp.verify_sha256());
        assert!(lp.verify_physical_sha256());

        let mut re_evaluated = lp.clone();
        re_evaluated.settings.cal_spec_interval = CalInterval::Hours24;
        re_evaluated.settings.ref_spec_interval = CalInterval::Hours24;
        re_evaluated.settings.custom_ref_uncert_ppm = Some(0.5);
        if let Some(first) = re_evaluated.points.first_mut() {
            first.spec_limit_ppm = Some(12.34);
            first.ref_uncert_override_ppm = Some(0.75);
        }
        assert!(
            re_evaluated.verify_physical_sha256(),
            "Changing post-capture spec intervals/overrides must not break physical_plan_sha256"
        );
        assert!(
            !re_evaluated.verify_sha256(),
            "Legacy full plan_sha256 still detects full-struct mutation"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
