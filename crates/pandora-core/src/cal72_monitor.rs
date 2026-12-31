//! Multi-unit HP/Agilent/Keysight 3458A `CAL? 72` (`U180` A3 ADC) long-term drift,
//! internal temperature coefficient (`TEMP?`), short-term noise, and NPLC aperture-linearity
//! monitoring, crash-safe CSV persistence, external log ingestion, and metrology analytics.

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use pandora_transport::EndpointConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use thiserror::Error;

/// Agilent Service Note `3458A-18A` maximum permissible A3 `CAL? 72` time-drift rate (`ppm/day`).
/// Equivalent to `0.018 ppm/hour` (`0.432 ppm/day`). Units exceeding `0.43 ppm/day` continuously
/// after thermal stabilization fail SN18A and indicate secular drift in the A3 `U180` hybrid.
pub const SN18A_MAX_DRIFT_PPM_PER_DAY: f64 = 0.43;

/// Service Note 18A (p. 4) minimum powered continuous monitoring days (168.0 h).
pub const SN18A_MIN_POWERED_DAYS: f64 = 7.0;

/// Default metrological daily drift limit (`ppm/day`) for healthy reference-lab 3458A operation (`~18 ppm/yr`).
pub const DEFAULT_DRIFT_LIMIT_PPM_PER_DAY: f64 = 0.05;

/// General lab transfer drift limit (`ppm/day`).
pub const LAB_TRANSFER_PPM_PER_DAY: f64 = 0.10;

/// Reference-grade daily `CAL? 72` stability threshold (`ppm/day`, thermally decoupled).
pub const GOLDEN_REF_PPM_PER_DAY: f64 = 0.025;
pub const REFERENCE_GRADE_PPM_PER_DAY: f64 = 0.025;

/// Watch threshold (`ppm/day`) between healthy aging (`<= 0.20`) and the SN18A failure limit (`0.43`).
pub const WATCH_DRIFT_PPM_PER_DAY: f64 = 0.20;

/// Nominal 3458A 10 V DCV shorted-input RMS noise watch threshold at `NPLC 100` (`ppm` of 10 V).
/// Factory specification at `NPLC 100` is `~0.01 ppm` RMS (`100 nV`); `> 0.025 ppm` (`250 nV`) warrants inspection.
pub const NOISE_WATCH_NPLC100_PPM: f64 = 0.025;

/// `NPLC 1` vs `NPLC 100` aperture offset watch threshold (`ppm` of 10 V range).
pub const APERTURE_OFFSET_WATCH_PPM: f64 = 0.25;

#[derive(Debug, Error)]
pub enum Cal72Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("CSV parse error: {0}")]
    Parse(String),
}

/// How each scheduled `CAL? 72` capture cycle interacts with the 3458A.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Cal72PollMode {
    /// Executes `ACAL DCV` (~2.5 min on hardware) before reading `CAL? 72` and `TEMP?`.
    /// Required on physical 3458As because `CAL? 72` in `U132` CalRAM only updates during `ACAL DCV` or `ACAL ALL`.
    AcalDcvAndQuery,
    /// Executes full `ACAL ALL` (~14 min on hardware) before reading `CAL? 72`, `CAL? 1,1`, `CAL? 2,1`, and `TEMP?`.
    AcalAllAndQuery,
    /// Passive read-only query (`TEMP?`, `CAL? 72`, `CALNUM?`, `ERRSTR?`) without running `ACAL`.
    PassiveReadOnly,
}

impl Cal72PollMode {
    pub fn event_tag(self) -> &'static str {
        match self {
            Self::AcalDcvAndQuery => "ACAL_DCV",
            Self::AcalAllAndQuery => "ACAL_ALL",
            Self::PassiveReadOnly => "PASSIVE",
        }
    }

    pub fn runs_acal(self) -> bool {
        matches!(self, Self::AcalDcvAndQuery | Self::AcalAllAndQuery)
    }
}

/// Configuration for one monitored HP/Agilent/Keysight 3458A unit.
/// The GUI displays 4 quick-select slots by default and supports adding arbitrary `N` units.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cal72SlotConfig {
    pub slot_id: String,
    pub label: String,
    pub enabled: bool,
    pub endpoint: EndpointConfig,
    /// Optional explicit CSV path; when `None`, writes to `<log_dir>/<slot_id>_cal72.csv`.
    pub csv_override: Option<PathBuf>,
    /// When enabled, blanks this 3458A's front-panel VFD (`DISP OFF,' '`) during active remote
    /// monitoring to preserve VFD phosphor life, and restores `DISP ON` on Stop/Abort/Disconnect.
    #[serde(default)]
    pub blank_display: bool,
    /// When enabled (and `blank_display` is false), keeps this slot's configured `label` shown on
    /// the 3458A front-panel VFD (`DISP MSG,'<label>'`) while active, restoring `DISP ON` on Stop/Disconnect.
    #[serde(default)]
    pub keep_display_name: bool,
}

impl Cal72SlotConfig {
    pub fn default_four(sim: bool) -> Vec<Self> {
        let profiles = [
            ("slot_1", "3458A #1 (Primary)", true, 22u8, "hp3458a_ref"),
            ("slot_2", "3458A #2", sim, 23u8, "hp3458a_good"),
            ("slot_3", "3458A #3", sim, 24u8, "hp3458a_sn18a"),
            ("slot_4", "3458A #4", sim, 25u8, "hp3458a_tempco"),
        ];
        profiles
            .into_iter()
            .map(|(id, label, enabled, pad, sim_prof)| Self {
                slot_id: id.to_string(),
                label: label.to_string(),
                enabled,
                endpoint: if sim {
                    EndpointConfig::Simulated {
                        profile: sim_prof.to_string(),
                        pad,
                    }
                } else {
                    EndpointConfig::Visa {
                        resource: format!("GPIB0::{pad}::INSTR"),
                    }
                },
                csv_override: None,
                blank_display: false,
                keep_display_name: false,
            })
            .collect()
    }

    pub fn resolved_csv_path(&self, log_dir: &Path) -> PathBuf {
        let actual_log_dir = pandora_transport::resolve_app_path(log_dir);
        if let Some(ref p) = self.csv_override {
            if !p.as_os_str().is_empty() {
                return pandora_transport::resolve_app_path(p);
            }
        }
        let clean: String = self
            .slot_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let stem = if clean.is_empty() { "meter" } else { &clean };
        actual_log_dir.join(format!("{stem}_cal72.csv"))
    }
}

fn default_io_timeout_secs() -> u32 {
    10
}

fn default_acal_dcv_wait_secs() -> u32 {
    130
}

fn default_acal_all_wait_secs() -> u32 {
    780
}

fn default_drift_limit_ppm_per_day() -> f64 {
    DEFAULT_DRIFT_LIMIT_PPM_PER_DAY
}

fn default_true() -> bool {
    true
}

static GLOBAL_SAVE_ALL_253_CONSTANTS: AtomicBool = AtomicBool::new(true);

/// Complete configuration for a multi-3458A `CAL? 72` monitoring campaign.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Cal72MonitorConfig {
    pub slots: Vec<Cal72SlotConfig>,
    pub poll_mode: Cal72PollMode,
    /// Scheduled interval between `ACAL DCV` + `CAL? 72` captures (minutes, e.g. `240` = 4 h).
    pub interval_minutes: u32,
    /// When all enabled slots use `EndpointConfig::Simulated` and `sim_accelerated_secs > 0`,
    /// ticks every `sim_accelerated_secs` wall-clock seconds so offline testing builds multi-day
    /// curves interactively without waiting hours.
    pub sim_accelerated_secs: u32,
    /// Capture short-term `10 V` DCV RMS noise and 1-step Allan deviation on each cycle
    /// (requires a low-thermal short or stable 10 V DC standard across front INPUT HI/LO).
    pub run_noise_probe: bool,
    pub noise_nplc: f64,
    pub noise_samples: usize,
    /// Capture `NPLC 1` vs `NPLC 100` offset (`ppm`) to check `U180` switch charge-injection linearity.
    pub run_aperture_linearity_probe: bool,
    pub log_dir: PathBuf,
    /// Automatically reload CSV history and resume active scheduled polling if `cal5700` restarts
    /// (e.g. after OS patching or power interruption).
    pub auto_resume_on_launch: bool,
    /// Per-command GPIB / VXI-11 / VISA I/O timeout (`seconds`) before aborting and alerting the user.
    #[serde(default = "default_io_timeout_secs")]
    pub io_timeout_secs: u32,
    /// Parallel multi-meter wait duration (`seconds`) after broadcasting `ACAL DCV` before reading results.
    #[serde(default = "default_acal_dcv_wait_secs")]
    pub acal_dcv_wait_secs: u32,
    /// Parallel multi-meter wait duration (`seconds`) after broadcasting `ACAL ALL` before reading results.
    #[serde(default = "default_acal_all_wait_secs")]
    pub acal_all_wait_secs: u32,
    /// User-configurable daily drift watch limit (`ppm/day`, default `0.05 ppm/day`).
    #[serde(default = "default_drift_limit_ppm_per_day")]
    pub drift_limit_ppm_per_day: f64,
    /// Automatically dumps and saves all 253 calibration constants (`CAL? 1,1` .. `CAL? 253,1`)
    /// into per-meter `.dsv` snapshot and rolling history files after each `ACAL` batch.
    #[serde(default = "default_true")]
    pub save_all_253_constants: bool,
    /// Optional LAN THP environmental sensor (Fluke 1620A / DewK / BME280 TCP) for lab ambient T/RH/P logging.
    #[serde(default)]
    pub thp_sensor: pandora_instruments::thp_sensor::ThpSensorConfig,
    /// Unified Laboratory Configuration (`pandora-environmentals`) shared across Pandora apps.
    #[serde(default)]
    pub lab_config: pandora_environmentals::LabConfiguration,
    /// Optional auto-stop threshold for consecutive failed monitor cycles (`0` = never auto-stop;
    /// preserve the schedule and keep retrying at every due time with visible fault warnings,
    /// recovering automatically when the gateway or instrument returns).
    #[serde(default)]
    pub max_consecutive_comm_failures: u32,
}

impl Default for Cal72MonitorConfig {
    fn default() -> Self {
        Self::new_with_mode(false)
    }
}

impl Cal72MonitorConfig {
    pub fn save_all_253_default() -> bool {
        GLOBAL_SAVE_ALL_253_CONSTANTS.load(Ordering::Relaxed)
    }

    pub fn set_save_all_253_default(enabled: bool) {
        GLOBAL_SAVE_ALL_253_CONSTANTS.store(enabled, Ordering::Relaxed);
    }

    pub fn new_with_mode(sim: bool) -> Self {
        Self {
            slots: Cal72SlotConfig::default_four(sim),
            poll_mode: Cal72PollMode::AcalDcvAndQuery,
            interval_minutes: 240, // 4 hours (6 points/day for clean diurnal tempco separation)
            sim_accelerated_secs: 4,
            run_noise_probe: sim,
            noise_nplc: if sim { 10.0 } else { 100.0 },
            noise_samples: if sim { 8 } else { 10 },
            run_aperture_linearity_probe: sim,
            log_dir: PathBuf::from("cal72_logs"),
            auto_resume_on_launch: true,
            io_timeout_secs: default_io_timeout_secs(),
            acal_dcv_wait_secs: default_acal_dcv_wait_secs(),
            acal_all_wait_secs: default_acal_all_wait_secs(),
            drift_limit_ppm_per_day: default_drift_limit_ppm_per_day(),
            save_all_253_constants: true,
            thp_sensor: Default::default(),
            lab_config: Default::default(),
            max_consecutive_comm_failures: 0,
        }
    }

    pub fn all_enabled_are_simulated(&self) -> bool {
        let mut any_enabled = false;
        for s in &self.slots {
            if s.enabled {
                any_enabled = true;
                if !matches!(s.endpoint, EndpointConfig::Simulated { .. }) {
                    return false;
                }
            }
        }
        any_enabled
    }

    pub fn effective_interval_secs(&self) -> u64 {
        if self.all_enabled_are_simulated() && self.sim_accelerated_secs > 0 {
            u64::from(self.sim_accelerated_secs.max(1))
        } else {
            u64::from(self.interval_minutes.max(1)) * 60
        }
    }

    /// Returns every duplicate physical endpoint conflict among enabled 3458A monitoring slots.
    pub fn duplicate_endpoint_conflicts(&self) -> Vec<pandora_transport::EndpointConflict> {
        let roles: Vec<(String, &EndpointConfig)> = self
            .slots
            .iter()
            .filter(|s| s.enabled)
            .map(|s| {
                let label = s.label.trim();
                let role = if label.is_empty() {
                    s.slot_id.clone()
                } else {
                    format!("{label} ({})", s.slot_id)
                };
                (role, &s.endpoint)
            })
            .collect();
        pandora_transport::detect_duplicate_endpoints(roles.iter().map(|(r, ep)| (r.as_str(), *ep)))
    }

    /// Rejects configurations where two enabled physical 3458A slots share the same endpoint.
    pub fn validate_unique_endpoints(&self) -> Result<(), String> {
        let conflicts = self.duplicate_endpoint_conflicts();
        if conflicts.is_empty() {
            Ok(())
        } else {
            Err(conflicts
                .into_iter()
                .map(|c| c.message)
                .collect::<Vec<_>>()
                .join("\n"))
        }
    }
}

/// Persistent checkpoint file written on every configuration change and completed poll so an
/// interrupted session (system patching, reboot, app close) resumes cleanly from disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cal72SessionCheckpoint {
    pub schema_version: u32,
    pub updated_at_utc: DateTime<Utc>,
    pub monitoring_active: bool,
    pub last_cycle_utc: Option<DateTime<Utc>>,
    pub next_due_utc: Option<DateTime<Utc>>,
    pub config: Cal72MonitorConfig,
}

impl Cal72SessionCheckpoint {
    pub fn state_file_path(log_dir: &Path) -> PathBuf {
        pandora_transport::resolve_app_path(log_dir).join("cal72_monitor_checkpoint.json")
    }

    pub fn save(&self, log_dir: &Path) -> Result<PathBuf, Cal72Error> {
        let actual_log_dir = pandora_transport::resolve_app_path(log_dir);
        fs::create_dir_all(&actual_log_dir)?;
        let path = Self::state_file_path(log_dir);
        let tmp = actual_log_dir.join("cal72_monitor_checkpoint.json.tmp");
        let payload = serde_json::to_string_pretty(self)?;
        {
            let mut f = File::create(&tmp)?;
            f.write_all(payload.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, &path)?;
        Ok(path)
    }

    pub fn load(log_dir: &Path) -> Result<Option<Self>, Cal72Error> {
        let path = Self::state_file_path(log_dir);
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)?;
        let value: serde_json::Value = serde_json::from_str(&raw)?;
        let (upgraded, _) = crate::record_upgrade::upgrade_checkpoint_value(value)
            .map_err(|e| Cal72Error::Parse(e.to_string()))?;
        let parsed: Self = serde_json::from_value(upgraded)?;
        Ok(Some(parsed))
    }
}

fn deserialize_f64_or_nan<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<f64>::deserialize(deserializer).map(|opt| opt.unwrap_or(f64::NAN))
}

/// One immutable time-series observation for a monitored 3458A unit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cal72Sample {
    pub timestamp_utc: DateTime<Utc>,
    /// Elapsed hours from the slot's initial baseline sample (`t0`).
    pub elapsed_hours: f64,
    pub slot_id: String,
    pub meter_id: String,
    /// `"ACAL_DCV"`, `"ACAL_ALL"`, `"PASSIVE"`, `"FAULT"`, or `"IMPORTED"`.
    pub event_kind: String,
    /// Internal temperature (`TEMP?`) in `°C` (`NaN` on FAULT rows without a reading).
    #[serde(deserialize_with = "deserialize_f64_or_nan")]
    pub temp_c: f64,
    #[serde(default)]
    pub temp_imputed: bool,
    /// Active `CAL? 72` DCV 10 V A3 gain transfer constant (~`0.9977`; `NaN` on FAULT rows).
    #[serde(deserialize_with = "deserialize_f64_or_nan")]
    pub cal72: f64,
    /// Relative deviation from the slot's first valid baseline `cal72_0` in `ppm`: `((cal72 - c0) / c0) * 1e6`.
    #[serde(deserialize_with = "deserialize_f64_or_nan")]
    pub cal72_ppm: f64,
    pub cal73: Option<f64>,
    /// Internal `40 kOhm` reference standard (`CAL? 1,1`).
    pub cal_40k_ohm: Option<f64>,
    /// Internal `~7.15 V` LTZ1000 reference standard (`CAL? 2,1`).
    pub cal_7v_ref: Option<f64>,
    pub calnum: Option<u32>,
    pub dcv_mean_v: Option<f64>,
    /// Short-term `10 V` DCV RMS noise in `ppm` of `10 V` (`0.01 ppm` = `100 nV`).
    pub rms_noise_ppm: Option<f64>,
    /// 1-step overlapping Allan deviation (`ppm` of `10 V`).
    pub allan_dev_ppm: Option<f64>,
    /// `(mean(NPLC 1) - mean(NPLC 100)) / 10 V * 1e6` (`U180` aperture charge-injection offset).
    pub nplc1_vs_100_ppm: Option<f64>,
    /// Semicolon/pipe-separated HPL hardware error codes (`114`, `205`, `209`, etc.), empty if clean.
    pub err_codes: String,
    /// Additional `CAL?` constants captured after `ACAL` or imported from full-suite logs
    /// (`CAL78_R10k`, `CAL79_R100k`, `CAL71_DCV1V`, `CAL70_DCV100mV`, `CAL86_R1kO`, `CAL87_R10kO`,
    /// `CAL97_DCI1mA`, `CAL176_ACAL_TEMP`, `CAL59_CAL10V_TEMP`, etc.).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_constants: BTreeMap<String, f64>,
    /// Recorded ambient lab temperature (`°C`) from LAN THP sensor, when enabled.
    #[serde(default)]
    pub env_temp_c: Option<f64>,
    /// Recorded ambient lab relative humidity (`%RH`) from LAN THP sensor, when enabled.
    #[serde(default)]
    pub env_rh_pct: Option<f64>,
    /// Recorded ambient lab barometric pressure (`hPa`) from LAN THP sensor, when enabled.
    #[serde(default)]
    pub env_pressure_hpa: Option<f64>,
    /// Meter calibration string (`CALSTR?`) recorded during the cycle, if available.
    #[serde(default)]
    pub calstr: String,
    /// Optional operator point/row annotation (persisted in trailing CSV column & JSON).
    #[serde(default)]
    pub annotation: Option<String>,
}

/// Comma-delimited schema v2 header (retained for v1 -> v2 upgrade chain).
pub(crate) const CAL72_CSV_V2_HEADER: &str = "timestamp_utc,elapsed_hours,slot_id,meter_id,event_kind,temp_c,cal72,cal72_ppm,cal73,cal_40k_ohm,cal_7v_ref,calnum,dcv_mean_v,rms_noise_ppm,allan_dev_ppm,nplc1_vs_100_ppm,err_codes,extra_constants,env_temp_c,env_rh_pct,env_pressure_hpa,calstr,annotation,temp_imputed";

/// Pipe-delimited (`|`) schema v3 header for 3458A stability-monitor slot logs.
pub const CAL72_CSV_HEADER: &str = "timestamp_utc|elapsed_hours|slot_id|meter_id|event_kind|temp_c|cal72|cal72_ppm|cal73|cal_40k_ohm|cal_7v_ref|calnum|dcv_mean_v|rms_noise_ppm|allan_dev_ppm|nplc1_vs_100_ppm|err_codes|extra_constants|env_temp_c|env_rh_pct|env_pressure_hpa|calstr|annotation|temp_imputed";

fn csv_escape(s: &str) -> String {
    crate::csv_escape_text(s)
}

fn sanitize_slot_pipe_text(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| c != '\u{FFFD}' && (c == '\r' || c == '\n' || c == '\t' || !c.is_control()))
        .collect();
    if matches!(cleaned.chars().next(), Some('=' | '+' | '-' | '@')) {
        format!("'{cleaned}")
    } else {
        cleaned
    }
}

fn fmt_opt_f64(v: Option<f64>, prec: usize) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:.prec$}"),
        _ => String::new(),
    }
}

fn fmt_opt_sci(v: Option<f64>, prec: usize) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:+.prec$E}"),
        _ => String::new(),
    }
}

/// Number of columns in the slot CSV before the trailing `temp_imputed` column was added.
pub(crate) const CAL72_CSV_LEGACY_COLUMNS: usize = 23;

impl Cal72Sample {
    /// True when this row records a communication/hardware cycle fault rather than a measurement.
    pub fn is_fault(&self) -> bool {
        self.event_kind.eq_ignore_ascii_case("FAULT")
    }

    /// True when this row carries a real, finite, non-zero `CAL? 72` measurement (not a FAULT placeholder).
    pub fn has_valid_cal72(&self) -> bool {
        !self.is_fault() && self.cal72.is_finite() && self.cal72.abs() > 1e-12
    }

    /// One schema-v3 pipe-delimited (`|`) slot log row including the trailing `temp_imputed`
    /// column (`1` / `0`), with lossless escaping for embedded `|`, `\`, `\r`, and `\n`.
    pub fn to_csv_line(&self) -> String {
        let extra_str = if self.extra_constants.is_empty() {
            String::new()
        } else {
            self.extra_constants
                .iter()
                .filter(|(_, v)| v.is_finite())
                .map(|(k, v)| format!("{k}={v:+.9E}"))
                .collect::<Vec<_>>()
                .join(";")
        };
        let temp_str = if self.temp_c.is_finite() {
            format!("{:.3}", self.temp_c)
        } else {
            String::new()
        };
        let cal72_str = if self.cal72.is_finite() {
            format!("{:+.9E}", self.cal72)
        } else {
            String::new()
        };
        let ppm_str = if self.cal72_ppm.is_finite() {
            format!("{:+.4}", self.cal72_ppm)
        } else {
            String::new()
        };
        let fields = [
            self.timestamp_utc.to_rfc3339(),
            format!("{:.6}", self.elapsed_hours),
            sanitize_slot_pipe_text(&self.slot_id),
            sanitize_slot_pipe_text(&self.meter_id),
            sanitize_slot_pipe_text(&self.event_kind),
            temp_str,
            cal72_str,
            ppm_str,
            fmt_opt_sci(self.cal73, 9),
            fmt_opt_sci(self.cal_40k_ohm, 8),
            fmt_opt_sci(self.cal_7v_ref, 8),
            self.calnum.map(|n| n.to_string()).unwrap_or_default(),
            fmt_opt_sci(self.dcv_mean_v, 9),
            fmt_opt_f64(self.rms_noise_ppm, 5),
            fmt_opt_f64(self.allan_dev_ppm, 5),
            fmt_opt_f64(self.nplc1_vs_100_ppm, 4),
            sanitize_slot_pipe_text(&self.err_codes),
            extra_str,
            fmt_opt_f64(self.env_temp_c, 3),
            fmt_opt_f64(self.env_rh_pct, 2),
            fmt_opt_f64(self.env_pressure_hpa, 2),
            sanitize_slot_pipe_text(&self.calstr),
            sanitize_slot_pipe_text(self.annotation.as_deref().unwrap_or("")),
            u8::from(self.temp_imputed).to_string(),
        ];
        pandora_transport::join_pipe_fields(&fields)
    }

    /// One slot CSV row in the older 23-column layout (no `temp_imputed` column).
    fn to_csv_line_legacy(&self) -> String {
        let extra_str = if self.extra_constants.is_empty() {
            String::new()
        } else {
            self.extra_constants
                .iter()
                .filter(|(_, v)| v.is_finite())
                .map(|(k, v)| format!("{k}={v:+.9E}"))
                .collect::<Vec<_>>()
                .join(";")
        };
        let temp_str = if self.temp_c.is_finite() {
            format!("{:.3}", self.temp_c)
        } else {
            String::new()
        };
        let cal72_str = if self.cal72.is_finite() {
            format!("{:+.9E}", self.cal72)
        } else {
            String::new()
        };
        let ppm_str = if self.cal72_ppm.is_finite() {
            format!("{:+.4}", self.cal72_ppm)
        } else {
            String::new()
        };
        format!(
            "{},{:.6},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            self.timestamp_utc.to_rfc3339(),
            self.elapsed_hours,
            csv_escape(&self.slot_id),
            csv_escape(&self.meter_id),
            csv_escape(&self.event_kind),
            temp_str,
            cal72_str,
            ppm_str,
            fmt_opt_sci(self.cal73, 9),
            fmt_opt_sci(self.cal_40k_ohm, 8),
            fmt_opt_sci(self.cal_7v_ref, 8),
            self.calnum.map(|n| n.to_string()).unwrap_or_default(),
            fmt_opt_sci(self.dcv_mean_v, 9),
            fmt_opt_f64(self.rms_noise_ppm, 5),
            fmt_opt_f64(self.allan_dev_ppm, 5),
            fmt_opt_f64(self.nplc1_vs_100_ppm, 4),
            csv_escape(&self.err_codes),
            csv_escape(&extra_str),
            fmt_opt_f64(self.env_temp_c, 3),
            fmt_opt_f64(self.env_rh_pct, 2),
            fmt_opt_f64(self.env_pressure_hpa, 2),
            csv_escape(&self.calstr),
            csv_escape(self.annotation.as_deref().unwrap_or("")),
        )
    }

    /// Looks up a monitored 3458A calibration constant by canonical or numeric key (`"CAL72"`, `"CAL73"`,
    /// `"CAL2"`, `"CAL1"`, `"CAL78_R10k"`, `"CAL78"`, `"CAL3"`..`"CAL253"`, etc.).
    pub fn constant_value(&self, key: &str) -> Option<f64> {
        let trimmed = key.trim();
        match trimmed {
            "" | "CAL72" => return Some(self.cal72).filter(|v| v.is_finite()),
            "CAL73" => {
                return self
                    .cal73
                    .or_else(|| self.extra_constants.get("CAL73").copied())
                    .filter(|v| v.is_finite());
            }
            "CAL1" | "CAL_40K" => {
                return self
                    .cal_40k_ohm
                    .or_else(|| self.extra_constants.get("CAL1").copied())
                    .filter(|v| v.is_finite());
            }
            "CAL2" | "CAL_7V" => {
                return self
                    .cal_7v_ref
                    .or_else(|| self.extra_constants.get("CAL2").copied())
                    .filter(|v| v.is_finite());
            }
            _ => {}
        }
        if let Some(v) = self
            .extra_constants
            .get(trimmed)
            .copied()
            .filter(|v| v.is_finite())
        {
            return Some(v);
        }
        if let Some(idx) = parse_cal_key_number(trimmed) {
            match idx {
                1 => {
                    return self
                        .cal_40k_ohm
                        .or_else(|| self.extra_constants.get("CAL1").copied())
                        .filter(|v| v.is_finite());
                }
                2 => {
                    return self
                        .cal_7v_ref
                        .or_else(|| self.extra_constants.get("CAL2").copied())
                        .filter(|v| v.is_finite());
                }
                72 => return Some(self.cal72).filter(|v| v.is_finite()),
                73 => {
                    return self
                        .cal73
                        .or_else(|| self.extra_constants.get("CAL73").copied())
                        .filter(|v| v.is_finite());
                }
                _ => {
                    let canon = canonical_constant_key_for_index(idx);
                    if let Some(v) = self
                        .extra_constants
                        .get(&canon)
                        .copied()
                        .filter(|v| v.is_finite())
                    {
                        return Some(v);
                    }
                    let num_key = format!("CAL{idx}");
                    if let Some(v) = self
                        .extra_constants
                        .get(&num_key)
                        .copied()
                        .filter(|v| v.is_finite())
                    {
                        return Some(v);
                    }
                    if idx == 59 {
                        if let Some(v) = self
                            .extra_constants
                            .get("CAL59_EXT_TEMP")
                            .copied()
                            .filter(|v| v.is_finite())
                        {
                            return Some(v);
                        }
                    }
                    if idx == 176 {
                        if let Some(v) = self
                            .extra_constants
                            .get("CAL176_ACAL_TEMP")
                            .copied()
                            .filter(|v| v.is_finite())
                        {
                            return Some(v);
                        }
                    }
                }
            }
        }
        None
    }

    pub fn has_a3_hardware_fault(&self) -> bool {
        err_codes_have_a3_fault(&self.err_codes)
    }
}

/// Canonical constant key used across UI selectors and CSV columns for HP 3458A constant `idx` (`1..=253`).
pub fn canonical_constant_key_for_index(idx: u16) -> String {
    match idx {
        1 => "CAL1".to_string(),
        2 => "CAL2".to_string(),
        59 => "CAL59_CAL10V_TEMP".to_string(),
        70 => "CAL70_DCV100mV".to_string(),
        71 => "CAL71_DCV1V".to_string(),
        72 => "CAL72".to_string(),
        73 => "CAL73".to_string(),
        78 => "CAL78_R10k".to_string(),
        79 => "CAL79_R100k".to_string(),
        86 => "CAL86_R1kO".to_string(),
        87 => "CAL87_R10kO".to_string(),
        97 => "CAL97_DCI1mA".to_string(),
        175 => "CAL175_ACAL_DCV_TEMP".to_string(),
        176 => "CAL176_ACAL_OHMS_TEMP".to_string(),
        177 => "CAL177_ACAL_AC_TEMP".to_string(),
        other => format!("CAL{other}"),
    }
}

/// Returns true if `key` refers to a known HP 3458A calibration constant (`1..=253` or named alias).
pub fn is_known_constant_key(key: &str) -> bool {
    matches!(key.trim(), "" | "CAL_40K" | "CAL_7V") || parse_cal_key_number(key).is_some()
}

/// Calibration / autocalibration routine that updates constant `idx` (`1..=253`) per HP 3458A
/// Calibration Manual (`03458-90017`, Chapter 5 `CAL?`, pp. 65-71).
pub fn hp3458a_constant_source_group(idx: u16) -> &'static str {
    match idx {
        1 => "Ext CAL 10E3",
        2 => "Ext CAL 10V",
        3..=48 | 61 => "Ext CAL 0",
        58..=60 => "Ext CAL Temp",
        70..=74 | 107..=122 => "ACAL DCV",
        49..=57 | 62..=69 | 75..=106 | 123..=174 => "ACAL OHMS",
        175..=177 => "Last ACAL Temp",
        178..=244 => "ACAL AC",
        245..=253 => "SCAL (Service)",
        _ => "U132 CalRAM",
    }
}

