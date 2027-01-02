//! Local user-defined Bench Connection & Workflow presets (`cal5700.local.json`).
//! Never contains hardcoded third-party lab setups; persists only the operator's
//! own saved presets and last-session preferences locally (gitignored).

use crate::app::EndpointFormState;
use crate::theme::{DisplayTheme, ThemeMode};
use crate::AppFlavor;
use pandora_core::manual_specs::{CalInterval, Meter3458ARefTier};
use pandora_core::{
    protocol::{CaptureStageMode, Meter5790AInputChoice},
    Artifact3458AConfig, CableHarnessMode, Cal72MonitorConfig, CalibratorFamily, EnvSensorConfig,
    ExtendedStandardsConfig, GraphTimeAxisMode, InstrumentUserTags, OperationMode,
    WebSecurityConfig,
};
use pandora_instruments::MeterOcompMode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Diagnostic details when an existing settings file could not be read or parsed on launch.
#[derive(Debug, Clone)]
pub struct SettingsLoadFailure {
    pub path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedBenchPreset {
    pub name: String,
    pub calibrator: EndpointFormState,
    pub meter: EndpointFormState,
    #[serde(default = "default_true", alias = "meter_3458a_enabled")]
    pub reference_dmm_enabled: bool,
    #[serde(default = "default_meter_5790a_form")]
    pub meter_5790a: EndpointFormState,
    #[serde(default, alias = "meter_5790a_enabled")]
    pub ac_transfer_standard_enabled: bool,
    #[serde(default = "default_mil6010b_form")]
    pub mil6010b: EndpointFormState,
    #[serde(default, alias = "mil6010b_enabled")]
    pub dcc_bridge_enabled: bool,
    #[serde(default)]
    pub mil6010b_config: pandora_instruments::Mil6010bConfig,
    #[serde(default = "default_mil6010b_target_samples")]
    pub mil6010b_target_samples: usize,
    #[serde(default)]
    pub env_sensor: EnvSensorConfig,
    #[serde(default)]
    pub user_tags: InstrumentUserTags,
    #[serde(default)]
    pub keep_display_name: pandora_core::InstrumentKeepDisplayFlags,
    pub meter_has_opt002: bool,
    #[serde(default)]
    pub meter_ref_tier: Meter3458ARefTier,
    #[serde(default)]
    pub meter_ocomp_mode: MeterOcompMode,
    #[serde(default = "default_ocomp_delay_secs")]
    pub meter_ocomp_delay_secs: f64,
    pub shunt_enabled: bool,
    pub shunt_ohms_val: f64,
    pub artifact_10v_pos: f64,
    pub artifact_10v_neg: f64,
    pub artifact_10k_ohm: f64,
    pub artifact_1_ohm: f64,
    #[serde(default)]
    pub cable_harness: CableHarnessMode,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedWorkflowPreset {
    pub name: String,
    #[serde(default)]
    pub operation_mode: OperationMode,
    #[serde(default = "default_io_timeout_secs")]
    pub io_timeout_secs: u64,
    #[serde(default)]
    pub io_timeout_ms: Option<u32>,
    pub phase_preflight: bool,
    pub phase_zero: bool,
    pub phase_ext_artifact: bool,
    pub phase_wideband: bool,
    pub phase_range_adj: bool,
    pub phase_verification: bool,
    #[serde(default)]
    pub phase_meter_3458a_artifact: bool,
    pub fn_dcv: bool,
    pub fn_acv: bool,
    pub fn_ohm: bool,
    #[serde(default)]
    pub fn_ohm_2w: bool,
    #[serde(default)]
    pub fn_ohm_dcc: bool,
    pub fn_dci: bool,
    pub fn_aci: bool,
    #[serde(default)]
    pub use_5790a_for_acv: bool,
    #[serde(default)]
    pub use_5790a_for_aci: bool,
    #[serde(default)]
    pub meter_5790a_input: Meter5790AInputChoice,
    #[serde(default)]
    pub meter_5790a_ext_guard: bool,
    #[serde(default)]
    pub meter_5790a_hires: bool,
    #[serde(default)]
    pub meter_5790a_dfilt_mode: pandora_core::Meter5790ADfiltMode,
    #[serde(default)]
    pub meter_5790a_dfilt_restart: pandora_core::Meter5790ADfiltRestart,
    #[serde(default)]
    pub pre_run_5790a_cmds: String,
    pub perform_adjustment: bool,
    pub nplc: f64,
    pub readings_per_point: usize,
    #[serde(default)]
    pub discard_first_readings: usize,
    pub ambient_temp_c: f64,
    #[serde(default)]
    pub cal_spec_interval: CalInterval,
    pub ref_spec_interval: CalInterval,
    #[serde(default)]
    pub meter_ref_tier: Meter3458ARefTier,
    #[serde(default)]
    pub meter_ocomp_mode: MeterOcompMode,
    #[serde(default = "default_ocomp_delay_secs")]
    pub meter_ocomp_delay_secs: f64,
    pub output_dir_text: String,
    #[serde(default)]
    pub cable_harness: CableHarnessMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastSessionSnapshot {
    #[serde(default = "default_dark_theme")]
    pub dark_theme: bool,
    #[serde(default)]
    pub display_theme: DisplayTheme,
    #[serde(default)]
    pub start_fullscreen: bool,
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: f32,
    #[serde(default)]
    pub ui_font_family: crate::theme::UiFontFamily,
    #[serde(default = "default_ui_font_size")]
    pub ui_font_size: f32,
    #[serde(default)]
    pub button_affordance: crate::theme::ButtonAffordanceStyle,
    #[serde(default)]
    pub monochrome_verdicts: bool,
    #[serde(default)]
    pub raw_scientific_readout: bool,
    #[serde(default)]
    pub graph_time_axis_mode: GraphTimeAxisMode,
    #[serde(default)]
    pub left_panel_collapsed: bool,
    #[serde(default = "default_recent_readings_count")]
    pub cal72_recent_readings_count: usize,
    #[serde(default = "default_true")]
    pub cal72_recent_table_open: bool,
    pub calibrator: EndpointFormState,
    pub meter: EndpointFormState,
    #[serde(default = "default_true", alias = "meter_3458a_enabled")]
    pub reference_dmm_enabled: bool,
    #[serde(default = "default_meter_5790a_form")]
    pub meter_5790a: EndpointFormState,
    #[serde(default, alias = "meter_5790a_enabled")]
    pub ac_transfer_standard_enabled: bool,
    #[serde(default = "default_mil6010b_form")]
    pub mil6010b: EndpointFormState,
    #[serde(default, alias = "mil6010b_enabled")]
    pub dcc_bridge_enabled: bool,
    #[serde(default)]
    pub mil6010b_config: pandora_instruments::Mil6010bConfig,
    #[serde(default = "default_mil6010b_target_samples")]
    pub mil6010b_target_samples: usize,
    #[serde(default)]
    pub env_sensor: EnvSensorConfig,
    #[serde(default)]
    pub lab_config: Option<pandora_environmentals::LabConfiguration>,
    #[serde(default)]
    pub user_tags: InstrumentUserTags,
    #[serde(default)]
    pub keep_display_name: pandora_core::InstrumentKeepDisplayFlags,
    #[serde(default)]
    pub use_5790a_for_acv: bool,
    #[serde(default)]
    pub use_5790a_for_aci: bool,
    #[serde(default)]
    pub meter_5790a_input: Meter5790AInputChoice,
    #[serde(default)]
    pub meter_5790a_ext_guard: bool,
    #[serde(default)]
    pub meter_5790a_hires: bool,
    #[serde(default)]
    pub meter_5790a_dfilt_mode: pandora_core::Meter5790ADfiltMode,
    #[serde(default)]
    pub meter_5790a_dfilt_restart: pandora_core::Meter5790ADfiltRestart,
    #[serde(default)]
    pub pre_run_5790a_cmds: String,
    #[serde(default)]
    pub operation_mode: OperationMode,
    #[serde(default = "default_io_timeout_secs")]
    pub io_timeout_secs: u64,
    #[serde(default)]
    pub io_timeout_ms: Option<u32>,
    #[serde(default)]
    pub extended_standards: ExtendedStandardsConfig,
    #[serde(default)]
    pub artifact_3458a: Artifact3458AConfig,
    pub meter_has_opt002: bool,
    #[serde(default)]
    pub meter_ref_tier: Meter3458ARefTier,
    #[serde(default)]
    pub meter_ocomp_mode: MeterOcompMode,
    #[serde(default = "default_ocomp_delay_secs")]
    pub meter_ocomp_delay_secs: f64,
    #[serde(default)]
    pub meter_3458a_blank_display: bool,
    pub shunt_enabled: bool,
    pub shunt_ohms_val: f64,
    pub artifact_10v_pos: f64,
    pub artifact_10v_neg: f64,
    pub artifact_10k_ohm: f64,
    pub artifact_1_ohm: f64,
    pub fn_dcv: bool,
    pub fn_acv: bool,
    pub fn_ohm: bool,
    #[serde(default)]
    pub fn_ohm_2w: bool,
    #[serde(default)]
    pub fn_ohm_dcc: bool,
    pub fn_dci: bool,
    pub fn_aci: bool,
    pub nplc: f64,
    pub readings_per_point: usize,
    #[serde(default)]
    pub discard_first_readings: usize,
    pub ambient_temp_c: f64,
    #[serde(default)]
    pub cal_spec_interval: CalInterval,
    pub ref_spec_interval: CalInterval,
    pub output_dir_text: String,
    #[serde(default = "default_cal72_log_dir")]
    pub cal72_log_dir_text: String,
    #[serde(default)]
    pub cal72_monitor: Option<Cal72MonitorConfig>,
    #[serde(default)]
    pub service_schedule: pandora_core::ServiceScheduleConfig,
    #[serde(default)]
    pub web_security: WebSecurityConfig,
    /// Explicitly records that the operator opted into web server auto-start in Options,
    /// so legacy pre-v0.6.12 local configs (which persisted `enabled: true` by default)
    /// do not auto-launch the web server on startup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub web_server_user_opt_in: bool,
    #[serde(default)]
    pub cable_harness: CableHarnessMode,
    #[serde(default)]
    pub calibrator_family: Option<CalibratorFamily>,
    #[serde(default = "default_datron_installed_opt")]
    pub datron_opt_20_acv: bool,
    #[serde(default = "default_datron_installed_opt")]
    pub datron_opt_30_hv_1000v: bool,
    #[serde(default = "default_datron_installed_opt")]
    pub datron_opt_40_current: bool,
    #[serde(default = "default_datron_installed_opt")]
    pub datron_opt_50_resistance: bool,
    #[serde(default)]
    pub datron_opt_60_current_10a: bool,
    #[serde(default)]
    pub datron_opt_70_wideband: bool,
    #[serde(default)]
    pub capture_stage: CaptureStageMode,
    #[serde(default)]
    pub global_soak_delay_secs: Option<f64>,
    #[serde(default)]
    pub primary_dmm: pandora_core::PrimaryReferenceDmm,
    #[serde(default)]
    pub fluke_5790_model: pandora_instruments::Fluke5790Model,
    #[serde(default = "default_keithley2002_nplc")]
    pub keithley2002_nplc: f64,
    #[serde(default)]
    pub keithley2002_autozero_type: pandora_instruments::Keithley2002AutozeroType,
    #[serde(default = "default_true")]
    pub keithley2002_line_sync: bool,
    #[serde(default = "default_true")]
    pub keithley2002_ocomp: bool,
    #[serde(default = "default_keithley2001_nplc")]
    pub keithley2001_nplc: f64,
    #[serde(default = "default_true")]
    pub keithley2001_ocomp: bool,
    #[serde(default)]
    pub keithley2001_preamp_1801: bool,
    #[serde(default)]
    pub datron1281_input_terminal: pandora_instruments::Datron1281InputTerminal,
    #[serde(default = "default_true")]
    pub datron1281_acv_hires: bool,
    #[serde(default)]
    pub datron1281_acv_coupling: pandora_instruments::Datron1281Coupling,
    #[serde(default)]
    pub datron1281_acv_filter: pandora_instruments::Datron1281AcFilterBand,
    #[serde(default)]
    pub datron1281_resolution: pandora_instruments::Datron1281Resolution,
    #[serde(default = "default_true")]
    pub datron1281_true_ohms: bool,
    #[serde(default)]
    pub datron1281_guard_mode: pandora_instruments::Datron1281GuardMode,
    #[serde(default = "default_true")]
    pub datron1281_selfcorr: bool,
    #[serde(default)]
    pub datron1281_dc_filter: bool,
    #[serde(default)]
    pub datron1271_input_terminal: pandora_instruments::Datron1271InputTerminal,
    #[serde(default = "default_true")]
    pub datron1271_acv_hires: bool,
    #[serde(default)]
    pub datron1271_acv_coupling: pandora_instruments::Datron1271Coupling,
    #[serde(default)]
    pub datron1271_acv_filter: pandora_instruments::Datron1271AcFilterBand,
    #[serde(default)]
    pub datron1271_resolution: pandora_instruments::Datron1271Resolution,
    #[serde(default = "default_true")]
    pub datron1271_true_ohms: bool,
    #[serde(default)]
    pub datron1271_guard_mode: pandora_instruments::Datron1271GuardMode,
    #[serde(default = "default_true")]
    pub datron1271_selfcorr: bool,
    #[serde(default)]
    pub datron4950_input_terminal: pandora_instruments::Datron4950InputTerminal,
    #[serde(default = "default_true")]
    pub datron4950_acv_hires: bool,
    #[serde(default)]
    pub datron4950_acv_coupling: pandora_instruments::Datron4950Coupling,
    #[serde(default)]
    pub datron4950_acv_filter: pandora_instruments::Datron4950AcFilterBand,
    #[serde(default)]
    pub datron4950_resolution: pandora_instruments::Datron4950Resolution,
    #[serde(default = "default_true")]
    pub datron4950_true_ohms: bool,
    #[serde(default)]
    pub datron4950_shunt_4953: bool,
    #[serde(default)]
    pub datron4950_guard_mode: pandora_instruments::Datron4950GuardMode,
    #[serde(default = "default_true")]
    pub datron4950_selfcorr: bool,
    #[serde(default)]
    pub fluke8508a_input_terminal: pandora_instruments::Fluke8508aInputTerminal,
    #[serde(default = "default_true")]
    pub fluke8508a_acv_hires: bool,
    #[serde(default)]
    pub fluke8508a_acv_coupling: pandora_instruments::Fluke8508aCoupling,
    #[serde(default)]
    pub fluke8508a_acv_filter: pandora_instruments::Fluke8508aAcFilterBand,
    #[serde(default)]
    pub fluke8508a_resolution: pandora_instruments::Fluke8508aResolution,
    #[serde(default = "default_true")]
    pub fluke8508a_true_ohms: bool,
    #[serde(default)]
    pub fluke8508a_guard_mode: pandora_instruments::Fluke8508aGuardMode,
    #[serde(default)]
    pub keithley2001_preamp_filter: pandora_instruments::Keithley1801FilterSpeed,
    #[serde(default)]
    pub hp34420a_function: pandora_instruments::Hp34420aFunction,
    #[serde(default = "default_keithley2001_nplc")]
    pub hp34420a_nplc: f64,
    #[serde(default = "default_true")]
    pub hp34420a_filter_enabled: bool,
    #[serde(default)]
    pub hp34420a_filter_type: pandora_instruments::Hp34420aFilterType,
    #[serde(default)]
    pub hp34420a_zero_null_enabled: bool,
    #[serde(default = "default_true")]
    pub hp34420a_polarity_reversal: bool,
    #[serde(default)]
    pub keithley182_resolution: pandora_instruments::Keithley182Resolution,
    #[serde(default)]
    pub keithley182_integration_rate: pandora_instruments::Keithley182IntegrationRate,
    #[serde(default)]
    pub keithley182_analog_filter: bool,
    #[serde(default)]
    pub keithley182_digital_filter: pandora_instruments::Keithley182DigitalFilter,
    #[serde(default)]
    pub keithley182_rel_enabled: bool,
    #[serde(default = "default_true")]
    pub keithley182_polarity_reversal: bool,
    #[serde(default)]
    pub keithley2182_channel: pandora_instruments::Keithley2182Channel,
    #[serde(default)]
    pub keithley2182_analog_filter: bool,
    #[serde(default = "default_true")]
    pub keithley2182_digital_filter: bool,
    #[serde(default)]
    pub keithley2182_rel_enabled: bool,
    #[serde(default = "default_true")]
    pub keithley2182_polarity_reversal: bool,
    #[serde(default = "default_keithley2001_nplc")]
    pub siglent_sdm3065x_nplc: f64,
    #[serde(default)]
    pub point_profile: pandora_core::manual_specs::VerificationPointProfile,
    #[serde(default)]
    pub custom_points: Vec<pandora_core::EditableTestPoint>,
    #[serde(default)]
    pub novice_mode: bool,
    #[serde(default)]
    pub selected_adjustment_mode: Option<OperationMode>,
    #[serde(default)]
    pub linearity_sweep: Option<pandora_core::LinearitySweepConfig>,
    /// Schema marker set when saving v0.8.20+ Linearity Sweep defaults so older profiles
    /// carrying stale pre-0.8.18 defaults (7.5 digits, 21 pts sequential, pre-cal OFF)
    /// cleanly upgrade to the new defaults on load.
    #[serde(default)]
    pub linearity_defaults_v2: bool,
    #[serde(default)]
    pub ac_flatness_sweep: Option<pandora_core::AcFlatnessSweepConfig>,
    #[serde(default)]
    pub wbv_test_sweep: Option<pandora_core::AcFlatnessSweepConfig>,
}

fn default_keithley2002_nplc() -> f64 {
    10.0
}

fn default_keithley2001_nplc() -> f64 {
    10.0
}

fn default_mil6010b_form() -> EndpointFormState {
    EndpointFormState::default_mil6010b(true)
}

fn default_mil6010b_target_samples() -> usize {
    10
}

fn default_datron_installed_opt() -> bool {
    true
}

fn default_true() -> bool {
    true
}

fn default_recent_readings_count() -> usize {
    5
}

fn default_io_timeout_secs() -> u64 {
    12
}

fn default_ocomp_delay_secs() -> f64 {
    0.2
}

fn default_dark_theme() -> bool {
    true
}

fn default_ui_zoom() -> f32 {
    1.0
}

fn default_ui_font_size() -> f32 {
    crate::theme::DEFAULT_UI_FONT_SIZE
}

fn default_cal72_log_dir() -> String {
    "cal72_logs".to_string()
}

fn default_meter_5790a_form() -> EndpointFormState {
    let mut f = EndpointFormState::default_meter(false);
    f.visa_resource = "GPIB0::6::INSTR".to_string();
    f.prologix_pad = 6;
    f.usb_pad = 6;
    f.vxi11_pad = 6;
    f.sim_profile = "Sim5790A".to_string();
    f.sim_pad = 6;
    f
}

impl LastSessionSnapshot {
    pub fn theme_mode(&self) -> ThemeMode {
        if self.dark_theme {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }
}

/// Per-calibrator-model persistent sub-profile stored inside `Pandora-Calibration.local.json`
/// so switching between Fluke 5700A/5720A/5730A and Datron 4708/4808 preserves each
/// instrument's GPIB endpoint, hardware options, booster configuration, and custom test points.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalibratorSubProfile {
    pub calibrator_endpoint: EndpointFormState,
    #[serde(default)]
    pub calibrator_tag: String,
    #[serde(default)]
    pub current_post: pandora_core::CurrentPostChoice,
    #[serde(default = "default_datron_installed_opt")]
    pub datron_opt_20_acv: bool,
    #[serde(default = "default_datron_installed_opt")]
    pub datron_opt_30_hv_1000v: bool,
    #[serde(default = "default_datron_installed_opt")]
    pub datron_opt_40_current: bool,
    #[serde(default = "default_datron_installed_opt")]
    pub datron_opt_50_resistance: bool,
    #[serde(default)]
    pub datron_opt_60_current_10a: bool,
    #[serde(default)]
    pub datron_opt_70_wideband: bool,
    #[serde(default)]
    pub custom_points: Vec<pandora_core::EditableTestPoint>,
    #[serde(default)]
    pub gpib_default_query: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserProfilesStore {
    /// Version of the saved layout (see `pandora_core::record_upgrade`); a file without it is
    /// version 1.
    #[serde(default = "default_settings_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub bench_presets: Vec<SavedBenchPreset>,
    #[serde(default)]
    pub workflow_presets: Vec<SavedWorkflowPreset>,
    #[serde(default)]
    pub last_session: Option<LastSessionSnapshot>,
    /// Independent saved sub-profiles keyed by calibrator family key (e.g. `fluke5720a`, `datron4808`).
    #[serde(default)]
    pub calibrator_sub_profiles: std::collections::BTreeMap<String, CalibratorSubProfile>,
}

fn default_settings_schema_version() -> u32 {
    1
}

impl Default for UserProfilesStore {
    fn default() -> Self {
        Self {
            schema_version: pandora_core::record_upgrade::SETTINGS_SCHEMA_VERSION,
            bench_presets: Vec::new(),
            workflow_presets: Vec::new(),
            last_session: None,
            calibrator_sub_profiles: std::collections::BTreeMap::new(),
        }
    }
}

impl UserProfilesStore {
    /// Reads a settings file's text: upgrades an older layout in memory, refuses a newer one.
    pub fn parse_text(text: &str) -> Result<Self, String> {
        let raw: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let (upgraded, _) =
            pandora_core::record_upgrade::upgrade_settings_value(raw).map_err(|e| e.to_string())?;
        serde_json::from_value(upgraded).map_err(|e| e.to_string())
    }

    /// Seeds editable starter presets reflecting the two instruments' factory-default
    /// GPIB addresses: Fluke 5700/5720/5730A `REM_ADDR = 4` (or Datron 4708/4808 `PAD = 16`)
    /// and HP 3458A `ADDRESS 22`.
    pub fn with_factory_defaults() -> Self {
        Self::with_factory_defaults_for_flavor(AppFlavor::Cal57xx)
    }

    pub fn with_factory_defaults_for_flavor(flavor: AppFlavor) -> Self {
        let is_datron = flavor == AppFlavor::Datron4708;
        let visa_cal = if is_datron {
            EndpointFormState::default_datron(false)
        } else {
            EndpointFormState::default_calibrator(false)
        };
        let visa_meter = EndpointFormState::default_meter(false);

        let mut plx_cal = if is_datron {
            EndpointFormState::default_datron(false)
        } else {
            EndpointFormState::default_calibrator(false)
        };
        plx_cal.backend_idx = 1;
        let mut plx_meter = EndpointFormState::default_meter(false);
        plx_meter.backend_idx = 1;
        let pad_lbl = if is_datron { "16 & 22" } else { "4 & 22" };

        Self {
            bench_presets: vec![
                SavedBenchPreset {
                    name: format!("Host VISA (Factory PAD {pad_lbl})"),
                    calibrator: visa_cal,
                    meter: visa_meter,
                    reference_dmm_enabled: true,
                    meter_5790a: default_meter_5790a_form(),
                    ac_transfer_standard_enabled: false,
                    mil6010b: default_mil6010b_form(),
                    dcc_bridge_enabled: false,
                    mil6010b_config: pandora_instruments::Mil6010bConfig::default(),
                    mil6010b_target_samples: default_mil6010b_target_samples(),
                    env_sensor: EnvSensorConfig::default(),
                    user_tags: InstrumentUserTags::default(),
                    keep_display_name: pandora_core::InstrumentKeepDisplayFlags::default(),
                    meter_has_opt002: false,
                    meter_ref_tier: Meter3458ARefTier::Standard,
                    meter_ocomp_mode: MeterOcompMode::On,
                    meter_ocomp_delay_secs: 0.2,
                    shunt_enabled: false,
                    shunt_ohms_val: 0.1,
                    artifact_10v_pos: 10.0,
                    artifact_10v_neg: -10.0,
                    artifact_10k_ohm: 10_000.0,
                    artifact_1_ohm: 1.0,
                    cable_harness: CableHarnessMode::IndividualLeads,
                },
                SavedBenchPreset {
                    name: format!("Prologix TCP (Factory PAD {pad_lbl})"),
                    calibrator: plx_cal,
                    meter: plx_meter,
                    reference_dmm_enabled: true,
                    meter_5790a: default_meter_5790a_form(),
                    ac_transfer_standard_enabled: false,
                    mil6010b: default_mil6010b_form(),
                    dcc_bridge_enabled: false,
                    mil6010b_config: pandora_instruments::Mil6010bConfig::default(),
                    mil6010b_target_samples: default_mil6010b_target_samples(),
                    env_sensor: EnvSensorConfig::default(),
                    user_tags: InstrumentUserTags::default(),
                    keep_display_name: pandora_core::InstrumentKeepDisplayFlags::default(),
                    meter_has_opt002: false,
                    meter_ref_tier: Meter3458ARefTier::Standard,
                    meter_ocomp_mode: MeterOcompMode::On,
                    meter_ocomp_delay_secs: 0.2,
                    shunt_enabled: false,
                    shunt_ohms_val: 0.1,
                    artifact_10v_pos: 10.0,
                    artifact_10v_neg: -10.0,
                    artifact_10k_ohm: 10_000.0,
                    artifact_1_ohm: 1.0,
                    cable_harness: CableHarnessMode::IndividualLeads,
                },
            ],
            workflow_presets: Vec::new(),
            last_session: None,
            ..Self::default()
        }
    }

    pub fn load_from(path: &Path) -> Self {
        Self::load_from_for_flavor(path, AppFlavor::Cal57xx)
    }

    pub fn load_from_for_flavor(path: &Path, flavor: AppFlavor) -> Self {
        Self::load_from_for_flavor_with_status(path, flavor).0
    }

    pub fn load_from_for_flavor_with_status(
        path: &Path,
        flavor: AppFlavor,
    ) -> (Self, Option<SettingsLoadFailure>) {
        if !path.exists() {
            return (Self::with_factory_defaults_for_flavor(flavor), None);
        }
        let reason = match std::fs::read_to_string(path) {
            Ok(text) => match Self::parse_text(&text) {
                Ok(parsed) => return (parsed, None),
                Err(why) => why,
            },
            Err(e) => format!("I/O error reading settings: {e}"),
        };
        eprintln!("{}: not loaded: {reason}", path.display());
        // Preserve any corrupt, hand-edited or newer-version JSON under a unique dated name
        // so previous backups are never overwritten.
        let backup_path = Self::backup_corrupt_settings_file(path);
        (
            Self::with_factory_defaults_for_flavor(flavor),
            Some(SettingsLoadFailure {
                path: path.to_path_buf(),
                backup_path,
                reason,
            }),
        )
    }

    fn backup_corrupt_settings_file(path: &Path) -> Option<PathBuf> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("settings");
        let stamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
        let mut candidate = parent.join(format!("{stem}.corrupt.{stamp}.json"));
        let mut suffix = 1u32;
        while candidate.exists() {
            candidate = parent.join(format!("{stem}.corrupt.{stamp}_{suffix}.json"));
            suffix = suffix.saturating_add(1);
        }
        std::fs::copy(path, &candidate).ok().map(|_| candidate)
    }

    /// Loads the flavor-specific store (`Pandora-*.local.json`), seamlessly migrating
    /// from legacy `57xxCal.local.json` / `3458aStudy.local.json` / `DatronCal.local.json`
    /// or `cal5700.local.json` in the same folder if present.
    pub fn load_for_flavor(path: &Path, flavor: AppFlavor) -> Self {
        Self::load_for_flavor_with_status(path, flavor).0
    }

    pub fn load_for_flavor_with_status(
        path: &Path,
        flavor: AppFlavor,
    ) -> (Self, Option<SettingsLoadFailure>) {
        if path.exists() {
            return Self::load_from_for_flavor_with_status(path, flavor);
        }
        if let Some(parent) = path.parent() {
            if flavor == AppFlavor::Calibration {
                // First-launch non-destructive auto-import of existing 0.6.x
                // `Pandora-57xx.local.json` / `57xxCal.local.json` AND
                // `Pandora-Datron.local.json` / `DatronCal.local.json` into per-family sub-profiles.
                let mut merged = Self::with_factory_defaults_for_flavor(flavor);
                let mut imported_any = false;
                let fluke_candidates = [
                    parent.join("Pandora-57xx.local.json"),
                    parent.join("57xxCal.local.json"),
                ];
                if let Some(fluke_path) = fluke_candidates.iter().find(|p| p.exists()) {
                    let (f_store, _) =
                        Self::load_from_for_flavor_with_status(fluke_path, AppFlavor::Cal57xx);
                    if let Some(ref snap) = f_store.last_session {
                        let fam = snap
                            .calibrator_family
                            .filter(|f| f.is_fluke())
                            .unwrap_or(CalibratorFamily::Fluke5720A);
                        merged.calibrator_sub_profiles.insert(
                            fam.sub_profile_key().to_string(),
                            CalibratorSubProfile {
                                calibrator_endpoint: snap.calibrator.clone(),
                                calibrator_tag: snap.user_tags.calibrator.clone(),
                                current_post: pandora_core::CurrentPostChoice::Aux,
                                datron_opt_20_acv: snap.datron_opt_20_acv,
                                datron_opt_30_hv_1000v: snap.datron_opt_30_hv_1000v,
                                datron_opt_40_current: snap.datron_opt_40_current,
                                datron_opt_50_resistance: snap.datron_opt_50_resistance,
                                datron_opt_60_current_10a: snap.datron_opt_60_current_10a,
                                datron_opt_70_wideband: snap.datron_opt_70_wideband,
                                custom_points: Vec::new(),
                                gpib_default_query: "*IDN?".to_string(),
                            },
                        );
                        merged.last_session = Some(snap.clone());
                    }
                    for bp in f_store.bench_presets {
                        merged.upsert_bench(bp);
                    }
                    for wp in f_store.workflow_presets {
                        merged.upsert_workflow(wp);
                    }
                    imported_any = true;
                }
                let datron_candidates = [
                    parent.join("Pandora-Datron.local.json"),
                    parent.join("DatronCal.local.json"),
                ];
                if let Some(datron_path) = datron_candidates.iter().find(|p| p.exists()) {
                    let (d_store, _) =
                        Self::load_from_for_flavor_with_status(datron_path, AppFlavor::Datron4708);
                    if let Some(ref snap) = d_store.last_session {
                        let fam = snap
                            .calibrator_family
                            .filter(|f| f.is_datron())
                            .unwrap_or(CalibratorFamily::Datron4808);
                        merged.calibrator_sub_profiles.insert(
                            fam.sub_profile_key().to_string(),
                            CalibratorSubProfile {
                                calibrator_endpoint: snap.calibrator.clone(),
                                calibrator_tag: snap.user_tags.calibrator.clone(),
                                current_post: pandora_core::CurrentPostChoice::Aux,
                                datron_opt_20_acv: snap.datron_opt_20_acv,
                                datron_opt_30_hv_1000v: snap.datron_opt_30_hv_1000v,
                                datron_opt_40_current: snap.datron_opt_40_current,
                                datron_opt_50_resistance: snap.datron_opt_50_resistance,
                                datron_opt_60_current_10a: snap.datron_opt_60_current_10a,
                                datron_opt_70_wideband: snap.datron_opt_70_wideband,
                                custom_points: Vec::new(),
                                gpib_default_query: "V3=".to_string(),
                            },
                        );
                        if merged.last_session.is_none() {
                            merged.last_session = Some(snap.clone());
                        }
                    }
                    for bp in d_store.bench_presets {
                        merged.upsert_bench(bp);
                    }
                    for wp in d_store.workflow_presets {
                        merged.upsert_workflow(wp);
                    }
                    imported_any = true;
                }
                if imported_any {
                    return (merged, None);
                }
            }
            let legacy_flavor = parent.join(flavor.legacy_store_filename());
            if legacy_flavor.exists() {
                return Self::load_from_for_flavor_with_status(&legacy_flavor, flavor);
            }
            let legacy = parent.join("cal5700.local.json");
            if legacy.exists() {
                let (mut migrated, failure) =
                    Self::load_from_for_flavor_with_status(&legacy, flavor);
                if flavor == AppFlavor::Study3458a {
                    if let Some(ref mut snap) = migrated.last_session {
                        let host = snap
                            .web_security
                            .bind_addr
                            .rsplit_once(':')
                            .map(|(h, _)| h)
                            .unwrap_or("127.0.0.1");
                        snap.web_security.bind_addr =
                            format!("{host}:{}", pandora_core::DEFAULT_WEB_PORT);
                        if snap.cal72_log_dir_text.trim().is_empty()
                            || snap.cal72_log_dir_text.trim() == "cal72_logs"
                        {
                            snap.cal72_log_dir_text = "cal72_logs".to_string();
                        }
                    }
                }
                return (migrated, failure);
            }
        }
        (Self::with_factory_defaults_for_flavor(flavor), None)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let mut tmp_name = path
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("settings.json"))
            .to_os_string();
        tmp_name.push(".tmp");
        let tmp_path = path.with_file_name(tmp_name);
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
            f.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
            f.flush().map_err(|e| e.to_string())?;
            f.sync_all().map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp_path, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            e.to_string()
        })
    }