/// Official HP 3458A calibration constant name lookup (`03458-90017`, Chapter 5 `CAL?`, pp. 65-71)
/// covering every single constant `1..=253`.
pub fn hp3458a_constant_official_name(idx: u16) -> Option<&'static str> {
    const OHM_ZERO_FRONT: [&str; 9] = [
        "OHM Zero Front 10Ω",
        "OHM Zero Front 100Ω",
        "OHM Zero Front 1kΩ",
        "OHM Zero Front 10kΩ",
        "OHM Zero Front 100kΩ",
        "OHM Zero Front 1MΩ",
        "OHM Zero Front 10MΩ",
        "OHM Zero Front 100MΩ",
        "OHM Zero Front 1GΩ",
    ];
    const OHM_ZERO_REAR: [&str; 9] = [
        "OHM Zero Rear 10Ω",
        "OHM Zero Rear 100Ω",
        "OHM Zero Rear 1kΩ",
        "OHM Zero Rear 10kΩ",
        "OHM Zero Rear 100kΩ",
        "OHM Zero Rear 1MΩ",
        "OHM Zero Rear 10MΩ",
        "OHM Zero Rear 100MΩ",
        "OHM Zero Rear 1GΩ",
    ];
    const OHMF_ZERO_FRONT: [&str; 9] = [
        "OHMF Zero Front 10Ω",
        "OHMF Zero Front 100Ω",
        "OHMF Zero Front 1kΩ",
        "OHMF Zero Front 10kΩ",
        "OHMF Zero Front 100kΩ",
        "OHMF Zero Front 1MΩ",
        "OHMF Zero Front 10MΩ",
        "OHMF Zero Front 100MΩ",
        "OHMF Zero Front 1GΩ",
    ];
    const OHMF_ZERO_REAR: [&str; 9] = [
        "OHMF Zero Rear 10Ω",
        "OHMF Zero Rear 100Ω",
        "OHMF Zero Rear 1kΩ",
        "OHMF Zero Rear 10kΩ",
        "OHMF Zero Rear 100kΩ",
        "OHMF Zero Rear 1MΩ",
        "OHMF Zero Rear 10MΩ",
        "OHMF Zero Rear 100MΩ",
        "OHMF Zero Rear 1GΩ",
    ];
    const OFFSET_OHM: [&str; 9] = [
        "Offset OHM 10Ω",
        "Offset OHM 100Ω",
        "Offset OHM 1kΩ",
        "Offset OHM 10kΩ",
        "Offset OHM 100kΩ",
        "Offset OHM 1MΩ",
        "Offset OHM 10MΩ",
        "Offset OHM 100MΩ",
        "Offset OHM 1GΩ",
    ];
    const DCI_ZERO_REAR: [&str; 8] = [
        "DCI Zero Rear 100nA",
        "DCI Zero Rear 1µA",
        "DCI Zero Rear 10µA",
        "DCI Zero Rear 100µA",
        "DCI Zero Rear 1mA",
        "DCI Zero Rear 10mA",
        "DCI Zero Rear 100mA",
        "DCI Zero Rear 1A",
    ];
    const OHM_2W_GAIN: [&str; 9] = [
        "10Ω 2W Gain",
        "100Ω 2W Gain",
        "1kΩ 2W Gain",
        "10kΩ 2W Gain",
        "100kΩ 2W Gain",
        "1MΩ 2W Gain",
        "10MΩ 2W Gain",
        "100MΩ 2W Gain",
        "1GΩ 2W Gain",
    ];
    const OHM_OCOMP_GAIN: [&str; 9] = [
        "10Ω OCOMP Gain",
        "100Ω OCOMP Gain",
        "1kΩ OCOMP Gain",
        "10kΩ OCOMP Gain",
        "100kΩ OCOMP Gain",
        "1MΩ OCOMP Gain",
        "10MΩ OCOMP Gain",
        "100MΩ OCOMP Gain",
        "1GΩ OCOMP Gain",
    ];
    const DCI_GAIN: [&str; 8] = [
        "100nA DCI Gain",
        "1µA DCI Gain",
        "10µA DCI Gain",
        "100µA DCI Gain",
        "1mA DCI Gain",
        "10mA DCI Gain",
        "100mA DCI Gain",
        "1A DCI Gain",
    ];
    const ULOAD_OHM: [&str; 9] = [
        "Underload OHM 10Ω",
        "Underload OHM 100Ω",
        "Underload OHM 1kΩ",
        "Underload OHM 10kΩ",
        "Underload OHM 100kΩ",
        "Underload OHM 1MΩ",
        "Underload OHM 10MΩ",
        "Underload OHM 100MΩ",
        "Underload OHM 1GΩ",
    ];
    const OLOAD_OHM: [&str; 9] = [
        "Overload OHM 10Ω",
        "Overload OHM 100Ω",
        "Overload OHM 1kΩ",
        "Overload OHM 10kΩ",
        "Overload OHM 100kΩ",
        "Overload OHM 1MΩ",
        "Overload OHM 10MΩ",
        "Overload OHM 100MΩ",
        "Overload OHM 1GΩ",
    ];
    const ULOAD_OCOMP: [&str; 9] = [
        "Underload OHM OCOMP 10Ω",
        "Underload OHM OCOMP 100Ω",
        "Underload OHM OCOMP 1kΩ",
        "Underload OHM OCOMP 10kΩ",
        "Underload OHM OCOMP 100kΩ",
        "Underload OHM OCOMP 1MΩ",
        "Underload OHM OCOMP 10MΩ",
        "Underload OHM OCOMP 100MΩ",
        "Underload OHM OCOMP 1GΩ",
    ];
    const OLOAD_OCOMP: [&str; 9] = [
        "Overload OHM OCOMP 10Ω",
        "Overload OHM OCOMP 100Ω",
        "Overload OHM OCOMP 1kΩ",
        "Overload OHM OCOMP 10kΩ",
        "Overload OHM OCOMP 100kΩ",
        "Overload OHM OCOMP 1MΩ",
        "Overload OHM OCOMP 10MΩ",
        "Overload OHM OCOMP 100MΩ",
        "Overload OHM OCOMP 1GΩ",
    ];
    const ULOAD_DCI: [&str; 8] = [
        "Underload DCI 100nA",
        "Underload DCI 1µA",
        "Underload DCI 10µA",
        "Underload DCI 100µA",
        "Underload DCI 1mA",
        "Underload DCI 10mA",
        "Underload DCI 100mA",
        "Underload DCI 1A",
    ];
    const OLOAD_DCI: [&str; 8] = [
        "Overload DCI 100nA",
        "Overload DCI 1µA",
        "Overload DCI 10µA",
        "Overload DCI 100µA",
        "Overload DCI 1mA",
        "Overload DCI 10mA",
        "Overload DCI 100mA",
        "Overload DCI 1A",
    ];
    match idx {
        1 => Some("40kΩ Internal Ref"),
        2 => Some("7V LTZ1000 Ref"),
        3 => Some("DCV Zero Front 100mV"),
        4 => Some("DCV Zero Rear 100mV"),
        5 => Some("DCV Zero Front 1V"),
        6 => Some("DCV Zero Rear 1V"),
        7 => Some("DCV Zero Front 10V"),
        8 => Some("DCV Zero Rear 10V"),
        9 => Some("DCV Zero Front 100V"),
        10 => Some("DCV Zero Rear 100V"),
        11 => Some("DCV Zero Front 1kV"),
        12 => Some("DCV Zero Rear 1kV"),
        13..=21 => Some(OHM_ZERO_FRONT[(idx - 13) as usize]),
        22..=30 => Some(OHM_ZERO_REAR[(idx - 22) as usize]),
        31..=39 => Some(OHMF_ZERO_FRONT[(idx - 31) as usize]),
        40..=48 => Some(OHMF_ZERO_REAR[(idx - 40) as usize]),
        49..=57 => Some(OFFSET_OHM[(idx - 49) as usize]),
        58 => Some("Ext CAL 0 Temp"),
        59 => Some("Ext 10V Cal Temp"),
        60 => Some("Ext 10kΩ Cal Temp"),
        61 => Some("VOS DAC (Bootstrap Zero)"),
        62..=69 => Some(DCI_ZERO_REAR[(idx - 62) as usize]),
        70 => Some("100mV DCV Gain"),
        71 => Some("1V DCV Gain"),
        72 => Some("10V Gain"),
        73 => Some("100V DCV Gain"),
        74 => Some("1000V DCV Gain"),
        75..=83 => Some(OHM_2W_GAIN[(idx - 75) as usize]),
        84..=92 => Some(OHM_OCOMP_GAIN[(idx - 84) as usize]),
        93..=100 => Some(DCI_GAIN[(idx - 93) as usize]),
        101 => Some("Precharge DAC"),
        102 => Some("MC DAC (Charge Coupling)"),
        103 => Some("High Speed Gain"),
        104 => Some("IL (Ohms Source Leakage)"),
        105 => Some("IL2 (Input Leakage >=1MΩ)"),
        106 => Some("RIN (10MΩ Atten RP7)"),
        107 => Some("Low Aperture"),
        108 => Some("High Aperture"),
        109 => Some("High Aperture Slope 0.01 PLC"),
        110 => Some("High Aperture Slope 0.1 PLC"),
        111 => Some("High Aperture Null 0.01 PLC"),
        112 => Some("High Aperture Null 0.1 PLC"),
        113 => Some("Underload DCV 100mV"),
        114 => Some("Underload DCV 1V"),
        115 => Some("Underload DCV 10V"),
        116 => Some("Underload DCV 100V"),
        117 => Some("Underload DCV 1000V"),
        118 => Some("Overload DCV 100mV"),
        119 => Some("Overload DCV 1V"),
        120 => Some("Overload DCV 10V"),
        121 => Some("Overload DCV 100V"),
        122 => Some("Overload DCV 1000V"),
        123..=131 => Some(ULOAD_OHM[(idx - 123) as usize]),
        132..=140 => Some(OLOAD_OHM[(idx - 132) as usize]),
        141..=149 => Some(ULOAD_OCOMP[(idx - 141) as usize]),
        150..=158 => Some(OLOAD_OCOMP[(idx - 150) as usize]),
        159..=166 => Some(ULOAD_DCI[(idx - 159) as usize]),
        167..=174 => Some(OLOAD_DCI[(idx - 167) as usize]),
        175 => Some("ACAL DCV Temp"),
        176 => Some("ACAL Ohms Temp"),
        177 => Some("ACAL ACV Temp"),
        178 => Some("AC Offset DAC 10mV"),
        179 => Some("AC Offset DAC 100mV"),
        180 => Some("AC Offset DAC 1V"),
        181 => Some("AC Offset DAC 10V"),
        182 => Some("AC Offset DAC 100V"),
        183 => Some("AC Offset DAC 1kV"),
        184 => Some("ACDC Offset DAC 10mV"),
        185 => Some("ACDC Offset DAC 100mV"),
        186 => Some("ACDC Offset DAC 1V"),
        187 => Some("ACDC Offset DAC 10V"),
        188 => Some("ACDC Offset DAC 100V"),
        189 => Some("ACDC Offset DAC 1kV"),
        190 => Some("ACDCI Offset DAC 100µA"),
        191 => Some("ACDCI Offset DAC 1mA"),
        192 => Some("ACDCI Offset DAC 10mA"),
        193 => Some("ACDCI Offset DAC 100mA"),
        194 => Some("ACDCI Offset DAC 1A"),
        195 => Some("Flatness DAC 10mV"),
        196 => Some("Flatness DAC 100mV"),
        197 => Some("Flatness DAC 1V"),
        198 => Some("Flatness DAC 10V"),
        199 => Some("Flatness DAC 100V"),
        200 => Some("Flatness DAC 1kV"),
        201 => Some("Level DAC DC 1.2V"),
        202 => Some("Level DAC DC 12V"),
        203 => Some("Level DAC AC 1.2V"),
        204 => Some("Level DAC AC 12V"),
        205 => Some("DCV Trigger Offset 100mV"),
        206 => Some("DCV Trigger Offset 1V"),
        207 => Some("DCV Trigger Offset 10V"),
        208 => Some("DCV Trigger Offset 100V"),
        209 => Some("DCV Trigger Offset 1000V"),
        210 => Some("ACDCV Sync Offset 10mV"),
        211 => Some("ACDCV Sync Offset 100mV"),
        212 => Some("ACDCV Sync Offset 1V"),
        213 => Some("ACDCV Sync Offset 10V"),
        214 => Some("ACDCV Sync Offset 100V"),
        215 => Some("ACDCV Sync Offset 1kV"),
        216 => Some("ACV Sync Offset 10mV"),
        217 => Some("ACV Sync Offset 100mV"),
        218 => Some("ACV Sync Offset 1V"),
        219 => Some("ACV Sync Offset 10V"),
        220 => Some("ACV Sync Offset 100V"),
        221 => Some("ACV Sync Offset 1kV"),
        222 => Some("ACV Sync Gain 10mV"),
        223 => Some("ACV Sync Gain 100mV"),
        224 => Some("ACV Sync Gain 1V"),
        225 => Some("ACV Sync Gain 10V"),
        226 => Some("ACV Sync Gain 100V"),
        227 => Some("ACV Sync Gain 1kV"),
        228 => Some("AB Ratio"),
        229 => Some("Gain Ratio"),
        230 => Some("ACV Analog Gain 10mV"),
        231 => Some("ACV Analog Gain 100mV"),
        232 => Some("ACV Analog Gain 1V"),
        233 => Some("ACV Analog Gain 10V"),
        234 => Some("ACV Analog Gain 100V"),
        235 => Some("ACV Analog Gain 1kV"),
        236 => Some("ACV Analog Offset 10mV"),
        237 => Some("ACV Analog Offset 100mV"),
        238 => Some("ACV Analog Offset 1V"),
        239 => Some("ACV Analog Offset 10V"),
        240 => Some("ACV Analog Offset 100V"),
        241 => Some("ACV Analog Offset 1kV"),
        242 => Some("RMS/DC Ratio"),
        243 => Some("Sample/DC Ratio"),
        244 => Some("ACI Gain"),
        245 => Some("Freq Gain"),
        246 => Some("Attenuator HF DAC"),
        247 => Some("Amp HF DAC 10mV"),
        248 => Some("Amp HF DAC 100mV"),
        249 => Some("Amp HF DAC 1V"),
        250 => Some("Amp HF DAC 10V"),
        251 => Some("Amp HF DAC 100V"),
        252 => Some("Amp HF DAC 1kV"),
        253 => Some("Interpolator"),
        _ => None,
    }
}

pub fn parse_cal_key_number(key: &str) -> Option<u16> {
    let digits: String = key
        .trim()
        .strip_prefix("CAL")
        .or_else(|| key.trim().strip_prefix("cal_"))
        .or_else(|| key.trim().strip_prefix("cal"))?
        .trim_start_matches('?')
        .trim_start_matches('_')
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let idx = digits.parse::<u16>().ok()?;
    (1..=253).contains(&idx).then_some(idx)
}

/// Concise metrology KPI constant title (e.g. `"CAL? 72 10V Gain"`, `"CAL? 78 10kΩ 2W Gain"`, `"CAL? 145"`)
/// used to construct `"1. <Constant> Stability"` without generic `"Drift"` wording.
pub fn constant_kpi_stability_title(key: &str) -> String {
    match key {
        "" | "CAL72" => "CAL? 72 10V Gain".to_string(),
        "CAL2" | "CAL_7V" => "CAL? 2,1 7V LTZ1000 Ref".to_string(),
        "CAL1" | "CAL_40K" => "CAL? 1,1 40kΩ Internal Ref".to_string(),
        "CAL73" => "CAL? 73 100V DCV Gain".to_string(),
        "CAL71_DCV1V" => "CAL? 71 1V DCV Gain".to_string(),
        "CAL70_DCV100mV" => "CAL? 70 100mV DCV Gain".to_string(),
        "CAL78_R10k" => "CAL? 78 10kΩ 2W Gain".to_string(),
        "CAL79_R100k" => "CAL? 79 100kΩ 2W Gain".to_string(),
        "CAL86_R1kO" => "CAL? 86 1kΩ OCOMP Gain".to_string(),
        "CAL87_R10kO" => "CAL? 87 10kΩ OCOMP Gain".to_string(),
        "CAL97_DCI1mA" => "CAL? 97 1mA DCI Gain".to_string(),
        "CAL175_ACAL_DCV_TEMP" => "CAL? 175 ACAL DCV Temp".to_string(),
        "CAL176_ACAL_OHMS_TEMP" | "CAL176_ACAL_TEMP" => "CAL? 176 ACAL Ohms Temp".to_string(),
        "CAL177_ACAL_AC_TEMP" => "CAL? 177 ACAL ACV Temp".to_string(),
        "CAL59_CAL10V_TEMP" => "CAL? 59 Ext 10V Cal Temp".to_string(),
        other => {
            if let Some(idx) = parse_cal_key_number(other) {
                match idx {
                    1 => "CAL? 1,1 40kΩ Internal Ref".to_string(),
                    2 => "CAL? 2,1 7V LTZ1000 Ref".to_string(),
                    _ => match hp3458a_constant_official_name(idx) {
                        Some(name) => format!("CAL? {idx} {name}"),
                        None => format!("CAL? {idx}"),
                    },
                }
            } else {
                other.to_string()
            }
        }
    }
}

/// Human-readable label for a canonical 3458A `CAL?` constant key.
pub fn constant_display_label(key: &str) -> String {
    match key {
        "" | "CAL72" => "CAL? 72 (10 V DCV A3 Gain)".to_string(),
        "CAL2" | "CAL_7V" => "CAL? 2,1 (7 V LTZ1000 Ref)".to_string(),
        "CAL1" | "CAL_40K" => "CAL? 1,1 (40 kΩ Internal Ref)".to_string(),
        "CAL73" => "CAL? 73 (100 V / HV Divider Gain)".to_string(),
        "CAL71_DCV1V" => "CAL? 71 (1 V DCV Gain)".to_string(),
        "CAL70_DCV100mV" => "CAL? 70 (100 mV DCV Gain)".to_string(),
        "CAL78_R10k" => "CAL? 78 (10 kΩ 2W Ohms Gain)".to_string(),
        "CAL79_R100k" => "CAL? 79 (100 kΩ 2W Ohms Gain)".to_string(),
        "CAL86_R1kO" => "CAL? 86 (1 kΩ OCOMP Ohms Gain)".to_string(),
        "CAL87_R10kO" => "CAL? 87 (10 kΩ OCOMP Ohms Gain)".to_string(),
        "CAL97_DCI1mA" => "CAL? 97 (1 mA DCI Gain)".to_string(),
        "CAL175_ACAL_DCV_TEMP" => "CAL? 175 (ACAL DCV Temp C)".to_string(),
        "CAL176_ACAL_OHMS_TEMP" | "CAL176_ACAL_TEMP" => "CAL? 176 (ACAL Ohms Temp C)".to_string(),
        "CAL177_ACAL_AC_TEMP" => "CAL? 177 (ACAL ACV Temp C)".to_string(),
        "CAL59_CAL10V_TEMP" => "CAL? 59 (Ext 10 V Cal Temp C)".to_string(),
        other => {
            if let Some(idx) = parse_cal_key_number(other) {
                match hp3458a_constant_official_name(idx) {
                    Some(name) => format!("CAL? {idx},1 ({name})"),
                    None => format!("CAL? {idx},1"),
                }
            } else {
                other.to_string()
            }
        }
    }
}

/// Short compact chart title token for a canonical 3458A `CAL?` constant key.
pub fn constant_short_title(key: &str) -> String {
    match key {
        "" | "CAL72" => "CAL? 72 (10 V Gain)".to_string(),
        "CAL2" | "CAL_7V" => "CAL? 2,1 (LTZ1000 7V)".to_string(),
        "CAL1" | "CAL_40K" => "CAL? 1,1 (40 kΩ Ref)".to_string(),
        "CAL73" => "CAL? 73 (100 V DCV)".to_string(),
        "CAL71_DCV1V" => "CAL? 71 (1 V DCV)".to_string(),
        "CAL70_DCV100mV" => "CAL? 70 (100 mV DCV)".to_string(),
        "CAL78_R10k" => "CAL? 78 (10 kΩ)".to_string(),
        "CAL79_R100k" => "CAL? 79 (100 kΩ)".to_string(),
        "CAL86_R1kO" => "CAL? 86 (1 kΩ OCOMP)".to_string(),
        "CAL87_R10kO" => "CAL? 87 (10 kΩ OCOMP)".to_string(),
        "CAL97_DCI1mA" => "CAL? 97 (1 mA DCI)".to_string(),
        "CAL175_ACAL_DCV_TEMP" => "CAL? 175 (ACAL DCV Temp)".to_string(),
        "CAL176_ACAL_OHMS_TEMP" | "CAL176_ACAL_TEMP" => "CAL? 176 (ACAL Ohms Temp)".to_string(),
        "CAL177_ACAL_AC_TEMP" => "CAL? 177 (ACAL ACV Temp)".to_string(),
        "CAL59_CAL10V_TEMP" => "CAL? 59 (Cal 10V Temp)".to_string(),
        other => {
            if let Some(idx) = parse_cal_key_number(other) {
                match hp3458a_constant_official_name(idx) {
                    Some(name) => format!("CAL? {idx} ({name})"),
                    None => format!("CAL? {idx}"),
                }
            } else {
                other.to_string()
            }
        }
    }
}

/// True when `ACAL` computes this constant directly against the A9 7 V LTZ1000 reference (`CAL? 2,1`),
/// so external 10 V calibration updates to `CAL? 2,1` introduce a 1:1 scale step `((vref_i - vref_0) / vref_0) * 1e6`.
pub fn constant_uses_ltz_ref(key: &str) -> bool {
    if matches!(
        key,
        "" | "CAL72" | "CAL73" | "CAL71_DCV1V" | "CAL70_DCV100mV" | "CAL97_DCI1mA"
    ) {
        return true;
    }
    matches!(parse_cal_key_number(key), Some(70..=74 | 93..=100))
}

/// True when `ACAL` computes this constant against the internal 40 kOhm reference (`CAL? 1,1`).
pub fn constant_uses_40k_ref(key: &str) -> bool {
    if matches!(
        key,
        "CAL78_R10k" | "CAL79_R100k" | "CAL86_R1kO" | "CAL87_R10kO"
    ) {
        return true;
    }
    matches!(parse_cal_key_number(key), Some(75..=92))
}

/// Lists all 253 HP 3458A calibration constants (`CAL? 1,1 .. CAL? 253,1`) in canonical metrology order:
/// primary headline constants first, followed by every remaining index in `1..=253` in ascending numeric
/// order (`(canonical_key, display_label, sample_count)`), plus any custom non-indexed keys in `samples`.
///
/// Computed in a single O(N) pass over `samples` rather than O(253 × N) repeated scans.
pub fn available_constants_in_samples(samples: &[Cal72Sample]) -> Vec<(String, String, usize)> {
    let preferred_indices: [u16; 11] = [72, 73, 71, 70, 78, 79, 86, 87, 97, 2, 1];
    let mut idx_counts = [0usize; 254];
    let mut custom_counts: BTreeMap<String, usize> = BTreeMap::new();

    for s in samples {
        let mut present_in_sample = [false; 254];
        if s.cal72.is_finite() && !s.is_fault() {
            present_in_sample[72] = true;
        }
        if s.cal73.is_some_and(f64::is_finite) {
            present_in_sample[73] = true;
        }
        if s.cal_40k_ohm.is_some_and(f64::is_finite) {
            present_in_sample[1] = true;
        }
        if s.cal_7v_ref.is_some_and(f64::is_finite) {
            present_in_sample[2] = true;
        }
        for (k, v) in &s.extra_constants {
            if !v.is_finite() {
                continue;
            }
            if let Some(num) = parse_cal_key_number(k) {
                if (1..=253).contains(&num) {
                    present_in_sample[num as usize] = true;
                }
            } else {
                *custom_counts.entry(k.clone()).or_insert(0) += 1;
            }
        }
        for idx in 1..=253usize {
            if present_in_sample[idx] {
                idx_counts[idx] += 1;
            }
        }
    }

    let mut out = Vec::with_capacity(253 + custom_counts.len());
    let mut emitted = [false; 254];

    for &idx in &preferred_indices {
        emitted[idx as usize] = true;
        let k = canonical_constant_key_for_index(idx);
        out.push((
            k.clone(),
            constant_display_label(&k),
            idx_counts[idx as usize],
        ));
    }

    for idx in 1..=253u16 {
        if emitted[idx as usize] {
            continue;
        }
        emitted[idx as usize] = true;
        let k = canonical_constant_key_for_index(idx);
        out.push((
            k.clone(),
            constant_display_label(&k),
            idx_counts[idx as usize],
        ));
    }

    for (k, cnt) in custom_counts {
        if cnt >= 1 {
            let lbl = constant_display_label(&k);
            out.push((k, lbl, cnt));
        }
    }
    out
}

/// Merges a companion `<stem>_cal_constants_history.dsv` file (`timestamp_utc;temp_c;cal_1;...;cal_253`)
/// in `log_dir` into `samples` so all 253 constants are available even if `<slot>.csv` was written
/// before full 253-constant persistence or imported separately.
pub fn merge_slot_253_constants_dsv(samples: &mut [Cal72Sample], log_dir: &Path, slot_label: &str) {
    if samples.is_empty() || !log_dir.exists() {
        return;
    }
    let sanitize = |raw: &str| -> String {
        let mut s: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        while s.contains("__") {
            s = s.replace("__", "_");
        }
        let trimmed = s.trim_matches('_');
        if trimmed.is_empty() {
            "hp3458a".to_string()
        } else {
            trimmed.to_string()
        }
    };

    let stem_lbl = sanitize(slot_label);
    let stem_id = sanitize(&samples[0].slot_id);
    let mut candidate_path = log_dir.join(format!("{stem_lbl}_cal_constants_history.dsv"));
    if !candidate_path.exists() {
        let p_id = log_dir.join(format!("{stem_id}_cal_constants_history.dsv"));
        if p_id.exists() {
            candidate_path = p_id;
        } else {
            return;
        }
    }

    let Ok(raw) = fs::read_to_string(&candidate_path) else {
        return;
    };
    let mut lines = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let Some(hdr_line) = lines.next() else {
        return;
    };
    let use_pipe = hdr_line.contains('|');
    let hdr_cols: Vec<String> = if use_pipe {
        pandora_transport::split_pipe_fields(hdr_line)
            .into_iter()
            .map(|s| s.trim().to_string())
            .collect()
    } else {
        hdr_line.split(';').map(|s| s.trim().to_string()).collect()
    };
    if hdr_cols.len() < 10 || !hdr_cols[0].eq_ignore_ascii_case("timestamp_utc") {
        return;
    }

    let mut col_idx_map: Vec<(usize, u16)> = Vec::new();
    for (ci, col_name) in hdr_cols.iter().enumerate().skip(2) {
        if let Some(idx) = parse_cal_key_number(col_name) {
            col_idx_map.push((ci, idx));
        }
    }
    if col_idx_map.is_empty() {
        return;
    }

    let mut dsv_rows: Vec<(DateTime<Utc>, BTreeMap<u16, f64>)> = Vec::new();
    for row_line in lines {
        let cols: Vec<String> = if use_pipe {
            pandora_transport::split_pipe_fields(row_line)
                .into_iter()
                .map(|s| s.trim().to_string())
                .collect()
        } else {
            row_line.split(';').map(|s| s.trim().to_string()).collect()
        };
        if cols.len() < 3 {
            continue;
        }
        let Ok(ts) = DateTime::parse_from_rfc3339(&cols[0]).map(|dt| dt.with_timezone(&Utc)) else {
            continue;
        };
        let mut vals = BTreeMap::new();
        for &(ci, cal_idx) in &col_idx_map {
            if let Some(cell) = cols.get(ci) {
                if let Ok(v) = cell.parse::<f64>() {
                    if v.is_finite() {
                        vals.insert(cal_idx, v);
                    }
                }
            }
        }
        if !vals.is_empty() {
            dsv_rows.push((ts, vals));
        }
    }
    if dsv_rows.is_empty() {
        return;
    }

    for s in samples.iter_mut() {
        // Match nearest DSV snapshot at or before `s.timestamp_utc + 120s` (or closest overall within 600s).
        let best = dsv_rows
            .iter()
            .filter(|(ts, _)| *ts <= s.timestamp_utc + chrono::Duration::seconds(120))
            .min_by_key(|(ts, _)| (s.timestamp_utc - *ts).num_seconds().abs())
            .or_else(|| {
                dsv_rows
                    .iter()
                    .min_by_key(|(ts, _)| (s.timestamp_utc - *ts).num_seconds().abs())
                    .filter(|(ts, _)| (s.timestamp_utc - *ts).num_seconds().abs() <= 600)
            });
        if let Some((_, vals)) = best {
            for (&cal_idx, &v) in vals {
                match cal_idx {
                    1 if s.cal_40k_ohm.is_none() => s.cal_40k_ohm = Some(v),
                    2 if s.cal_7v_ref.is_none() => s.cal_7v_ref = Some(v),
                    73 if s.cal73.is_none() => s.cal73 = Some(v),
                    _ => {}
                }
                let canon = canonical_constant_key_for_index(cal_idx);
                s.extra_constants.entry(canon).or_insert(v);
            }
        }
    }
}

/// Subsystem / severity classification of one HP/Agilent 3458A `ERRSTR?` entry.
///
/// Classification is derived **exclusively** from the full explanatory error text — never from
/// numeric error codes, which are generic and overloaded across unrelated instrument subsystems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hp3458aErrorKind {
    /// Confirmed A3 A/D Converter & Inguard Logic hardware fault identified specifically by
    /// explanatory text per the 3458A Assembly-Level Repair Manual (`03458-90011`, Table 9):
    /// e.g. `multislope rundown convergence`, `Interpolator Level Seek`,
    /// `Interpolator DAC Convergence`, `Reference Control Loop Failure`, `Slave Self Test`,
    /// `Slave Test: Gate Array`, or `Unexpected Slave Processor Reset`.
    A3HardwareFault,
    /// A5 Outguard Controller NVRAM / calibration RAM / battery / checksum warning identified by
    /// explanatory text (e.g. `SYSTEM ERROR -- Nonvolatile ram checksum`).
    A5NvramWarning,
    /// Hardware/system warning that is either non-A3 (e.g. A1 DC Circuitry, A2 AC Converter,
    /// A5 Outguard Controller) or multi-assembly (e.g. `CAL VALUE OUT OF RANGE <id>`,
    /// `TEST VALUE OUT OF RANGE <id>`, `TIMEOUT: UNABLE TO READ A/D`, `INTERNAL OVERLOAD`,
    /// `Isolator Does Not Respond`, `Slave Test: Overload/Convergence/Interpolator`) and must not
    /// be blindly attributed exclusively to the A3 A/D board.
    NonA3HardwareWarning,
    /// Syntax, parameter, bare numeric code without explanatory text, or other non-hardware entry.
    Other,
}

/// One parsed entry from a `Cal72Sample::err_codes` string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedHp3458aError {
    pub code: Option<i32>,
    pub message: String,
    pub raw: String,
    pub kind: Hp3458aErrorKind,
}

/// Aggregated HP 3458A error diagnostics over a chronological sequence of `Cal72Sample` rows.
#[derive(Debug, Clone, Default)]
pub struct Hp3458aErrorSummary {
    /// Number of samples containing at least one confirmed A3 hardware fault.
    pub a3_fault_count: usize,
    /// True if the latest sample has an A3 hardware fault.
    pub a3_fault_on_latest: bool,
    /// Number of clean samples recorded after the last A3 hardware fault.
    pub clean_cycles_after_last_a3_fault: usize,
    /// Timestamp (UTC) and formatted `ERRSTR?` text of the most recent A3 hardware fault.
    pub latest_a3_fault: Option<(DateTime<Utc>, String)>,

    /// Number of samples containing at least one A5 NVRAM / battery checksum warning.
    pub a5_nvram_warning_count: usize,
    /// True if the latest sample has an A5 NVRAM warning.
    pub a5_nvram_on_latest: bool,
    /// Number of clean samples recorded after the last A5 NVRAM warning.
    pub clean_cycles_after_last_a5_nvram: usize,
    /// Timestamp (UTC) and formatted `ERRSTR?` text of the most recent A5 NVRAM warning.
    pub latest_a5_nvram_warning: Option<(DateTime<Utc>, String)>,

    /// Number of samples containing at least one non-A3 hardware/system warning (e.g. ERR 204 Flatness DAC).
    pub non_a3_warning_count: usize,
    /// True if the latest sample has a non-A3 hardware warning.
    pub non_a3_on_latest: bool,
    /// Number of clean samples recorded after the last non-A3 hardware warning.
    pub clean_cycles_after_last_non_a3: usize,
    /// Timestamp (UTC) and formatted `ERRSTR?` text of the most recent non-A3 hardware warning.
    pub latest_non_a3_warning: Option<(DateTime<Utc>, String)>,
}

impl Hp3458aErrorSummary {
    /// True when confirmed A3 hardware faults are active on the latest cycle or recurring (`>= 2` events),
    /// warranting `U180HealthVerdict::CriticalHardwareFault`.
    /// A single cleared historical A3 fault followed by clean cycles does NOT permanently lock the verdict.
    pub fn triggers_critical_a3_verdict(&self) -> bool {
        self.a3_fault_on_latest || self.a3_fault_count >= 2
    }

    /// Formats concise, accurate diagnostic notes for A3 faults, A5 NVRAM warnings, and non-A3 hardware warnings,
    /// always including the actual recorded `ERRSTR?` text, UTC timestamp, and active/recurring vs cleared status.
    pub fn format_findings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some((ts, ref raw)) = self.latest_a3_fault {
            let ts_str = ts.format("%Y-%m-%d %H:%M:%S UTC");
            if self.triggers_critical_a3_verdict() {
                let status = if self.a3_fault_on_latest && self.a3_fault_count >= 2 {
                    "active on latest cycle, recurring".to_string()
                } else if self.a3_fault_on_latest {
                    "active on latest cycle".to_string()
                } else {
                    format!(
                        "recurring; {} clean cycle(s) since last event",
                        self.clean_cycles_after_last_a3_fault
                    )
                };
                out.push(format!(
                    "A3 / ADC hardware fault ({} event(s), {status}): last at {ts_str} — \"{raw}\". Check A3 multislope rundown / U180 / CAL 72 health.",
                    self.a3_fault_count
                ));
            } else {
                out.push(format!(
                    "Cleared historical A3 / ADC hardware fault (1 event at {ts_str} — \"{raw}\"); {} subsequent cycle(s) completed with zero A3 errors.",
                    self.clean_cycles_after_last_a3_fault
                ));
            }
        }
        if let Some((ts, ref raw)) = self.latest_a5_nvram_warning {
            let ts_str = ts.format("%Y-%m-%d %H:%M:%S UTC");
            let status = if self.a5_nvram_on_latest {
                "active on latest cycle".to_string()
            } else {
                format!(
                    "cleared — {} clean cycle(s) since",
                    self.clean_cycles_after_last_a5_nvram
                )
            };
            out.push(format!(
                "A5 NVRAM / battery warning ({} event(s), {status}, separate from A3 ADC health): last at {ts_str} — \"{raw}\". Back up U132 CalRAM and check A5 NVRAM/SNAPHAT battery.",
                self.a5_nvram_warning_count
            ));
        }
        if let Some((ts, ref raw)) = self.latest_non_a3_warning {
            let ts_str = ts.format("%Y-%m-%d %H:%M:%S UTC");
            let status = if self.non_a3_on_latest {
                "active on latest cycle".to_string()
            } else {
                format!(
                    "cleared — {} clean cycle(s) since",
                    self.clean_cycles_after_last_non_a3
                )
            };
            let diag = diagnose_hp3458a_error_text(raw);
            let annotated =
                pandora_instruments::hp3458a::annotate_hp3458a_error_with_cal_constant(raw);
            out.push(format!(
                "Hardware/system warning ({} event(s), {status}): last at {ts_str} — \"{annotated}\". {diag}",
                self.non_a3_warning_count
            ));
        }
        out
    }
}

/// Returns an assembly-level probable-cause diagnostic sentence for an HP/Agilent/Keysight 3458A
/// hardware/system error message, based on the 3458A Calibration Manual (`03458-90017`) and
/// Assembly-Level Repair Manual (`03458-90011`, Chapter 4 & Table 9).
pub fn diagnose_hp3458a_error_text(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();

    if lower.contains("cal value out of range")
        || lower.contains("test value out of range")
        || lower.contains("invalid cal value")
    {
        if let Some(id) = pandora_instruments::hp3458a::extract_cal_constant_id_from_error(raw) {
            if let Some(info) = pandora_instruments::hp3458a::lookup_cal_constant(id) {
                return format!(
                    "Affected calibration constant #{}: {} ({}). Probable assembly: {}. Verify inputs are disconnected and meter is warmed up (>=4 h); also check A4/A6 power supply rails and A5 CalRAM.",
                    info.id, info.name, info.derived_from, info.probable_assembly
                );
            }
        }
        return "Multi-assembly calibration/test range fault: may originate from A1 (DC Circuitry), A2 (AC Converter), A3 (A/D Converter), A5 (CalRAM/NVRAM), A4/A6 (Power Supplies), A9 (DC Reference), or external leads / insufficient warm-up. Check power supply rails first and query ERRSTR?/AUXERR? for the specific constant ID.".to_string();
    }

    if lower.contains("unable to read a/d") || lower.contains("a/d timeout") {
        return "Multi-assembly A/D communication timeout (not exclusively A3): check A4/A6 Inguard & Outguard power supply rails first, then the inguard/outguard optical isolation link (A3<->A5), A5 (Outguard Controller), and A3 (A/D Converter & Inguard Logic).".to_string();
    }

    if lower.contains("internal overload") || lower.contains("slave test: overload") {
        return "Multi-assembly internal overload (not exclusively A3): verify no external signal/leads remain on terminals during ACAL/TEST, then check A1 (DC Circuitry), A2 (AC Converter), A3 (A/D Converter), and A4 (Inguard Power Supply) rails.".to_string();
    }

    if lower.contains("dc vos dac")
        || lower.contains("precharge dac")
        || lower.contains("slave test: dc board")
    {
        return "Probable assembly: A1 (DC Circuitry) — separate from A3 ADC health.".to_string();
    }

    if lower.contains("flatness")
        || lower.contains("mc dac")
        || lower.contains("level dac")
        || lower.contains("ac vos dac")
        || lower.contains("atten hf dac")
        || lower.contains("ac amp hf dac")
        || lower.contains("ac converter")
        || lower.contains("rms converter")
        || lower.contains("slave test: ac board")
        || lower.contains("slave test: intr data")
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "a2")
    {
        return "Probable assembly: A2 (AC Converter) — separate from A3 ADC health.".to_string();
    }

    if lower.contains("slave test: convergence")
        || lower.contains("slave test: covergence")
        || lower.contains("slave test: interpolator")
    {
        return "Multi-assembly self-test fault: probable cause is A1 (DC Circuitry) or A3 (A/D Converter & Inguard Logic); check A4/A6 power supply rails first.".to_string();
    }

    if lower.contains("isolator") {
        return "Multi-assembly isolation-link fault: probable cause is A3 (A/D Converter & Inguard Logic) or A5 (Outguard Controller); check A4/A6 power supply rails first.".to_string();
    }

    if lower.contains("dtack")
        || lower.contains("hpib")
        || lower.contains("uart")
        || lower.contains("timer")
        || lower.contains("rom ")
        || lower.contains("optional ram")
    {
        return "Probable assembly: A5 (Outguard Controller) — separate from A3 ADC health."
            .to_string();
    }

    "Non-A3 or multi-assembly hardware/system warning — check A4/A6 power supply rails and run TEST / AUXERR? to isolate the affected assembly.".to_string()
}

/// Checks whether `s` begins with an integer error code (`digits` followed by `:`, `,`, whitespace, or end).
fn parse_leading_err_code(s: &str) -> Option<(i32, &str)> {
    let trimmed = s.trim();
    let body = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("errstr ") {
        trimmed[7..].trim_start()
    } else {
        trimmed
    };
    let bytes = body.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut idx = 0usize;
    if matches!(bytes[0], b'+' | b'-') {
        idx = 1;
    }
    let start_digits = idx;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        idx += 1;
    }
    if idx == start_digits {
        return None;
    }
    if idx < bytes.len() && !matches!(bytes[idx], b':' | b',' | b' ' | b'\t') {
        return None;
    }
    let code = body[..idx].parse::<i32>().ok()?;
    let rest = body[idx..]
        .trim_start_matches(|c: char| c == ':' || c == ',' || c.is_ascii_whitespace())
        .trim()
        .trim_matches('"')
        .trim();
    Some((code, rest))
}

/// Splits a `|`-delimited chunk on `;` ONLY when the segment after `;` starts with a numeric error code,
/// preserving internal semicolons inside HP 3458A syntax error messages such as
/// `103:SYNTAX -- ADDRESS ;   Expected: a number,-,+,( `.
fn split_err_entries(err_codes: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for pipe_chunk in err_codes.split('|') {
        let chunk = pipe_chunk.trim();
        if chunk.is_empty() {
            continue;
        }
        let mut start = 0usize;
        for (semi_idx, _) in chunk.match_indices(';') {
            let after = chunk[semi_idx + 1..].trim_start();
            if parse_leading_err_code(after).is_some() {
                let seg = chunk[start..semi_idx].trim();
                if !seg.is_empty() {
                    out.push(seg);
                }
                start = semi_idx + 1;
            }
        }
        let tail = chunk[start..].trim();
        if !tail.is_empty() {
            out.push(tail);
        }
    }
    out
}

/// Classifies an HP/Agilent 3458A error entry strictly from its full explanatory message text.
///
/// Numeric error codes are intentionally ignored because 3458A error codes are generic/overloaded
/// across unrelated subsystems; bare numeric codes without explanatory text always classify as
/// [`Hp3458aErrorKind::Other`].
fn classify_hp3458a_error(message: &str) -> Hp3458aErrorKind {
    let msg = message.trim().to_ascii_lowercase();
    if msg.is_empty() || msg == "no error" || msg == "none" {
        return Hp3458aErrorKind::Other;
    }

    // Syntax, command, and parameter errors are never hardware faults regardless of any numeric prefix.
    if msg.starts_with("syntax")
        || msg.contains("syntax --")
        || msg.contains("syntax error")
        || msg.contains("expected:")
        || msg.contains("undefined")
        || msg.contains("parameter out of range")
        || msg.contains("illegal parameter")
        || msg.contains("command error")
        || msg.contains("bad arg")
    {
        return Hp3458aErrorKind::Other;
    }

    // 1. A5 NVRAM / CalRAM / battery / checksum warnings (checked before A3/general hardware).
    if msg.contains("nonvolatile")
        || msg.contains("non-volatile")
        || msg.contains("nvram")
        || msg.contains("nv ram")
        || msg.contains("calram")
        || msg.contains("cal ram")
        || msg.contains("checksum")
        || msg.contains("battery")
        || msg.contains("sram")
        || msg.contains("ram error")
        || msg.contains("ram test")
        || msg.contains("ram fail")
        || msg.contains("ram lost")
        || msg.contains("memory lost")
    {
        return Hp3458aErrorKind::A5NvramWarning;
    }

    let has_word = |needle: &str| {
        msg.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|w| w == needle)
    };

    // 2. Explicit non-A3 / multi-assembly hardware warnings (never misattributed exclusively to A3 ADC).
    // Per Keysight 3458A Assembly-Level Repair Manual (03458-90011, pp. 77-79):
    // - CAL VALUE OUT OF RANGE / TEST VALUE OUT OF RANGE can implicate A1, A2, A3, A5, A4/A6, or A9.
    // - TIMEOUT: UNABLE TO READ A/D can implicate A4/A6 power supplies, optical isolator, A5, or A3.
    // - INTERNAL OVERLOAD can implicate external inputs, A1, A2, A3, or A4 power supply.
    // - Slave Test: Overload/Convergence/Interpolator implicate both A1 and A3; Isolator implicates A3 or A5.
    // - DC VOS / Precharge DAC implicate A1; Flatness/MC/Level/AC VOS/HF DACs implicate A2.
    if msg.contains("cal value out of range")
        || msg.contains("test value out of range")
        || msg.contains("invalid cal value")
        || msg.contains("unable to read a/d")
        || msg.contains("a/d timeout")
        || msg.contains("internal overload")
        || msg.contains("slave test: overload")
        || msg.contains("slave test: convergence")
        || msg.contains("slave test: covergence")
        || msg.contains("slave test: interpolator")
        || msg.contains("slave test: dc board")
        || msg.contains("slave test: ac board")
        || msg.contains("slave test: intr data")
        || msg.contains("isolator")
        || msg.contains("dc vos dac")
        || msg.contains("precharge dac")
        || msg.contains("flatness")
        || msg.contains("mc dac")
        || msg.contains("level dac")
        || msg.contains("ac vos dac")
        || msg.contains("atten hf dac")
        || msg.contains("ac amp hf dac")
        || msg.contains("ac converter")
        || msg.contains("rms converter")
        || msg.contains("dtack")
        || has_word("a2")
    {
        return Hp3458aErrorKind::NonA3HardwareWarning;
    }

    let is_hw_context = msg.contains("hardware")
        || msg.contains("system error")
        || msg.contains("fault")
        || msg.contains("fail")
        || msg.contains("error");
    let mentions_a3_fault = is_hw_context
        && has_word("a3")
        && !msg.contains("non-a3")
        && !msg.contains("non a3")
        && !msg.contains("non_a3");

    // 3. Confirmed A3 A/D Converter & Inguard Logic faults per 03458-90011 Table 9.
    if msg.contains("rundown")
        || msg.contains("multislope")
        || msg.contains("multi-slope")
        || msg.contains("interpolator level seek")
        || msg.contains("interpolator dac")
        || msg.contains("reference control loop")
        || msg.contains("slave self test")
        || msg.contains("slave test: gate array")
        || msg.contains("unexpected slave processor reset")
        || msg.contains("u180")
        || msg.contains("cal 72")
        || msg.contains("cal72")
        || msg.contains("cal? 72")
        || mentions_a3_fault
    {
        return Hp3458aErrorKind::A3HardwareFault;
    }

    // 4. Other non-A3 hardware/system error messages.
    if msg.contains("hardware failure")
        || msg.contains("system error")
        || msg.contains("self test")
        || msg.contains("self-test")
        || msg.contains("selftest")
        || msg.contains("rom error")
        || msg.contains("power supply")
        || msg.contains("overtemp")
        || msg.contains("over-temp")
    {
        return Hp3458aErrorKind::NonA3HardwareWarning;
    }

    Hp3458aErrorKind::Other
}

/// Parses individual HP/Agilent 3458A `ERRSTR?` entries from a `Cal72Sample::err_codes` string
/// (splitting on `|` and code-delimited `;`) and classifies each entry exclusively from its
/// explanatory text.
pub fn parse_hp3458a_err_codes(err_codes: &str) -> Vec<ParsedHp3458aError> {
    split_err_entries(err_codes)
        .into_iter()
        .map(|raw| {
            let (code, msg) = match parse_leading_err_code(raw) {
                Some((c, m)) => (Some(c), m.to_string()),
                None => (None, raw.to_string()),
            };
            let kind = classify_hp3458a_error(&msg);
            ParsedHp3458aError {
                code,
                message: msg,
                raw: raw.to_string(),
                kind,
            }
        })
        .collect()
}

/// Returns `true` if `err_codes` contains a confirmed HP 3458A A3 A/D Converter & Inguard Logic
/// hardware fault based solely on explanatory error text (e.g. `multislope rundown convergence`,
/// `Interpolator Level Seek`, `Interpolator DAC Convergence`, `Reference Control Loop Failure`,
/// `Slave Self Test`, `Slave Test: Gate Array`, `Unexpected Slave Processor Reset`).
///
/// Explicitly ignores numeric error codes alone and does NOT misclassify multi-assembly or non-A3
/// errors (`CAL VALUE OUT OF RANGE`, `TIMEOUT: UNABLE TO READ A/D`, `INTERNAL OVERLOAD`,
/// `SYSTEM ERROR -- Nonvolatile ram checksum`, `FLATNESS DAC CONVERGENCE`, syntax/parameter errors,
/// or bare numeric codes with no explanation) as A3-only faults.
pub fn err_codes_have_a3_fault(err_codes: &str) -> bool {
    parse_hp3458a_err_codes(err_codes)
        .iter()
        .any(|e| e.kind == Hp3458aErrorKind::A3HardwareFault)
}

/// Returns `true` if `err_codes` contains an HP 3458A A5 NVRAM / calibration RAM / battery warning
/// (such as `114:SYSTEM ERROR -- Nonvolatile ram checksum`).
pub fn err_codes_have_a5_nvram_warning(err_codes: &str) -> bool {
    parse_hp3458a_err_codes(err_codes)
        .iter()
        .any(|e| e.kind == Hp3458aErrorKind::A5NvramWarning)
}

/// Aggregates A3 faults, A5 NVRAM warnings, and non-A3 hardware warnings over a slice of samples.
pub fn summarize_hp3458a_errors(samples: &[Cal72Sample]) -> Hp3458aErrorSummary {
    let refs: Vec<&Cal72Sample> = samples.iter().collect();
    summarize_hp3458a_errors_refs(&refs)
}

/// Aggregates A3 faults, A5 NVRAM warnings, and non-A3 hardware warnings over borrowed sample refs.
pub fn summarize_hp3458a_errors_refs(samples: &[&Cal72Sample]) -> Hp3458aErrorSummary {
    let mut summary = Hp3458aErrorSummary::default();
    let total = samples.len();
    let mut last_a3_idx: Option<usize> = None;
    let mut last_nvram_idx: Option<usize> = None;
    let mut last_non_a3_idx: Option<usize> = None;

    for (idx, s) in samples.iter().enumerate() {
        if s.err_codes.trim().is_empty() {
            continue;
        }
        let parsed = parse_hp3458a_err_codes(&s.err_codes);
        let a3_entries: Vec<&str> = parsed
            .iter()
            .filter(|e| e.kind == Hp3458aErrorKind::A3HardwareFault)
            .map(|e| e.raw.as_str())
            .collect();
        if !a3_entries.is_empty() {
            summary.a3_fault_count += 1;
            last_a3_idx = Some(idx);
            summary.latest_a3_fault = Some((s.timestamp_utc, a3_entries.join(" | ")));
        }

        let nvram_entries: Vec<&str> = parsed
            .iter()
            .filter(|e| e.kind == Hp3458aErrorKind::A5NvramWarning)
            .map(|e| e.raw.as_str())
            .collect();
        if !nvram_entries.is_empty() {
            summary.a5_nvram_warning_count += 1;
            last_nvram_idx = Some(idx);
            summary.latest_a5_nvram_warning = Some((s.timestamp_utc, nvram_entries.join(" | ")));
        }

        let non_a3_entries: Vec<&str> = parsed
            .iter()
            .filter(|e| e.kind == Hp3458aErrorKind::NonA3HardwareWarning)
            .map(|e| e.raw.as_str())
            .collect();
        if !non_a3_entries.is_empty() {
            summary.non_a3_warning_count += 1;
            last_non_a3_idx = Some(idx);
            summary.latest_non_a3_warning = Some((s.timestamp_utc, non_a3_entries.join(" | ")));
        }
    }

    if let Some(i) = last_a3_idx {
        summary.a3_fault_on_latest = i + 1 == total;
        summary.clean_cycles_after_last_a3_fault = total.saturating_sub(i + 1);
    }
    if let Some(i) = last_nvram_idx {
        summary.a5_nvram_on_latest = i + 1 == total;
        summary.clean_cycles_after_last_a5_nvram = total.saturating_sub(i + 1);
    }
    if let Some(i) = last_non_a3_idx {
        summary.non_a3_on_latest = i + 1 == total;
        summary.clean_cycles_after_last_non_a3 = total.saturating_sub(i + 1);
    }

    summary
}

/// Result of inspecting the header of an existing slot CSV before appending to it.
enum SlotCsvLayout {
    /// Header already ends with the `temp_imputed` column.
    Current,
    /// Native header without the `temp_imputed` column.
    Legacy,
    /// Anything else (external layout, unreadable); rows are written in the legacy layout.
    Other,
}

fn detect_slot_csv_layout(text: &str) -> SlotCsvLayout {
    let Some(header) = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
    else {
        return SlotCsvLayout::Other;
    };
    if header.starts_with("timestamp_utc|elapsed_hours|slot_id|") {
        return SlotCsvLayout::Current;
    }
    if header.starts_with("timestamp_utc,elapsed_hours,slot_id,") {
        return SlotCsvLayout::Legacy;
    }
    SlotCsvLayout::Other
}

/// Rewrites a legacy-header slot CSV (version 1) to the current version with the same step chain
/// that reads use (`record_upgrade`): header and every data row get the current column count
/// (short rows are padded with empty fields, then `temp_imputed = 0`) and the file gets its
/// version comment. No existing value changes. Returns `Ok(false)` without touching the file if
/// any row is wider than the legacy layout.
///
/// Before the file is replaced, its original bytes are copied once to `<file name>.pre-migration`
/// (an existing copy is never overwritten). If that copy cannot be made, nothing is migrated:
/// `Ok(false)` is returned and `notes` receives one warning.
fn migrate_legacy_slot_csv(
    csv_path: &Path,
    text: &str,
    notes: &mut Vec<String>,
) -> Result<bool, Cal72Error> {
    // The version steps live in `record_upgrade`; this keeps the in-place replacement and the
    // `.pre-migration` copy of the original.
    let Ok((out, _)) = crate::record_upgrade::upgrade_slot_csv_text(text) else {
        return Ok(false);
    };
    let mut backup_name = csv_path.file_name().unwrap_or_default().to_os_string();
    backup_name.push(".pre-migration");
    let backup = csv_path.with_file_name(backup_name);
    if !backup.is_file() {
        let copied = (|| -> std::io::Result<()> {
            let original = fs::read(csv_path)?;
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&backup)?;
            f.write_all(&original)?;
            f.flush()?;
            f.sync_all()
        })();
        if let Err(e) = copied {
            notes.push(format!(
                "Slot file {} was not migrated to the new column layout because its backup copy {} could not be created: {e}",
                csv_path.display(),
                backup.display()
            ));
            return Ok(false);
        }
    }
    let tmp = csv_path.with_extension("csv.tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(out.as_bytes())?;
        f.flush()?;
        f.sync_all()?;
    }
    fs::rename(&tmp, csv_path)?;
    Ok(true)
}

/// Reads only the leading comment/header lines of a slot CSV (up to 8 KiB / 32 lines) so
/// appending a new sample stays O(1) regardless of file size.
fn read_csv_header_snippet(csv_path: &Path) -> std::io::Result<String> {
    use std::io::BufRead;
    let file = File::open(csv_path)?;
    let mut reader = std::io::BufReader::new(file);
    let mut out = String::new();
    let mut line = String::new();
    for _ in 0..32 {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        out.push_str(&line);
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            // Reached the first non-comment (header) line.
            break;
        }
        if out.len() >= 8_192 {
            break;
        }
    }
    Ok(out)
}

/// Appends one `Cal72Sample` to `csv_path`, creating parent directories and writing the CSV header
/// when the file is new or empty, and flushing + `sync_data()` immediately for crash resilience.
pub fn append_sample_csv(csv_path: &Path, sample: &Cal72Sample) -> Result<(), Cal72Error> {
    append_sample_csv_noted(csv_path, sample, &mut Vec::new())
}

/// Like [`append_sample_csv`], and pushes one message onto `notes` for each non-fatal problem
/// (for example a slot file that could not be migrated), for the caller to log.
pub fn append_sample_csv_noted(
    csv_path: &Path,
    sample: &Cal72Sample,
    notes: &mut Vec<String>,
) -> Result<(), Cal72Error> {
    if let Some(parent) = csv_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let write_header = !csv_path.exists() || fs::metadata(csv_path)?.len() == 0;
    // Read only the leading header/comment lines (O(1)) instead of reading the entire CSV file
    // twice on every append, which previously grew O(N) over multi-day stability sessions.
    let mut legacy_rows = false;
    if !write_header {
        let header_snippet = read_csv_header_snippet(csv_path);
        if let Ok(ref snippet) = header_snippet {
            if let Some(found) = crate::record_upgrade::slot_csv_version(snippet) {
                if found > crate::record_upgrade::SLOT_CSV_SCHEMA_VERSION {
                    return Err(Cal72Error::Parse(
                        crate::record_upgrade::UpgradeError::Newer {
                            what: "The slot file",
                            found,
                            supported: crate::record_upgrade::SLOT_CSV_SCHEMA_VERSION,
                        }
                        .to_string(),
                    ));
                }
            }
            match detect_slot_csv_layout(snippet) {
                SlotCsvLayout::Current => {}
                SlotCsvLayout::Legacy => {
                    // Only read the full file in the one-time legacy-header migration case.
                    legacy_rows = match fs::read_to_string(csv_path) {
                        Ok(full_text) => {
                            !migrate_legacy_slot_csv(csv_path, &full_text, notes).unwrap_or(false)
                        }
                        Err(_) => true,
                    };
                }
                SlotCsvLayout::Other => legacy_rows = true,
            }
        } else {
            legacy_rows = true;
        }
    }
    let needs_leading_newline = if !write_header {
        use std::io::{Read, Seek, SeekFrom};
        let mut rf = File::open(csv_path)?;
        let len = rf.metadata()?.len();
        if len > 0 {
            rf.seek(SeekFrom::End(-1))?;
            let mut last = [0u8; 1];
            rf.read_exact(&mut last)?;
            last[0] != b'\n'
        } else {
            false
        }
    } else {
        false
    };
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(csv_path)?;
    if write_header {
        writeln!(
            f,
            "{}{}",
            crate::record_upgrade::SLOT_CSV_VERSION_PREFIX,
            crate::record_upgrade::SLOT_CSV_SCHEMA_VERSION
        )?;
        writeln!(f, "{CAL72_CSV_HEADER}")?;
    } else if needs_leading_newline {
        // Recover cleanly from a torn last line (e.g. crash mid-write) so the new sample
        // is never concatenated onto the partial row.
        writeln!(f)?;
    }
    if legacy_rows {
        writeln!(f, "{}", sample.to_csv_line_legacy())?;
    } else {
        writeln!(f, "{}", sample.to_csv_line())?;
    }
    f.flush()?;
    f.sync_data()?;
    Ok(())
}

/// Overwrites `csv_path` atomically with a normalized, chronologically sorted sequence of samples
/// (used when seeding/merging an imported external tool log into a tracked slot CSV).
pub fn write_all_samples_csv(csv_path: &Path, samples: &[Cal72Sample]) -> Result<(), Cal72Error> {
    if let Some(parent) = csv_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let tmp = csv_path.with_extension("csv.tmp");
    {
        let mut f = File::create(&tmp)?;
        writeln!(
            f,
            "{}{}",
            crate::record_upgrade::SLOT_CSV_VERSION_PREFIX,
            crate::record_upgrade::SLOT_CSV_SCHEMA_VERSION
        )?;
        writeln!(f, "{CAL72_CSV_HEADER}")?;
        for s in samples {
            writeln!(f, "{}", s.to_csv_line())?;
        }
        f.flush()?;
        f.sync_all()?;
    }
    fs::rename(&tmp, csv_path)?;
    Ok(())
}

/// Splits RFC-4180 CSV text into logical records, keeping embedded `\n` / `\r\n` inside
/// double-quoted fields attached to their parent record so multiline annotations round-trip cleanly.
pub(crate) fn split_csv_records(text: &str) -> Vec<String> {
    let mut records = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                cur.push('"');
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push(chars.next().unwrap());
                } else {
                    in_quotes = !in_quotes;
                }
            }
            '\r' if !in_quotes => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                records.push(std::mem::take(&mut cur));
            }
            '\n' if !in_quotes => {
                records.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        records.push(cur);
    }
    records
}

/// Splits a delimited CSV/DSV line honoring RFC-4180 double-quoted fields.
pub(crate) fn split_delimited_line(line: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    let _ = chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == delim {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Copies an existing slot CSV to a unique dated archive file before an import overwrites it,
/// returning `Ok(Some(archive_path))` when a backup was created or `Ok(None)` if no file existed.
pub fn backup_csv_before_overwrite(csv_path: &Path) -> Result<Option<PathBuf>, Cal72Error> {
    if !csv_path.is_file() {
        return Ok(None);
    }
    let meta = fs::metadata(csv_path)?;
    if meta.len() == 0 {
        return Ok(None);
    }
    let parent = csv_path.parent().unwrap_or_else(|| Path::new("."));
    let archive_dir = parent.join("archive");
    fs::create_dir_all(&archive_dir)?;
    let stem = csv_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("slot");
    let stamp = Utc::now().format("%Y%m%d_%H%M%S");
    let mut candidate = archive_dir.join(format!("{stem}_pre_import_{stamp}.csv"));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = archive_dir.join(format!("{stem}_pre_import_{stamp}_{suffix}.csv"));
        suffix = suffix.saturating_add(1);
    }
    let original = fs::read(csv_path)?;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&candidate)?;
    f.write_all(&original)?;
    f.flush()?;
    f.sync_all()?;
    Ok(Some(candidate))
}

/// Removes duplicate rows sharing the same `(timestamp_utc, meter_id)` (or matching `timestamp_utc`
/// when one row has an empty `meter_id`), keeping the richer record (more `extra_constants`,
/// non-fault over fault, non-empty annotation/calstr). Returns the number of duplicates removed.
pub fn deduplicate_samples(samples: &mut Vec<Cal72Sample>) -> usize {
    if samples.len() <= 1 {
        return 0;
    }
    samples.sort_by_key(|s| s.timestamp_utc);
    let before = samples.len();
    let mut deduped: Vec<Cal72Sample> = Vec::with_capacity(before);
    for s in samples.drain(..) {
        let s_id = s.meter_id.trim();
        let dup_pos = deduped.iter().rposition(|existing| {
            if existing.timestamp_utc != s.timestamp_utc {
                return false;
            }
            let e_id = existing.meter_id.trim();
            e_id.eq_ignore_ascii_case(s_id) || e_id.is_empty() || s_id.is_empty()
        });
        if let Some(idx) = dup_pos {
            let existing = &deduped[idx];
            let score = |row: &Cal72Sample| -> (u8, usize, u8, u8) {
                (
                    u8::from(row.has_valid_cal72()),
                    row.extra_constants.len(),
                    u8::from(row.annotation.as_deref().is_some_and(|a| !a.is_empty())),
                    u8::from(!row.calstr.trim().is_empty()),
                )
            };
            if score(&s) > score(existing) {
                deduped[idx] = s;
            }
        } else {
            deduped.push(s);
        }
    }
    let removed = before.saturating_sub(deduped.len());
    *samples = deduped;
    removed
}

/// Loads native `cal5700` `CAL72` CSV rows (or transparently falls back to `ingest_external_log`
/// if the file uses an external tool's column layout), tolerating invalid UTF-8 bytes and corrupt
/// lines while reporting any skipped lines in `warnings`.
pub fn load_slot_csv_with_diagnostics(
    csv_path: &Path,
    slot_id_fallback: &str,
) -> Result<(Vec<Cal72Sample>, Vec<String>), Cal72Error> {
    if !csv_path.exists() {
        return Ok((Vec::new(), Vec::new()));
    }
    let raw_bytes = fs::read(csv_path)?;
    let mut warnings = Vec::new();
    let mut text = match String::from_utf8(raw_bytes) {
        Ok(s) => s,
        Err(e) => {
            let lossy = String::from_utf8_lossy(e.as_bytes()).into_owned();
            let bad_utf8_lines = lossy.lines().filter(|l| l.contains('\u{FFFD}')).count();
            warnings.push(format!(
                "{}: recovered from invalid UTF-8 bytes on {} line(s) using lossy decoding",
                csv_path.display(),
                bad_utf8_lines.max(1)
            ));
            lossy
        }
    };
    // An older slot file is upgraded in memory (the file itself is only rewritten by the append
    // path, which keeps a `.pre-migration` copy); a newer one is refused. A file the chain cannot
    // upgrade (a row wider than its version allows) is read as it is, as before.
    if crate::record_upgrade::slot_csv_version(&text).is_some() {
        match crate::record_upgrade::upgrade_slot_csv_text(&text) {
            Ok((upgraded, _)) => text = upgraded,
            Err(e @ crate::record_upgrade::UpgradeError::Newer { .. }) => {
                return Err(Cal72Error::Parse(e.to_string()))
            }
            Err(_) => {}
        }
    }
    let mut first_non_empty = None;
    let mut raw_lines = Vec::new();
    for line in split_csv_records(&text) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if first_non_empty.is_none() && !trimmed.starts_with('#') {
            first_non_empty = Some(trimmed.to_string());
        }
        raw_lines.push(line);
    }

    let Some(header) = first_non_empty else {
        return Ok((Vec::new(), warnings));
    };

    let is_pipe_native = header.starts_with("timestamp_utc|elapsed_hours|slot_id|");
    let is_csv_native = header.starts_with("timestamp_utc,elapsed_hours,slot_id,");
    if is_pipe_native || is_csv_native {
        let mut out = Vec::new();
        let mut skipped_lines = 0usize;
        for (idx, line) in raw_lines.iter().enumerate() {
            let t = line.trim();
            if idx == 0
                || t.is_empty()
                || t.starts_with('#')
                || t.starts_with("timestamp_utc|")
                || t.starts_with("timestamp_utc,")
            {
                continue;
            }
            let cols = if is_pipe_native {
                pandora_transport::split_pipe_fields(t)
            } else {
                split_delimited_line(t, ',')
            };
            if cols.len() < 8 {
                skipped_lines += 1;
                continue;
            }
            let Ok(ts) = DateTime::parse_from_rfc3339(&cols[0]).map(|d| d.with_timezone(&Utc))
            else {
                skipped_lines += 1;
                continue;
            };
            let is_fault = cols[4].eq_ignore_ascii_case("FAULT");
            let temp_c = match cols[5].parse::<f64>() {
                Ok(v) if v.is_finite() => v,
                _ if is_fault && cols[5].trim().is_empty() => f64::NAN,
                _ => {
                    skipped_lines += 1;
                    continue;
                }
            };
            let cal72 = match cols[6].parse::<f64>() {
                Ok(v) if v.is_finite() => v,
                _ if is_fault && cols[6].trim().is_empty() => f64::NAN,
                _ => {
                    skipped_lines += 1;
                    continue;
                }
            };
            let elapsed_hours = cols[1].parse::<f64>().unwrap_or(0.0);
            let cal72_ppm = if !cal72.is_finite() {
                f64::NAN
            } else {
                cols[7].parse::<f64>().unwrap_or(0.0)
            };
            let parse_opt = |i: usize| -> Option<f64> {
                cols.get(i)
                    .and_then(|s| (!s.is_empty()).then(|| s.parse::<f64>().ok()).flatten())
            };
            let mut extra_constants = BTreeMap::new();
            if let Some(extra_raw) = cols.get(17) {
                for kv in extra_raw.split(';') {
                    if let Some((k, v)) = kv.split_once('=') {
                        let kt = k.trim();
                        if !kt.is_empty() {
                            if let Ok(fv) = v.trim().parse::<f64>() {
                                if fv.is_finite() {
                                    extra_constants.insert(kt.to_string(), fv);
                                }
                            }
                        }
                    }
                }
            }
            out.push(Cal72Sample {
                timestamp_utc: ts,
                elapsed_hours,
                slot_id: if cols[2].is_empty() {
                    slot_id_fallback.to_string()
                } else {
                    cols[2].clone()
                },
                meter_id: cols[3].clone(),
                event_kind: cols[4].clone(),
                temp_c,
                temp_imputed: cols
                    .get(23)
                    .is_some_and(|s| matches!(s.trim(), "1" | "true" | "TRUE" | "True")),
                cal72,
                cal72_ppm,
                cal73: parse_opt(8),
                cal_40k_ohm: parse_opt(9),
                cal_7v_ref: parse_opt(10),
                calnum: cols.get(11).and_then(|s| s.parse::<u32>().ok()),
                dcv_mean_v: parse_opt(12),
                rms_noise_ppm: parse_opt(13),
                allan_dev_ppm: parse_opt(14),
                nplc1_vs_100_ppm: parse_opt(15),
                err_codes: cols.get(16).cloned().unwrap_or_default(),
                extra_constants,
                env_temp_c: parse_opt(18),
                env_rh_pct: parse_opt(19),
                env_pressure_hpa: parse_opt(20),
                calstr: cols.get(21).cloned().unwrap_or_default(),
                annotation: cols
                    .get(22)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
            });
        }
        if skipped_lines > 0 {
            warnings.push(format!(
                "{}: skipped {} malformed/corrupt CSV line(s) while preserving {} valid row(s)",
                csv_path.display(),
                skipped_lines,
                out.len()
            ));
        }
        renormalize_samples(&mut out);
        return Ok((out, warnings));
    }

    let imported = ingest_external_log(csv_path, slot_id_fallback)?;
    Ok((imported, warnings))
}

/// Loads native `cal5700` `CAL72` CSV rows (or transparently falls back to `ingest_external_log`
/// if the file uses an external tool's column layout).
pub fn load_slot_csv(
    csv_path: &Path,
    slot_id_fallback: &str,
) -> Result<Vec<Cal72Sample>, Cal72Error> {
    load_slot_csv_with_diagnostics(csv_path, slot_id_fallback).map(|(rows, _)| rows)
}

/// Re-sorts samples chronologically and recomputes `elapsed_hours` and `cal72_ppm` relative to
/// the first valid (non-FAULT) sample (`t0`, `cal72_0`) so merged/resumed logs share a single
/// consistent baseline.
pub fn renormalize_samples(samples: &mut [Cal72Sample]) {
    samples.sort_by_key(|s| s.timestamp_utc);
    if samples.is_empty() {
        return;
    }
    let baseline = samples
        .iter()
        .find(|s| s.has_valid_cal72())
        .map(|s| (s.timestamp_utc, s.cal72));
    match baseline {
        Some((t0, c0)) => {
            for s in samples.iter_mut() {
                let dt_secs = (s.timestamp_utc - t0).num_milliseconds() as f64 / 1000.0;
                s.elapsed_hours = (dt_secs / 3600.0).max(0.0);
                if s.cal72.is_finite() {
                    s.cal72_ppm = ((s.cal72 - c0) / c0) * 1e6;
                } else {
                    s.cal72_ppm = f64::NAN;
                }
            }
        }
        None => {
            let t0 = samples[0].timestamp_utc;
            for s in samples.iter_mut() {
                let dt_secs = (s.timestamp_utc - t0).num_milliseconds() as f64 / 1000.0;
                s.elapsed_hours = (dt_secs / 3600.0).max(0.0);
                s.cal72_ppm = f64::NAN;
            }
        }
    }
}

/// Returns a non-destructive derived slice of `samples` starting at `origin_idx`,
/// re-anchoring `elapsed_hours` (`0.0 h` / `Day 0.000`) and `cal72_ppm` (`0.000 ppm`)
/// to the first valid non-FAULT sample at or after `samples[origin_idx]`.
///
/// When `origin_idx` is `None`, `Some(0)`, or out of bounds, returns `samples.to_vec()` unchanged.
pub fn reanchor_samples_at_epoch(
    samples: &[Cal72Sample],
    origin_idx: Option<usize>,
) -> Vec<Cal72Sample> {
    let Some(idx) = origin_idx.filter(|&i| i > 0 && i < samples.len()) else {
        return samples.to_vec();
    };
    let mut out = samples[idx..].to_vec();
    let baseline = out
        .iter()
        .find(|s| s.has_valid_cal72())
        .map(|s| (s.timestamp_utc, s.cal72));
    if let Some((t0, c0)) = baseline {
        for s in out.iter_mut() {
            let dt_secs = (s.timestamp_utc - t0).num_milliseconds() as f64 / 1000.0;
            s.elapsed_hours = (dt_secs / 3600.0).max(0.0);
            if s.has_valid_cal72() {
                s.cal72_ppm = ((s.cal72 - c0) / c0) * 1e6;
            } else {
                s.cal72_ppm = f64::NAN;
            }
        }
    }
    out
}

/// Resolves the anchor index for a shared UTC epoch timestamp across any timestamped series.
///
/// Returns the index of the earliest valid (non-FAULT) sample whose timestamp is at or after
/// `epoch_utc`:
/// - If the series started at or after `epoch_utc`, returns the first valid sample index so no
///   data is dropped.
/// - `FAULT` / invalid rows are always skipped and never selected as the epoch anchor.
/// - If the series has no valid samples at or after `epoch_utc`, returns `None`.
pub fn resolve_epoch_index_for_timestamp<T, FTime, FValid>(
    samples: &[T],
    epoch_utc: DateTime<Utc>,
    mut time_of: FTime,
    mut is_valid: FValid,
) -> Option<usize>
where
    FTime: FnMut(&T) -> DateTime<Utc>,
    FValid: FnMut(&T) -> bool,
{
    let mut best: Option<(usize, DateTime<Utc>)> = None;
    for (idx, s) in samples.iter().enumerate() {
        if !is_valid(s) {
            continue;
        }
        let ts = time_of(s);
        if ts >= epoch_utc {
            match best {
                None => best = Some((idx, ts)),
                Some((_, best_ts)) if ts < best_ts => best = Some((idx, ts)),
                _ => {}
            }
        }
    }
    best.map(|(idx, _)| idx)
}

/// Convenience wrapper around [`resolve_epoch_index_for_timestamp`] for [`Cal72Sample`] series,
/// excluding `FAULT` rows (`!s.has_valid_cal72()`).
pub fn resolve_cal72_epoch_index_at_utc(
    samples: &[Cal72Sample],
    epoch_utc: DateTime<Utc>,
) -> Option<usize> {
    resolve_epoch_index_for_timestamp(
        samples,
        epoch_utc,
        |s| s.timestamp_utc,
        |s| s.has_valid_cal72(),
    )
}

/// Returns a non-destructive derived slice of `samples` anchored to a shared UTC `epoch_utc`.
///
/// - Resolves the anchor to the earliest valid (non-FAULT) sample with `timestamp_utc >= epoch_utc`.
/// - Re-anchors `elapsed_hours` relative to `epoch_utc` (`>= 0.0 h`) so all meters/series share
///   the exact same `t = 0` timeline even when a series started after `epoch_utc`.
/// - Re-anchors `cal72_ppm` (`0.000 ppm`) to that resolved valid anchor sample.
/// - When `epoch_utc` is `None`, returns `samples.to_vec()` unchanged.
/// - When `samples` has no valid (non-FAULT) samples at or after `epoch_utc`, returns an empty `Vec`.
pub fn reanchor_samples_at_epoch_utc(
    samples: &[Cal72Sample],
    epoch_utc: Option<DateTime<Utc>>,
) -> Vec<Cal72Sample> {
    let Some(t_epoch) = epoch_utc else {
        return samples.to_vec();
    };
    let Some(idx) = resolve_cal72_epoch_index_at_utc(samples, t_epoch) else {
        return Vec::new();
    };
    let mut out = samples[idx..].to_vec();
    let c0 = out[0].cal72;
    for s in out.iter_mut() {
        let dt_secs = (s.timestamp_utc - t_epoch).num_milliseconds() as f64 / 1000.0;
        s.elapsed_hours = (dt_secs / 3600.0).max(0.0);
        if s.has_valid_cal72() {
            s.cal72_ppm = ((s.cal72 - c0) / c0) * 1e6;
        } else {
            s.cal72_ppm = f64::NAN;
        }
    }
    out
}