    pub fn upsert_bench(&mut self, preset: SavedBenchPreset) {
        let key = preset.name.trim().to_ascii_lowercase();
        if let Some(existing) = self
            .bench_presets
            .iter_mut()
            .find(|p| p.name.trim().to_ascii_lowercase() == key)
        {
            *existing = preset;
        } else {
            self.bench_presets.push(preset);
        }
    }

    pub fn delete_bench(&mut self, name: &str) -> bool {
        let key = name.trim().to_ascii_lowercase();
        let before = self.bench_presets.len();
        self.bench_presets
            .retain(|p| p.name.trim().to_ascii_lowercase() != key);
        self.bench_presets.len() != before
    }

    pub fn upsert_workflow(&mut self, preset: SavedWorkflowPreset) {
        let key = preset.name.trim().to_ascii_lowercase();
        if let Some(existing) = self
            .workflow_presets
            .iter_mut()
            .find(|p| p.name.trim().to_ascii_lowercase() == key)
        {
            *existing = preset;
        } else {
            self.workflow_presets.push(preset);
        }
    }

    pub fn delete_workflow(&mut self, name: &str) -> bool {
        let key = name.trim().to_ascii_lowercase();
        let before = self.workflow_presets.len();
        self.workflow_presets
            .retain(|p| p.name.trim().to_ascii_lowercase() != key);
        self.workflow_presets.len() != before
    }
}