/// Parses an operator-supplied UTC epoch timestamp string into `DateTime<Utc>`.
///
/// Accepts RFC 3339 (`2026-12-03T12:34:56Z`), `YYYY-MM-DD HH:MM:SS UTC`,
/// `YYYY-MM-DD HH:MM:SS`, `YYYY-MM-DD HH:MM`, or `YYYY-MM-DD` (00:00:00 UTC).
pub fn parse_epoch_utc_input(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    let stripped = trimmed
        .strip_suffix("UTC")
        .or_else(|| trimmed.strip_suffix("utc"))
        .or_else(|| trimmed.strip_suffix('Z'))
        .or_else(|| trimmed.strip_suffix('z'))
        .unwrap_or(trimmed)
        .trim();
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(stripped, fmt) {
            return Some(DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc));
        }
    }
    if let Ok(nd) = NaiveDate::parse_from_str(stripped, "%Y-%m-%d") {
        let ndt = nd.and_hms_opt(0, 0, 0)?;
        return Some(DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc));
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlashDateOrder {
    MonthDayYear,
    DayMonthYear,
}

fn parse_clock_hms(raw_time: &str) -> Option<(u32, u32, u32, u32)> {
    let t = raw_time.trim().trim_matches('"');
    if t.is_empty() {
        return None;
    }
    let upper = t.to_ascii_uppercase();
    let (core, is_pm, is_am) = if let Some(s) = upper.strip_suffix("PM") {
        (s.trim(), true, false)
    } else if let Some(s) = upper.strip_suffix("AM") {
        (s.trim(), false, true)
    } else {
        (upper.as_str(), false, false)
    };
    let parts: Vec<&str> = core.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let mut hh: u32 = parts[0].trim().parse().ok()?;
    let mm: u32 = parts[1].trim().parse().ok()?;
    let (ss, nanos) = if let Some(sec_str) = parts.get(2) {
        let sec_f: f64 = sec_str.trim().parse().ok()?;
        let s_whole = sec_f.trunc() as u32;
        let ns = ((sec_f.fract().abs()) * 1e9).round() as u32;
        (s_whole, ns.min(999_999_999))
    } else {
        (0, 0)
    };
    if is_pm && hh < 12 {
        hh += 12;
    } else if is_am && hh == 12 {
        hh = 0;
    }
    if hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    Some((hh, mm, ss, nanos))
}

fn parse_calendar_date(raw_date: &str, order: SlashDateOrder) -> Option<NaiveDate> {
    let d = raw_date.trim().trim_matches('"');
    if d.is_empty() {
        return None;
    }
    if let Ok(nd) = NaiveDate::parse_from_str(d, "%Y-%m-%d") {
        return Some(nd);
    }
    if let Ok(nd) = NaiveDate::parse_from_str(d, "%d %b %Y") {
        return Some(nd);
    }
    let sep = if d.contains('/') {
        '/'
    } else if d.contains('-') {
        '-'
    } else {
        return None;
    };
    let parts: Vec<&str> = d.split(sep).collect();
    if parts.len() != 3 {
        return None;
    }
    let a: i32 = parts[0].trim().parse().ok()?;
    let b: u32 = parts[1].trim().parse().ok()?;
    let c: i32 = parts[2].trim().parse().ok()?;
    if parts[0].trim().len() == 4 {
        return NaiveDate::from_ymd_opt(a, b, c as u32);
    }
    let year = if (0..100).contains(&c) { 2000 + c } else { c };
    let (month, day) = match order {
        SlashDateOrder::MonthDayYear => {
            if a > 12 && b <= 12 {
                (b, a as u32)
            } else {
                (a as u32, b)
            }
        }
        SlashDateOrder::DayMonthYear => {
            if b > 12 && a <= 12 {
                (a as u32, b)
            } else {
                (b, a as u32)
            }
        }
    };
    NaiveDate::from_ymd_opt(year, month, day)
}

/// Parses timestamps across ISO-8601 (with offsets), `YYYY-MM-DD HH:MM:SS`, xDevs `DD/MM/YYYY-HH:MM:SS`,
/// US/EU slash dates (`M/D/YY H:MM`, `DD/MM/YYYY HH:MM:SS`), `DD Mon YYYY [HH:MM[:SS]]`,
/// and Unix epoch seconds. Naive local timestamps without an explicit offset are treated as UTC.
fn parse_flexible_timestamp_ordered(
    raw: &str,
    base_epoch: DateTime<Utc>,
    slash_order: SlashDateOrder,
) -> Option<DateTime<Utc>> {
    let s = raw.trim().trim_matches('"');
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    // Unix epoch seconds (e.g. `1705600000` or `1705600000.25`) or relative elapsed seconds
    if let Ok(num) = s.parse::<f64>() {
        if num > 1_000_000_000.0 && num < 5_000_000_000.0 {
            let secs = num.trunc() as i64;
            let nsecs = ((num.fract().abs()) * 1e9) as u32;
            return Utc.timestamp_opt(secs, nsecs).single();
        }
        if (0.0..1.0e8).contains(&num) {
            let ms = (num * 1000.0).round() as i64;
            return Some(base_epoch + chrono::Duration::milliseconds(ms));
        }
    }

    // Combined xDevs `DD/MM/YYYY-HH:MM:SS`
    if let Some((d_part, t_part)) = s.split_once('-') {
        if d_part.contains('/') && t_part.contains(':') {
            if let (Some(nd), Some((hh, mm, ss, ns))) = (
                parse_calendar_date(d_part, SlashDateOrder::DayMonthYear),
                parse_clock_hms(t_part),
            ) {
                if let Some(ndt) = nd.and_hms_nano_opt(hh, mm, ss, ns) {
                    return Some(Utc.from_utc_datetime(&ndt));
                }
            }
        }
    }

    // Space-separated `<date> <time>` (including AM/PM)
    if let Some((d_part, t_part)) = s.split_once(' ') {
        if let (Some(nd), Some((hh, mm, ss, ns))) = (
            parse_calendar_date(d_part, slash_order),
            parse_clock_hms(t_part),
        ) {
            if let Some(ndt) = nd.and_hms_nano_opt(hh, mm, ss, ns) {
                return Some(Utc.from_utc_datetime(&ndt));
            }
        }
    }

    let dt_formats = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%d %b %Y %H:%M:%S",
        "%d %b %Y %H:%M",
    ];
    for fmt in dt_formats {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(Utc.from_utc_datetime(&ndt));
        }
    }

    if let Some(nd) = parse_calendar_date(s, slash_order) {
        if let Some(ndt) = nd.and_hms_opt(0, 0, 0) {
            return Some(Utc.from_utc_datetime(&ndt));
        }
    }
    None
}

/// Coalesces unquoted HPL sub-index commas in CSV header rows (for example,
/// `...,CAL? 72,CAL? 1,1 40k,CAL? 2,1 Vref,CAL? 1,1 Dev,CAL? 2,1 Dev,...` where `CAL? 1,1` was
/// written without CSV quotes, shifting subsequent header columns relative to data columns).
fn coalesce_unquoted_hpl_header_tokens(raw_headers: &[String], delim: char) -> Vec<String> {
    if delim != ',' {
        return raw_headers.to_vec();
    }
    let mut out = Vec::with_capacity(raw_headers.len());
    let mut i = 0;
    while i < raw_headers.len() {
        let cur = raw_headers[i].trim();
        let cur_low = cur.to_ascii_lowercase();
        if i + 1 < raw_headers.len()
            && (cur_low == "cal? 1"
                || cur_low == "cal? 2"
                || cur_low == "cal?1"
                || cur_low == "cal?2")
        {
            let nxt = raw_headers[i + 1].trim();
            if nxt == "1" || nxt.starts_with("1 ") || nxt.starts_with("1_") {
                out.push(format!("{cur},{nxt}"));
                i += 2;
                continue;
            }
        }
        out.push(cur.to_string());
        i += 1;
    }
    out
}

fn header_recognition_score(cols: &[String]) -> usize {
    let mut score = 0;
    for raw in cols {
        let h = raw.trim().to_ascii_lowercase();
        if h.is_empty() {
            continue;
        }
        if h == "date"
            || h == "time"
            || h.contains("timestamp")
            || h.contains("datetime")
            || h.contains("cal72")
            || h.contains("cal_72")
            || h.contains("cal? 72")
            || h.contains("cal?72")
            || h.contains("temp")
            || h.contains("3458")
            || h.contains("volt_dc")
            || h.contains("ppm")
        {
            score += 1;
        }
    }
    score
}

fn infer_slash_date_order(rows: &[Vec<String>], col_idx: usize, delim: char) -> SlashDateOrder {
    for cols in rows {
        let Some(cell) = cols.get(col_idx) else {
            continue;
        };
        let d_part = cell
            .trim()
            .trim_matches('"')
            .split([' ', '-'])
            .next()
            .unwrap_or("");
        if d_part.contains('/') {
            let parts: Vec<&str> = d_part.split('/').collect();
            if parts.len() == 3 && parts[0].len() <= 2 {
                if let (Ok(a), Ok(b)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) {
                    if b > 12 && a <= 12 {
                        return SlashDateOrder::MonthDayYear;
                    }
                    if a > 12 && b <= 12 {
                        return SlashDateOrder::DayMonthYear;
                    }
                }
            }
        }
    }
    if matches!(delim, ';' | '|') {
        SlashDateOrder::DayMonthYear
    } else {
        SlashDateOrder::MonthDayYear
    }
}

/// Explicit source format selector for the UI's `Import Data` menu items.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ExternalLogFormat {
    /// Automatically detects `tin-/3458a_diag` transcripts/dumps, xDevs legacy `ts;KEY = VAL|` DSVs,
    /// `X18` pipe/semicolon DSVs, Ian Johnston `WinGPIB` CSVs, `TestController` exports, or generic CSV/TSV logs.
    #[default]
    AutoDetect,
    /// Ian Johnston's `WinGPIB` 3458A `CAL? 72` CSV log (`SerialNumber` preamble + `Day,Date,Time,Temp,CAL? 72,...`).
    IanJohnstonWinGpib,
    /// `tin-/3458a_diag` autogenerated communication/footprint `.log`, `DUMP CAL VALUES` dump, or `X18` DSV.
    Tin3458aDiag,
    /// xDevs `X18` 14-column Textile pipe (`|...|`) or semicolon (`;`) DSV stability log.
    XdevsX18Dsv,
    /// Legacy xDevs internal Python 2.7 self-tagged pipe DSV (`DD/MM/YYYY-HH:MM:SS;CAL? ... = VAL|...`).
    XdevsLegacyKeyValDsv,
    /// TestController exported `.csv` or `.tab` datalog.
    TestController,
    /// Generic comma-, semicolon-, or tab-delimited `Timestamp + TEMP? + CAL? 72` file.
    GenericDelimited,
}

impl ExternalLogFormat {
    pub fn menu_label(self) -> &'static str {
        match self {
            Self::AutoDetect => "Auto-Detect External 3458A Log",
            Self::IanJohnstonWinGpib => "Ian Johnston WinGPIB 3458A CSV",
            Self::Tin3458aDiag => "tin-/3458a_diag Log / Cal Dump",
            Self::XdevsX18Dsv => "xDevs X18 Pipe / Semicolon DSV",
            Self::XdevsLegacyKeyValDsv => "xDevs legacy (do not use)",
            Self::TestController => "TestController CSV / TAB Export",
            Self::GenericDelimited => "Generic Timestamp + CAL? 72 CSV",
        }
    }
}

/// Generates a ready-to-edit example template file `(suggested_filename, contents)` for importing
/// historical 3458A calibration constants into `3458aStudy`.
pub fn generate_example_log_template(format: ExternalLogFormat) -> (&'static str, String) {
    match format {
        ExternalLogFormat::IanJohnstonWinGpib => (
            "3458a_wingpib_template.csv",
            "\
SerialNumber,MY45000001
Day,Date,Time,Temp,CAL? 72,\"CAL? 1,1 40k\",\"CAL? 2,1 Vref\",Notes
1,2026-11-01,08:00:00,35.2,0.997711420,39999.7232,7.18736439,[AUTO] ACAL DCV
2,2026-11-02,08:00:00,35.4,0.997711395,39999.7232,7.18736439,[AUTO] ACAL DCV
3,2026-11-03,08:00:00,35.1,0.997711450,39999.7232,7.18736439,[AUTO] ACAL DCV
"
            .to_string(),
        ),
        ExternalLogFormat::XdevsX18Dsv => (
            "3458a_xdevs_x18_template.dsv",
            "\
|_. Date/time |_. TEMP? |_. CAL? 1,1 40k |_. 2,1 LTZ |_. 78 R10kG |_. 79 R100kG |_. 71 DCV 1G |_. 70 DCV 100mV G |_. 86 R1k GO |_. 87 R10kGO |_. 176 ACAL T |_. 59 CAL 10V T |_. 97 DCI1mAG |_. CAL? 72 |
|01/11/2026-08:00:00| 35.2 | 39999.7232 | 7.18736439 | 1.00334496 | 1.00012594 | 1.00105381 | 0.99850120 | 1.00298709 | 1.00334551 | 35.18 | 35.548 | 0.99905562 | 1.00100395 |
|02/11/2026-08:00:00| 35.5 | 39999.7232 | 7.18736439 | 1.00334502 | 1.00012601 | 1.00105375 | 0.99850114 | 1.00298712 | 1.00334558 | 35.46 | 35.548 | 0.99905558 | 1.00100388 |
"
            .to_string(),
        ),
        ExternalLogFormat::XdevsLegacyKeyValDsv => (
            "3458a_xdevs_legacy_template.dsv",
            "\
01/11/2026-08:00:00;TEMP? = 35.2|01/11/2026-08:00:00;CAL? 1,1 = 39.9997232E+03|01/11/2026-08:00:00;CAL? 2,1 = 7.18736439E+00|01/11/2026-08:00:00;CAL? 78 R10kG = 1.00334496E+00|01/11/2026-08:00:00;CAL? 72 = 1.00100395E+00|
02/11/2026-08:00:00;TEMP? = 35.5|02/11/2026-08:00:00;CAL? 1,1 = 39.9997232E+03|02/11/2026-08:00:00;CAL? 2,1 = 7.18736439E+00|02/11/2026-08:00:00;CAL? 78 R10kG = 1.00334502E+00|02/11/2026-08:00:00;CAL? 72 = 1.00100388E+00|
"
            .to_string(),
        ),
        _ => (
            "3458a_import_template.csv",
            "\
# 3458aStudy Multi-Constant CSV Import Template
# Accepted timestamps: ISO-8601 (2026-11-01T08:00:00Z), YYYY-MM-DD HH:MM:SS, DD/MM/YYYY-HH:MM:SS, or Unix epoch seconds.
# Required columns: Timestamp, Temp_C, CAL72. Optional columns: CAL1_40k, CAL2_7V, CAL73, CAL78_R10k, CAL79_R100k, CAL71_DCV1V, CAL70_DCV100mV, CAL86_R1kO, CAL87_R10kO, CAL97_DCI1mA, Notes
Timestamp,Temp_C,CAL72,CAL1_40k,CAL2_7V,CAL73,CAL78_R10k,CAL71_DCV1V,Notes
2026-11-01T08:00:00Z,35.2,0.997711420,39999.7232,7.18736439,0.99785010,1.00024562,0.99776100,ACAL_ALL
2026-11-01T12:00:00Z,35.6,0.997711305,39999.7232,7.18736439,0.99785004,1.00024570,0.99776091,ACAL_ALL
2026-11-01T16:00:00Z,35.1,0.997711455,39999.7232,7.18736439,0.99785014,1.00024559,0.99776105,ACAL_ALL
"
            .to_string(),
        ),
    }
}

/// Clean-room importer for third-party 3458A CSV/DSV/TSV/LOG files.
pub fn ingest_external_log(path: &Path, slot_id: &str) -> Result<Vec<Cal72Sample>, Cal72Error> {
    ingest_external_log_with_format(path, slot_id, ExternalLogFormat::AutoDetect)
}

pub fn ingest_external_log_with_format(
    path: &Path,
    slot_id: &str,
    format: ExternalLogFormat,
) -> Result<Vec<Cal72Sample>, Cal72Error> {
    let raw = fs::read_to_string(path)?;
    ingest_external_log_str_with_format(&raw, slot_id, format)
}

pub fn ingest_external_log_str(raw: &str, slot_id: &str) -> Result<Vec<Cal72Sample>, Cal72Error> {
    ingest_external_log_str_with_format(raw, slot_id, ExternalLogFormat::AutoDetect)
}

/// Clean-room state-machine parser for `tin-/3458a_diag` autogenerated TX/RX communication logs
/// (`HH:MM:SS  TX  CAL? 72` / `HH:MM:SS  RX  982.330316E-03` / `10V gain received ...`) and
/// single-snapshot `DUMP CAL VALUES` key-value files (`CAL? 72` + `CAL? 1,1` + `CAL? 2,1` + `TEMP?`).
fn try_parse_tin_3458a_diag_log_or_dump(raw: &str, slot_id: &str) -> Option<Vec<Cal72Sample>> {
    let base_date = Utc::now().date_naive() - chrono::Duration::days(1);
    let mut active_date: NaiveDate = base_date;
    let mut prev_clock_secs: Option<u32> = None;
    let mut meter_id = String::from("HP3458A (3458a_diag)");
    let mut last_tx_cmd = String::new();
    let mut cur_temp_c: Option<f64> = None;
    let mut cur_40k: Option<f64> = None;
    let mut cur_7v: Option<f64> = None;
    let mut cur_cal73: Option<f64> = None;
    let mut cur_calnum: Option<u32> = None;
    let mut cur_errs: Vec<String> = Vec::new();
    let mut cur_extra: BTreeMap<String, f64> = BTreeMap::new();
    let mut samples: Vec<Cal72Sample> = Vec::new();
    let mut saw_tx_rx_markers = false;

    // Also track key-value constant dump (`CAL? N` -> value) if file is a `DUMP CAL VALUES` or `.dsv` snapshot
    let mut dump_cal72: Option<f64> = None;
    let mut dump_cal73: Option<f64> = None;
    let mut dump_40k: Option<f64> = None;
    let mut dump_7v: Option<f64> = None;
    let mut dump_temp: Option<f64> = None;
    let mut dump_extra: BTreeMap<String, f64> = BTreeMap::new();
    let mut dump_constant_hits = 0usize;

    let parse_first_float = |s: &str| -> Option<f64> {
        for tok in s.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '=' | '|' | '"'))
        {
            let clean = tok.trim();
            if clean.is_empty() {
                continue;
            }
            if let Ok(v) = clean.parse::<f64>() {
                if v.is_finite() {
                    return Some(v);
                }
            }
        }
        None
    };

    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        // Check for explicit date stamp anywhere on header/banner lines (`27.JUN.2026` or `YYYY-MM-DD`)
        if line.len() >= 10 {
            for word in line.split_whitespace() {
                let w = word.trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | '|'));
                if let Ok(nd) = NaiveDate::parse_from_str(w, "%Y-%m-%d") {
                    active_date = nd;
                } else if let Ok(nd) = NaiveDate::parse_from_str(&w.replace('.', " "), "%d %b %Y") {
                    active_date = nd;
                }
            }
        }

        // Check for TX / RX communication transcript lines (`[YYYY-MM-DD ]HH:MM:SS  TX  ...`)
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let mut ts_for_line: Option<DateTime<Utc>> = None;
        let mut body_start_tok = 0usize;

        if tokens.len() >= 2 {
            // Optional leading date + clock, or clock alone
            if let (Some(nd), Some((hh, mm, ss, ns))) = (
                parse_calendar_date(tokens[0], SlashDateOrder::DayMonthYear),
                parse_clock_hms(tokens[1]),
            ) {
                active_date = nd;
                prev_clock_secs = Some(hh * 3600 + mm * 60 + ss);
                ts_for_line = nd
                    .and_hms_nano_opt(hh, mm, ss, ns)
                    .map(|ndt| Utc.from_utc_datetime(&ndt));
                body_start_tok = 2;
            } else if let Some((hh, mm, ss, ns)) =
                parse_clock_hms(tokens[0].trim_matches(|c| c == '[' || c == ']'))
            {
                let cur_secs = hh * 3600 + mm * 60 + ss;
                if let Some(prev_s) = prev_clock_secs {
                    if cur_secs + 3600 < prev_s {
                        // Rolled past midnight (`23:59` -> `00:01`)
                        active_date += chrono::Duration::days(1);
                    }
                }
                prev_clock_secs = Some(cur_secs);
                ts_for_line = active_date
                    .and_hms_nano_opt(hh, mm, ss, ns)
                    .map(|ndt| Utc.from_utc_datetime(&ndt));
                body_start_tok = 1;
            }
        }

        if body_start_tok > 0 && tokens.len() > body_start_tok {
            let dir_tok = tokens[body_start_tok];
            let rest = tokens[body_start_tok + 1..].join(" ");
            if dir_tok.eq_ignore_ascii_case("TX") || dir_tok == "->" || dir_tok == ">>" {
                saw_tx_rx_markers = true;
                last_tx_cmd = rest.trim().to_ascii_uppercase();
                continue;
            } else if dir_tok.eq_ignore_ascii_case("RX") || dir_tok == "<-" || dir_tok == "<<" {
                saw_tx_rx_markers = true;
                let reply = rest.trim();
                if last_tx_cmd.starts_with("ID?") && !reply.is_empty() {
                    meter_id = format!("{} (3458a_diag)", reply.trim());
                } else if last_tx_cmd.starts_with("TEMP?") {
                    if let Some(tc) = parse_first_float(reply) {
                        if (10.0..=75.0).contains(&tc) {
                            cur_temp_c = Some(tc);
                        }
                    }
                } else if last_tx_cmd.starts_with("CAL? 1,") || last_tx_cmd == "CAL? 1" {
                    if let Some(v) = parse_first_float(reply) {
                        if (35_000.0..=45_000.0).contains(&v) {
                            cur_40k = Some(v);
                            cur_extra.insert("CAL1".to_string(), v);
                        }
                    }
                } else if last_tx_cmd.starts_with("CAL? 2,") || last_tx_cmd == "CAL? 2" {
                    if let Some(v) = parse_first_float(reply) {
                        if (6.5..=7.8).contains(&v) {
                            cur_7v = Some(v);
                            cur_extra.insert("CAL2".to_string(), v);
                        }
                    }
                } else if last_tx_cmd.starts_with("CAL? 73,")
                    || last_tx_cmd == "CAL? 73"
                    || last_tx_cmd.starts_with("CAL? 73 ")
                {
                    if let Some(v) = parse_first_float(reply) {
                        cur_cal73 = Some(v);
                        cur_extra.insert("CAL73".to_string(), v);
                    }
                } else if last_tx_cmd.starts_with("CALNUM?") {
                    cur_calnum = parse_first_float(reply).map(|v| v.round() as u32);
                } else if last_tx_cmd.starts_with("ERRSTR?") {
                    if let Some((code_s, msg_s)) = reply.split_once(',') {
                        if let Ok(code) = code_s.trim().parse::<i32>() {
                            if code != 0 {
                                let msg = msg_s.trim().trim_matches('"').trim();
                                if msg.is_empty() {
                                    cur_errs.push(code.to_string());
                                } else {
                                    cur_errs.push(format!("{code}:{msg}"));
                                }
                            }
                        }
                    }
                } else if last_tx_cmd == "CAL? 72"
                    || last_tx_cmd.starts_with("CAL? 72 ")
                    || last_tx_cmd.starts_with("CAL? 72,")
                {
                    if let Some(c72) = parse_first_float(reply) {
                        if (0.85..=1.15).contains(&c72) {
                            cur_extra.insert("CAL72".to_string(), c72);
                            let ts = ts_for_line.unwrap_or_else(Utc::now);
                            samples.push(Cal72Sample {
                                timestamp_utc: ts,
                                elapsed_hours: 0.0,
                                slot_id: slot_id.to_string(),
                                meter_id: meter_id.clone(),
                                event_kind: "3458A_DIAG".to_string(),
                                temp_c: cur_temp_c.unwrap_or(f64::NAN),
                                temp_imputed: false,
                                cal72: c72,
                                cal72_ppm: 0.0,
                                cal73: cur_cal73,
                                cal_40k_ohm: cur_40k,
                                cal_7v_ref: cur_7v,
                                calnum: cur_calnum,
                                dcv_mean_v: None,
                                rms_noise_ppm: None,
                                allan_dev_ppm: None,
                                nplc1_vs_100_ppm: None,
                                err_codes: std::mem::take(&mut cur_errs).join("|"),
                                extra_constants: cur_extra.clone(),
                                env_temp_c: None,
                                env_rh_pct: None,
                                env_pressure_hpa: None,
                                calstr: String::new(),
                                annotation: None,
                            });
                        }
                    }
                } else if let Some(idx) = parse_cal_key_number(&last_tx_cmd) {
                    if let Some(v) = parse_first_float(reply) {
                        cur_extra.insert(canonical_constant_key_for_index(idx), v);
                        if let Some(last_s) = samples.last_mut() {
                            if ts_for_line.map_or(true, |ts| {
                                (ts - last_s.timestamp_utc).num_seconds().abs() <= 180
                            }) {
                                last_s
                                    .extra_constants
                                    .insert(canonical_constant_key_for_index(idx), v);
                            }
                        }
                    }
                }
                last_tx_cmd.clear();
                continue;
            } else {
                // Summary log line such as `00:32:33  10V gain received  982.330316E-03`
                let full_rest = tokens[body_start_tok..].join(" ");
                let low_rest = full_rest.to_ascii_lowercase();
                if low_rest.contains("10v gain") || low_rest.contains("cal72") {
                    if let Some(val_str) = tokens.last() {
                        if let Ok(c72) = val_str.parse::<f64>() {
                            if (0.85..=1.15).contains(&c72) {
                                let ts = ts_for_line.unwrap_or_else(Utc::now);
                                let is_dup = samples.last().is_some_and(|prev| {
                                    (ts - prev.timestamp_utc).num_seconds().abs() <= 3
                                        && (prev.cal72 - c72).abs() < 1e-11
                                });
                                if !is_dup {
                                    samples.push(Cal72Sample {
                                        timestamp_utc: ts,
                                        elapsed_hours: 0.0,
                                        slot_id: slot_id.to_string(),
                                        meter_id: meter_id.clone(),
                                        event_kind: "3458A_DIAG".to_string(),
                                        temp_c: cur_temp_c.unwrap_or(f64::NAN),
                                        temp_imputed: false,
                                        cal72: c72,
                                        cal72_ppm: 0.0,
                                        cal73: cur_cal73,
                                        cal_40k_ohm: cur_40k,
                                        cal_7v_ref: cur_7v,
                                        calnum: cur_calnum,
                                        dcv_mean_v: None,
                                        rms_noise_ppm: None,
                                        allan_dev_ppm: None,
                                        nplc1_vs_100_ppm: None,
                                        err_codes: String::new(),
                                        extra_constants: BTreeMap::new(),
                                        env_temp_c: None,
                                        env_rh_pct: None,
                                        env_pressure_hpa: None,
                                        calstr: String::new(),
                                        annotation: None,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        // Also check `DUMP CAL VALUES` key-value lines (`CAL? 72, 0.982330316` or `72 : 0.982330316`
        // or `72;CAL? 72,1;0.997711420` snapshot `.dsv` files!)
        let low = line.to_ascii_lowercase();
        if !saw_tx_rx_markers && !low.starts_with("cal_index;") {
            // Check 3-column snapshot `.dsv` row `idx;CAL? idx,1;val` first
            let semi_parts: Vec<&str> = line.split(';').map(str::trim).collect();
            if semi_parts.len() >= 3
                && semi_parts[0]
                    .parse::<u16>()
                    .is_ok_and(|idx| (1..=253).contains(&idx))
            {
                let idx = semi_parts[0].parse::<u16>().unwrap_or(0);
                if let Some(v) = parse_first_float(semi_parts[2]) {
                    dump_extra.insert(canonical_constant_key_for_index(idx), v);
                    dump_constant_hits += 1;
                    match idx {
                        1 if (35_000.0..=45_000.0).contains(&v) => dump_40k = Some(v),
                        2 if (6.5..=7.8).contains(&v) => dump_7v = Some(v),
                        72 if (0.85..=1.15).contains(&v) => dump_cal72 = Some(v),
                        73 if (0.85..=1.15).contains(&v) => dump_cal73 = Some(v),
                        175 | 176 | 59 if (15.0..=65.0).contains(&v) && dump_temp.is_none() => {
                            dump_temp = Some(v);
                        }
                        _ => {}
                    }
                }
            } else if let Some((lhs, rhs)) = line.split_once([':', '=', ',', ';', '\t']) {
                let k = lhs
                    .trim()
                    .to_ascii_lowercase()
                    .trim_start_matches("cal?")
                    .trim()
                    .to_string();
                if let Some(v) = parse_first_float(rhs) {
                    let parsed_idx = k
                        .trim_start_matches("cal")
                        .trim_start_matches('_')
                        .trim()
                        .split(',')
                        .next()
                        .and_then(|s| s.trim().parse::<u16>().ok())
                        .filter(|i| (1..=253).contains(i));
                    if let Some(idx) = parsed_idx {
                        dump_extra.insert(canonical_constant_key_for_index(idx), v);
                        dump_constant_hits += 1;
                        match idx {
                            1 if (35_000.0..=45_000.0).contains(&v) => dump_40k = Some(v),
                            2 if (6.5..=7.8).contains(&v) => dump_7v = Some(v),
                            72 if (0.85..=1.15).contains(&v) => dump_cal72 = Some(v),
                            73 if (0.85..=1.15).contains(&v) => dump_cal73 = Some(v),
                            175 | 176 | 59 if (15.0..=65.0).contains(&v) && dump_temp.is_none() => {
                                dump_temp = Some(v);
                            }
                            _ => {}
                        }
                    } else if low.starts_with("temp") && (15.0..=65.0).contains(&v) {
                        dump_temp = Some(v);
                    }
                }
            }
        }
    }

    if !samples.is_empty() {
        backfill_missing_imported_temps(&mut samples);
        renormalize_samples(&mut samples);
        return Some(samples);
    }

    if let Some(c72) = dump_cal72 {
        if dump_constant_hits >= 2 {
            let ts = active_date
                .and_hms_opt(12, 0, 0)
                .map(|ndt| Utc.from_utc_datetime(&ndt))
                .unwrap_or_else(Utc::now);
            return Some(vec![Cal72Sample {
                timestamp_utc: ts,
                elapsed_hours: 0.0,
                slot_id: slot_id.to_string(),
                meter_id: "HP3458A (Cal Dump)".to_string(),
                event_kind: "CAL_DUMP_SEED".to_string(),
                temp_c: dump_temp.unwrap_or(35.0),
                temp_imputed: dump_temp.is_none(),
                cal72: c72,
                cal72_ppm: 0.0,
                cal73: dump_cal73,
                cal_40k_ohm: dump_40k,
                cal_7v_ref: dump_7v,
                calnum: None,
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: dump_extra,
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
            }]);
        }
    }

    None
}

/// Maps header or legacy self-tagged `CAL? ...` labels to canonical `extra_constants` keys,
/// disambiguating historical `CAL? 87 R1kGO` vs `CAL? 87 R10kGO` labels cleanly.
fn map_header_or_tag_to_extra_constant_key(raw_label: &str) -> Option<String> {
    let low = raw_label.trim().to_ascii_lowercase();
    if low.is_empty()
        || low.contains("dev")
        || low.contains("ppm")
        || low.contains("days ")
        || low == "date"
        || low == "time"
        || low.contains("timestamp")
    {
        return None;
    }
    if low.contains("r10kgo") || low.contains("87 r10k") || low == "cal87_r10ko" {
        return Some("CAL87_R10kO".to_string());
    }
    if low.contains("r1kgo")
        || low.contains("r1k go")
        || low.contains("86 ")
        || low == "cal? 86"
        || low == "cal86"
        || low == "cal86_r1ko"
    {
        return Some("CAL86_R1kO".to_string());
    }
    if low == "cal? 87" || low == "cal87" {
        return Some("CAL87_R10kO".to_string());
    }
    if low.contains("r10kg")
        || low.contains("78 ")
        || low == "cal? 78"
        || low == "cal78"
        || low == "cal78_r10k"
    {
        return Some("CAL78_R10k".to_string());
    }
    if low.contains("r100kg")
        || low.contains("79 ")
        || low == "cal? 79"
        || low == "cal79"
        || low == "cal79_r100k"
    {
        return Some("CAL79_R100k".to_string());
    }
    if low.contains("dcv 1g")
        || low.contains("dcv1g")
        || low.contains("71 ")
        || low == "cal? 71"
        || low == "cal71"
        || low == "cal71_dcv1v"
    {
        return Some("CAL71_DCV1V".to_string());
    }
    if low.contains("100mv")
        || low.contains("70 ")
        || low == "cal? 70"
        || low == "cal70"
        || low == "cal70_dcv100mv"
    {
        return Some("CAL70_DCV100mV".to_string());
    }
    if low.contains("dci1ma")
        || low.contains("97 ")
        || low == "cal? 97"
        || low == "cal97"
        || low == "cal97_dci1ma"
    {
        return Some("CAL97_DCI1mA".to_string());
    }
    if low.contains("175") || low.contains("acal dcv t") {
        return Some("CAL175_ACAL_DCV_TEMP".to_string());
    }
    if low.contains("177") || low.contains("acal ac") {
        return Some("CAL177_ACAL_AC_TEMP".to_string());
    }
    if low.contains("acal temp") || low.contains("acal t") || low.contains("176") {
        return Some("CAL176_ACAL_OHMS_TEMP".to_string());
    }
    if low.contains("cal 10v t")
        || low.contains("59 ")
        || low == "cal? 59"
        || low == "cal59"
        || low == "cal59_cal10v_temp"
    {
        return Some("CAL59_CAL10V_TEMP".to_string());
    }
    if low.contains("cal? 73") || low == "cal73" || low == "cal_73" || low.starts_with("73 ") {
        return Some("CAL73".to_string());
    }
    if let Some(rest) = low.strip_prefix("cal?") {
        let digits: String = rest
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !digits.is_empty() && !matches!(digits.as_str(), "1" | "2" | "72") {
            return Some(format!("CAL{digits}"));
        }
    }
    if let Some(rest) = low.strip_prefix("cal_") {
        if let Ok(idx) = rest.trim().parse::<u16>() {
            return match idx {
                1 | 2 | 72 => None,
                59 => Some("CAL59_CAL10V_TEMP".to_string()),
                70 => Some("CAL70_DCV100mV".to_string()),
                71 => Some("CAL71_DCV1V".to_string()),
                73 => Some("CAL73".to_string()),
                78 => Some("CAL78_R10k".to_string()),
                79 => Some("CAL79_R100k".to_string()),
                86 => Some("CAL86_R1kO".to_string()),
                87 => Some("CAL87_R10kO".to_string()),
                97 => Some("CAL97_DCI1mA".to_string()),
                175 => Some("CAL175_ACAL_DCV_TEMP".to_string()),
                176 => Some("CAL176_ACAL_OHMS_TEMP".to_string()),
                177 => Some("CAL177_ACAL_AC_TEMP".to_string()),
                3..=253 => Some(format!("CAL{idx}")),
                _ => None,
            };
        }
    }
    None
}

/// Parses one row of TiN's legacy Python 2.7 self-tagged pipe DSV format (`"xDevs legacy (do not use)"`):
/// `20/08/2026-19:56:59;TEMP? = 32.8|20/08/2026-19:56:59;CAL? 1,1 = 39.9997232E+03|...|20/08/2026-19:56:59;CAL? 72 = 1.00100395E+00|`
/// Handles arbitrary column ordering and mid-file column additions/removals cleanly per row.
fn try_parse_xdevs_tagged_dsv_row(
    raw_line: &str,
    slot_id: &str,
    meter_id: &str,
    base_epoch: DateTime<Utc>,
) -> Option<Cal72Sample> {
    if !raw_line.contains('=') || (!raw_line.contains('|') && !raw_line.contains("CAL?")) {
        return None;
    }
    let mut row_ts: Option<DateTime<Utc>> = None;
    let mut temp_c: Option<f64> = None;
    let mut cal72: Option<f64> = None;
    let mut cal73: Option<f64> = None;
    let mut cal_40k: Option<f64> = None;
    let mut cal_7v: Option<f64> = None;
    let mut extra = BTreeMap::new();

    for cell_raw in raw_line.split('|') {
        let cell = cell_raw.trim();
        if cell.is_empty() {
            continue;
        }
        let (opt_ts_str, kv_part) = if let Some((lhs_sc, rhs_sc)) = cell.split_once(';') {
            if rhs_sc.contains('=') {
                (Some(lhs_sc.trim()), rhs_sc.trim())
            } else {
                (None, cell)
            }
        } else {
            (None, cell)
        };
        if row_ts.is_none() {
            if let Some(ts_s) = opt_ts_str {
                row_ts = parse_flexible_timestamp_ordered(
                    ts_s,
                    base_epoch,
                    SlashDateOrder::DayMonthYear,
                );
            }
        }
        let Some((k_raw, v_raw)) = kv_part.split_once('=') else {
            continue;
        };
        let k_low = k_raw.trim().to_ascii_lowercase();
        let val_clean: String = v_raw
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'))
            .collect();
        let Ok(val) = val_clean.parse::<f64>() else {
            continue;
        };
        if !val.is_finite() {
            continue;
        }

        if k_low == "temp?" || k_low == "temp" {
            temp_c = Some(val);
        } else if k_low == "cal? 72" || k_low.starts_with("cal? 72 ") || k_low == "cal72" {
            cal72 = Some(val);
        } else if k_low == "cal? 1,1"
            || k_low.starts_with("cal? 1,1 ")
            || k_low == "cal? 1"
            || k_low == "cal1"
        {
            cal_40k = Some(val);
        } else if k_low == "cal? 2,1"
            || k_low.starts_with("cal? 2,1 ")
            || k_low == "cal? 2"
            || k_low == "cal2"
        {
            cal_7v = Some(val);
        } else if k_low == "cal? 73" || k_low.starts_with("cal? 73 ") || k_low == "cal73" {
            cal73 = Some(val);
        } else if let Some(canon_key) = map_header_or_tag_to_extra_constant_key(k_raw) {
            if canon_key == "CAL73" {
                cal73 = Some(val);
            } else {
                extra.insert(canon_key, val);
            }
        }
    }

    let c72 = cal72?;
    let ts = row_ts?;
    let resolved_temp = temp_c
        .or_else(|| extra.get("CAL176_ACAL_TEMP").copied())
        .unwrap_or(f64::NAN);

    Some(Cal72Sample {
        timestamp_utc: ts,
        elapsed_hours: 0.0,
        slot_id: slot_id.to_string(),
        meter_id: meter_id.to_string(),
        event_kind: "XDEVS_LEGACY".to_string(),
        temp_c: resolved_temp,
        temp_imputed: false,
        cal72: c72,
        cal72_ppm: 0.0,
        cal73,
        cal_40k_ohm: cal_40k,
        cal_7v_ref: cal_7v,
        calnum: None,
        dcv_mean_v: None,
        rms_noise_ppm: None,
        allan_dev_ppm: None,
        nplc1_vs_100_ppm: None,
        err_codes: String::new(),
        extra_constants: extra,
        env_temp_c: None,
        env_rh_pct: None,
        env_pressure_hpa: None,
        calstr: String::new(),
        annotation: None,
    })
}

pub fn ingest_external_log_str_with_format(
    raw: &str,
    slot_id: &str,
    format: ExternalLogFormat,
) -> Result<Vec<Cal72Sample>, Cal72Error> {
    if matches!(
        format,
        ExternalLogFormat::Tin3458aDiag | ExternalLogFormat::AutoDetect
    ) {
        // Check if this is a `tin-/3458a_diag` TX/RX communication log or `DUMP CAL VALUES` dump
        let looks_like_diag = matches!(format, ExternalLogFormat::Tin3458aDiag)
            || raw.contains("  TX  ")
            || raw.contains("\tTX\t")
            || raw.contains("10V gain received")
            || raw.contains("DUMP CAL")
            || raw.contains("cal_index;hpl_query;value");
        if looks_like_diag {
            if let Some(parsed) = try_parse_tin_3458a_diag_log_or_dump(raw, slot_id) {
                return Ok(parsed);
            }
        }
    }

    let all_non_comment: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(';'))
        .collect();
    if all_non_comment.is_empty() {
        return Ok(Vec::new());
    }

    // Row-by-row pass for self-tagged `"xDevs legacy (do not use)"` rows (`ts;CAL? ... = VAL|...`).
    // Any remaining untagged lines in a mixed file continue through the tabular/positional parser below!
    let base_epoch = Utc::now() - chrono::Duration::days(7);
    let mut tagged_samples: Vec<Cal72Sample> = Vec::new();
    let mut candidate_lines: Vec<&str> = Vec::with_capacity(all_non_comment.len());
    for line in all_non_comment {
        if let Some(s) =
            try_parse_xdevs_tagged_dsv_row(line, slot_id, "HP3458A (xDevs DSV)", base_epoch)
        {
            tagged_samples.push(s);
        } else {
            candidate_lines.push(line);
        }
    }
    if candidate_lines.is_empty() {
        if !tagged_samples.is_empty() {
            backfill_missing_imported_temps(&mut tagged_samples);
            renormalize_samples(&mut tagged_samples);
            return Ok(tagged_samples);
        }
        return Ok(Vec::new());
    }

    // Auto-detect delimiter from first 6 non-comment lines (`|`, `;`, `\t`, `,`).
    let sample_probe = candidate_lines[..candidate_lines.len().min(6)].join("\n");
    let pipe_cnt = sample_probe.matches('|').count();
    let semi_cnt = sample_probe.matches(';').count();
    let tab_cnt = sample_probe.matches('\t').count();
    let comma_cnt = sample_probe.matches(',').count();
    let delim =
        if pipe_cnt >= semi_cnt && pipe_cnt >= comma_cnt && pipe_cnt >= tab_cnt && pipe_cnt >= 2 {
            '|'
        } else if semi_cnt >= comma_cnt && semi_cnt >= tab_cnt && semi_cnt > 0 {
            ';'
        } else if tab_cnt >= comma_cnt && tab_cnt > 0 {
            '\t'
        } else {
            ','
        };

    // Split all rows, stripping leading/trailing `|` and Textile `_.` header markers on pipe tables,
    // and drop empty spreadsheet padding rows (`,,,,,,,,,,,,,,,,,,`).
    let mut split_rows: Vec<Vec<String>> = Vec::new();
    for line in candidate_lines {
        let trimmed_line = if delim == '|' {
            line.trim_matches('|')
        } else {
            line
        };
        let mut cols = split_delimited_line(trimmed_line, delim);
        if delim == '|' {
            for c in &mut cols {
                let cleaned = c.trim().trim_start_matches("_.").trim().to_string();
                *c = cleaned;
            }
        }
        if cols.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        split_rows.push(cols);
    }
    if split_rows.is_empty() {
        return Ok(Vec::new());
    }

    // Scan the first up-to-10 rows for optional metadata (`SerialNumber,<sn>`) and the real header row.
    let mut imported_meter_id = String::from("Imported 3458A Log");
    let mut best_header_row: Option<(usize, usize)> = None;
    for (r_idx, row) in split_rows.iter().enumerate().take(10) {
        let c0_low = row
            .first()
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if c0_low.contains("serial") {
            if let Some(sn_val) = row.iter().skip(1).find(|v| !v.trim().is_empty()) {
                imported_meter_id = format!("HP3458A ({})", sn_val.trim());
            }
        }
        let coalesced = coalesce_unquoted_hpl_header_tokens(row, delim);
        let score = header_recognition_score(&coalesced);
        if score >= 2 && best_header_row.map_or(true, |(_, best_s)| score > best_s) {
            best_header_row = Some((r_idx, score));
        }
    }

    let base_epoch = Utc::now() - chrono::Duration::days(7);
    let mut ts_col: Option<usize> = None;
    let mut date_only_col: Option<usize> = None;
    let mut time_only_col: Option<usize> = None;
    let mut cal72_col: Option<usize> = None;
    let mut ppm_col: Option<usize> = None;
    let mut dcv_col: Option<usize> = None;
    let mut temp_col: Option<usize> = None;
    let mut noise_col: Option<usize> = None;
    let mut c40k_col: Option<usize> = None;
    let mut c7v_col: Option<usize> = None;
    let mut c73_col: Option<usize> = None;
    let mut notes_col: Option<usize> = None;
    let mut extra_col_map: Vec<(usize, String)> = Vec::new();
    let mut timestamp_is_hours = false;
    let mut timestamp_is_days = false;

    let data_start_idx = if let Some((hdr_idx, _)) = best_header_row {
        let headers = coalesce_unquoted_hpl_header_tokens(&split_rows[hdr_idx], delim);
        for (idx, h_raw) in headers.iter().enumerate() {
            let h = h_raw.trim().to_ascii_lowercase();
            if h.is_empty() {
                continue;
            }
            if h == "date" && date_only_col.is_none() {
                date_only_col = Some(idx);
            } else if h == "time" && date_only_col.is_some() && time_only_col.is_none() {
                time_only_col = Some(idx);
            } else if ts_col.is_none()
                && !h.contains("days from")
                && (h.contains("timestamp")
                    || h.contains("datetime")
                    || h == "time"
                    || h.contains("date")
                    || h == "ts"
                    || h.contains("utc")
                    || h.contains("hour"))
            {
                ts_col = Some(idx);
                if h.contains("hour") || h == "elapsed_h" {
                    timestamp_is_hours = true;
                }
            } else if cal72_col.is_none()
                && (h.contains("cal72")
                    || h.contains("cal_72")
                    || h.contains("cal? 72")
                    || h.contains("cal?72")
                    || h == "c72"
                    || h == "cal 72")
            {
                cal72_col = Some(idx);
            } else if c40k_col.is_none()
                && !h.contains("dev")
                && (h.contains("40k")
                    || h.contains("cal1")
                    || h.contains("cal_1")
                    || h.contains("cal? 1")
                    || h.contains("cal?1"))
            {
                c40k_col = Some(idx);
            } else if c7v_col.is_none()
                && !h.contains("dev")
                && (h.contains("7v")
                    || h.contains("vref")
                    || h.contains("ltz")
                    || h.contains("cal2")
                    || h.contains("cal_2")
                    || h.contains("cal? 2")
                    || h.contains("cal?2"))
            {
                c7v_col = Some(idx);
            } else if let Some(extra_key) = map_header_or_tag_to_extra_constant_key(h_raw) {
                if extra_key == "CAL73" && c73_col.is_none() {
                    c73_col = Some(idx);
                } else {
                    extra_col_map.push((idx, extra_key));
                }
            } else if temp_col.is_none() && (h.contains("temp") || h == "t_c" || h.ends_with("_c"))
            {
                temp_col = Some(idx);
            } else if noise_col.is_none()
                && (h.contains("noise") || h.contains("stdev") || h.contains("rms"))
            {
                noise_col = Some(idx);
            } else if ppm_col.is_none()
                && h.contains("ppm")
                && !h.contains("last")
                && !h.contains("/day")
            {
                ppm_col = Some(idx);
            } else if dcv_col.is_none()
                && (h.contains("3458")
                    || h.contains("volt_dc")
                    || h.contains("dcv")
                    || h.contains("reading")
                    || h == "v")
            {
                dcv_col = Some(idx);
            } else if notes_col.is_none() && (h == "notes" || h == "note" || h == "event") {
                notes_col = Some(idx);
            } else if ts_col.is_none() && date_only_col.is_none() && h.contains("days from day 1") {
                ts_col = Some(idx);
                timestamp_is_days = true;
            }
        }
        hdr_idx + 1
    } else {
        let first_cols = &split_rows[0];
        let order0 = infer_slash_date_order(&split_rows, 0, delim);
        let first_looks_like_data =
            parse_flexible_timestamp_ordered(&first_cols[0], base_epoch, order0).is_some();
        if first_looks_like_data {
            ts_col = Some(0);
            // Special recognition for headerless xDevs X18 14-column DSV / pipe logs:
            // `[0] date | [1] temp | [2] 40k | [3] 7V | [4..12] other CAL constants | [13] CAL? 72`
            if first_cols.len() == 14
                && first_cols[2]
                    .parse::<f64>()
                    .is_ok_and(|v| (35_000.0..=45_000.0).contains(&v))
                && first_cols[3]
                    .parse::<f64>()
                    .is_ok_and(|v| (6.5..=7.8).contains(&v))
                && first_cols[13]
                    .parse::<f64>()
                    .is_ok_and(|v| (0.85..=1.15).contains(&v))
            {
                temp_col = Some(1);
                c40k_col = Some(2);
                c7v_col = Some(3);
                cal72_col = Some(13);
                extra_col_map.extend([
                    (4, "CAL78_R10k".to_string()),
                    (5, "CAL79_R100k".to_string()),
                    (6, "CAL71_DCV1V".to_string()),
                    (7, "CAL70_DCV100mV".to_string()),
                    (8, "CAL86_R1kO".to_string()),
                    (9, "CAL87_R10kO".to_string()),
                    (10, "CAL176_ACAL_OHMS_TEMP".to_string()),
                    (11, "CAL59_CAL10V_TEMP".to_string()),
                    (12, "CAL97_DCI1mA".to_string()),
                ]);
            } else {
                for (idx, tok) in first_cols.iter().enumerate().skip(1) {
                    if let Ok(v) = tok.parse::<f64>() {
                        if (0.90..=1.10).contains(&v) && cal72_col.is_none() {
                            cal72_col = Some(idx);
                        } else if (20.0..=62.0).contains(&v) && temp_col.is_none() {
                            temp_col = Some(idx);
                        } else if (9.5..=10.5).contains(&v.abs()) && dcv_col.is_none() {
                            dcv_col = Some(idx);
                        }
                    }
                }
            }
            0
        } else {
            1
        }
    };

    let date_probe_col = date_only_col.or(ts_col).unwrap_or(0);
    let slash_order = infer_slash_date_order(&split_rows[data_start_idx..], date_probe_col, delim);
    let ts_idx = ts_col.unwrap_or(0);
    let mut samples = Vec::new();
    let mut synthetic_step = 0i64;

    for cols in split_rows.iter().skip(data_start_idx) {
        if cols.len() < 2 {
            continue;
        }

        let ts = if let Some(d_col) = date_only_col {
            let d_str = cols.get(d_col).map(String::as_str).unwrap_or("");
            let t_str = time_only_col
                .and_then(|tc| cols.get(tc))
                .map(String::as_str)
                .unwrap_or("");
            if !t_str.trim().is_empty() {
                parse_calendar_date(d_str, slash_order).and_then(|nd| {
                    let (hh, mm, ss, ns) = parse_clock_hms(t_str).unwrap_or((0, 0, 0, 0));
                    nd.and_hms_nano_opt(hh, mm, ss, ns)
                        .map(|ndt| Utc.from_utc_datetime(&ndt))
                })
            } else {
                parse_flexible_timestamp_ordered(d_str, base_epoch, slash_order)
            }
        } else if timestamp_is_hours {
            cols.get(ts_idx)
                .and_then(|s| s.parse::<f64>().ok())
                .map(|hrs| base_epoch + chrono::Duration::milliseconds((hrs * 3_600_000.0) as i64))
        } else if timestamp_is_days {
            cols.get(ts_idx)
                .and_then(|s| s.parse::<f64>().ok())
                .map(|days| {
                    base_epoch + chrono::Duration::milliseconds((days * 86_400_000.0) as i64)
                })
        } else {
            cols.get(ts_idx)
                .and_then(|s| parse_flexible_timestamp_ordered(s, base_epoch, slash_order))
        }
        .unwrap_or_else(|| {
            synthetic_step += 1;
            base_epoch + chrono::Duration::hours(synthetic_step)
        });

        let parse_at = |opt_i: Option<usize>| -> Option<f64> {
            let s = cols.get(opt_i?)?.trim();
            if s.is_empty() {
                return None;
            }
            let num_prefix: String = s
                .chars()
                .take_while(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'))
                .collect();
            num_prefix.parse::<f64>().ok().filter(|v| v.is_finite())
        };

        let raw_cal72 = parse_at(cal72_col);
        let raw_dcv = parse_at(dcv_col);
        let raw_ppm = parse_at(ppm_col);

        let cal72_val = if let Some(c72) = raw_cal72 {
            c72
        } else if let Some(v) = raw_dcv {
            if v.abs() > 1e-9 {
                v
            } else {
                continue;
            }
        } else if let Some(ppm) = raw_ppm {
            1.0 + ppm * 1e-6
        } else {
            continue;
        };

        let temp_c = parse_at(temp_col)
            .filter(|v| (5.0..=85.0).contains(v))
            .unwrap_or(f64::NAN);
        let rms_noise_ppm = parse_at(noise_col);
        let cal_40k_ohm = parse_at(c40k_col);
        let cal_7v_ref = parse_at(c7v_col);
        let cal73 = parse_at(c73_col);
        let mut extra_constants = BTreeMap::new();
        for (e_idx, e_key) in &extra_col_map {
            if let Some(ev) = parse_at(Some(*e_idx)) {
                extra_constants.insert(e_key.clone(), ev);
            }
        }
        let ev_kind = notes_col
            .and_then(|ni| cols.get(ni))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("IMPORTED")
            .to_string();

        samples.push(Cal72Sample {
            timestamp_utc: ts,
            elapsed_hours: 0.0,
            slot_id: slot_id.to_string(),
            meter_id: imported_meter_id.clone(),
            event_kind: ev_kind,
            temp_c,
            temp_imputed: false,
            cal72: cal72_val,
            cal72_ppm: 0.0,
            cal73,
            cal_40k_ohm,
            cal_7v_ref,
            calnum: None,
            dcv_mean_v: raw_dcv,
            rms_noise_ppm,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        });
    }

    samples.extend(tagged_samples);

    if samples.is_empty() {
        return Err(Cal72Error::Parse(
            "No valid timestamp + CAL? 72 / DCV / ppm rows recognized in external file".into(),
        ));
    }

    backfill_missing_imported_temps(&mut samples);
    renormalize_samples(&mut samples);
    Ok(samples)
}

/// Ensures missing `TEMP?` cells in imported third-party logs carry forward the nearest real
/// temperature (or stay flat at `35.0 °C` if the entire file lacked `TEMP?`), preventing artificial
/// `35.0 °C` steps from corrupting bivariate tempco regression.
fn backfill_missing_imported_temps(samples: &mut [Cal72Sample]) {
    samples.sort_by_key(|s| s.timestamp_utc);
    let first_real = samples
        .iter()
        .find_map(|s| s.temp_c.is_finite().then_some(s.temp_c))
        .unwrap_or(35.0);
    let mut carry = first_real;
    for s in samples.iter_mut() {
        if s.temp_c.is_finite() {
            carry = s.temp_c;
        } else {
            s.temp_c = carry;
            s.temp_imputed = true;
        }
    }
}

// ============================================================================
// Metrology Regression, Modal Tempco Projection & SN18A / U180 Health Verdict
// ============================================================================

/// Overall engineering health classification for a monitored 3458A's `U180` / A3 ADC assembly.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum U180HealthVerdict {
    /// `< 2` ACAL samples collected so far.
    CollectingBaseline,
    /// `< 24 h` span so far, zero hardware errors, initial slope within normal bounds.
    WarmingUpNominal,
    /// `>= 24 h` span, thermally decoupled drift `<= 0.05 ppm/day`, low noise, zero errors.
    ReferenceGrade,
    /// `>= 24 h` span, passes Service Note `3458A-18A` (`<= 0.43 ppm/day`) and `<= 0.20 ppm/day` watch limit.
    HealthyPass,
    /// Within `0.43 ppm/day` SN18A ceiling, or short span, but exhibits elevated drift (`0.20..0.43 ppm/day`),
    /// elevated tempco (`> 0.50 ppm/°C`), elevated noise (`> 0.025 ppm`), or NPLC 1/100 offset (`> 0.25 ppm`).
    MarginalWatch,
    /// Exceeds Agilent Service Note `3458A-18A` `0.43 ppm/day` continuous A3 `CAL? 72` drift limit!
    Sn18aDriftFail,
    /// Confirmed A3 ADC / U180 hardware fault detected from full `ERRSTR?` explanatory text.
    CriticalHardwareFault,
}

impl U180HealthVerdict {
    pub fn badge_text(self) -> &'static str {
        match self {
            Self::CollectingBaseline => "BASELINE",
            Self::WarmingUpNominal => "Idle, pending",
            Self::ReferenceGrade => "REF GRADE",
            Self::HealthyPass => "SN18A PASS",
            Self::MarginalWatch => "WATCH",
            Self::Sn18aDriftFail => "SN18A FAIL (U180)",
            Self::CriticalHardwareFault => "A3 FAULT",
        }
    }
}

/// Projected `CAL? 72` behavior at one common operating temperature (from the unit's observed
/// `TEMP?` histogram + standard `±1 °C` ACAL boundary steps).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempProjectionRow {
    pub bucket_label: String,
    pub temp_c: f64,
    /// Share of recorded samples falling inside this `0.5 °C` bin (`0.0..=100.0`), `None` for synthetic step rows.
    pub observed_share_pct: Option<f64>,
    pub observed_hits: usize,
    /// Mean empirical `cal72_ppm` observed while inside this temperature bin (if `observed_hits > 0`).
    pub empirical_mean_ppm: Option<f64>,
    /// Thermal shift `beta * (temp_c - modal_temp_c)` relative to the unit's primary operating temperature.
    pub thermal_offset_vs_modal_ppm: f64,
    /// Model-projected `CAL? 72` constant at `temp_c` at the current elapsed day.
    pub projected_cal72_now: f64,
    /// Model-projected `cal72_ppm` at `temp_c` in `+30 days` given `alpha` (`ppm/day`) and `beta` (`ppm/°C`).
    pub projected_ppm_in_30d: f64,
}

/// Rolling / multi-horizon regression summary showing how drift (`ppm/day`) and tempco (`ppm/°C`)
/// behave over different time windows (`24 h`, `7 d`, `10 d SN18A`, `30 d`, `Full Run`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowRegressionSummary {
    pub window_label: String,
    pub sample_count: usize,
    pub span_days: f64,
    pub modal_temp_c: f64,
    pub temp_span_pp_c: f64,
    pub raw_drift_ppm_per_day: Option<f64>,
    pub temp_decoupled_ppm_per_day: Option<f64>,
    pub tempco_ppm_per_c: Option<f64>,
    pub fit_r2: Option<f64>,
}

/// Complete statistical, thermal, noise, linearity, and `U180` health analysis for one 3458A slot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cal72SlotAnalysis {
    pub slot_id: String,
    pub sample_count: usize,
    pub elapsed_days: f64,
    pub baseline_cal72: Option<f64>,
    pub latest_cal72: Option<f64>,
    pub net_delta_ppm: Option<f64>,
    pub pp_span_ppm: Option<f64>,

    /// Exact Agilent Service Note `3458A-18A` endpoint drift rate: `((c_last - c_0) / c_0 * 1e6) / days`.
    pub sn18a_endpoint_ppm_per_day: Option<f64>,
    /// Ordinary least-squares linear drift rate (`ppm/day`) without temperature compensation.
    pub raw_ols_ppm_per_day: Option<f64>,
    /// Bivariate temperature-decoupled secular `U180` aging rate `alpha` (`ppm/day`).
    pub temp_decoupled_ppm_per_day: Option<f64>,
    /// Estimated internal `CAL? 72` temperature coefficient `beta` (`ppm/°C`).
    pub tempco_ppm_per_c: Option<f64>,
    /// Pure univariate slope of `cal72_ppm` vs `TEMP?` (`ppm/°C`).
    pub univariate_tempco_ppm_per_c: Option<f64>,
    /// Coefficient of determination `R^2` (`0.0..=1.0`) of the bivariate `(time + temp)` model.
    pub bivariate_r2: Option<f64>,
    /// Residual RMS scatter (`ppm`) after removing linear time drift and linear tempco.
    pub fit_residual_rms_ppm: Option<f64>,
    /// Student-`t` + AR(1)/HAC autocorrelation-adjusted 95% confidence half-width (`±ppm/day`) on `temp_decoupled_ppm_per_day`.
    #[serde(default)]
    pub alpha_ci95_ppm_per_day: Option<f64>,
    /// Variance Inflation Factor `1 / (1 - r^2_{t,T})` between elapsed time and `TEMP?` (`<= 10.0` when accepted).
    #[serde(default)]
    pub collinearity_vif: Option<f64>,
    /// Durbin-Watson residual serial-correlation statistic (`~2.0` = white noise, `< 1.2` = positive autocorrelation).
    #[serde(default)]
    pub durbin_watson: Option<f64>,
    /// Whether `TEMP?` spanned at least `0.4 °C` across `>= 4` samples so `tempco_ppm_per_c` is well-conditioned.
    pub tempco_well_conditioned: bool,

    pub latest_temp_c: Option<f64>,
    pub modal_temp_c: Option<f64>,
    pub min_temp_c: Option<f64>,
    pub max_temp_c: Option<f64>,
    pub temp_span_pp_c: f64,

    pub mean_rms_noise_ppm: Option<f64>,
    pub latest_rms_noise_ppm: Option<f64>,
    pub latest_allan_dev_ppm: Option<f64>,
    pub mean_aperture_offset_ppm: Option<f64>,
    pub latest_aperture_offset_ppm: Option<f64>,
    pub calnum_changed_count: usize,
    pub hardware_fault_count: usize,
    #[serde(default)]
    pub nvram_warning_count: usize,
    #[serde(default)]
    pub non_a3_warning_count: usize,

    /// Per-sample `(elapsed_hours, temp_compensated_ppm)` trace normalized to `modal_temp_c`.
    pub temp_compensated_trace: Vec<(f64, f64)>,
    /// Projections at the most common `TEMP?` values observed in the data + `±1 °C` ACAL step.
    pub temp_projections: Vec<TempProjectionRow>,
    /// Multi-window evolution (`Last 24h`, `Last 7d`, `Last 10d (SN18A)`, `Last 30d`, `Full Run`).
    pub window_summaries: Vec<WindowRegressionSummary>,

    pub verdict: U180HealthVerdict,
    pub findings: Vec<String>,
}

/// Solves univariate OLS `y = a + b * x`, returning `(intercept_a, slope_b, r2)`.
pub(crate) fn fit_univariate_ols(xs: &[f64], ys: &[f64]) -> Option<(f64, f64, f64)> {
    let n = xs.len().min(ys.len());
    if n < 2 {
        return None;
    }
    if xs[..n].iter().any(|v| !v.is_finite()) || ys[..n].iter().any(|v| !v.is_finite()) {
        return None;
    }
    let nf = n as f64;
    let mx = xs[..n].iter().sum::<f64>() / nf;
    let my = ys[..n].iter().sum::<f64>() / nf;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    let mut syy = 0.0;
    for i in 0..n {
        let dx = xs[i] - mx;
        let dy = ys[i] - my;
        sxx += dx * dx;
        sxy += dx * dy;
        syy += dy * dy;
    }
    if !sxx.is_finite() || sxx <= 1e-15 {
        return None;
    }
    let b = sxy / sxx;
    let a = my - b * mx;
    let r2 = if syy > 1e-15 {
        ((b * sxy) / syy).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some((a, b, r2))
}

/// Full diagnostic output of centered bivariate OLS `y = c0 + alpha * t + beta * (T - T_ref)`
/// with `VIF <= 10.0` collinearity protection, Durbin-Watson, lag-1 AR(1)/HAC standard-error
/// inflation, and Student-`t` 95% confidence intervals.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BivariateDiagnostics {
    pub intercept_at_t0_tref: f64,
    pub alpha_ppm_per_day: f64,
    pub ci95_alpha: Option<f64>,
    pub beta_ppm_per_c: f64,
    pub ci95_beta: Option<f64>,
    pub r2: f64,
    pub residual_rms_ppm: f64,
    pub r_time_temp: f64,
    pub vif: f64,
    pub ar1_rho: f64,
    pub durbin_watson: f64,
    pub effective_n: f64,
    pub mean_t_days: f64,
    pub mean_temp_c: f64,
    pub s_tt: f64,
    pub s_uu: f64,
    pub s_tc: f64,
    pub det: f64,
    pub hac_sigma2: f64,
    pub t_crit_95: f64,
}

/// Computes lag-1 autocorrelation `rho1`, Durbin-Watson `DW`, and Bartlett/AR(1) HAC standard-error
/// multiplier across regression residuals `res`, skipping pairs separated by large logging gaps.
pub(crate) fn residual_autocorr_diagnostics(t_days: &[f64], res: &[f64]) -> (f64, f64, f64, f64) {
    let n = res.len();
    if n < 3 {
        return (0.0, 2.0, 1.0, n as f64);
    }
    let sse: f64 = res.iter().map(|&e| e * e).sum();
    if sse <= 1e-18 {
        return (0.0, 2.0, 1.0, n as f64);
    }
    let mut dts: Vec<f64> = t_days
        .windows(2)
        .map(|w| (w[1] - w[0]).max(0.0))
        .filter(|&d| d > 0.0)
        .collect();
    dts.sort_by(|a, b| a.total_cmp(b));
    let med_dt = if dts.is_empty() {
        1.0
    } else {
        dts[dts.len() / 2]
    };
    let mut diff_sq = 0.0;
    let mut cov1 = 0.0;
    for i in 1..n {
        let de = res[i] - res[i - 1];
        diff_sq += de * de;
        if (t_days[i] - t_days[i - 1]) <= 2.5 * med_dt {
            cov1 += res[i] * res[i - 1];
        }
    }
    let dw = (diff_sq / sse).clamp(0.0, 4.0);
    let rho1 = (cov1 / sse).clamp(-0.5, 0.96);
    let pos_rho = rho1.max(0.0);
    let hac_mult = ((1.0 + pos_rho) / (1.0 - pos_rho)).sqrt().clamp(1.0, 8.0);
    let eff_n = ((n as f64) * (1.0 - pos_rho) / (1.0 + pos_rho)).clamp(1.0, n as f64);
    (rho1, dw, hac_mult, eff_n)
}

/// Univariate OLS `y = a + b * x` with `(a, b, r2, ci95_b, rms_resid, mean_x, sxx, hac_sigma2, t_crit)`.
#[allow(clippy::type_complexity)]
pub(crate) fn fit_univariate_ols_with_ci95(
    xs: &[f64],
    ys: &[f64],
) -> Option<(f64, f64, f64, Option<f64>, f64, f64, f64, f64, f64)> {
    let (a, b, r2) = fit_univariate_ols(xs, ys)?;
    let n = xs.len().min(ys.len());
    let nf = n as f64;
    let mx = xs[..n].iter().sum::<f64>() / nf;
    let mut sxx = 0.0;
    let mut res = Vec::with_capacity(n);
    for i in 0..n {
        let dx = xs[i] - mx;
        sxx += dx * dx;
        res.push(ys[i] - (a + b * xs[i]));
    }
    let sse: f64 = res.iter().map(|&e| e * e).sum();
    let rms = (sse / ((n.saturating_sub(2).max(1)) as f64)).sqrt();
    let (ci95, hac_sigma2, t_crit) = if n >= 3 && sxx > 1e-15 {
        let sigma2 = sse / ((n - 2) as f64);
        // Newey-West (Bartlett kernel) HAC covariance matrix estimation
        let mut sum_s = 0.0;
        let max_lag = (0.75 * (n as f64).powf(1.0 / 3.0)).ceil() as usize;
        for i in 0..n {
            sum_s += res[i] * res[i] * (xs[i] - mx) * (xs[i] - mx);
        }
        for lag in 1..=max_lag.min(n.saturating_sub(1)) {
            let w = 1.0 - (lag as f64) / ((max_lag + 1) as f64);
            for i in lag..n {
                sum_s += 2.0 * w * res[i] * res[i - lag] * (xs[i] - mx) * (xs[i - lag] - mx);
            }
        }

        let (_, _, hac_mult, eff_n) = residual_autocorr_diagnostics(&xs[..n], &res);
        let df_satt = (eff_n - 2.0).max(1.0);
        let tc = crate::student_t_crit_95(df_satt);
        let hs2 = sigma2 * hac_mult * hac_mult;
        let df_corr = (n as f64) / ((n - 2) as f64);
        let se_nw = ((sum_s * df_corr) / (sxx * sxx)).max(0.0).sqrt();
        let se_ar1 = (hs2 / sxx).max(0.0).sqrt();
        let se_b = se_nw.max(se_ar1);
        (Some(tc * se_b), hs2, tc)
    } else {
        (None, 0.0, 1.96)
    };
    Some((a, b, r2, ci95, rms, mx, sxx, hac_sigma2, t_crit))
}

pub(crate) fn fit_bivariate_time_temp_full(
    t_days: &[f64],
    temps_c: &[f64],
    y_ppm: &[f64],
    t_ref_c: f64,
) -> Option<BivariateDiagnostics> {
    let n = t_days.len().min(temps_c.len()).min(y_ppm.len());
    if n < 4 || !t_ref_c.is_finite() {
        return None;
    }
    if t_days[..n].iter().any(|v| !v.is_finite())
        || temps_c[..n].iter().any(|v| !v.is_finite())
        || y_ppm[..n].iter().any(|v| !v.is_finite())
    {
        return None;
    }
    let nf = n as f64;
    let mt = t_days[..n].iter().sum::<f64>() / nf;
    let mtemp = temps_c[..n].iter().sum::<f64>() / nf;
    let mu = mtemp - t_ref_c;
    let my = y_ppm[..n].iter().sum::<f64>() / nf;

    let mut stt = 0.0;
    let mut scc = 0.0;
    let mut stc = 0.0;
    let mut sty = 0.0;
    let mut scy = 0.0;
    let mut syy = 0.0;

    for i in 0..n {
        let dt = t_days[i] - mt;
        let dc = temps_c[i] - mtemp;
        let dy = y_ppm[i] - my;
        stt += dt * dt;
        scc += dc * dc;
        stc += dt * dc;
        sty += dt * dy;
        scy += dc * dy;
        syy += dy * dy;
    }

    let det = stt * scc - stc * stc;
    if !det.is_finite() || stt <= 1e-10 || scc <= 1e-6 || det <= 1e-12 {
        return None;
    }
    let r2_tc = ((stc * stc) / (stt * scc)).clamp(0.0, 1.0);
    // Reject severe multicollinearity (`VIF > 10.0`, i.e., `r^2_{t,T} > 0.90`) so monotonic room
    // drift cannot masquerade as unstable opposing `alpha` and `beta` slopes.
    if r2_tc > 0.90 {
        return None;
    }
    let vif = 1.0 / (1.0 - r2_tc).max(1e-6);
    let r_time_temp = (stc / (stt * scc).sqrt()).clamp(-1.0, 1.0);

    let alpha = (sty * scc - scy * stc) / det;
    let beta = (scy * stt - sty * stc) / det;
    let intercept_at_t0_tref = my - alpha * mt - beta * mu;

    let mut res = Vec::with_capacity(n);
    let mut sse = 0.0;
    for i in 0..n {
        let pred = intercept_at_t0_tref + alpha * t_days[i] + beta * (temps_c[i] - t_ref_c);
        let err = y_ppm[i] - pred;
        res.push(err);
        sse += err * err;
    }
    let r2 = if syy > 1e-15 {
        (1.0 - sse / syy).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let df = (n - 3) as f64;
    let sigma2 = sse / df;
    let residual_rms_ppm = sigma2.sqrt();
    let (ar1_rho, durbin_watson, hac_mult, effective_n) =
        residual_autocorr_diagnostics(&t_days[..n], &res);
    let df_satt = (effective_n - 3.0).max(1.0);
    let t_crit_95 = crate::student_t_crit_95(df_satt);
    let hac_sigma2 = sigma2 * hac_mult * hac_mult;

    // Newey-West (Bartlett kernel) HAC covariance matrix for bivariate + AR(1) small-sample floor
    let mut sum_saa = 0.0;
    let mut sum_sbb = 0.0;
    let max_lag = (0.75 * (n as f64).powf(1.0 / 3.0)).ceil() as usize;
    for i in 0..n {
        let dt = t_days[i] - mt;
        let dc = temps_c[i] - mtemp;
        let qa = (scc * dt - stc * dc) / det;
        let qb = (stt * dc - stc * dt) / det;
        sum_saa += res[i] * res[i] * qa * qa;
        sum_sbb += res[i] * res[i] * qb * qb;
    }
    for lag in 1..=max_lag.min(n.saturating_sub(1)) {
        let w = 1.0 - (lag as f64) / ((max_lag + 1) as f64);
        for i in lag..n {
            let dt_i = t_days[i] - mt;
            let dc_i = temps_c[i] - mtemp;
            let qa_i = (scc * dt_i - stc * dc_i) / det;
            let qb_i = (stt * dc_i - stc * dt_i) / det;

            let dt_j = t_days[i - lag] - mt;
            let dc_j = temps_c[i - lag] - mtemp;
            let qa_j = (scc * dt_j - stc * dc_j) / det;
            let qb_j = (stt * dc_j - stc * dt_j) / det;

            sum_saa += 2.0 * w * res[i] * res[i - lag] * qa_i * qa_j;
            sum_sbb += 2.0 * w * res[i] * res[i - lag] * qb_i * qb_j;
        }
    }

    let df_corr = (n as f64) / df;
    let se_alpha_nw = (sum_saa * df_corr).max(0.0).sqrt();
    let se_beta_nw = (sum_sbb * df_corr).max(0.0).sqrt();
    let se_alpha_ar1 = (hac_sigma2 * scc / det).max(0.0).sqrt();
    let se_beta_ar1 = (hac_sigma2 * stt / det).max(0.0).sqrt();
    let se_alpha_hac = se_alpha_nw.max(se_alpha_ar1);
    let se_beta_hac = se_beta_nw.max(se_beta_ar1);
    let ci95_alpha = Some(t_crit_95 * se_alpha_hac);
    let ci95_beta = Some(t_crit_95 * se_beta_hac);

    Some(BivariateDiagnostics {
        intercept_at_t0_tref,
        alpha_ppm_per_day: alpha,
        ci95_alpha,
        beta_ppm_per_c: beta,
        ci95_beta,
        r2,
        residual_rms_ppm,
        r_time_temp,
        vif,
        ar1_rho,
        durbin_watson,
        effective_n,
        mean_t_days: mt,
        mean_temp_c: mtemp,
        s_tt: stt,
        s_uu: scc,
        s_tc: stc,
        det,
        hac_sigma2,
        t_crit_95,
    })
}

/// Unified CI-, span-, and sample-count-aware Service Note 3458A-18A verdict classifier
/// shared across both [`analyze_slot`] and [`crate::cal72_analyzer::analyze_slot_deep`].
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn classify_u180_verdict(
    n: usize,
    span_hours: f64,
    any_hw_err: bool,
    drift_ppm_per_day: Option<f64>,
    ci95_ppm_per_day: Option<f64>,
    tempco_ppm_per_c: Option<f64>,
    mean_rms_noise_ppm: Option<f64>,
    mean_aperture_offset_ppm: Option<f64>,
) -> U180HealthVerdict {
    classify_u180_verdict_with_limit(
        n,
        span_hours,
        any_hw_err,
        drift_ppm_per_day,
        ci95_ppm_per_day,
        tempco_ppm_per_c,
        mean_rms_noise_ppm,
        mean_aperture_offset_ppm,
        WATCH_DRIFT_PPM_PER_DAY,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn classify_u180_verdict_with_limit(
    n: usize,
    span_hours: f64,
    any_hw_err: bool,
    drift_ppm_per_day: Option<f64>,
    ci95_ppm_per_day: Option<f64>,
    tempco_ppm_per_c: Option<f64>,
    mean_rms_noise_ppm: Option<f64>,
    mean_aperture_offset_ppm: Option<f64>,
    drift_limit_ppm_per_day: f64,
) -> U180HealthVerdict {
    if any_hw_err {
        return U180HealthVerdict::CriticalHardwareFault;
    }
    if n < 2 {
        return U180HealthVerdict::CollectingBaseline;
    }
    let Some(raw_rate) = drift_ppm_per_day.filter(|v| v.is_finite()) else {
        return if span_hours < 24.0 {
            U180HealthVerdict::WarmingUpNominal
        } else {
            U180HealthVerdict::MarginalWatch
        };
    };
    let rate = raw_rate.abs();
    let ci_opt = ci95_ppm_per_day.filter(|v| v.is_finite() && *v >= 0.0);
    if span_hours < SN18A_MIN_POWERED_DAYS * 24.0 {
        return if ci_opt.is_some_and(|c| (rate - c) > SN18A_MAX_DRIFT_PPM_PER_DAY)
            || rate > SN18A_MAX_DRIFT_PPM_PER_DAY * 1.5
        {
            U180HealthVerdict::MarginalWatch
        } else {
            U180HealthVerdict::WarmingUpNominal
        };
    }

    // Require finite CI and lower confidence bound `|rate| - ci > 0.43` to declare hardware FAIL;
    // when point estimate > 0.43 but 95% CI straddles 0.43 (or CI is unavailable), hold at Watch!
    if rate > SN18A_MAX_DRIFT_PPM_PER_DAY {
        return if ci_opt.is_some_and(|c| (rate - c) > SN18A_MAX_DRIFT_PPM_PER_DAY) {
            U180HealthVerdict::Sn18aDriftFail
        } else {
            U180HealthVerdict::MarginalWatch
        };
    }

    // Require `n >= 4` and a finite CI to award `HealthyPass` or `ReferenceGrade`
    let Some(ci) = ci_opt.filter(|_| n >= 4) else {
        return U180HealthVerdict::MarginalWatch;
    };

    let watch_lim = if drift_limit_ppm_per_day.is_finite() && drift_limit_ppm_per_day > 0.0 {
        drift_limit_ppm_per_day.min(SN18A_MAX_DRIFT_PPM_PER_DAY)
    } else {
        WATCH_DRIFT_PPM_PER_DAY
    };

    let noisy = mean_rms_noise_ppm.is_some_and(|v| v > NOISE_WATCH_NPLC100_PPM);
    let ap_high = mean_aperture_offset_ppm.is_some_and(|v| v > APERTURE_OFFSET_WATCH_PPM);
    let tc_high = tempco_ppm_per_c.is_some_and(|b| b.abs() > 0.50);

    if rate > watch_lim || (rate + ci) > SN18A_MAX_DRIFT_PPM_PER_DAY || noisy || ap_high || tc_high
    {
        U180HealthVerdict::MarginalWatch
    } else if n >= 8
        && (rate + ci) <= LAB_TRANSFER_PPM_PER_DAY
        && rate <= GOLDEN_REF_PPM_PER_DAY
        && mean_rms_noise_ppm.map_or(true, |v| v <= 0.015)
    {
        U180HealthVerdict::ReferenceGrade
    } else {
        U180HealthVerdict::HealthyPass
    }
}

/// Removes persistent Heaviside step jumps (`>= 0.65 ppm`, `z >= 4.5`, post-confirmed) from `y_ppm`
/// so continuous U180 aging rate is not distorted by a discrete calibration/popcorn step.
pub(crate) fn remove_persistent_steps(t_days: &[f64], y_ppm: &[f64]) -> (Vec<f64>, usize) {
    let n = t_days.len().min(y_ppm.len());
    if n < 6 {
        return (y_ppm[..n].to_vec(), 0);
    }
    let mut dts: Vec<f64> = t_days[..n]
        .windows(2)
        .map(|w| (w[1] - w[0]).max(0.0))
        .filter(|&d| d > 0.0)
        .collect();
    dts.sort_by(|a, b| a.total_cmp(b));
    let med_dt = dts.get(dts.len() / 2).copied().unwrap_or(0.25).max(1e-4);
    let mut step_rates = Vec::new();
    for i in 1..n {
        let dt = t_days[i] - t_days[i - 1];
        if dt >= 0.2 * med_dt && dt <= 2.2 * med_dt {
            step_rates.push((y_ppm[i] - y_ppm[i - 1]) / dt);
        }
    }
    step_rates.sort_by(|a, b| a.total_cmp(b));
    let prelim_slope = step_rates.get(step_rates.len() / 2).copied().unwrap_or(0.0);
    let mut innovs = Vec::with_capacity(n - 1);
    let mut active_innovs = Vec::new();
    for i in 1..n {
        let dt = (t_days[i] - t_days[i - 1]).max(0.0);
        let inv = (y_ppm[i] - y_ppm[i - 1]) - prelim_slope * dt;
        innovs.push(inv);
        if dt <= 2.2 * med_dt {
            active_innovs.push(inv);
        }
    }
    if active_innovs.len() < 4 {
        return (y_ppm[..n].to_vec(), 0);
    }
    let mut s_inv = active_innovs.clone();
    s_inv.sort_by(|a, b| a.total_cmp(b));
    let med_inv = s_inv[s_inv.len() / 2];
    let mut abs_d: Vec<f64> = active_innovs.iter().map(|&v| (v - med_inv).abs()).collect();
    abs_d.sort_by(|a, b| a.total_cmp(b));
    let sigma_rob = (1.4826 * abs_d[abs_d.len() / 2]).max(0.04);
    let levels: Vec<f64> = (0..n)
        .map(|i| y_ppm[i] - prelim_slope * (t_days[i] - t_days[0]))
        .collect();

    let mut out = Vec::with_capacity(n);
    let mut cum_jump = 0.0;
    let mut jump_cnt = 0usize;
    out.push(y_ppm[0]);
    for i in 1..n {
        let dt = (t_days[i] - t_days[i - 1]).max(0.0);
        let inv = innovs[i - 1];
        let z = (inv - med_inv).abs() / sigma_rob;
        if dt <= 2.2 * med_dt && z >= 4.5 && inv.abs() >= 0.65 && i + 1 < n {
            let pre_end = i;
            let pre_start = i.saturating_sub(3);
            let post_end = (i + 3).min(n);
            let mut pre_v = levels[pre_start..pre_end].to_vec();
            let mut post_v = levels[i..post_end].to_vec();
            pre_v.sort_by(|a, b| a.total_cmp(b));
            post_v.sort_by(|a, b| a.total_cmp(b));
            let med_pre = pre_v[pre_v.len() / 2];
            let med_post = post_v[post_v.len() / 2];
            if (med_post - med_pre) * inv.signum() >= 0.45 * inv.abs() {
                cum_jump += inv;
                jump_cnt += 1;
            }
        }
        out.push(y_ppm[i] - cum_jump);
    }
    (out, jump_cnt)
}

/// Solves centered bivariate OLS `y - my = alpha * (t - mt) + beta * (T - mT)`
/// (`y` in ppm, `t` in days, `T` in °C). Falls back cleanly if time/temp is constant or `VIF > 10`.
pub(crate) fn fit_bivariate_time_temp(
    t_days: &[f64],
    temps_c: &[f64],
    y_ppm: &[f64],
    t_ref_c: f64,
) -> Option<(f64, f64, f64, f64, f64)> {
    let d = fit_bivariate_time_temp_full(t_days, temps_c, y_ppm, t_ref_c)?;
    Some((
        d.intercept_at_t0_tref,
        d.alpha_ppm_per_day,
        d.beta_ppm_per_c,
        d.r2,
        d.residual_rms_ppm,
    ))
}

/// Finds the modal (`0.5 °C` bin center) internal temperature and sorted top histogram bins.
fn compute_temp_histogram(samples: &[Cal72Sample]) -> (Option<f64>, Vec<(i32, usize, f64)>) {
    if samples.is_empty() {
        return (None, Vec::new());
    }
    let mut bins: std::collections::BTreeMap<i32, (usize, f64)> = std::collections::BTreeMap::new();
    for s in samples {
        if !s.has_valid_cal72() || !s.temp_c.is_finite() || !s.cal72_ppm.is_finite() {
            continue;
        }
        let bin_key = (s.temp_c * 2.0).round() as i32; // 0.5 °C resolution
        let entry = bins.entry(bin_key).or_insert((0, 0.0));
        entry.0 += 1;
        entry.1 += s.cal72_ppm;
    }
    let mut ranked: Vec<(i32, usize, f64)> = bins
        .into_iter()
        .map(|(k, (cnt, sum_ppm))| (k, cnt, sum_ppm / (cnt as f64)))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let modal = ranked.first().map(|(k, _, _)| (*k as f64) * 0.5);
    (modal, ranked)
}

fn summarize_window(label: &str, slice: &[Cal72Sample]) -> WindowRegressionSummary {
    let n = slice.len();
    if n == 0 {
        return WindowRegressionSummary {
            window_label: label.to_string(),
            sample_count: 0,
            span_days: 0.0,
            modal_temp_c: 0.0,
            temp_span_pp_c: 0.0,
            raw_drift_ppm_per_day: None,
            temp_decoupled_ppm_per_day: None,
            tempco_ppm_per_c: None,
            fit_r2: None,
        };
    }
    let t0_h = slice.first().map(|s| s.elapsed_hours).unwrap_or(0.0);
    let t_days: Vec<f64> = slice
        .iter()
        .map(|s| (s.elapsed_hours - t0_h) / 24.0)
        .collect();
    let temps: Vec<f64> = slice.iter().map(|s| s.temp_c).collect();
    let c0 = slice[0].cal72.max(1e-12);
    let y_ppm: Vec<f64> = slice.iter().map(|s| ((s.cal72 - c0) / c0) * 1e6).collect();
    let span_days = t_days.last().copied().unwrap_or(0.0);
    let min_t = temps.iter().copied().fold(f64::INFINITY, f64::min);
    let max_t = temps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let temp_span_pp_c = (max_t - min_t).max(0.0);
    let (modal_opt, _) = compute_temp_histogram(slice);
    let modal_temp_c = modal_opt.unwrap_or(slice[0].temp_c);

    let raw_drift = if span_days >= 0.02 {
        fit_univariate_ols(&t_days, &y_ppm).map(|(_, b, _)| b)
    } else {
        None
    };

    let biv = if span_days >= 0.02 && temp_span_pp_c >= 0.25 && n >= 4 {
        fit_bivariate_time_temp(&t_days, &temps, &y_ppm, modal_temp_c)
    } else {
        None
    };

    let uni_tc = if temp_span_pp_c >= 0.25 && n >= 3 {
        fit_univariate_ols(&temps, &y_ppm)
    } else {
        None
    };

    WindowRegressionSummary {
        window_label: label.to_string(),
        sample_count: n,
        span_days,
        modal_temp_c,
        temp_span_pp_c,
        raw_drift_ppm_per_day: raw_drift,
        temp_decoupled_ppm_per_day: biv.map(|(_, a, _, _, _)| a).or(raw_drift),
        tempco_ppm_per_c: biv
            .map(|(_, _, b, _, _)| b)
            .or_else(|| uni_tc.map(|(_, b, _)| b)),
        fit_r2: biv
            .map(|(_, _, _, r2, _)| r2)
            .or_else(|| uni_tc.map(|(_, _, r2)| r2)),
    }
}

/// Derivation from 3458A Calibration Manual:
/// When `CAL 10` updates the 7V LTZ1000 reference value (`CAL? 2,1`) upward by X ppm (while the physical zener
/// voltage is unchanged), the firmware believes the reference is larger, so it synthesizes a proportionally
/// larger internal 10V. To read the same 10V input at the terminals, the A3 ADC gain constant `CAL? 72`
/// must be adjusted UPWARD by X ppm. Thus, `CAL? 72` scales directly in the same direction as `CAL? 2,1`.
/// This function computes LTZ1000 (`CAL? 2,1`) external-calibration step shifts `((vref_i - vref_0) / vref_0) * 1e6`
/// when `CAL? 2,1` changed across the sample slice (`span > 0.05 ppm`), returning `(per_sample_ltz_shift_ppm, epoch_count, net_ltz_shift_ppm)`.
pub fn compute_ltz_step_shifts_ppm(samples: &[Cal72Sample]) -> (Vec<f64>, usize, f64) {
    let n = samples.len();
    let mut shifts = vec![0.0; n];
    let Some(v0) = samples
        .iter()
        .find_map(|s| s.cal_7v_ref.filter(|v| v.is_finite() && v.abs() > 1.0))
    else {
        return (shifts, 1, 0.0);
    };
    let mut carry = v0;
    let mut prev = v0;
    let mut epochs = 1usize;
    let mut min_s = 0.0_f64;
    let mut max_s = 0.0_f64;
    for (i, s) in samples.iter().enumerate() {
        if let Some(v) = s.cal_7v_ref.filter(|v| v.is_finite() && v.abs() > 1.0) {
            if ((v - prev).abs() / v0) * 1e6 > 0.05 {
                epochs += 1;
            }
            prev = v;
            carry = v;
        }
        let sh = ((carry - v0) / v0) * 1e6;
        min_s = min_s.min(sh);
        max_s = max_s.max(sh);
        shifts[i] = sh;
    }
    if (max_s - min_s) <= 0.05 {
        return (vec![0.0; n], 1, 0.0);
    }
    let net = shifts.last().copied().unwrap_or(0.0);
    (shifts, epochs, net)
}

/// Computes the complete `Cal72SlotAnalysis` for a monitored 3458A unit using standard watch thresholds.
pub fn analyze_slot(slot_id: &str, samples: &[Cal72Sample]) -> Cal72SlotAnalysis {
    analyze_slot_with_limit(slot_id, samples, WATCH_DRIFT_PPM_PER_DAY)
}

/// Computes the complete `Cal72SlotAnalysis` with a configurable daily drift watch limit (`ppm/day`).
pub fn analyze_slot_with_limit(
    slot_id: &str,
    all_samples: &[Cal72Sample],
    drift_limit_ppm_per_day: f64,
) -> Cal72SlotAnalysis {
    let err_summary = summarize_hp3458a_errors(all_samples);
    let total_hardware_fault_count = err_summary.a3_fault_count;
    let fault_row_count = all_samples.iter().filter(|s| s.is_fault()).count();
    let valid_samples: Vec<Cal72Sample> = all_samples
        .iter()
        .filter(|s| s.has_valid_cal72())
        .cloned()
        .collect();
    let samples = valid_samples.as_slice();
    let n = samples.len();
    if n == 0 {
        let mut findings = vec![if fault_row_count > 0 {
            format!(
                "No valid CAL? 72 measurements recorded yet ({fault_row_count} cycle fault row(s) logged)."
            )
        } else {
            "No samples recorded yet. Start monitoring or import an existing CSV/DSV log.".into()
        }];
        findings.extend(err_summary.format_findings());
        return Cal72SlotAnalysis {
            slot_id: slot_id.to_string(),
            sample_count: 0,
            elapsed_days: 0.0,
            baseline_cal72: None,
            latest_cal72: None,
            net_delta_ppm: None,
            pp_span_ppm: None,
            sn18a_endpoint_ppm_per_day: None,
            raw_ols_ppm_per_day: None,
            temp_decoupled_ppm_per_day: None,
            tempco_ppm_per_c: None,
            univariate_tempco_ppm_per_c: None,
            bivariate_r2: None,
            fit_residual_rms_ppm: None,
            alpha_ci95_ppm_per_day: None,
            collinearity_vif: None,
            durbin_watson: None,
            tempco_well_conditioned: false,
            latest_temp_c: None,
            modal_temp_c: None,
            min_temp_c: None,
            max_temp_c: None,
            temp_span_pp_c: 0.0,
            mean_rms_noise_ppm: None,
            latest_rms_noise_ppm: None,
            latest_allan_dev_ppm: None,
            mean_aperture_offset_ppm: None,
            latest_aperture_offset_ppm: None,
            calnum_changed_count: 0,
            hardware_fault_count: total_hardware_fault_count,
            nvram_warning_count: err_summary.a5_nvram_warning_count,
            non_a3_warning_count: err_summary.non_a3_warning_count,
            temp_compensated_trace: Vec::new(),
            temp_projections: Vec::new(),
            window_summaries: Vec::new(),
            verdict: if err_summary.triggers_critical_a3_verdict() {
                U180HealthVerdict::CriticalHardwareFault
            } else {
                U180HealthVerdict::CollectingBaseline
            },
            findings,
        };
    }

    let first = &samples[0];
    let last = &samples[n - 1];
    let elapsed_days = (last.elapsed_hours / 24.0).max(0.0);
    let c0 = first.cal72;
    let c_last = last.cal72;
    let net_delta_ppm = last.cal72_ppm;

    let min_ppm = samples
        .iter()
        .map(|s| s.cal72_ppm)
        .fold(f64::INFINITY, f64::min);
    let max_ppm = samples
        .iter()
        .map(|s| s.cal72_ppm)
        .fold(f64::NEG_INFINITY, f64::max);
    let pp_span_ppm = (max_ppm - min_ppm).max(0.0);

    let min_t = samples
        .iter()
        .map(|s| s.temp_c)
        .fold(f64::INFINITY, f64::min);
    let max_t = samples
        .iter()
        .map(|s| s.temp_c)
        .fold(f64::NEG_INFINITY, f64::max);
    let temp_span_pp_c = (max_t - min_t).max(0.0);
    let (modal_temp_opt, ranked_bins) = compute_temp_histogram(samples);
    let modal_temp_c = modal_temp_opt.unwrap_or(first.temp_c);

    let (ltz_shifts_ppm, ltz_epochs, ltz_net_shift_ppm) = compute_ltz_step_shifts_ppm(samples);
    let mut t_days = Vec::new();
    let mut temps = Vec::new();
    let mut y_ppm = Vec::new();
    let mut biv_t_days = Vec::new();
    let mut biv_temps = Vec::new();
    let mut biv_y_ppm = Vec::new();

    let mut prev_cal72 = samples[0].cal72;
    let mut prev_calnum = samples[0].calnum;
    for (i, s) in samples.iter().enumerate() {
        let is_passive = s.event_kind == "PASSIVE" || s.event_kind == "PASSIVE_READ_ONLY";
        let cal72_changed = (s.cal72 - prev_cal72).abs() / s.cal72.abs().max(1e-9) > 1e-11;
        let calnum_changed = s.calnum.is_some() && s.calnum != prev_calnum;
        let qualified = i == 0 || i == n - 1 || !is_passive || cal72_changed || calnum_changed;

        if qualified {
            let y = s.cal72_ppm - ltz_shifts_ppm[i];
            t_days.push(s.elapsed_hours / 24.0);
            temps.push(s.temp_c);
            y_ppm.push(y);
            if !s.temp_imputed {
                biv_t_days.push(s.elapsed_hours / 24.0);
                biv_temps.push(s.temp_c);
                biv_y_ppm.push(y);
            }
        }
        prev_cal72 = s.cal72;
        if s.calnum.is_some() {
            prev_calnum = s.calnum;
        }
    }

    // Update n for the new lengths (time regressions use t_days)
    let n_reg = t_days.len();

    let sn18a_endpoint_ppm_per_day = if elapsed_days >= 0.04 {
        Some((net_delta_ppm - ltz_net_shift_ppm) / elapsed_days)
    } else {
        None
    };

    let raw_ols_full = if elapsed_days >= 0.02 && n_reg >= 2 {
        fit_univariate_ols_with_ci95(&t_days, &y_ppm)
    } else {
        None
    };
    let raw_ols_ppm_per_day = raw_ols_full.map(|(_, b, _, _, _, _, _, _, _)| b);

    let uni_tc = if temp_span_pp_c >= 0.20 && biv_temps.len() >= 3 {
        fit_univariate_ols(&biv_temps, &biv_y_ppm)
    } else {
        None
    };
    let univariate_tempco_ppm_per_c = uni_tc.map(|(_, b, _)| b);

    let tempco_well_conditioned =
        temp_span_pp_c >= 0.40 && biv_temps.len() >= 4 && elapsed_days >= 0.05;
    let mut vif_collinear_rejected = false;
    let biv = if biv_temps.len() >= 4 && temp_span_pp_c >= 0.20 && elapsed_days >= 0.02 {
        let fit = fit_bivariate_time_temp_full(&biv_t_days, &biv_temps, &biv_y_ppm, modal_temp_c);
        if fit.is_none() {
            if let Some((_, _, r2_tc)) = fit_univariate_ols(&biv_t_days, &biv_temps) {
                if r2_tc > 0.90 {
                    vif_collinear_rejected = true;
                }
            }
        }
        fit
    } else {
        None
    };

    // If persistent step jumps exist and contaminate OLS (`DW < 0.85`), detect steps on the
    // temperature-normalized series (never on raw diurnal thermal swings!) and refit step-removed bivariate OLS.
    let (detected_jumps_cnt, destep_biv) = if let Some(orig) = biv {
        if orig.durbin_watson < 0.85 && biv_temps.len() >= 6 {
            let norm_y: Vec<f64> = (0..biv_temps.len())
                .map(|i| biv_y_ppm[i] - orig.beta_ppm_per_c * (biv_temps[i] - modal_temp_c))
                .collect();
            let (norm_destep, jumps_cnt) = remove_persistent_steps(&biv_t_days, &norm_y);
            if jumps_cnt > 0 {
                let y_destep: Vec<f64> = (0..biv_temps.len())
                    .map(|i| biv_y_ppm[i] - (norm_y[i] - norm_destep[i]))
                    .collect();
                (
                    jumps_cnt,
                    fit_bivariate_time_temp_full(&biv_t_days, &biv_temps, &y_destep, modal_temp_c),
                )
            } else {
                (0, None)
            }
        } else {
            (0, None)
        }
    } else {
        (0, None)
    };

    let active_biv = destep_biv.or(biv);
    let is_biv_decoupled = active_biv.is_some();

    let (intercept0, eff_alpha, eff_beta, eff_r2, resid_rms, alpha_ci95, vif_opt, dw_opt) =
        match active_biv {
            Some(d) => (
                d.intercept_at_t0_tref,
                Some(d.alpha_ppm_per_day),
                Some(d.beta_ppm_per_c),
                Some(d.r2),
                Some(d.residual_rms_ppm),
                d.ci95_alpha,
                Some(d.vif),
                Some(
                    biv.map(|orig| orig.durbin_watson)
                        .unwrap_or(d.durbin_watson),
                ),
            ),
            None => (
                raw_ols_full
                    .map(|(a, _, _, _, _, _, _, _, _)| a)
                    .unwrap_or(0.0),
                raw_ols_ppm_per_day,
                None, // Never mix unadjusted time OLS with univariate tempco (prevents double-counting H7!)
                raw_ols_full.map(|(_, _, r2, _, _, _, _, _, _)| r2),
                raw_ols_full.map(|(_, _, _, _, rms, _, _, _, _)| rms),
                raw_ols_full.and_then(|(_, _, _, ci, _, _, _, _, _)| ci),
                None,
                None,
            ),
        };

    let beta_for_comp = eff_beta.unwrap_or(0.0);
    let temp_compensated_trace: Vec<(f64, f64)> = if is_biv_decoupled || ltz_epochs > 1 {
        let base_temp_c = samples[0].temp_c;
        let base_y_ppm = samples[0].cal72_ppm - ltz_shifts_ppm[0];
        samples
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let s_y = s.cal72_ppm - ltz_shifts_ppm[i];
                let comp = (s_y - base_y_ppm) - beta_for_comp * (s.temp_c - base_temp_c);
                (s.elapsed_hours.max(0.0), comp)
            })
            .collect()
    } else {
        Vec::new()
    };

    // Build Tempco Projection rows: Top 4 most common observed 0.5 °C bins + `Modal - 1°C` & `Modal + 1°C` ACAL guard steps
    let mut temp_projections = Vec::new();
    let alpha_val = eff_alpha.unwrap_or(0.0);
    for (rank_idx, &(bin_key, hits, emp_mean)) in ranked_bins.iter().take(4).enumerate() {
        let tc = (bin_key as f64) * 0.5;
        let share = (hits as f64 / n as f64) * 100.0;
        let dt_modal = tc - modal_temp_c;
        let proj_ppm_now = intercept0 + alpha_val * elapsed_days + beta_for_comp * dt_modal;
        let proj_ppm_30d =
            intercept0 + alpha_val * (elapsed_days + 30.0) + beta_for_comp * dt_modal;
        temp_projections.push(TempProjectionRow {
            bucket_label: if rank_idx == 0 {
                format!("Modal #{}: {:.1} °C", rank_idx + 1, tc)
            } else {
                format!("Common #{}: {:.1} °C", rank_idx + 1, tc)
            },
            temp_c: tc,
            observed_share_pct: Some(share),
            observed_hits: hits,
            empirical_mean_ppm: Some(emp_mean),
            thermal_offset_vs_modal_ppm: beta_for_comp * dt_modal,
            projected_cal72_now: c0 * (1.0 + proj_ppm_now * 1e-6),
            projected_ppm_in_30d: proj_ppm_30d,
        });
    }
    if eff_beta.is_some() {
        for &(lbl, delta_c) in &[
            ("Modal - 1.0 °C (ACAL step)", -1.0_f64),
            ("Modal + 1.0 °C (ACAL step)", 1.0_f64),
            ("Modal + 3.0 °C (Warm lab)", 3.0_f64),
        ] {
            let tc = modal_temp_c + delta_c;
            let proj_ppm_now = intercept0 + alpha_val * elapsed_days + beta_for_comp * delta_c;
            let proj_ppm_30d =
                intercept0 + alpha_val * (elapsed_days + 30.0) + beta_for_comp * delta_c;
            temp_projections.push(TempProjectionRow {
                bucket_label: lbl.to_string(),
                temp_c: tc,
                observed_share_pct: None,
                observed_hits: 0,
                empirical_mean_ppm: None,
                thermal_offset_vs_modal_ppm: beta_for_comp * delta_c,
                projected_cal72_now: c0 * (1.0 + proj_ppm_now * 1e-6),
                projected_ppm_in_30d: proj_ppm_30d,
            });
        }
    }

    // Multi-window evolution summaries (`24h`, `7d`, `10d SN18A`, `30d`, `All Data`)
    let end_h = last.elapsed_hours;
    let mut window_summaries = Vec::new();
    for &(w_lbl, w_hours) in &[
        ("Last 24 Hours", 24.0_f64),
        ("Last 7 Days", 24.0 * 7.0),
        ("Last 10 Days (SN18A)", 24.0 * 10.0),
        ("Last 30 Days", 24.0 * 30.0),
    ] {
        // Only emit a trailing window when total session duration reaches at least 85% of that window
        // so "Last 30 Days" on a 10-day log never silently duplicates "Full Dataset"!
        if end_h >= w_hours * 0.85 {
            let start_idx = samples
                .iter()
                .position(|s| s.elapsed_hours >= (end_h - w_hours))
                .unwrap_or(0);
            if n - start_idx >= 4 {
                window_summaries.push(summarize_window(w_lbl, &samples[start_idx..]));
            }
        }
    }
    window_summaries.push(summarize_window("Full Dataset", samples));

    // Noise, Aperture Linearity, CALNUM changes & Hardware Faults
    let noise_vals: Vec<f64> = samples.iter().filter_map(|s| s.rms_noise_ppm).collect();
    let mean_rms_noise_ppm = (!noise_vals.is_empty())
        .then(|| noise_vals.iter().sum::<f64>() / (noise_vals.len() as f64));
    let latest_rms_noise_ppm = samples.iter().rev().find_map(|s| s.rms_noise_ppm);
    let latest_allan_dev_ppm = samples.iter().rev().find_map(|s| s.allan_dev_ppm);

    let ap_vals: Vec<f64> = samples
        .iter()
        .filter_map(|s| s.nplc1_vs_100_ppm.map(f64::abs))
        .collect();
    let mean_aperture_offset_ppm =
        (!ap_vals.is_empty()).then(|| ap_vals.iter().sum::<f64>() / (ap_vals.len() as f64));
    let latest_aperture_offset_ppm = samples.iter().rev().find_map(|s| s.nplc1_vs_100_ppm);

    let mut calnum_changed_count = 0usize;
    let mut prev_calnum = None;
    for cn in samples.iter().filter_map(|s| s.calnum) {
        if let Some(p) = prev_calnum {
            if cn != p {
                calnum_changed_count += 1;
            }
        }
        prev_calnum = Some(cn);
    }
    let hardware_fault_count = total_hardware_fault_count;

    // Verdict & Plain-English Metrology Findings (unified CI-aware classifier H3/H4/H7)
    let mut findings = Vec::new();
    let rate_opt = eff_alpha
        .or(raw_ols_ppm_per_day)
        .or(sn18a_endpoint_ppm_per_day);
    let primary_rate = rate_opt.unwrap_or(0.0);
    let sn18_rate = sn18a_endpoint_ppm_per_day.unwrap_or(primary_rate);
    let basis_lbl = if destep_biv.is_some() {
        "Step-adjusted thermally decoupled drift"
    } else if is_biv_decoupled {
        "Thermally decoupled drift"
    } else {
        "Unadjusted time OLS drift"
    };

    if ltz_epochs > 1 {
        findings.push(format!(
            "Compensated external 10 V cal LTZ1000 (CAL? 2,1) scale shift of {ltz_net_shift_ppm:+.2} ppm across {ltz_epochs} cal epochs."
        ));
    }
    if calnum_changed_count > 0 {
        findings.push(format!(
            "CALNUM? incremented {calnum_changed_count} time(s) during this log; external CAL resets baseline continuity."
        ));
    }
    if vif_collinear_rejected {
        findings.push(
            "Bivariate temperature decoupling skipped: time and TEMP? were strongly collinear (VIF > 10 / r² > 0.90); reporting unadjusted time OLS.".into(),
        );
    }
    if detected_jumps_cnt > 0 {
        findings.push(format!(
            "Detected {detected_jumps_cnt} persistent discrete step jump(s); continuous U180 drift ({primary_rate:+.3} ppm/d) separated from net OLS ({:+.3} ppm/d).",
            biv.map(|b| b.alpha_ppm_per_day).unwrap_or(primary_rate)
        ));
    }

    let verdict = classify_u180_verdict_with_limit(
        n,
        last.elapsed_hours.max(0.0),
        err_summary.triggers_critical_a3_verdict(),
        rate_opt,
        alpha_ci95,
        eff_beta,
        mean_rms_noise_ppm,
        mean_aperture_offset_ppm,
        drift_limit_ppm_per_day,
    );

    match verdict {
        U180HealthVerdict::CriticalHardwareFault => {
            // Detailed A3 fault prose with actual ERRSTR? text & timestamp is appended below.
        }
        U180HealthVerdict::CollectingBaseline => {
            findings.push(
                "Initial baseline captured; waiting for subsequent ACAL DCV cycles to compute drift slope.".into(),
            );
        }
        U180HealthVerdict::WarmingUpNominal => {
            findings.push(format!(
                "Span is {:.1} h (< 24 h); early slope is {primary_rate:+.3} ppm/day. Service Note 3458A-18A recommends 7-10 days of continuous operation after warm-up.",
                elapsed_days * 24.0
            ));
        }
        U180HealthVerdict::Sn18aDriftFail => {
            let ci_txt = alpha_ci95.map(|c| format!(" ± {c:.3}")).unwrap_or_default();
            findings.push(format!(
                "{basis_lbl} ({primary_rate:+.3}{ci_txt} ppm/day; SN18A endpoint {sn18_rate:+.3} ppm/day) statistically exceeds the ±0.43 ppm/day Service Note 3458A-18A limit."
            ));
        }
        U180HealthVerdict::MarginalWatch => {
            let ci_txt = alpha_ci95
                .map(|c| format!(" ± {c:.3}"))
                .unwrap_or_else(|| " (CI pending)".into());
            findings.push(format!(
                "{basis_lbl} is {primary_rate:+.3}{ci_txt} ppm/day; monitor further to tighten confidence bounds or check tempco/noise watch flags."
            ));
        }
        U180HealthVerdict::ReferenceGrade => {
            let ci_txt = alpha_ci95.map(|c| format!(" ± {c:.4}")).unwrap_or_default();
            let span_note = if elapsed_days < 7.0 {
                format!(
                    " ({:.1} d logged; continue to 7–10 d for formal SN18A sign-off)",
                    elapsed_days
                )
            } else {
                String::new()
            };
            findings.push(format!(
                "Reference-grade A3 stability: {} is {primary_rate:+.4}{ci_txt} ppm/day{span_note}.",
                basis_lbl.to_ascii_lowercase()
            ));
        }
        U180HealthVerdict::HealthyPass => {
            let ci_txt = alpha_ci95.map(|c| format!(" ± {c:.3}")).unwrap_or_default();
            findings.push(format!(
                "Passes Service Note 3458A-18A: {} is {primary_rate:+.3}{ci_txt} ppm/day (within ±0.43 ppm/day).",
                basis_lbl.to_ascii_lowercase()
            ));
        }
    }
    findings.extend(err_summary.format_findings());

    if let Some(tc) = eff_beta {
        if tempco_well_conditioned {
            findings.push(format!(
                "Estimated internal tempco: {tc:+.3} ppm/°C across {:.2} °C TEMP? span (modal {:.1} °C, R² = {:.2}).",
                temp_span_pp_c,
                modal_temp_c,
                eff_r2.unwrap_or(0.0)
            ));
        } else {
            findings.push(format!(
                "Preliminary tempco: {tc:+.3} ppm/°C (TEMP? span so far is {:.2} °C; >= 0.4 °C diurnal swing improves tempco confidence).",
                temp_span_pp_c
            ));
        }
    }

    Cal72SlotAnalysis {
        slot_id: slot_id.to_string(),
        sample_count: n,
        elapsed_days,
        baseline_cal72: Some(c0),
        latest_cal72: Some(c_last),
        net_delta_ppm: Some(net_delta_ppm),
        pp_span_ppm: Some(pp_span_ppm),
        sn18a_endpoint_ppm_per_day,
        raw_ols_ppm_per_day,
        temp_decoupled_ppm_per_day: eff_alpha,
        tempco_ppm_per_c: eff_beta,
        univariate_tempco_ppm_per_c,
        bivariate_r2: eff_r2,
        fit_residual_rms_ppm: resid_rms,
        alpha_ci95_ppm_per_day: alpha_ci95,
        collinearity_vif: vif_opt,
        durbin_watson: dw_opt,
        tempco_well_conditioned,
        latest_temp_c: Some(last.temp_c),
        modal_temp_c: Some(modal_temp_c),
        min_temp_c: Some(min_t),
        max_temp_c: Some(max_t),
        temp_span_pp_c,
        mean_rms_noise_ppm,
        latest_rms_noise_ppm,
        latest_allan_dev_ppm,
        mean_aperture_offset_ppm,
        latest_aperture_offset_ppm,
        calnum_changed_count,
        hardware_fault_count,
        nvram_warning_count: err_summary.a5_nvram_warning_count,
        non_a3_warning_count: err_summary.non_a3_warning_count,
        temp_compensated_trace,
        temp_projections,
        window_summaries,
        verdict,
        findings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cal10_event_ltz_step_rescaling() {
        let t0 = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
        let mut samples = Vec::new();
        samples.push(Cal72Sample {
            timestamp_utc: t0,
            elapsed_hours: 0.0,
            slot_id: "s1".into(),
            meter_id: "m".into(),
            event_kind: "ACAL".into(),
            temp_c: 35.0,
            temp_imputed: false,
            cal72: 1.0,
            cal72_ppm: 0.0,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: Some(7.15),
            calnum: Some(1),
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: std::collections::BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        });
        samples.push(Cal72Sample {
            timestamp_utc: t0 + chrono::Duration::hours(24),
            elapsed_hours: 24.0,
            slot_id: "s1".into(),
            meter_id: "m".into(),
            event_kind: "ACAL".into(),
            temp_c: 35.0,
            temp_imputed: false,
            cal72: 1.000010,
            cal72_ppm: 0.0,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: Some(7.1500715),
            calnum: Some(2),
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: std::collections::BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        });
        renormalize_samples(&mut samples);
        let (shifts, epochs, _) = compute_ltz_step_shifts_ppm(&samples);
        assert_eq!(epochs, 2);
        assert!((shifts[1] - 10.0).abs() < 1e-4);

        let analysis = analyze_slot("s1", &samples);
        assert!(analysis.temp_decoupled_ppm_per_day.unwrap().abs() < 1e-4);
    }

    #[test]
    fn bivariate_regression_separates_u180_drift_from_diurnal_tempco() {
        let t0 = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
        let c0 = 0.997_711_42_f64;
        let true_alpha_ppm_day = 0.68_f64; // SN18A failing U180 drift (> 0.43 ppm/day)
        let true_beta_ppm_c = -0.32_f64;
        let base_temp = 36.0_f64;

        let mut samples = Vec::new();
        for step in 0..40 {
            let hours = (step as f64) * 6.0; // 10 days at 4 samples/day
            let days = hours / 24.0;
            let diurnal_c = 1.8 * ((hours / 24.0) * 2.0 * std::f64::consts::PI).sin()
                + 0.4 * ((hours / 84.0) * 2.0 * std::f64::consts::PI).cos();
            let temp_c = base_temp + diurnal_c;
            let ppm = true_alpha_ppm_day * days + true_beta_ppm_c * (temp_c - base_temp);
            let cal72 = c0 * (1.0 + ppm * 1e-6);
            samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::hours(step * 6),
                elapsed_hours: hours,
                slot_id: "slot_3".into(),
                meter_id: "HP3458A REV 8,2".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c,
                temp_imputed: false,
                cal72,
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: Some(39_999.1),
                cal_7v_ref: Some(7.152),
                calnum: Some(42),
                dcv_mean_v: Some(0.0),
                rms_noise_ppm: Some(0.028),
                allan_dev_ppm: Some(0.020),
                nplc1_vs_100_ppm: Some(0.38),
                err_codes: String::new(),
                extra_constants: BTreeMap::new(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
            });
        }
        renormalize_samples(&mut samples);
        let analysis = analyze_slot("slot_3", &samples);
        assert_eq!(analysis.verdict, U180HealthVerdict::Sn18aDriftFail);
        let est_alpha = analysis.temp_decoupled_ppm_per_day.unwrap();
        let est_beta = analysis.tempco_ppm_per_c.unwrap();
        assert!((est_alpha - true_alpha_ppm_day).abs() < 0.01);
        assert!((est_beta - true_beta_ppm_c).abs() < 0.01);
        assert!(analysis.bivariate_r2.unwrap() > 0.99);
        assert!(!analysis.temp_projections.is_empty());
        assert!(analysis.window_summaries.len() >= 3);
    }

    #[test]
    fn healthy_unit_with_large_room_temp_step_is_not_misdiagnosed_as_sn18a_fail() {
        let t0 = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
        let c0 = 0.998_100_00_f64;
        // True U180 aging is tiny (+0.02 ppm/day), while HVAC swung +8.5 °C across 8 days (>= 7d SN18A window)
        // with a normal -0.45 ppm/°C tempco (-3.665 ppm raw shift / 8 days = -0.458 ppm/day naive!).
        let mut samples = Vec::new();
        let temps = [31.0, 34.5, 31.2, 36.5, 33.0, 38.0, 34.0, 39.8, 39.5];
        for (i, &tc) in temps.iter().enumerate() {
            let hours = (i as f64) * 24.0;
            let days = hours / 24.0;
            let ppm = 0.02 * days + (-0.45) * (tc - 31.0);
            samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::hours((i as i64) * 24),
                elapsed_hours: hours,
                slot_id: "slot_1".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c: tc,
                temp_imputed: false,
                cal72: c0 * (1.0 + ppm * 1e-6),
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(12),
                dcv_mean_v: None,
                rms_noise_ppm: Some(0.009),
                allan_dev_ppm: Some(0.007),
                nplc1_vs_100_ppm: Some(0.03),
                err_codes: String::new(),
                extra_constants: BTreeMap::new(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
            });
        }
        renormalize_samples(&mut samples);
        let analysis = analyze_slot("slot_1", &samples);
        // Naive endpoint rate exceeded -0.43 ppm/day due to +3 °C HVAC shift, but bivariate
        // temperature decoupling recovers +0.02 ppm/day and classifies the meter as ReferenceGrade!
        assert!(analysis.sn18a_endpoint_ppm_per_day.unwrap().abs() > 0.43);
        assert!((analysis.temp_decoupled_ppm_per_day.unwrap() - 0.02).abs() < 0.01);
        assert_eq!(analysis.verdict, U180HealthVerdict::ReferenceGrade);

        // Imputed temperatures (`temp_imputed == true`) must be excluded from thermal regression (C10)
        for s in &mut samples {
            s.temp_imputed = true;
        }
        let imp_analysis = analyze_slot("slot_1", &samples);
        assert!(
            imp_analysis.tempco_ppm_per_c.is_none(),
            "Imputed temperatures must not be used to fit tempco"
        );
    }

    #[test]
    fn csv_append_reload_and_checkpoint_roundtrip_preserve_baseline_on_resume() {
        let dir = std::env::temp_dir().join(format!(
            "cal5700_cal72_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let csv_path = dir.join("slot_1_cal72.csv");
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
        let s1 = Cal72Sample {
            timestamp_utc: t0,
            elapsed_hours: 0.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A REV 9,2".into(),
            event_kind: "ACAL_DCV".into(),
            temp_c: 35.2,
            temp_imputed: false,
            cal72: 0.997_711_00,
            cal72_ppm: 0.0,
            cal73: Some(0.997_850_00),
            cal_40k_ohm: Some(39_999.87),
            cal_7v_ref: Some(7.180_75),
            calnum: Some(42),
            dcv_mean_v: Some(1.2e-8),
            rms_noise_ppm: Some(0.0085),
            allan_dev_ppm: Some(0.0062),
            nplc1_vs_100_ppm: Some(0.025),
            err_codes: String::new(),
            extra_constants: BTreeMap::from([("CAL78_R10k".to_string(), 1.003_344_96)]),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };
        let s2 = Cal72Sample {
            timestamp_utc: t0 + chrono::Duration::hours(12),
            elapsed_hours: 12.0,
            cal72: 0.997_711_00 * (1.0 + 0.15e-6),
            cal72_ppm: 0.15,
            temp_c: 34.7,
            ..s1.clone()
        };
        append_sample_csv(&csv_path, &s1).unwrap();
        append_sample_csv(&csv_path, &s2).unwrap();

        let ckpt = Cal72SessionCheckpoint {
            schema_version: 1,
            updated_at_utc: Utc::now(),
            monitoring_active: true,
            last_cycle_utc: Some(s2.timestamp_utc),
            next_due_utc: Some(s2.timestamp_utc + chrono::Duration::hours(4)),
            config: Cal72MonitorConfig::new_with_mode(true),
        };
        ckpt.save(&dir).unwrap();
        let loaded_ckpt = Cal72SessionCheckpoint::load(&dir).unwrap().unwrap();
        assert!(loaded_ckpt.monitoring_active);

        let reloaded = load_slot_csv(&csv_path, "slot_1").unwrap();
        assert_eq!(reloaded.len(), 2);
        assert!((reloaded[1].elapsed_hours - 12.0).abs() < 1e-4);
        assert!((reloaded[1].cal72_ppm - 0.15).abs() < 1e-3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_log_importer_parses_semicolon_xdevs_and_comma_python_logs() {
        let xdevs_dsv = "\
date;hp3458a;level;kei2001;temp;ppm_level;kppm
18/01/2016-12:00:00;10.00001000;10.00000000;10.00000500;34.5;+1.000;+0.500
19/01/2016-12:00:00;10.00001250;10.00000000;10.00000510;35.1;+1.250;+0.510
20/01/2016-12:00:00;10.00001500;10.00000000;10.00000505;34.8;+1.500;+0.505
";
        let imported_dsv = ingest_external_log_str(xdevs_dsv, "slot_1").unwrap();
        assert_eq!(imported_dsv.len(), 3);
        assert!((imported_dsv[2].elapsed_hours - 48.0).abs() < 1e-4);
        assert!((imported_dsv[2].cal72_ppm - 0.50).abs() < 0.01);
        assert!((imported_dsv[1].temp_c - 35.1).abs() < 1e-4);

        let py_csv = "\
Timestamp,Temp (C),CAL? 72,Noise_ppm
2026-10-01T00:00:00Z,36.2,997.706500E-03,0.009
2026-10-02T00:00:00Z,35.8,997.706600E-03,0.010
";
        let imported_py = ingest_external_log_str(py_csv, "slot_2").unwrap();
        assert_eq!(imported_py.len(), 2);
        assert!((imported_py[1].elapsed_hours - 24.0).abs() < 1e-4);
        assert!(imported_py[1].cal72_ppm > 0.09 && imported_py[1].cal72_ppm < 0.11);
        assert_eq!(imported_py[0].rms_noise_ppm, Some(0.009));

        // Spreadsheet-saved community CAL? 72 log with preamble rows, unquoted `CAL? 1,1` commas
        // in the header, split US `Date,Time` (`M/D/YY,H:MM`) crossing month boundary (`11/30/26`
        // -> `12/1/26`), mid-run `Days From Day 1 = 0` reset, and trailing empty comma rows:
        let sheet_csv = "\
SerialNumber,,,,,,,,,,,,,,,,,,
,,,,,,,,,,,,,,,,,,
Day,Date,Time,Temp,CAL? 72,CAL? 1,1 40k,CAL? 2,1 Vref,CAL? 1,1 Dev,CAL? 2,1 Dev,Days From Day 1,Days From Last,Drift ppm Day 1,Avg ppm/day,Drift ppm Last,Notes
1,11/25/26,7:36,39.1,1.00168448,39.9994224E+03,7.19786417E+00,0,0,0,0,0,0,0,[AUTO] ACAL DCV,,,,
5,11/29/26,10:15,40.9,1.00167398,39999.4224,7.19786417,0,0,0,0,0,0,0,[AUTO] ACAL DCV,,,,
7,12/1/26,1:02,40.4,1.00166196,39999.4224,7.19786417,0,0,1.61597222,0.04375,-11.999912,7.425816,0.456384,[AUTO] ACAL DCV,,,,
8,12/2/26,20:57,39.7,1.00165171,39999.4224,7.19786417,0,0,3.44583333,0.04375,-22.232783,6.452077,-2.510139,[AUTO] ACAL DCV,,,,
,,,,,,,,,,,,,,,,,,
,,,,,,,,,,,,,,,,,,
";
        let imported_sheet = ingest_external_log_str(sheet_csv, "slot_3").unwrap();
        assert_eq!(imported_sheet.len(), 4);
        assert!((imported_sheet[0].cal_40k_ohm.unwrap() - 39_999.422_4).abs() < 1e-3);
        assert!((imported_sheet[0].cal_7v_ref.unwrap() - 7.197_864_17).abs() < 1e-6);
        assert_eq!(imported_sheet[0].event_kind, "[AUTO] ACAL DCV");
        // Continuous `Date + Time` span from 11/25/26 07:36 to 12/02/26 20:57 = 181.35 hours (~7.556 days)
        assert!((imported_sheet[3].elapsed_hours - 181.35).abs() < 0.02);
        // True baseline-referenced shift is ~ -32.71 ppm (not reset to 0 on Day 5!)
        assert!((imported_sheet[3].cal72_ppm - (-32.7149)).abs() < 0.05);
        let sheet_analysis = analyze_slot("slot_3", &imported_sheet);
        assert_eq!(sheet_analysis.verdict, U180HealthVerdict::Sn18aDriftFail);
    }

    #[test]
    fn tin_3458a_diag_log_cal_dump_and_x18_pipe_dsv_import_cleanly() {
        // 1. `tin-/3458a_diag` autogenerated communication/footprint `.log` across midnight rollover:
        let diag_log = "\
Rev 0.2 | Diagnostics for checking HP/Agilent/Keysight 3458A | 27.JUN.2026 (C)
23:32:30  TX  ID?
23:32:30  RX  HP3458A
23:32:31  TX  TEMP?
23:32:31  RX  35.0
23:32:32  TX  CAL? 2,1
23:32:32  RX  7.07029635E+00
23:32:32  TX  CAL? 1,1
23:32:32  RX  39.9991618E+03
23:32:33  TX  CAL? 72
23:32:33  RX  982.330316E-03
23:32:33  10V gain received  982.330316E-03
23:32:33  TX  ERRSTR?
23:32:33  RX  0,\"NO ERROR\"
01:32:33  TX  TEMP?
01:32:33  RX  35.4
01:32:34  TX  CAL? 72
01:32:34  RX  982.330807E-03
01:32:34  10V gain received  982.330807E-03
";
        let from_diag = ingest_external_log_str_with_format(
            diag_log,
            "slot_1",
            ExternalLogFormat::Tin3458aDiag,
        )
        .unwrap();
        assert_eq!(
            from_diag.len(),
            2,
            "Duplicate `10V gain received` line must not double-emit"
        );
        assert!((from_diag[1].elapsed_hours - 2.0002).abs() < 0.01);
        assert!((from_diag[0].cal_7v_ref.unwrap() - 7.070_296_35).abs() < 1e-6);
        assert!((from_diag[0].cal_40k_ohm.unwrap() - 39_999.161_8).abs() < 1e-3);
        assert!((from_diag[1].cal72 - 0.982_330_807).abs() < 1e-9);

        // 2. `DUMP CAL VALUES` key-value snapshot:
        let cal_dump = "\
CAL? 1,1 = 39999.2479
CAL? 2,1 = 7.07034404
CAL? 72 = 0.982331213
CAL? 73 = 0.982401000
CAL? 176 = 39.56
";
        let from_dump = ingest_external_log_str_with_format(
            cal_dump,
            "slot_1",
            ExternalLogFormat::Tin3458aDiag,
        )
        .unwrap();
        assert_eq!(from_dump.len(), 1);
        assert!((from_dump[0].cal72 - 0.982_331_213).abs() < 1e-9);
        assert!((from_dump[0].temp_c - 39.56).abs() < 1e-3);

        // 3. xDevs `X18` 14-column Textile pipe-delimited DSV (with & without header):
        let x18_pipe = "\
|_. Date/time |_. TEMP? |_. CAL? 1,1 40k |_. 2,1 LTZ |_. 78 R10kG |_. 79 R100kG |_. 71 DCV 1G |_. 70 DCV 100mV G |_. 86 R1k GO |_. 87 R10kGO |_. 176 ACAL T |_. 59 CAL 10V T |_. 97 DCI1mAG |_. CAL? 72 |
|12/01/2020-07:48:31|  39.6|39999.2479|7.07034404|1.00024562|0.999875281|0.982396017|     0.979582634| 1.00000410|1.00024523| 39.56| 37.488  | 0.979079210 | 0.982331213|
|14/01/2020-07:48:31|  37.0|39999.2479|7.07034404|1.00024294|0.999873368|0.982395332|     0.979581538| 1.00000223|1.00024260| 37.03| 37.488  | 0.979084107 | 0.982331306|
";
        let from_x18 =
            ingest_external_log_str_with_format(x18_pipe, "slot_2", ExternalLogFormat::XdevsX18Dsv)
                .unwrap();
        assert_eq!(from_x18.len(), 2);
        assert!((from_x18[1].elapsed_hours - 48.0).abs() < 1e-4);
        assert!((from_x18[0].cal72 - 0.982_331_213).abs() < 1e-9);
        assert!((from_x18[1].temp_c - 37.0).abs() < 1e-4);
        assert!((from_x18[0].constant_value("CAL78_R10k").unwrap() - 1.000_245_62).abs() < 1e-8);
        assert!((from_x18[0].constant_value("CAL71_DCV1V").unwrap() - 0.982_396_017).abs() < 1e-8);
    }

    #[test]
    fn xdevs_legacy_self_tagged_dsv_mixed_columns_and_ltz1000_step_compensation_work() {
        // Exact format from TiN's Python 2.7 script (`sn20b_3459ll_asreceived.dsv`), including
        // historical `CAL? 87 R1kGO` vs `CAL? 87 R10kGO` quirk AND mid-file column count changes:
        let legacy_dsv = "\
20/08/2026-19:56:59;TEMP? = 32.8|20/08/2026-19:56:59;CAL? 1,1 =  39.9997232E+03|20/08/2026-19:56:59;CAL? 2,1 =  7.18736439E+00|20/08/2026-19:56:59;CAL? 78 R10kG =  1.00334496E+00|20/08/2026-19:56:59;CAL? 79 R100kG =  1.00012594E+00|20/08/2026-19:56:59;CAL? 71 DCV1G =  1.00105381E+00|20/08/2026-19:56:59;CAL? 70 DCV100mVG =  998.501200E-03|20/08/2026-19:56:59;CAL? 87 R1kGO =  1.00298709E+00|20/08/2026-19:56:59;CAL? 87 R10kGO =  1.00334551E+00|20/08/2026-19:56:59;CAL? 176 ACAL TEMP =  32.4475543E+00|20/08/2026-19:56:59;CAL? 59 CAL 10V TEMP =  35.5486512E+00|20/08/2026-19:56:59;CAL? 97 DCI1mAG =  999.055624E-03|20/08/2026-19:56:59;CAL? 72 =  1.00100395E+00|
21/08/2026-19:56:59;TEMP? = 33.4|21/08/2026-19:56:59;CAL? 2,1 =  7.18736439E+00|21/08/2026-19:56:59;CAL? 72 =  1.00100375E+00|
22/08/2026-19:56:59;CAL? 72 =  1.00100385E+00|22/08/2026-19:56:59;TEMP? = 33.1|22/08/2026-19:56:59;CAL? 2,1 =  7.18731192E+00|
";
        assert_eq!(
            ExternalLogFormat::XdevsLegacyKeyValDsv.menu_label(),
            "xDevs legacy (do not use)"
        );
        let rows = ingest_external_log_str_with_format(
            legacy_dsv,
            "slot_1",
            ExternalLogFormat::AutoDetect,
        )
        .unwrap();
        assert_eq!(rows.len(), 3);
        assert!((rows[0].cal72 - 1.001_003_95).abs() < 1e-8);
        assert!((rows[0].constant_value("CAL86_R1kO").unwrap() - 1.002_987_09).abs() < 1e-8);
        assert!((rows[0].constant_value("CAL87_R10kO").unwrap() - 1.003_345_51).abs() < 1e-8);
        assert!((rows[0].constant_value("CAL78_R10k").unwrap() - 1.003_344_96).abs() < 1e-8);
        assert!((rows[0].constant_value("CAL97_DCI1mA").unwrap() - 0.999_055_624).abs() < 1e-8);
        assert!((rows[2].elapsed_hours - 48.0).abs() < 1e-4);

        // Verify LTZ1000 (`CAL? 2,1`) step compensation stitches external 10V calibration steps:
        let t0 = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let c0 = 1.000_000_00_f64;
        let v0 = 7.150_000_00_f64;
        let mut ltz_samples = Vec::new();
        for d in 0..12 {
            let temp = 35.0 + if d % 2 == 0 { -0.4 } else { 0.4 };
            // At day 6, external 10 V cal adjusts CAL? 2,1 by -7.30 ppm (which shifts raw CAL? 72 by -7.30 ppm!)
            let ltz_ppm = if d >= 6 { -7.30 } else { 0.0 };
            let true_u180_ppm = 0.010 * (d as f64) - 0.25 * (temp - 35.0);
            let raw_72_ppm = true_u180_ppm + ltz_ppm;
            ltz_samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::days(d),
                elapsed_hours: (d as f64) * 24.0,
                slot_id: "golden".into(),
                meter_id: "HP3458A".into(),
                event_kind: "ACAL_ALL".into(),
                temp_c: temp,
                temp_imputed: false,
                cal72: c0 * (1.0 + raw_72_ppm * 1e-6),
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: Some(40_000.0),
                cal_7v_ref: Some(v0 * (1.0 + ltz_ppm * 1e-6)),
                calnum: Some(if d >= 6 { 11 } else { 10 }),
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: BTreeMap::new(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
            });
        }
        renormalize_samples(&mut ltz_samples);
        let ana = analyze_slot_with_limit("golden", &ltz_samples, DEFAULT_DRIFT_LIMIT_PPM_PER_DAY);
        assert!((ana.temp_decoupled_ppm_per_day.unwrap() - 0.010).abs() < 0.005);
        assert_eq!(ana.verdict, U180HealthVerdict::ReferenceGrade);
    }

    #[test]
    fn all_253_constants_are_named_selectable_and_aliased() {
        let mut extra = BTreeMap::new();
        for idx in 1..=253u16 {
            assert!(
                hp3458a_constant_official_name(idx).is_some(),
                "Missing official name for CAL? {idx}"
            );
            extra.insert(format!("CAL{idx}"), idx as f64);
        }
        let s = Cal72Sample {
            timestamp_utc: Utc::now(),
            elapsed_hours: 0.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: "ACAL_ALL".into(),
            temp_c: 35.0,
            temp_imputed: false,
            cal72: 0.999_800,
            cal72_ppm: 0.0,
            cal73: Some(1.000_100),
            cal_40k_ohm: Some(40_000.0),
            cal_7v_ref: Some(7.150),
            calnum: Some(42),
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: extra,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };
        let avail = available_constants_in_samples(std::slice::from_ref(&s));
        assert_eq!(avail.len(), 253);
        for (canon_key, _lbl, cnt) in &avail {
            assert_eq!(*cnt, 1, "Expected sample count 1 for {canon_key}");
            assert!(
                s.constant_value(canon_key).is_some(),
                "Failed lookup for {canon_key}"
            );
        }
        assert_eq!(s.constant_value("CAL253"), Some(253.0));
        assert_eq!(s.constant_value("CAL78_R10k"), Some(78.0));
    }

    #[test]
    fn csv_loads_legacy_18_col_rows_and_roundtrips_thp_columns() {
        let dir = std::env::temp_dir().join(format!(
            "cal5700_cal72_thp_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        fs::create_dir_all(&dir).unwrap();

        // 1. Legacy 18-column CSV without env_temp_c, env_rh_pct, env_pressure_hpa
        let legacy_csv = dir.join("legacy_cal72.csv");
        let legacy_body = concat!(
            "timestamp_utc,elapsed_hours,slot_id,meter_id,event_kind,temp_c,cal72,cal72_ppm,cal73,cal_40k_ohm,cal_7v_ref,calnum,dcv_mean_v,rms_noise_ppm,allan_dev_ppm,nplc1_vs_100_ppm,err_codes,extra_constants\n",
            "2026-12-01T12:00:00+00:00,0.000000,slot_1,HP3458A,ACAL_DCV,35.200,+9.977110000E-01,+0.0000,,,,,,,,,\"\",\"\"\n"
        );
        fs::write(&legacy_csv, legacy_body).unwrap();
        let loaded_legacy = load_slot_csv(&legacy_csv, "slot_1").unwrap();
        assert_eq!(loaded_legacy.len(), 1);
        assert_eq!(loaded_legacy[0].env_temp_c, None);
        assert_eq!(loaded_legacy[0].env_rh_pct, None);
        assert_eq!(loaded_legacy[0].env_pressure_hpa, None);

        // 2. New 21-column CSV roundtrip with THP readings + None pressure
        let thp_csv = dir.join("thp_cal72.csv");
        let t0 = Utc.with_ymd_and_hms(2026, 12, 2, 12, 0, 0).unwrap();
        let s_full = Cal72Sample {
            timestamp_utc: t0,
            elapsed_hours: 0.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: "ACAL_DCV".into(),
            temp_c: 35.1,
            temp_imputed: false,
            cal72: 0.997_711_00,
            cal72_ppm: 0.0,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: None,
            calnum: Some(42),
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: BTreeMap::new(),
            env_temp_c: Some(23.145),
            env_rh_pct: Some(44.25),
            env_pressure_hpa: Some(1013.25),
            calstr: "2026-12-01 LAB CAL".into(),
            annotation: None,
        };
        let s_no_p = Cal72Sample {
            timestamp_utc: t0 + chrono::Duration::hours(4),
            elapsed_hours: 4.0,
            env_temp_c: Some(23.210),
            env_rh_pct: Some(43.80),
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
            ..s_full.clone()
        };
        append_sample_csv(&thp_csv, &s_full).unwrap();
        append_sample_csv(&thp_csv, &s_no_p).unwrap();

        let reloaded = load_slot_csv(&thp_csv, "slot_1").unwrap();
        assert_eq!(reloaded.len(), 2);
        assert!((reloaded[0].env_temp_c.unwrap() - 23.145).abs() < 1e-3);
        assert!((reloaded[0].env_rh_pct.unwrap() - 44.25).abs() < 1e-2);
        assert!((reloaded[0].env_pressure_hpa.unwrap() - 1013.25).abs() < 1e-2);
        assert!((reloaded[1].env_temp_c.unwrap() - 23.210).abs() < 1e-3);
        assert!((reloaded[1].env_rh_pct.unwrap() - 43.80).abs() < 1e-2);
        assert_eq!(reloaded[1].env_pressure_hpa, None);
        assert_eq!(reloaded[0].calstr, "2026-12-01 LAB CAL");

        // 3. Config backward compatibility: old JSON without `thp_sensor` deserializes cleanly
        let mut cfg = Cal72MonitorConfig::new_with_mode(true);
        cfg.thp_sensor =
            pandora_instruments::thp_sensor::ThpSensorConfig::new_enabled("192.0.2.11", 10001);
        let json_val = serde_json::to_value(&cfg).unwrap();
        let mut map = json_val.as_object().unwrap().clone();
        map.remove("thp_sensor");
        let old_cfg: Cal72MonitorConfig =
            serde_json::from_value(serde_json::Value::Object(map)).unwrap();
        assert!(!old_cfg.thp_sensor.enabled);
        assert_eq!(old_cfg.thp_sensor.port, 10001);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cal72_rom_bounds_096_to_104_and_cal175_vs_cal176_and_cal87_ocomp_labels() {
        // 1. Units with CAL? 72 at 0.9866, 0.9835, and ROM extremes 0.9600 / 1.0400 import cleanly
        let headerless = "\
2026-11-01T08:00:00Z,35.2,0.986600120
2026-11-01T12:00:00Z,35.4,0.983500450
2026-11-01T16:00:00Z,35.1,0.960000100
2026-11-01T20:00:00Z,35.3,1.040000100
";
        let rows = ingest_external_log_str(headerless, "slot_rom").unwrap();
        assert_eq!(rows.len(), 4);
        assert!((rows[0].cal72 - 0.986_600_120).abs() < 1e-9);
        assert!((rows[1].cal72 - 0.983_500_450).abs() < 1e-9);
        assert!((rows[2].cal72 - 0.960_000_100).abs() < 1e-9);
        assert!((rows[3].cal72 - 1.040_000_100).abs() < 1e-9);

        // 2. CAL? 175 = ACAL DCV Temp, CAL? 176 = ACAL Ohms Temp, CAL? 87 = 10kΩ OCOMP Gain
        assert_eq!(
            canonical_constant_key_for_index(175),
            "CAL175_ACAL_DCV_TEMP"
        );
        assert_eq!(
            canonical_constant_key_for_index(176),
            "CAL176_ACAL_OHMS_TEMP"
        );
        assert_eq!(canonical_constant_key_for_index(87), "CAL87_R10kO");
        assert_eq!(hp3458a_constant_official_name(175), Some("ACAL DCV Temp"));
        assert_eq!(hp3458a_constant_official_name(176), Some("ACAL Ohms Temp"));
        assert_eq!(hp3458a_constant_official_name(87), Some("10kΩ OCOMP Gain"));
        assert!(constant_kpi_stability_title("CAL175_ACAL_DCV_TEMP").contains("175 ACAL DCV Temp"));
        assert!(
            constant_kpi_stability_title("CAL176_ACAL_OHMS_TEMP").contains("176 ACAL Ohms Temp")
        );
    }

    #[test]
    fn reanchor_samples_at_epoch_recalculates_time_baseline_and_drift() {
        let t0 = DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mk = |day: i64, cal72: f64| Cal72Sample {
            timestamp_utc: t0 + chrono::Duration::days(day),
            elapsed_hours: (day as f64) * 24.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: "ACAL_DCV".into(),
            temp_c: 35.0,
            temp_imputed: false,
            cal72,
            cal72_ppm: 0.0,
            cal73: None,
            dcv_mean_v: None,
            cal_40k_ohm: Some(40_000.0),
            cal_7v_ref: Some(7.0),
            calnum: Some(10),
            rms_noise_ppm: Some(0.015),
            allan_dev_ppm: Some(0.010),
            nplc1_vs_100_ppm: Some(0.02),
            err_codes: String::new(),
            extra_constants: BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };

        // Initial warm-up jump of +10 ppm between Day 0 and Day 2, followed by flat 0.000 ppm/day from Day 2..Day 5
        let mut samples = vec![
            mk(0, 1.000_000_00),
            mk(1, 1.000_005_00),
            mk(2, 1.000_010_00),
            mk(3, 1.000_010_00),
            mk(4, 1.000_010_00),
            mk(5, 1.000_010_00),
        ];
        renormalize_samples(&mut samples);

        // None / Some(0) / out-of-bounds return unchanged copy
        assert_eq!(reanchor_samples_at_epoch(&samples, None).len(), 6);
        assert_eq!(reanchor_samples_at_epoch(&samples, Some(0)).len(), 6);
        assert_eq!(reanchor_samples_at_epoch(&samples, Some(99)).len(), 6);

        // Re-anchoring at index 2 (Day 2) yields 4 samples starting at t = 0.0 h, Δ = 0.000 ppm, ~0.0 ppm/day drift
        let re = reanchor_samples_at_epoch(&samples, Some(2));
        assert_eq!(re.len(), 4);
        assert!((re[0].elapsed_hours - 0.0).abs() < 1e-9);
        assert!((re[0].cal72_ppm - 0.0).abs() < 1e-9);
        assert!((re[3].elapsed_hours - 72.0).abs() < 1e-9);
        assert!((re[3].cal72_ppm - 0.0).abs() < 1e-9);

        // Full session had positive drift from warm-up; post-epoch analysis is flat (~0 ppm/day)
        let full_a = analyze_slot("slot_1", &samples);
        let ep_a = analyze_slot("slot_1", &re);
        assert!(full_a.raw_ols_ppm_per_day.unwrap() > 1.0);
        assert!(ep_a.raw_ols_ppm_per_day.unwrap().abs() < 1e-6);

        // Original raw samples remain completely untouched
        assert_eq!(samples.len(), 6);
        assert!((samples[2].elapsed_hours - 48.0).abs() < 1e-9);
        assert!((samples[2].cal72_ppm - 10.0).abs() < 1e-3);
    }

    #[test]
    fn reanchor_samples_at_epoch_utc_handles_sync_late_start_faults_and_empty_tail() {
        let t0 = DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mk = |hours: i64, cal72: f64, event_kind: &str| Cal72Sample {
            timestamp_utc: t0 + chrono::Duration::hours(hours),
            elapsed_hours: hours as f64,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: event_kind.into(),
            temp_c: 35.0,
            temp_imputed: false,
            cal72,
            cal72_ppm: 0.0,
            cal73: None,
            dcv_mean_v: None,
            cal_40k_ohm: Some(40_000.0),
            cal_7v_ref: Some(7.0),
            calnum: Some(12),
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };

        // Series with a FAULT row right at the epoch timestamp (48h) and valid samples at 0h, 24h, 49h, 72h.
        let mut s_with_fault = vec![
            mk(0, 1.000_000_00, "ACAL_DCV"),
            mk(24, 1.000_002_00, "ACAL_DCV"),
            mk(48, f64::NAN, "FAULT"),
            mk(49, 1.000_005_00, "ACAL_DCV"),
            mk(72, 1.000_006_00, "ACAL_DCV"),
        ];
        renormalize_samples(&mut s_with_fault);

        let epoch_utc = t0 + chrono::Duration::hours(48);
        assert_eq!(
            resolve_cal72_epoch_index_at_utc(&s_with_fault, epoch_utc),
            Some(3)
        );
        let re = reanchor_samples_at_epoch_utc(&s_with_fault, Some(epoch_utc));
        assert_eq!(re.len(), 2);
        // Elapsed hours are relative to shared epoch_utc (49h - 48h = 1.0h, 72h - 48h = 24.0h)
        assert!((re[0].elapsed_hours - 1.0).abs() < 1e-9);
        assert!((re[0].cal72_ppm - 0.0).abs() < 1e-9);
        assert!((re[1].elapsed_hours - 24.0).abs() < 1e-9);
        assert!((re[1].cal72_ppm - 1.0).abs() < 1e-3);

        // Series that started AFTER epoch_utc (at 72h, 96h) remains completely intact
        let mut late_series = vec![
            mk(72, 1.000_010_00, "ACAL_DCV"),
            mk(96, 1.000_012_00, "ACAL_DCV"),
        ];
        renormalize_samples(&mut late_series);
        assert_eq!(
            resolve_cal72_epoch_index_at_utc(&late_series, epoch_utc),
            Some(0)
        );
        let re_late = reanchor_samples_at_epoch_utc(&late_series, Some(epoch_utc));
        assert_eq!(re_late.len(), 2);
        assert!((re_late[0].elapsed_hours - 24.0).abs() < 1e-9);
        assert!((re_late[0].cal72_ppm - 0.0).abs() < 1e-9);
        assert!((re_late[1].elapsed_hours - 48.0).abs() < 1e-9);

        // Series with no valid samples at or after epoch_utc yields None / empty slice
        let early_only = vec![
            mk(0, 1.000_000_00, "ACAL_DCV"),
            mk(24, 1.000_001_00, "ACAL_DCV"),
            mk(60, f64::NAN, "FAULT"),
        ];
        assert_eq!(
            resolve_cal72_epoch_index_at_utc(&early_only, epoch_utc),
            None
        );
        assert!(reanchor_samples_at_epoch_utc(&early_only, Some(epoch_utc)).is_empty());

        // Date/time parser accepts standard UTC formats
        assert_eq!(
            parse_epoch_utc_input("2026-12-03 00:00:00 UTC"),
            Some(epoch_utc)
        );
        assert_eq!(
            parse_epoch_utc_input("2026-12-03T00:00:00Z"),
            Some(epoch_utc)
        );
        assert_eq!(parse_epoch_utc_input("2026-12-03"), Some(epoch_utc));
        assert_eq!(parse_epoch_utc_input("not-a-date"), None);
    }

    #[test]
    fn cal72_annotation_csv_roundtrip_and_backward_compat() {
        let dir = std::env::temp_dir().join(format!(
            "pandora_cal72_ann_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let csv_path = dir.join("slot_1_cal72.csv");

        // 1. Legacy 22-column CSV (no annotation column) must load cleanly with annotation = None
        let legacy = "timestamp_utc,elapsed_hours,slot_id,meter_id,event_kind,temp_c,cal72,cal72_ppm,cal73,cal_40k_ohm,cal_7v_ref,calnum,dcv_mean_v,rms_noise_ppm,allan_dev_ppm,nplc1_vs_100_ppm,err_codes,extra_constants,env_temp_c,env_rh_pct,env_pressure_hpa,calstr\n\
2026-12-15T00:00:00Z,0.000000,slot_1,HP3458A,ACAL_DCV,35.100,+1.000000000E+00,+0.0000,,,,,,,,,,,23.100,44.20,1013.20,LAB CAL\n";
        std::fs::write(&csv_path, legacy).unwrap();
        let mut loaded = load_slot_csv(&csv_path, "slot_1").unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].annotation, None);

        // 2. Round-trip an annotation containing commas and quotes
        loaded[0].annotation = Some("Swapped PTFE leads, \"low-thermal\" check".to_string());
        write_all_samples_csv(&csv_path, &loaded).unwrap();
        let reloaded = load_slot_csv(&csv_path, "slot_1").unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(
            reloaded[0].annotation.as_deref(),
            Some("Swapped PTFE leads, \"low-thermal\" check")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    const TEMP_IMPUTED_LEGACY_HEADER: &str = "timestamp_utc,elapsed_hours,slot_id,meter_id,event_kind,temp_c,cal72,cal72_ppm,cal73,cal_40k_ohm,cal_7v_ref,calnum,dcv_mean_v,rms_noise_ppm,allan_dev_ppm,nplc1_vs_100_ppm,err_codes,extra_constants,env_temp_c,env_rh_pct,env_pressure_hpa,calstr,annotation";
    const TEMP_IMPUTED_LEGACY_ROW: &str = "2026-12-15T00:00:00+00:00,0.000000,slot_1,HP3458A,ACAL_DCV,35.100,+1.000000000E+00,+0.0000,,,,,,,,,,,23.100,44.20,1013.20,LAB CAL,note";

    fn temp_imputed_scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pandora_temp_imputed_{tag}_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn data_line_widths(path: &Path) -> Vec<usize> {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| {
                if l.contains('|') {
                    pandora_transport::split_pipe_fields(l).len()
                } else {
                    split_delimited_line(l, ',').len()
                }
            })
            .collect()
    }

    #[test]
    fn temp_imputed_roundtrips_through_slot_csv() {
        let dir = temp_imputed_scratch("roundtrip");
        let path = dir.join("slot_1_cal72.csv");
        fs::write(
            &path,
            format!("{TEMP_IMPUTED_LEGACY_HEADER}\n{TEMP_IMPUTED_LEGACY_ROW}\n"),
        )
        .unwrap();
        let base = load_slot_csv(&path, "slot_1").unwrap().remove(0);
        fs::remove_file(&path).unwrap();

        let mut measured = base.clone();
        measured.timestamp_utc = base.timestamp_utc + chrono::Duration::hours(1);
        measured.temp_imputed = false;
        let mut imputed = base.clone();
        imputed.timestamp_utc = base.timestamp_utc + chrono::Duration::hours(2);
        imputed.temp_imputed = true;

        append_sample_csv(&path, &measured).unwrap();
        append_sample_csv(&path, &imputed).unwrap();
        let loaded = load_slot_csv(&path, "slot_1").unwrap();
        assert_eq!(loaded.len(), 2);
        assert!(!loaded[0].temp_imputed);
        assert!(loaded[1].temp_imputed);
        assert!(fs::read_to_string(&path)
            .unwrap()
            .lines()
            .nth(1)
            .unwrap()
            .ends_with("|annotation|temp_imputed"));

        // A full rewrite keeps the flag as well.
        write_all_samples_csv(&path, &loaded).unwrap();
        let again = load_slot_csv(&path, "slot_1").unwrap();
        assert!(!again[0].temp_imputed && again[1].temp_imputed);
        assert!(data_line_widths(&path).iter().all(|&w| w == 24));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_slot_csv_loads_with_temp_imputed_false() {
        let dir = temp_imputed_scratch("legacy_load");
        let path = dir.join("slot_1_cal72.csv");
        fs::write(
            &path,
            format!("{TEMP_IMPUTED_LEGACY_HEADER}\n{TEMP_IMPUTED_LEGACY_ROW}\n"),
        )
        .unwrap();
        let loaded = load_slot_csv(&path, "slot_1").unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(!loaded[0].temp_imputed);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn appending_to_legacy_header_file_migrates_it_without_mixed_rows() {
        let dir = temp_imputed_scratch("legacy_append");
        let path = dir.join("slot_1_cal72.csv");
        // Old file: a 23-column row, and a short 22-column row (older still).
        let short_row = TEMP_IMPUTED_LEGACY_ROW.rsplit_once(',').unwrap().0;
        fs::write(
            &path,
            format!("{TEMP_IMPUTED_LEGACY_HEADER}\n{TEMP_IMPUTED_LEGACY_ROW}\n{short_row}\n"),
        )
        .unwrap();
        let mut loaded = load_slot_csv(&path, "slot_1").unwrap();
        assert_eq!(loaded.len(), 2);

        let mut new_sample = loaded.remove(0);
        new_sample.timestamp_utc += chrono::Duration::hours(3);
        new_sample.temp_imputed = true;
        append_sample_csv(&path, &new_sample).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().next(), Some("# pandora_schema_version=3"));
        assert_eq!(text.lines().nth(1), Some(CAL72_CSV_HEADER));
        let widths = data_line_widths(&path);
        assert_eq!(widths, vec![24, 24, 24, 24]);
        let reloaded = load_slot_csv(&path, "slot_1").unwrap();
        assert_eq!(reloaded.len(), 3);
        assert!(reloaded[..2].iter().all(|s| !s.temp_imputed));
        assert!(reloaded[2].temp_imputed);
        assert_eq!(reloaded[0].annotation.as_deref(), Some("note"));
        assert_eq!(reloaded[0].calstr, "LAB CAL");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn appending_to_legacy_file_with_overwide_row_keeps_legacy_width() {
        let dir = temp_imputed_scratch("legacy_wide");
        let path = dir.join("slot_1_cal72.csv");
        fs::write(
            &path,
            format!("{TEMP_IMPUTED_LEGACY_HEADER}\n{TEMP_IMPUTED_LEGACY_ROW},extra,more\n"),
        )
        .unwrap();
        let mut s = load_slot_csv(&path, "slot_1").unwrap().remove(0);
        s.timestamp_utc += chrono::Duration::hours(1);
        s.temp_imputed = true;
        append_sample_csv(&path, &s).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(TEMP_IMPUTED_LEGACY_HEADER));
        assert_eq!(data_line_widths(&path), vec![23, 25, 23]);
        let _ = fs::remove_dir_all(&dir);
    }

    fn legacy_file_bytes(crlf: bool) -> Vec<u8> {
        let nl = if crlf { "\r\n" } else { "\n" };
        format!("{TEMP_IMPUTED_LEGACY_HEADER}{nl}{TEMP_IMPUTED_LEGACY_ROW}{nl}").into_bytes()
    }

    fn sample_for_append(path: &Path) -> Cal72Sample {
        let mut s = load_slot_csv(path, "slot_1").unwrap().remove(0);
        s.timestamp_utc += chrono::Duration::hours(1);
        s.temp_imputed = true;
        s
    }

    #[test]
    fn migration_keeps_a_byte_identical_copy_of_the_original() {
        for crlf in [false, true] {
            let dir = temp_imputed_scratch("pre_migration");
            let path = dir.join("slot_1.csv");
            let original = legacy_file_bytes(crlf);
            fs::write(&path, &original).unwrap();
            let s = sample_for_append(&path);
            let mut notes = Vec::new();
            append_sample_csv_noted(&path, &s, &mut notes).unwrap();
            assert!(notes.is_empty());
            assert_eq!(
                fs::read(dir.join("slot_1.csv.pre-migration")).unwrap(),
                original
            );
            let migrated = fs::read_to_string(&path).unwrap();
            assert_eq!(migrated.lines().next(), Some("# pandora_schema_version=3"));
            assert_eq!(migrated.lines().nth(1), Some(CAL72_CSV_HEADER));
            assert!(!dir.join("slot_1.csv.tmp").exists());
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn existing_pre_migration_copy_is_never_overwritten() {
        let dir = temp_imputed_scratch("pre_migration_exists");
        let path = dir.join("slot_1.csv");
        let backup = dir.join("slot_1.csv.pre-migration");
        fs::write(&path, legacy_file_bytes(false)).unwrap();
        fs::write(&backup, b"older backup").unwrap();
        let s = sample_for_append(&path);
        append_sample_csv(&path, &s).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"older backup");
        let migrated = fs::read_to_string(&path).unwrap();
        assert_eq!(migrated.lines().nth(1), Some(CAL72_CSV_HEADER));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_backup_copy_leaves_file_unmigrated_with_old_width_rows() {
        let dir = temp_imputed_scratch("pre_migration_fails");
        let path = dir.join("slot_1.csv");
        let original = legacy_file_bytes(true);
        fs::write(&path, &original).unwrap();
        fs::create_dir(dir.join("slot_1.csv.pre-migration")).unwrap();
        let s = sample_for_append(&path);
        let mut notes = Vec::new();
        append_sample_csv_noted(&path, &s, &mut notes).unwrap();
        assert_eq!(notes.len(), 1);
        let after = fs::read(&path).unwrap();
        assert!(after.starts_with(&original));
        let appended = String::from_utf8(after[original.len()..].to_vec()).unwrap();
        assert_eq!(split_delimited_line(appended.trim(), ',').len(), 23);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fault_first_row_writes_empty_fields_and_does_not_poison_baseline_or_analysis() {
        let dir = temp_imputed_scratch("fault_baseline");
        let path = dir.join("slot_1.csv");
        let t0 = DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let fault = Cal72Sample {
            timestamp_utc: t0,
            elapsed_hours: 0.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: "FAULT".into(),
            temp_c: f64::NAN,
            temp_imputed: true,
            cal72: f64::NAN,
            cal72_ppm: f64::NAN,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: None,
            calnum: None,
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: "FAULT(connect): timeout".into(),
            extra_constants: BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };
        let real1 = Cal72Sample {
            timestamp_utc: t0 + chrono::Duration::hours(1),
            elapsed_hours: 0.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: "ACAL_DCV".into(),
            temp_c: 38.2,
            temp_imputed: false,
            cal72: 1.001_684_48,
            cal72_ppm: 0.0,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: None,
            calnum: Some(12),
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };
        let real2 = Cal72Sample {
            timestamp_utc: t0 + chrono::Duration::hours(25),
            cal72: 1.001_684_50,
            temp_c: 38.4,
            ..real1.clone()
        };

        // FAULT row must serialize temp_c, cal72, cal72_ppm as empty fields (never 35.0 / 1.0).
        let fault_cols = pandora_transport::split_pipe_fields(&fault.to_csv_line());
        assert_eq!(fault_cols[4], "FAULT");
        assert!(fault_cols[5].is_empty(), "FAULT temp_c must be empty");
        assert!(fault_cols[6].is_empty(), "FAULT cal72 must be empty");
        assert!(fault_cols[7].is_empty(), "FAULT cal72_ppm must be empty");

        write_all_samples_csv(&path, &[fault, real1, real2]).unwrap();
        let loaded = load_slot_csv(&path, "slot_1").unwrap();
        assert_eq!(loaded.len(), 3);
        assert!(loaded[0].is_fault());
        assert!(loaded[0].cal72.is_nan());
        assert!(
            loaded[1].cal72_ppm.abs() < 1e-9,
            "first real sample must be 0 ppm baseline"
        );
        assert!(
            loaded[2].cal72_ppm.abs() < 0.1,
            "second real sample must not be offset by ~1684 ppm, got {}",
            loaded[2].cal72_ppm
        );

        let analysis = analyze_slot("slot_1", &loaded);
        assert_eq!(analysis.sample_count, 2);
        assert!((analysis.baseline_cal72.unwrap() - 1.001_684_48).abs() < 1e-9);
        assert!((analysis.min_temp_c.unwrap() - 38.2).abs() < 1e-6);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_slot_csv_recovers_from_invalid_utf8_and_corrupt_lines_with_diagnostics() {
        let dir = temp_imputed_scratch("bad_utf8_csv");
        let path = dir.join("slot_1.csv");
        let t0 = DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let s1 = Cal72Sample {
            timestamp_utc: t0,
            elapsed_hours: 0.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: "ACAL_DCV".into(),
            temp_c: 38.0,
            temp_imputed: false,
            cal72: 1.001_684_48,
            cal72_ppm: 0.0,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: None,
            calnum: Some(12),
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };
        let mut s2 = s1.clone();
        s2.timestamp_utc = s1.timestamp_utc + chrono::Duration::hours(2);
        write_all_samples_csv(&path, &[s1, s2]).unwrap();

        // Append a corrupt truncated UTF-8 trailing line as from a mid-write crash.
        let mut raw = fs::read(&path).unwrap();
        raw.extend_from_slice(b"2026-12-01T05:00:00Z,5.0,slot_1,HP3458A,ACAL_DCV,38.1,1.0,0.0,,,,,,,,,,,,,calstr\xE2\x80\n");
        raw.extend_from_slice(b"not-a-timestamp,bad,row\n");
        fs::write(&path, &raw).unwrap();

        let (rows, warnings) = load_slot_csv_with_diagnostics(&path, "slot_1").unwrap();
        assert!(
            rows.len() >= 2,
            "valid history must be preserved, got {}",
            rows.len()
        );
        assert!(
            warnings.iter().any(|w| w.contains("UTF-8")),
            "expected invalid UTF-8 recovery warning, got {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("skipped")),
            "expected skipped corrupt line warning, got {warnings:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_csv_before_overwrite_and_deduplicate_samples_preserve_history() {
        let dir = temp_imputed_scratch("import_backup_dedup");
        let path = dir.join("slot_1.csv");
        let t0 = DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let s1 = Cal72Sample {
            timestamp_utc: t0,
            elapsed_hours: 0.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A REV 8,2".into(),
            event_kind: "ACAL_DCV".into(),
            temp_c: 38.0,
            temp_imputed: false,
            cal72: 1.001_684_48,
            cal72_ppm: 0.0,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: None,
            calnum: Some(12),
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };
        let mut s2 = s1.clone();
        s2.timestamp_utc = s1.timestamp_utc + chrono::Duration::hours(1);
        write_all_samples_csv(&path, &[s1.clone(), s2.clone()]).unwrap();

        let b1 = backup_csv_before_overwrite(&path)
            .unwrap()
            .expect("first backup");
        let b2 = backup_csv_before_overwrite(&path)
            .unwrap()
            .expect("second backup");
        assert!(b1.is_file());
        assert!(b2.is_file());
        assert_ne!(b1, b2, "repeated backups must get unique names");

        let mut dup = s1.clone();
        dup.extra_constants.insert("CAL73".into(), 1.0001);
        let mut merged = vec![s1, s2, dup];
        let removed = deduplicate_samples(&mut merged);
        assert_eq!(removed, 1);
        assert_eq!(merged.len(), 2);
        assert!(
            merged[0].extra_constants.contains_key("CAL73"),
            "dedup should retain the richer duplicate row"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn slot_csv_sanitizes_control_chars_defends_formulas_roundtrips_multiline_notes_and_recovers_torn_last_line(
    ) {
        let dir = temp_imputed_scratch("csv_sanitize_and_torn_line");
        let path = dir.join("slot_1_cal72.csv");
        let t0 = DateTime::parse_from_rfc3339("2026-12-16T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let s1 = Cal72Sample {
            timestamp_utc: t0,
            elapsed_hours: 0.0,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: "ACAL_DCV".into(),
            temp_c: 35.1,
            temp_imputed: false,
            cal72: 0.997711420,
            cal72_ppm: 0.0,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: None,
            calnum: Some(42),
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: "CAL\x00OK\x07\u{FFFD}".into(),
            annotation: Some("=CMD|note\nsecond line".into()),
        };
        append_sample_csv(&path, &s1).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains('\x00') && !raw.contains('\x07') && !raw.contains('\u{FFFD}'));
        assert!(raw.contains(r"'=CMD\|note\nsecond line"));

        let loaded = load_slot_csv(&path, "slot_1").unwrap();
        assert_eq!(
            loaded.len(),
            1,
            "multiline annotation must not lose the row"
        );
        assert_eq!(loaded[0].calstr, "CALOK");
        assert_eq!(
            loaded[0].annotation.as_deref(),
            Some("'=CMD|note\nsecond line")
        );

        // Simulate a torn last line (crash mid-write with no trailing newline):
        {
            use std::io::Write;
            let mut f = OpenOptions::new().append(true).open(&path).unwrap();
            write!(f, "2026-12-16T01:00:00Z,1.0,slot_1,HP3458A,TRUNC").unwrap();
        }
        let mut s2 = s1.clone();
        s2.timestamp_utc = t0 + chrono::Duration::hours(2);
        s2.elapsed_hours = 2.0;
        s2.annotation = Some("recovered after torn line".into());
        append_sample_csv(&path, &s2).unwrap();

        let (reloaded, warnings) = load_slot_csv_with_diagnostics(&path, "slot_1").unwrap();
        assert_eq!(
            reloaded.len(),
            2,
            "new sample appended after a torn line must not be swallowed"
        );
        assert_eq!(
            reloaded[1].annotation.as_deref(),
            Some("recovered after torn line")
        );
        assert!(
            !warnings.is_empty(),
            "torn line should be reported in load diagnostics"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn make_clean_cal72_session(n: usize) -> Vec<Cal72Sample> {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 10, 0, 0, 0).unwrap();
        let c0 = 0.997_700_0_f64;
        let mut samples = Vec::with_capacity(n);
        for i in 0..n {
            let h = (i as f64) * 6.0;
            let tc = 35.0 + 0.4 * ((i as f64) * 0.7).sin();
            let ppm = 0.01 * (h / 24.0) - 0.12 * (tc - 35.0);
            samples.push(Cal72Sample {
                timestamp_utc: t0 + chrono::Duration::hours((i as i64) * 6),
                elapsed_hours: h,
                slot_id: "slot_err".into(),
                meter_id: "HP3458A REV 9,2".into(),
                event_kind: "ACAL_DCV".into(),
                temp_c: tc,
                temp_imputed: false,
                cal72: c0 * (1.0 + ppm * 1e-6),
                cal72_ppm: 0.0,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(42),
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: BTreeMap::new(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
            });
        }
        renormalize_samples(&mut samples);
        samples
    }

    #[test]
    fn err_114_nvram_checksum_is_a5_warning_not_a3_fault() {
        let raw = "103:SYNTAX -- ADDRESS ;   Expected: a number,-,+,( | 114:SYSTEM ERROR -- Nonvolatile ram checksum";
        let parsed = parse_hp3458a_err_codes(raw);
        assert_eq!(
            parsed.len(),
            2,
            "must preserve internal `;` inside 103:SYNTAX: {parsed:?}"
        );
        assert_eq!(parsed[0].code, Some(103));
        assert_eq!(parsed[0].kind, Hp3458aErrorKind::Other);
        assert_eq!(parsed[1].code, Some(114));
        assert_eq!(parsed[1].kind, Hp3458aErrorKind::A5NvramWarning);
        assert!(!err_codes_have_a3_fault(raw));
        assert!(err_codes_have_a5_nvram_warning(raw));

        // Semicolon-separated list of error codes must still split cleanly.
        let semi = "103:SYNTAX -- bad arg; 114:SYSTEM ERROR -- multislope rundown convergence";
        let parsed_semi = parse_hp3458a_err_codes(semi);
        assert_eq!(parsed_semi.len(), 2);
        assert_eq!(parsed_semi[1].kind, Hp3458aErrorKind::A3HardwareFault);
        assert!(err_codes_have_a3_fault(semi));

        // 204 Flatness DAC is A2 AC board, NOT A3 ADC.
        let err_204 = "204:HARDWARE FAILURE -- FLATNESS DAC CONVERGENCE";
        assert!(!err_codes_have_a3_fault(err_204));
        assert_eq!(
            parse_hp3458a_err_codes(err_204)[0].kind,
            Hp3458aErrorKind::NonA3HardwareWarning
        );

        // Multi-assembly errors MUST NOT be misclassified as A3-only hardware faults.
        for multi in [
            "205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE",
            "205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE 78",
            "205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE 195",
            "205:HARDWARE FAILURE -- TEST VALUE OUT OF RANGE 72",
            "209:HARDWARE FAILURE -- TIMEOUT: UNABLE TO READ A/D",
            "HARDWARE FAILURE -- TIMEOUT: UNABLE TO READ A/D",
            "209:HARDWARE FAILURE -- INTERNAL OVERLOAD",
            "204:HARDWARE FAILURE -- DC VOS DAC CONVERGENCE",
            "204:HARDWARE FAILURE -- PRECHARGE DAC CONVERGENCE",
            "200:HARDWARE FAILURE -- ISOLATOR DOES NOT RESPOND",
            "202:HARDWARE FAILURE -- SLAVE TEST: CONVERGENCE",
        ] {
            assert!(
                !err_codes_have_a3_fault(multi),
                "multi-assembly/non-A3 error `{multi}` must NOT classify as A3HardwareFault"
            );
            assert_eq!(
                parse_hp3458a_err_codes(multi)[0].kind,
                Hp3458aErrorKind::NonA3HardwareWarning,
                "expected NonA3HardwareWarning for `{multi}`"
            );
        }

        // Confirmed A3-specific faults per 03458-90011 Table 9 still trigger A3HardwareFault.
        for a3_specific in [
            "SYSTEM ERROR -- multislope rundown convergence",
            "204:HARDWARE FAILURE -- INTERPOLATOR LEVEL SEEK",
            "204:HARDWARE FAILURE -- INTERPOLATOR DAC CONVERGENCE",
            "204:HARDWARE FAILURE -- REFERENCE CONTROL LOOP FAILURE",
            "202:HARDWARE FAILURE -- SLAVE TEST: GATE ARRAY",
            "200:HARDWARE FAILURE -- UNEXPECTED SLAVE PROCESSOR RESET",
        ] {
            assert!(
                err_codes_have_a3_fault(a3_specific),
                "confirmed A3 fault `{a3_specific}` must classify as A3HardwareFault"
            );
        }

        // CAL VALUE OUT OF RANGE xxx findings include the exact constant/range name & probable assembly.
        let mut cal_oor = make_clean_cal72_session(16);
        cal_oor.last_mut().unwrap().err_codes =
            "205:HARDWARE FAILURE -- CAL VALUE OUT OF RANGE 78".to_string();
        let ana_oor = analyze_slot("slot_oor", &cal_oor);
        assert_ne!(ana_oor.verdict, U180HealthVerdict::CriticalHardwareFault);
        assert_eq!(ana_oor.hardware_fault_count, 0);
        assert!(
            ana_oor.findings.iter().any(|f| {
                f.contains("CAL #78")
                    && f.contains("OHM gain 10 kΩ")
                    && f.contains("ACAL OHMS")
                    && f.contains("A1 (DC Circuitry)")
            }),
            "expected CAL #78 constant/range & A1 assembly in findings: {:?}",
            ana_oor.findings
        );

        // Never classify based on bare error code numbers with no explanatory text.
        for bare in ["114", "204", "205", "209", "0"] {
            let parsed_bare = parse_hp3458a_err_codes(bare);
            assert_eq!(parsed_bare.len(), 1);
            assert_eq!(
                parsed_bare[0].kind,
                Hp3458aErrorKind::Other,
                "bare numeric code `{bare}` must never trigger a hardware classification"
            );
            assert!(!err_codes_have_a3_fault(bare));
            assert!(!err_codes_have_a5_nvram_warning(bare));
        }

        // Numeric code must never override explanatory text (even when paired with another code).
        assert_eq!(
            parse_hp3458a_err_codes("205:SYNTAX -- unexpected token")[0].kind,
            Hp3458aErrorKind::Other
        );
        assert_eq!(
            parse_hp3458a_err_codes("209:SYSTEM ERROR -- Nonvolatile ram checksum")[0].kind,
            Hp3458aErrorKind::A5NvramWarning
        );
        assert_eq!(
            parse_hp3458a_err_codes("114:HARDWARE FAILURE -- FLATNESS DAC CONVERGENCE")[0].kind,
            Hp3458aErrorKind::NonA3HardwareWarning
        );
        assert_eq!(
            U180HealthVerdict::CriticalHardwareFault.badge_text(),
            "A3 FAULT"
        );

        // Full slot analysis: historical 114 NVRAM checksum must NOT trigger CriticalHardwareFault.
        let mut samples = make_clean_cal72_session(20);
        samples[2].err_codes = raw.to_string();
        let ana = analyze_slot("slot_err", &samples);
        assert_ne!(ana.verdict, U180HealthVerdict::CriticalHardwareFault);
        assert_eq!(ana.hardware_fault_count, 0);
        assert_eq!(ana.nvram_warning_count, 1);
        assert!(
            ana.findings
                .iter()
                .any(|f| f.contains("A5 NVRAM / battery warning")
                    && f.contains("Nonvolatile ram checksum")
                    && f.contains("cleared")),
            "expected A5 NVRAM warning with actual ERRSTR? text and cleared status: {:?}",
            ana.findings
        );
    }

    #[test]
    fn err_114_a3_rundown_triggers_fault_and_distinguishes_cleared_historical() {
        let rundown = "114:SYSTEM ERROR -- multislope rundown convergence";

        // Active on latest cycle -> CriticalHardwareFault.
        let mut active = make_clean_cal72_session(16);
        active.last_mut().unwrap().err_codes = rundown.to_string();
        let ana_active = analyze_slot("slot_err", &active);
        assert_eq!(ana_active.verdict, U180HealthVerdict::CriticalHardwareFault);
        assert_eq!(ana_active.hardware_fault_count, 1);
        assert!(
            ana_active
                .findings
                .iter()
                .any(|f| f.contains("active on latest cycle")
                    && f.contains("multislope rundown convergence")),
            "expected active A3 fault finding with raw ERRSTR?: {:?}",
            ana_active.findings
        );

        // Single cleared historical A3 fault followed by clean cycles -> does NOT permanently lock CriticalHardwareFault,
        // but still surfaces a clear historical A3 fault note with actual ERRSTR? text.
        let mut cleared = make_clean_cal72_session(16);
        cleared[1].err_codes = rundown.to_string();
        let ana_cleared = analyze_slot("slot_err", &cleared);
        assert_ne!(
            ana_cleared.verdict,
            U180HealthVerdict::CriticalHardwareFault
        );
        assert_eq!(ana_cleared.hardware_fault_count, 1);
        assert!(
            ana_cleared
                .findings
                .iter()
                .any(|f| f.contains("Cleared historical A3")
                    && f.contains("multislope rundown convergence")
                    && f.contains("14 subsequent cycle(s)")),
            "expected cleared historical A3 finding: {:?}",
            ana_cleared.findings
        );

        // Recurring A3 faults (2+ events) -> CriticalHardwareFault even if latest row is clean.
        let mut recurring = make_clean_cal72_session(16);
        recurring[1].err_codes = rundown.to_string();
        recurring[5].err_codes = "204:HARDWARE FAILURE -- INTERPOLATOR LEVEL SEEK".to_string();
        let ana_rec = analyze_slot("slot_err", &recurring);
        assert_eq!(ana_rec.verdict, U180HealthVerdict::CriticalHardwareFault);
        assert_eq!(ana_rec.hardware_fault_count, 2);
        assert!(
            ana_rec
                .findings
                .iter()
                .any(|f| f.contains("recurring") && f.contains("INTERPOLATOR LEVEL SEEK")),
            "expected recurring A3 fault finding: {:?}",
            ana_rec.findings
        );
    }

    #[test]
    fn small_sample_ols_and_bivariate_use_df1_student_t_not_clamped_df2() {
        // n = 3 OLS -> df = n - 2 = 1 -> t_crit_95(1) ~= 12.7062 (not 4.3027).
        let xs = [0.0, 1.0, 2.0];
        let ys = [0.0, 1.05, 1.95];
        let (_, _, _, ci95, _, _, _, _, t_crit) =
            fit_univariate_ols_with_ci95(&xs, &ys).expect("ols n=3");
        assert!(ci95.is_some());
        assert!(
            (t_crit - 12.706_204).abs() < 0.01,
            "expected df=1 t_crit ~12.706, got {t_crit}"
        );

        // n = 4 bivariate -> df = n - 3 = 1 -> t_crit_95(1) ~= 12.7062 (not 4.3027).
        let t_days = [0.0, 1.0, 2.0, 3.0];
        let temps = [23.0, 24.5, 22.8, 24.2];
        let y_ppm = [0.0, -0.52, 0.14, -0.40];
        let diag =
            fit_bivariate_time_temp_full(&t_days, &temps, &y_ppm, 23.0).expect("bivariate n=4");
        assert!(
            (diag.t_crit_95 - 12.706_204).abs() < 0.01,
            "expected df=1 t_crit ~12.706, got {}",
            diag.t_crit_95
        );
    }
}