/// Resolves the local gitignored preset store path for `flavor`:
/// 1. `<bin>.local.json` alongside the running executable if it already exists or can be written.
/// 2. `%APPDATA%\cal5700\<bin>.local.json` (Windows) or `$XDG_CONFIG_HOME/cal5700/<bin>.local.json` fallback.
pub fn resolve_default_store_path(flavor: AppFlavor) -> PathBuf {
    let fname = flavor.default_store_filename();
    let legacy = flavor.legacy_store_filename();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join(fname);
            if portable.exists() {
                return portable;
            }
            let legacy_portable = dir.join(legacy);
            if legacy_portable.exists() {
                return legacy_portable;
            }
            let dir_str = dir.to_string_lossy();
            if !dir_str.contains("cargo-target") {
                return portable;
            }
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let p_new = PathBuf::from(&appdata).join("Pandora").join(fname);
        if p_new.exists() {
            return p_new;
        }
        let p_old = PathBuf::from(&appdata).join("cal5700").join(legacy);
        if p_old.exists() {
            return p_old;
        }
        return p_new;
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let p_new = PathBuf::from(&xdg).join("pandora").join(fname);
        if p_new.exists() {
            return p_new;
        }
        let p_old = PathBuf::from(&xdg).join("cal5700").join(legacy);
        if p_old.exists() {
            return p_old;
        }
        return p_new;
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p_new = PathBuf::from(&home)
            .join(".config")
            .join("pandora")
            .join(fname);
        if p_new.exists() {
            return p_new;
        }
        let p_old = PathBuf::from(&home)
            .join(".config")
            .join("cal5700")
            .join(legacy);
        if p_old.exists() {
            return p_old;
        }
        return p_new;
    }
    PathBuf::from(fname)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_without_a_version_load_and_a_newer_version_is_refused() {
        let old = UserProfilesStore::parse_text(
            "{\"bench_presets\":[],\"workflow_presets\":[],\"last_session\":null}",
        )
        .unwrap();
        assert_eq!(
            old.schema_version,
            pandora_core::record_upgrade::SETTINGS_SCHEMA_VERSION
        );
        let err = UserProfilesStore::parse_text("{\"schema_version\":99,\"bench_presets\":[]}")
            .unwrap_err();
        assert!(err.contains("newer version of Pandora"), "{err}");
        // The store writes its version.
        let json = serde_json::to_value(UserProfilesStore::default()).unwrap();
        assert_eq!(
            json["schema_version"],
            pandora_core::record_upgrade::SETTINGS_SCHEMA_VERSION
        );
    }

    #[test]
    fn user_presets_upsert_delete_and_roundtrip_json() {
        let tmp = std::env::temp_dir().join("cal5700_presets_unit_test.local.json");
        let _ = std::fs::remove_file(&tmp);

        let mut store = UserProfilesStore::default();
        assert!(store.bench_presets.is_empty());

        let mut cal = EndpointFormState::default_calibrator(false);
        cal.visa_resource = "GPIB0::11::INSTR".into();
        let mut dmm = EndpointFormState::default_meter(false);
        dmm.visa_resource = "GPIB0::22::INSTR".into();

        store.upsert_bench(SavedBenchPreset {
            name: "Bench A".into(),
            calibrator: cal.clone(),
            meter: dmm.clone(),
            reference_dmm_enabled: true,
            meter_5790a: default_meter_5790a_form(),
            ac_transfer_standard_enabled: true,
            mil6010b: default_mil6010b_form(),
            dcc_bridge_enabled: false,
            mil6010b_config: pandora_instruments::Mil6010bConfig::default(),
            mil6010b_target_samples: default_mil6010b_target_samples(),
            env_sensor: EnvSensorConfig {
                enabled: true,
                host: "192.0.2.65".into(),
                port: 10002,
            },
            user_tags: InstrumentUserTags {
                calibrator: "Bench-5720A".into(),
                meter_3458a: "Gold-3458A".into(),
                meter_5790a: "AC-5790A".into(),
                thp_sensor: "Lab-THP".into(),
                disciplined_dut_dmm: String::new(),
            },
            keep_display_name: pandora_core::InstrumentKeepDisplayFlags::default(),
            meter_has_opt002: true,
            meter_ref_tier: Meter3458ARefTier::Hfl,
            meter_ocomp_mode: MeterOcompMode::On,
            meter_ocomp_delay_secs: 0.25,
            shunt_enabled: true,
            shunt_ohms_val: 0.1,
            artifact_10v_pos: 10.0000123,
            artifact_10v_neg: -10.0000121,
            artifact_10k_ohm: 10000.015,
            artifact_1_ohm: 1.000004,
            cable_harness: CableHarnessMode::Pentahose5Wire,
        });
        assert_eq!(store.bench_presets.len(), 1);

        // Case-insensitive overwrite by name
        cal.visa_resource = "GPIB0::14::INSTR".into();
        store.upsert_bench(SavedBenchPreset {
            name: "bench a".into(),
            calibrator: cal,
            meter: dmm,
            reference_dmm_enabled: false,
            meter_5790a: default_meter_5790a_form(),
            ac_transfer_standard_enabled: true,
            mil6010b: default_mil6010b_form(),
            dcc_bridge_enabled: false,
            mil6010b_config: pandora_instruments::Mil6010bConfig::default(),
            mil6010b_target_samples: default_mil6010b_target_samples(),
            env_sensor: EnvSensorConfig {
                enabled: true,
                host: "192.0.2.66".into(),
                port: 10005,
            },
            user_tags: InstrumentUserTags {
                calibrator: "Primary-5720A".into(),
                meter_3458a: "Ref-3458A".into(),
                meter_5790a: "Std-5790A".into(),
                thp_sensor: "Probe-THP".into(),
                disciplined_dut_dmm: String::new(),
            },
            keep_display_name: pandora_core::InstrumentKeepDisplayFlags::default(),
            meter_has_opt002: false,
            meter_ref_tier: Meter3458ARefTier::Standard,
            meter_ocomp_mode: MeterOcompMode::On,
            meter_ocomp_delay_secs: 0.2,
            shunt_enabled: false,
            shunt_ohms_val: 0.1,
            artifact_10v_pos: 10.0,
            artifact_10v_neg: -10.0,
            artifact_10k_ohm: 10000.0,
            artifact_1_ohm: 1.0,
            cable_harness: CableHarnessMode::Hexahose6WireGuard,
        });
        assert_eq!(store.bench_presets.len(), 1);
        assert_eq!(
            store.bench_presets[0].calibrator.visa_resource,
            "GPIB0::14::INSTR"
        );

        store.upsert_workflow(SavedWorkflowPreset {
            name: "Daily DCV Check".into(),
            operation_mode: OperationMode::BasicCalibration,
            io_timeout_secs: 12,
            io_timeout_ms: None,
            phase_preflight: true,
            phase_zero: false,
            phase_ext_artifact: false,
            phase_wideband: false,
            phase_range_adj: false,
            phase_verification: true,
            phase_meter_3458a_artifact: false,
            fn_dcv: true,
            fn_acv: false,
            fn_ohm: false,
            fn_ohm_2w: false,
            fn_ohm_dcc: false,
            fn_dci: false,
            fn_aci: false,
            use_5790a_for_acv: false,
            use_5790a_for_aci: false,
            meter_5790a_input: Meter5790AInputChoice::Input2,
            meter_5790a_ext_guard: false,
            meter_5790a_hires: false,
            meter_5790a_dfilt_mode: pandora_core::Meter5790ADfiltMode::Auto,
            meter_5790a_dfilt_restart: pandora_core::Meter5790ADfiltRestart::Auto,
            pre_run_5790a_cmds: String::new(),
            perform_adjustment: false,
            nplc: 100.0,
            readings_per_point: 32,
            discard_first_readings: 8,
            ambient_temp_c: 23.0,
            cal_spec_interval: CalInterval::Days90,
            ref_spec_interval: CalInterval::Days90,
            meter_ref_tier: Meter3458ARefTier::Hfl,
            meter_ocomp_mode: MeterOcompMode::On,
            meter_ocomp_delay_secs: 0.2,
            output_dir_text: "reports".into(),
            cable_harness: CableHarnessMode::Pentahose5Wire,
        });

        store.save_to(&tmp).expect("save local presets");
        let loaded = UserProfilesStore::load_from(&tmp);
        assert_eq!(loaded.bench_presets.len(), 1);
        assert!(!loaded.bench_presets[0].reference_dmm_enabled);
        assert!(loaded.bench_presets[0].ac_transfer_standard_enabled);
        assert!(loaded.bench_presets[0].env_sensor.enabled);
        assert_eq!(loaded.bench_presets[0].env_sensor.host, "192.0.2.66");
        assert_eq!(loaded.bench_presets[0].env_sensor.port, 10005);
        assert_eq!(
            loaded.bench_presets[0].user_tags.calibrator,
            "Primary-5720A"
        );
        assert_eq!(loaded.bench_presets[0].user_tags.meter_5790a, "Std-5790A");
        assert_eq!(loaded.bench_presets[0].user_tags.thp_sensor, "Probe-THP");
        assert_eq!(loaded.workflow_presets.len(), 1);
        assert_eq!(loaded.workflow_presets[0].nplc, 100.0);

        let mut loaded = loaded;
        assert!(loaded.delete_bench("BENCH A"));
        assert!(loaded.bench_presets.is_empty());
        assert!(loaded.delete_workflow("daily dcv check"));
        assert!(loaded.workflow_presets.is_empty());

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn settings_save_is_atomic_and_corrupt_load_keeps_unique_dated_backups() {
        let dir = std::env::temp_dir().join(format!(
            "pandora_settings_atomic_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Pandora-3458A.local.json");

        let store = UserProfilesStore::with_factory_defaults_for_flavor(AppFlavor::Study3458a);
        store.save_to(&path).expect("atomic save succeeds");
        assert!(path.is_file());
        assert!(!dir.join("Pandora-3458A.local.json.tmp").exists());

        std::fs::write(&path, "{ invalid json").unwrap();
        let (_, fail1) =
            UserProfilesStore::load_for_flavor_with_status(&path, AppFlavor::Study3458a);
        let (_, fail2) =
            UserProfilesStore::load_for_flavor_with_status(&path, AppFlavor::Study3458a);
        let b1 = fail1
            .expect("first failure")
            .backup_path
            .expect("first backup");
        let b2 = fail2
            .expect("second failure")
            .backup_path
            .expect("second backup");
        assert!(b1.is_file());
        assert!(b2.is_file());
        assert_ne!(b1, b2, "corrupt backups must use unique dated names");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mil6010b_settings_and_instrument_params_survive_save_and_reload() {
        let dir = std::env::temp_dir().join(format!(
            "pandora_mil6010b_persist_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Pandora-Calibration.local.json");

        let mut store = UserProfilesStore::with_factory_defaults_for_flavor(AppFlavor::Calibration);
        let mut mil_ep = EndpointFormState::default_mil6010b(false);
        mil_ep.backend_idx = 2; // VXI-11
        mil_ep.vxi11_host = "192.0.2.50".into();
        mil_ep.vxi11_pad = 12;

        let mil_cfg = pandora_instruments::Mil6010bConfig {
            ix_ma: 25.0,
            reversal_time_secs: 16,
            rs_ohms: 10.000123,
            rs_uncert_ppm: 0.45,
            rx_nominal_ohms: 100.0,
            meas_count: 50,
            stat_count: 25,
            output_is_ratio: true,
            orientation: pandora_instruments::Mil6010bOrientation::Auto,
            ..Default::default()
        };

        store.upsert_bench(SavedBenchPreset {
            name: "5720A + 6010B".into(),
            calibrator: EndpointFormState::default_calibrator(false),
            meter: EndpointFormState::default_meter(false),
            reference_dmm_enabled: false,
            meter_5790a: default_meter_5790a_form(),
            ac_transfer_standard_enabled: false,
            mil6010b: mil_ep.clone(),
            dcc_bridge_enabled: true,
            mil6010b_config: mil_cfg.clone(),
            mil6010b_target_samples: 50,
            env_sensor: EnvSensorConfig::default(),
            user_tags: InstrumentUserTags::default(),
            keep_display_name: pandora_core::InstrumentKeepDisplayFlags::default(),
            meter_has_opt002: false,
            meter_ref_tier: Meter3458ARefTier::Standard,
            meter_ocomp_mode: MeterOcompMode::On,
            meter_ocomp_delay_secs: 0.2,
            shunt_enabled: false,
            shunt_ohms_val: 0.1,
            artifact_10v_pos: 10.0,
            artifact_10v_neg: -10.0,
            artifact_10k_ohm: 10_000.0,
            artifact_1_ohm: 1.0,
            cable_harness: CableHarnessMode::IndividualLeads,
        });

        store.save_to(&path).expect("save succeeds");
        let loaded = UserProfilesStore::load_from_for_flavor(&path, AppFlavor::Calibration);
        let preset = loaded
            .bench_presets
            .iter()
            .find(|p| p.name == "5720A + 6010B")
            .expect("preset persisted");
        assert!(preset.dcc_bridge_enabled);
        assert_eq!(preset.mil6010b.vxi11_host, "192.0.2.50");
        assert_eq!(preset.mil6010b.vxi11_pad, 12);
        assert!((preset.mil6010b_config.ix_ma - 25.0).abs() < 1e-9);
        assert_eq!(preset.mil6010b_config.reversal_time_secs, 16);
        assert!((preset.mil6010b_config.rs_ohms - 10.000123).abs() < 1e-9);
        assert_eq!(preset.mil6010b_config.meas_count, 50);
        assert_eq!(preset.mil6010b_target_samples, 50);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
