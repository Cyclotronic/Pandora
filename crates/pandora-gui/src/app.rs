//! Centralized `Cal5700App` state, Left-Rail Workspace Navigation, Theme/Zoom state,
//! non-blocking `EngineEvent` pump, and automated OpenGL screenshot review driver.

use crate::panels::{
    ac_flatness::AcFlatnessPanel,
    block_diagram::{BlockDiagramPanel, BlockDiagramState},
    cal72_analyzer_ui::compute_deep_for_slot,
    cal72_monitor::Cal72MonitorPanel,
    calcheck_service::CalCheckAndLinearityWorkspace,
    config_modal::ConfigModal,
    connection::ConnectionPanel,
    gpib_monitor::GpibMonitor,
    header::HeaderPanel,
    modals::Modals,
    options_drawer::OptionsDrawerPanel,
    plots::PlotsPanel,
    results::ResultsPanel,
    sequencer::SequencerPanel,
    vault::VaultPanel,
};
use crate::presets::{
    LastSessionSnapshot, SavedBenchPreset, SavedWorkflowPreset, UserProfilesStore,
};
use crate::service_manager::{detect_primary_lan_ipv4, OsServiceAsyncResult, OsServiceState};
use crate::theme::{draw_pill, DisplayTheme, Palette, ThemeMode};
use crate::updater::{UpdateUiState, APP_GIT_HASH, APP_VERSION_TAG};
use crate::web_server::{
    spawn_web_server_with_port_fallback, SharedWebSnapshot, WebServerHandle, WebSlotView,
};
use crate::AppFlavor;
use chrono::{DateTime, Utc};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use pandora_analysis::{AnalysisWindowMode, AnalysisWindowSpec, DeepSlotAnalysis};
use pandora_core::{
    analyze_slot_with_limit, generate_example_log_template, renormalize_samples,
    Cal72MonitorConfig, Cal72PollMode, Cal72Sample, Cal72SlotAnalysis, Cal72SlotConfig,
    CalibrationPhase, CalibratorFamily, ConstantCategory, ConstantDiffRow, EngineChannels,
    EngineCommand, EngineEvent, ExternalLogFormat, LiveSampleEvent, LogLevel, OperationMode,
    OperatorGate, RangePointResult, RunConfiguration, SampleBurstStats, SampleStage, SimKnobs,
    SpecGrade, VaultComparison, WebSecurityConfig,
};
use pandora_datavisualization::{LinkedSelection, RecordKey};
use pandora_instruments::{
    CalibratorLiveState, CalibratorModel, Fluke5790ALiveState, GpibScanHit, HardwareStateCertainty,
    Meter3458ALiveState,
};
use pandora_transport::{
    resolve_app_path, BusDirection, BusEvent, BusMonitor, DiscoveredResource, EndpointConfig,
};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

/// Top-level general functional areas of the application (swaps the entire page and left menu).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopFunctionalArea {
    /// Fluke 5700 / 5720 / 5730A Calibration, Verification, Vault, and Bus Monitor.
    Calibration = 0,
    /// Multi-Unit HP/Agilent/Keysight 3458A `CAL? 72` Drift & `U180` Stability Lab.
    DriftLab = 1,
}

impl TopFunctionalArea {
    pub fn title(self) -> &'static str {
        match self {
            Self::Calibration => "Fluke Calibration",
            Self::DriftLab => "3458A Drift Lab",
        }
    }
}

/// Left-rail navigation items when `TopFunctionalArea::Calibration` is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceTab {
    Connect = 0,
    BlockDiagram = 12,
    Workflow = 1,
    TestPointProtocol = 2,
    GraphAndResults = 3,
    Adjustments = 4,
    ServiceAndLinearity = 5,
    AcFlatness = 6,
    WbvTest = 7,
    Vault = 8,
    DeepCalAnalyzer = 9,
    DccBridge = 10,
    GpibMonitor = 11,
}

impl WorkspaceTab {
    pub const ALL_CALIBRATOR: [Self; 13] = [
        Self::Connect,
        Self::BlockDiagram,
        Self::Workflow,
        Self::TestPointProtocol,
        Self::GraphAndResults,
        Self::Adjustments,
        Self::ServiceAndLinearity,
        Self::AcFlatness,
        Self::WbvTest,
        Self::Vault,
        Self::DeepCalAnalyzer,
        Self::DccBridge,
        Self::GpibMonitor,
    ];
}

/// Left-rail navigation items when `TopFunctionalArea::DriftLab` (`3458aStudy`) is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriftLabSubView {
    StackedMonitor,
    SetupAndSchedule,
    Datalogger,
    TempcoAndTables,
    GpibBusMonitor,
    SessionAndImport,
    Adjustment,
    Service,
    UnitAnalyzer(usize),
}

/// Guided workflow procedure preset cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcedurePreset {
    AsFoundVerify,
    RangeTrim3458A,
    FullChapter3Cal,
    Custom,
}

fn default_lxi_raw_port_form() -> u16 {
    pandora_transport::default_lxi_raw_port()
}

fn default_lxi_vxi11_device_form() -> String {
    pandora_transport::default_lxi_vxi11_device()
}

/// Editable form state for one instrument's connection endpoint across all 7 backends.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EndpointFormState {
    /// `0 = Visa`, `1 = PrologixEthernet`, `2 = PrologixUsb`, `3 = Vxi11Lan`, `4 = Simulated`,
    /// `5 = LxiRaw`, `6 = LxiVxi11`
    pub backend_idx: usize,
    pub visa_resource: String,
    pub prologix_host: String,
    pub prologix_port: u16,
    pub prologix_pad: u8,
    pub prologix_sad_enabled: bool,
    pub prologix_sad: u8,
    pub usb_port_name: String,
    pub usb_baud_rate: u32,
    pub usb_pad: u8,
    pub vxi11_host: String,
    pub vxi11_interface: String,
    pub vxi11_pad: u8,
    #[serde(default)]
    pub vxi11_sad_enabled: bool,
    #[serde(default)]
    pub vxi11_sad: u8,
    pub sim_profile: String,
    pub sim_pad: u8,
    #[serde(default)]
    pub lxi_host: String,
    #[serde(default = "default_lxi_raw_port_form")]
    pub lxi_port: u16,
    #[serde(default)]
    pub lxi_terminator: pandora_transport::LxiTerminator,
    #[serde(default = "default_lxi_vxi11_device_form")]
    pub lxi_vxi11_device: String,
}

impl EndpointFormState {
    pub fn default_calibrator(sim: bool) -> Self {
        Self {
            backend_idx: if sim { 4 } else { 0 },
            visa_resource: "GPIB0::4::INSTR".to_string(),
            prologix_host: "127.0.0.1".to_string(),
            prologix_port: 1234,
            prologix_pad: 4,
            prologix_sad_enabled: false,
            prologix_sad: 0,
            usb_port_name: "COM3".to_string(),
            usb_baud_rate: 115_200,
            usb_pad: 4,
            vxi11_host: String::new(),
            vxi11_interface: "gpib0".to_string(),
            vxi11_pad: 4,
            vxi11_sad_enabled: false,
            vxi11_sad: 0,
            sim_profile: "fluke5720a".to_string(),
            sim_pad: 4,
            lxi_host: String::new(),
            lxi_port: default_lxi_raw_port_form(),
            lxi_terminator: pandora_transport::LxiTerminator::Lf,
            lxi_vxi11_device: default_lxi_vxi11_device_form(),
        }
    }

    pub fn default_mil6010b(sim: bool) -> Self {
        Self {
            backend_idx: if sim { 4 } else { 3 },
            visa_resource: format!(
                "GPIB0::{}::INSTR",
                pandora_instruments::MIL6010B_DEFAULT_GPIB_PAD
            ),
            prologix_host: "127.0.0.1".to_string(),
            prologix_port: 1234,
            prologix_pad: pandora_instruments::MIL6010B_DEFAULT_GPIB_PAD,
            prologix_sad_enabled: false,
            prologix_sad: 0,
            usb_port_name: "COM3".to_string(),
            usb_baud_rate: 115_200,
            usb_pad: pandora_instruments::MIL6010B_DEFAULT_GPIB_PAD,
            vxi11_host: String::new(),
            vxi11_interface: "gpib0".to_string(),
            vxi11_pad: pandora_instruments::MIL6010B_DEFAULT_GPIB_PAD,
            vxi11_sad_enabled: false,
            vxi11_sad: 0,
            sim_profile: "mil6010b".to_string(),
            sim_pad: pandora_instruments::MIL6010B_DEFAULT_GPIB_PAD,
            lxi_host: String::new(),
            lxi_port: default_lxi_raw_port_form(),
            lxi_terminator: pandora_transport::LxiTerminator::Lf,
            lxi_vxi11_device: default_lxi_vxi11_device_form(),
        }
    }

    pub fn default_datron(sim: bool) -> Self {
        Self {
            backend_idx: if sim { 4 } else { 0 },
            visa_resource: "GPIB0::16::INSTR".to_string(),
            prologix_host: "127.0.0.1".to_string(),
            prologix_port: 1234,
            prologix_pad: 16,
            prologix_sad_enabled: false,
            prologix_sad: 0,
            usb_port_name: "COM3".to_string(),
            usb_baud_rate: 115_200,
            usb_pad: 16,
            vxi11_host: String::new(),
            vxi11_interface: "gpib0".to_string(),
            vxi11_pad: 16,
            vxi11_sad_enabled: false,
            vxi11_sad: 0,
            sim_profile: "4808".to_string(),
            sim_pad: 16,
            lxi_host: String::new(),
            lxi_port: default_lxi_raw_port_form(),
            lxi_terminator: pandora_transport::LxiTerminator::Lf,
            lxi_vxi11_device: default_lxi_vxi11_device_form(),
        }
    }

    pub fn default_meter(sim: bool) -> Self {
        Self {
            backend_idx: if sim { 4 } else { 0 },
            visa_resource: "GPIB0::22::INSTR".to_string(),
            prologix_host: "127.0.0.1".to_string(),
            prologix_port: 1234,
            prologix_pad: 22,
            prologix_sad_enabled: false,
            prologix_sad: 0,
            usb_port_name: "COM3".to_string(),
            usb_baud_rate: 115_200,
            usb_pad: 22,
            vxi11_host: String::new(),
            vxi11_interface: "gpib0".to_string(),
            vxi11_pad: 22,
            vxi11_sad_enabled: false,
            vxi11_sad: 0,
            sim_profile: "hp3458a".to_string(),
            sim_pad: 22,
            lxi_host: String::new(),
            lxi_port: default_lxi_raw_port_form(),
            lxi_terminator: pandora_transport::LxiTerminator::Lf,
            lxi_vxi11_device: default_lxi_vxi11_device_form(),
        }
    }

    pub fn backend_short_label(&self) -> &'static str {
        match self.backend_idx {
            0 => "Host VISA",
            1 => "Prologix TCP",
            2 => "Prologix USB",
            3 => "VXI-11 LAN",
            5 => "LXI Raw TCP",
            6 => "LXI VXI-11",
            _ => "Simulated",
        }
    }

    pub fn to_endpoint(&self) -> EndpointConfig {
        match self.backend_idx {
            0 => EndpointConfig::Visa {
                resource: self.visa_resource.trim().to_string(),
            },
            1 => EndpointConfig::PrologixEthernet {
                host: self.prologix_host.trim().to_string(),
                port: self.prologix_port,
                pad: self.prologix_pad,
                sad: self.prologix_sad_enabled.then_some(self.prologix_sad),
            },
            2 => EndpointConfig::PrologixUsb {
                port_name: self.usb_port_name.trim().to_string(),
                baud_rate: self.usb_baud_rate,
                pad: self.usb_pad,
                sad: None,
            },
            3 => EndpointConfig::Vxi11Lan {
                host: self.vxi11_host.trim().to_string(),
                interface: self.vxi11_interface.trim().to_string(),
                pad: self.vxi11_pad,
                sad: self.vxi11_sad_enabled.then_some(self.vxi11_sad),
            },
            5 => EndpointConfig::LxiRaw {
                host: self.lxi_host.trim().to_string(),
                port: self.lxi_port.max(1),
                terminator: self.lxi_terminator,
            },
            6 => {
                let dev = self.lxi_vxi11_device.trim();
                EndpointConfig::LxiVxi11 {
                    host: self.lxi_host.trim().to_string(),
                    device: if dev.is_empty() {
                        default_lxi_vxi11_device_form()
                    } else {
                        dev.to_string()
                    },
                }
            }
            _ => EndpointConfig::Simulated {
                profile: self.sim_profile.trim().to_string(),
                pad: self.sim_pad,
            },
        }
    }

    pub fn from_endpoint(ep: &EndpointConfig) -> Self {
        let mut s = Self::default_meter(false);
        match ep {
            EndpointConfig::Visa { resource } => {
                s.backend_idx = 0;
                s.visa_resource = resource.clone();
            }
            EndpointConfig::PrologixEthernet {
                host,
                port,
                pad,
                sad,
            } => {
                s.backend_idx = 1;
                s.prologix_host = host.clone();
                s.prologix_port = *port;
                s.prologix_pad = *pad;
                s.prologix_sad_enabled = sad.is_some();
                s.prologix_sad = sad.unwrap_or(0);
            }
            EndpointConfig::PrologixUsb {
                port_name,
                baud_rate,
                pad,
                ..
            } => {
                s.backend_idx = 2;
                s.usb_port_name = port_name.clone();
                s.usb_baud_rate = *baud_rate;
                s.usb_pad = *pad;
            }
            EndpointConfig::Vxi11Lan {
                host,
                interface,
                pad,
                sad,
            } => {
                s.backend_idx = 3;
                s.vxi11_host = host.clone();
                s.vxi11_interface = interface.clone();
                s.vxi11_pad = *pad;
                s.vxi11_sad_enabled = sad.is_some();
                s.vxi11_sad = sad.unwrap_or(0);
            }
            EndpointConfig::LxiRaw {
                host,
                port,
                terminator,
            } => {
                s.backend_idx = 5;
                s.lxi_host = host.clone();
                s.lxi_port = *port;
                s.lxi_terminator = *terminator;
            }
            EndpointConfig::LxiVxi11 { host, device } => {
                s.backend_idx = 6;
                s.lxi_host = host.clone();
                s.lxi_vxi11_device = device.clone();
            }
            EndpointConfig::Simulated { profile, pad } => {
                s.backend_idx = 4;
                s.sim_profile = profile.clone();
                s.sim_pad = *pad;
            }
        }
        s
    }
}

/// UI state for one monitored HP/Agilent/Keysight 3458A unit in the `CAL72` Monitor workspace.
#[derive(Debug, Clone)]
pub struct Cal72SlotUiState {
    pub slot_id: String,
    pub label: String,
    pub enabled: bool,
    pub visible_on_plot: bool,
    pub ep_form: EndpointFormState,
    pub csv_path: Option<PathBuf>,
    pub samples: Vec<Cal72Sample>,
    pub analysis: Cal72SlotAnalysis,
    pub confirm_reset_armed: bool,
    pub blank_display: bool,
    pub keep_display_name: bool,
    pub display_state: Option<pandora_instruments::Hp3458ADisplayState>,
    pub display_pending: bool,
    /// Non-destructive custom Epoch / Origin sample index into `samples` (`None` = session start,
    /// or no valid samples at/after `epoch_origin_utc` when a global UTC epoch is active).
    pub epoch_origin_idx: Option<usize>,
    /// Shared global UTC Epoch / Origin timestamp applied across all graphed meters/series.
    pub epoch_origin_utc: Option<chrono::DateTime<chrono::Utc>>,
    /// Cached `available_constants_in_samples(&samples)` recomputed only when `samples` changes.
    pub cached_available_constants: Vec<(String, String, usize)>,
    /// Cached re-anchored epoch slice (populated when `epoch_origin_utc` is `Some(_)` or `epoch_origin_idx` is `Some(i)` with `i > 0`).
    pub cached_epoch_samples: Vec<Cal72Sample>,
    /// Most recent live transport/connection fault for this slot (not written to measurement CSV).
    pub last_fault: Option<(chrono::DateTime<chrono::Utc>, String)>,
}

impl Cal72SlotUiState {
    /// Recomputes per-slot derived caches (`cached_available_constants` and `cached_epoch_samples`).
    /// Call whenever `samples`, `epoch_origin_utc`, or `epoch_origin_idx` is modified.
    pub fn refresh_sample_caches(&mut self) {
        self.cached_available_constants =
            pandora_core::available_constants_in_samples(&self.samples);
        if let Some(t_epoch) = self.epoch_origin_utc {
            self.epoch_origin_idx =
                pandora_core::resolve_cal72_epoch_index_at_utc(&self.samples, t_epoch);
            self.cached_epoch_samples =
                pandora_core::reanchor_samples_at_epoch_utc(&self.samples, Some(t_epoch));
        } else {
            let eff_idx = self.effective_epoch_idx();
            if eff_idx > 0 {
                self.cached_epoch_samples =
                    pandora_core::reanchor_samples_at_epoch(&self.samples, Some(eff_idx));
            } else {
                self.cached_epoch_samples.clear();
            }
        }
    }

    /// Returns the cached `available_constants_in_samples` list for this slot (zero per-frame scan).
    pub fn available_constants(&self) -> &[(String, String, usize)] {
        &self.cached_available_constants
    }

    /// Returns the effective origin sample index clamped to `0..=samples.len()`.
    /// - When a shared `epoch_origin_utc` is active and no valid sample exists at/after it,
    ///   returns `self.samples.len()` (empty tail slice).
    /// - Otherwise advances past any legacy `FAULT` placeholder row to the first valid sample.
    pub fn effective_epoch_idx(&self) -> usize {
        if let Some(t_epoch) = self.epoch_origin_utc {
            return pandora_core::resolve_cal72_epoch_index_at_utc(&self.samples, t_epoch)
                .unwrap_or(self.samples.len());
        }
        let Some(idx) = self
            .epoch_origin_idx
            .filter(|&i| i > 0 && i < self.samples.len())
        else {
            return 0;
        };
        if self.samples[idx].has_valid_cal72() {
            idx
        } else if let Some(rel) = self.samples[idx..].iter().position(|s| s.has_valid_cal72()) {
            idx + rel
        } else {
            idx
        }
    }

    /// True when a custom Epoch / Origin is active for this slot.
    pub fn has_custom_epoch(&self) -> bool {
        self.epoch_origin_utc.is_some() || self.effective_epoch_idx() > 0
    }

    /// Returns a borrowed slice starting at the active Epoch / Origin,
    /// re-anchored to the shared epoch timeline and `cal72_ppm = 0.000` (zero per-frame copy).
    pub fn epoch_samples(&self) -> &[Cal72Sample] {
        if self.epoch_origin_utc.is_some()
            || (self.has_custom_epoch() && !self.cached_epoch_samples.is_empty())
        {
            &self.cached_epoch_samples
        } else {
            &self.samples
        }
    }

    /// Returns a concise human-readable indicator of the active custom Epoch / Origin, if any.
    pub fn epoch_indicator_label(&self) -> Option<String> {
        if let Some(t_epoch) = self.epoch_origin_utc {
            let utc_str = t_epoch.format("%Y-%m-%d %H:%M:%S UTC");
            let idx = self.effective_epoch_idx();
            return if idx < self.samples.len() {
                Some(format!("Sample #{} ({utc_str})", idx + 1))
            } else {
                Some(format!("No samples >= {utc_str}"))
            };
        }
        let idx = self.effective_epoch_idx();
        if idx == 0 {
            return None;
        }
        let s = self.samples.get(idx)?;
        Some(format!(
            "Sample #{} ({})",
            idx + 1,
            s.timestamp_utc.format("%Y-%m-%d %H:%M:%S UTC")
        ))
    }
}

/// Cache key for `Cal5700App::get_or_compute_deep_analysis`:
/// `(slot_idx, sample_count, last_timestamp_ms, effective_epoch_idx, epoch_origin_utc_ms, window_spec)`.
type Cal72DeepCacheKey = (usize, usize, i64, usize, Option<i64>, AnalysisWindowSpec);

/// Optional automated screenshot-tour state (`--capture-screenshots <dir>`).
pub struct ScreenshotTour {
    pub out_dir: PathBuf,
    pub step: usize,
    pub frames_waited: usize,
    pub requested_this_step: bool,
}

/// A Suncal run in flight: its (result index, As-Returned) key and where the answer arrives.
pub type SuncalRun = (
    (usize, bool),
    std::sync::mpsc::Receiver<Result<pandora_analysis::gum_mc::SuncalHostArtifacts, String>>,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpibScannerReturnTarget {
    BenchConnection,
    MetersAndSchedule,
}

/// Top-center header toast banner (`Success` auto-expires after 8 s; `Warn` / `Error` persist until dismissed or next run).
#[derive(Debug, Clone)]
pub struct HeaderToast {
    pub message: String,
    pub level: LogLevel,
    pub created_at: std::time::Instant,
    pub dismissed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatasetDialogKind {
    Save,
    Load,
    Upgrade,
    ExportRaw,
    ImportRaw,
}

/// Remembered per-calibration-mode metrology parameters so switching between modes
/// (e.g. Basic <-> Quick Check) preserves each mode's operator settings like a profile.
#[derive(Debug, Clone)]
pub struct ModeParamProfile {
    pub nplc: f64,
    pub readings_per_point: usize,
    pub discard_first_readings: usize,
    pub global_soak_delay_secs: Option<f64>,
    pub samples_to_settle: pandora_core::SamplesToSettleConfig,
}

impl ModeParamProfile {
    pub fn from_config(cfg: &RunConfiguration) -> Self {
        Self {
            nplc: cfg.nplc,
            readings_per_point: cfg.readings_per_point,
            discard_first_readings: cfg.discard_first_readings,
            global_soak_delay_secs: cfg.global_soak_delay_secs,
            samples_to_settle: cfg.samples_to_settle,
        }
    }

    pub fn apply_to_config(&self, cfg: &mut RunConfiguration) {
        cfg.nplc = self.nplc;
        cfg.readings_per_point = self.readings_per_point;
        cfg.discard_first_readings = self.discard_first_readings;
        cfg.global_soak_delay_secs = self.global_soak_delay_secs;
        cfg.samples_to_settle = self.samples_to_settle;
    }
}

/// Live wall-clock progress & countdown state for long-running hardware operations
/// (e.g., HP 3458A `ACAL DCV` / `ACAL ALL`, DMM `*CAL?` Selfcal, and calibrator `CAL_CHK`).
///
/// Tracks `started_at` locally so the header countdown badge and wait modal tick smoothly every
/// second even while the engine thread is blocked inside an instrument driver call.
#[derive(Debug, Clone)]
pub struct ServiceOpProgressState {
    pub operation: String,
    pub reported_elapsed_secs: u64,
    pub estimated_total_secs: u64,
    pub started_at: std::time::Instant,
}

impl ServiceOpProgressState {
    pub fn new(operation: String, elapsed_secs: u64, estimated_total_secs: u64) -> Self {
        let now = std::time::Instant::now();
        let started_at = now
            .checked_sub(std::time::Duration::from_secs(elapsed_secs))
            .unwrap_or(now);
        Self {
            operation,
            reported_elapsed_secs: elapsed_secs,
            estimated_total_secs,
            started_at,
        }
    }

    pub fn live_elapsed_secs(&self) -> u64 {
        self.reported_elapsed_secs
            .max(self.started_at.elapsed().as_secs())
    }

    pub fn remaining_secs(&self) -> u64 {
        self.estimated_total_secs
            .saturating_sub(self.live_elapsed_secs())
    }

    pub fn is_overtime(&self) -> bool {
        self.estimated_total_secs > 0 && self.live_elapsed_secs() > self.estimated_total_secs
    }

    pub fn overtime_secs(&self) -> u64 {
        self.live_elapsed_secs()
            .saturating_sub(self.estimated_total_secs)
    }

    pub fn is_acal_or_selfcal(&self) -> bool {
        let up = self.operation.to_ascii_uppercase();
        up.contains("ACAL") || up.contains("SELFCAL") || up.contains("*CAL?")
    }

    pub fn format_mm_ss(secs: u64) -> String {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    /// Formats a compact header pill string where the live `MM:SS` countdown suffix is NEVER
    /// truncated away even on narrow windows.
    pub fn header_pill_text(&self, max_chars: usize) -> String {
        let suffix = if self.estimated_total_secs == 0 {
            format!(" • {}", Self::format_mm_ss(self.live_elapsed_secs()))
        } else if self.is_overtime() {
            format!(" • +{} over", Self::format_mm_ss(self.overtime_secs()))
        } else {
            format!(" • {} left", Self::format_mm_ss(self.remaining_secs()))
        };
        let suffix_len = suffix.chars().count();
        if max_chars <= suffix_len + 3 {
            return suffix.trim_start_matches(" • ").to_string();
        }
        let op_budget = max_chars - suffix_len;
        let op_trimmed = if self.operation.chars().count() <= op_budget {
            self.operation.clone()
        } else if op_budget <= 1 {
            "…".to_string()
        } else {
            let mut s: String = self.operation.chars().take(op_budget - 1).collect();
            s.push('…');
            s
        };
        format!("{op_trimmed}{suffix}")
    }
}

pub struct Cal5700App {
    pub flavor: AppFlavor,
    pub channels: EngineChannels,

    // Visual Appearance & Dedicated Left-Rail Sub-Views
    pub theme_mode: ThemeMode,
    pub display_theme: DisplayTheme,
    pub fullscreen_mode: bool,
    pub start_fullscreen: bool,
    pub fullscreen_sync_frames_skip: u8,
    pub ui_zoom: f32,
    pub ui_font_family: crate::theme::UiFontFamily,
    pub applied_ui_font: Option<crate::theme::UiFontFamily>,
    pub ui_font_size: f32,
    pub button_affordance: crate::theme::ButtonAffordanceStyle,
    pub monochrome_verdicts: bool,
    pub show_verdict_legend: bool,
    pub zoom_controller: crate::theme::UiZoomController,
    pub raw_scientific_readout: bool,
    pub graph_time_axis_mode: pandora_core::GraphTimeAxisMode,
    pub style_dirty: bool,
    pub top_area: TopFunctionalArea,
    pub active_workspace: WorkspaceTab,
    pub drift_subview: DriftLabSubView,
    pub fresh_session_modal_open: bool,
    /// Plot both stages together instead of only the selected one.
    pub overlay_both_stages: bool,

    // Connection & Run Configuration
    pub config: RunConfiguration,
    pub cal_ep_form: EndpointFormState,
    pub meter_ep_form: EndpointFormState,
    pub meter_5790a_form: EndpointFormState,
    pub disciplined_dut_form: EndpointFormState,
    pub discovered_visa: Vec<DiscoveredResource>,
    pub visa_scan_error: Option<String>,
    pub validation_results:
        std::collections::BTreeMap<String, pandora_instruments::InstrumentValidationResult>,
    pub validation_pending: std::collections::BTreeSet<String>,
    pub sim_knobs: SimKnobs,

    // Guided Workflow & Presets
    pub active_preset: ProcedurePreset,
    pub custom_phases_override: bool,
    pub phase_preflight: bool,
    pub phase_zero: bool,
    pub phase_ext_artifact: bool,
    pub phase_wideband: bool,
    pub phase_range_adj: bool,
    pub phase_verification: bool,
    pub phase_meter_3458a_artifact: bool,
    pub fn_dcv: bool,
    pub fn_acv: bool,
    pub fn_ohm: bool,
    pub fn_ohm_2w: bool,
    pub fn_ohm_dcc: bool,
    pub fn_dci: bool,
    pub fn_aci: bool,
    pub shunt_enabled: bool,
    pub shunt_ohms_val: f64,
    pub output_dir_text: String,
    pub last_verify_mode: OperationMode,
    pub mode_profiles: std::collections::BTreeMap<u8, ModeParamProfile>,
    pub selected_adjustment_mode: OperationMode,
    pub adj_password_input: String,
    pub adj_password_error: Option<String>,
    pub protocol_csv_path_text: String,
    pub protocol_pps_path_text: String,

    // Live Instrument & Campaign Telemetry
    pub calibrator_state: Option<CalibratorLiveState>,
    pub meter_state: Option<Meter3458ALiveState>,
    pub meter_vfd_state: Option<pandora_instruments::Hp3458ADisplayState>,
    pub meter_vfd_pending: bool,
    pub meter_5790a_state: Option<Fluke5790ALiveState>,
    pub meter_1271_state: Option<pandora_instruments::Datron1271LiveState>,
    pub meter_1281_state: Option<pandora_instruments::Datron1281LiveState>,
    pub meter_4950_state: Option<pandora_instruments::Datron4950LiveState>,
    pub meter_8508a_state: Option<pandora_instruments::Fluke8508aLiveState>,
    pub meter_2001_state: Option<pandora_instruments::Keithley2001LiveState>,
    pub meter_2002_state: Option<pandora_instruments::Keithley2002LiveState>,
    pub meter_34420a_state: Option<pandora_instruments::Hp34420aLiveState>,
    pub meter_182_state: Option<pandora_instruments::Keithley182LiveState>,
    pub meter_2182_state: Option<pandora_instruments::Keithley2182LiveState>,
    pub meter_sdm3065x_state: Option<pandora_instruments::SiglentSdm3065xLiveState>,
    pub detector_5790a_last_fault: Option<String>,
    pub active_meter_bezel_5790a: bool,
    pub active_meter_bezel_mil6010b: bool,
    pub latest_measured_freq_hz: Option<f64>,
    pub calibrator_unknown_reason: Option<String>,
    pub aborted_banner: Option<(String, Option<PathBuf>)>,
    pub last_debug_bundle: Option<pandora_core::SavedDebugBundle>,
    pub show_pyvisa_drawer: bool,
    pub show_signal_path_strip: bool,
    pub phase_status: (Option<CalibrationPhase>, String, f32, bool),
    pub settling_countdown: Option<(String, f64, f64)>,
    pub pending_gate: Option<(u64, OperatorGate)>,
    pub pending_gate_context: pandora_core::GateContext,
    /// Global "Network connection lost" modal state: `(context, error_detail)`.
    pub network_lost_modal: Option<(String, String)>,
    /// True while a "Reconnect and resume" or "Reset everything" recovery action is running.
    pub network_recovery_busy: bool,
    /// Temporary backup of live app configuration before importing a RAW/results file so the
    /// operator can inspect differences or revert after reviewing/exporting the imported session.
    pub pre_import_config_backup: Option<Box<RunConfiguration>>,
    /// Diff items shown after importing RAW data or a results dataset: `(source_label, diffs)`.
    pub imported_config_diff: Option<(String, Vec<pandora_core::ImportedConfigDiffItem>)>,
    pub campaign_paused: bool,
    pub service_op_progress: Option<ServiceOpProgressState>,

    // Live Streaming Samples & Completed Results
    pub active_point_label: String,
    pub live_burst_active: bool,
    pub live_pre_samples: Vec<LiveSampleEvent>,
    pub live_post_samples: Vec<LiveSampleEvent>,
    pub completed_results: Vec<RangePointResult>,
    pub resolved_plans: Vec<pandora_core::ResolvedTestPlan>,
    pub run_index_base: usize,
    pub append_loaded_results: bool,
    pub confirm_clear_results_armed: bool,
    pub dataset_file_modal_open: bool,
    pub dataset_file_modal_is_save: bool,
    pub dataset_file_path_text: String,
    pub pending_dataset_dialog: Option<
        std::sync::mpsc::Receiver<(
            DatasetDialogKind,
            PathBuf,
            crate::file_dialog::DialogOutcome,
        )>,
    >,
    /// Position of the pinned record in `completed_results`, `None` while following live.
    /// Derived from `result_link`; change it only through `pin_result` / `follow_live`.
    pub selected_result_idx: Option<usize>,
    /// Source of truth for the pinned record: selections route by record identity, not row number.
    pub result_link: LinkedSelection,
    /// Record keys of `completed_results`, refreshed by `resync_result_selection`.
    pub result_keys: Vec<RecordKey>,
    /// One-shot request for the results table to scroll the record at this position into view.
    pub scroll_to_result: Option<usize>,
    pub selected_result_indices: std::collections::BTreeSet<usize>,
    pub result_selection_anchor: Option<usize>,
    pub simulated_adjustment_steps: Vec<pandora_core::protocol::SimulatedAdjustmentStep>,
    pub header_toast: Option<HeaderToast>,
    /// Standing storage faults reported by the engine (record journal, automatic diagnostics
    /// bundle), keyed by source. The header shows them until they clear.
    pub engine_storage_faults: std::collections::BTreeMap<String, String>,
    /// Standing storage faults of the bus journals (flight log, session recording, bus journal),
    /// refreshed every frame from the transport layer.
    pub bus_storage_faults: Vec<pandora_transport::StorageFault>,
    /// Last storage-fault summary explicitly dismissed by the operator via the header `×` button.
    pub dismissed_storage_fault: Option<String>,
    /// Highest bus storage fault already written to the activity log.
    pub storage_fault_seen: u64,
    pub results_func_filter: String,
    pub results_grade_filter: usize,
    pub results_stage_as_returned: bool,
    pub results_export_filename: String,
    pub last_export_banner: Option<(bool, String, Vec<PathBuf>)>,
    /// Generated Suncal (YAML, PDF) pairs keyed by (point index, As-Returned).
    pub suncal_reports: BTreeMap<(usize, bool), (PathBuf, PathBuf)>,
    pub suncal_running_point: Option<SuncalRun>,

    // Plot Controls
    pub plot_tab: usize,
    pub plot_y_ppm: bool,
    pub plot_x_elapsed: bool,
    pub live_burst_origin_utc: Option<DateTime<Utc>>,
    pub show_spec_lines: bool,
    pub show_sigma_band: bool,
    pub show_drift_line: bool,
    pub show_temp_overlay: bool,
    pub gum_hist_in_ppm: bool,
    pub gum_view_mode: usize,

    // GPIB Monitor & Activity Log Sub-View
    pub monitor_subtab: usize,
    pub bus_events: VecDeque<BusEvent>,
    pub gpib_paused: bool,
    pub gpib_target_filter: usize,
    pub gpib_dir_filter: usize,
    pub gpib_search: String,
    pub journal_enabled: bool,
    pub journal_path: String,
    pub gpib_scan_running: bool,
    pub gpib_scan_progress: (u8, u8),
    pub gpib_scan_max_pad: u8,
    pub gpib_scan_probe_idn: bool,
    pub gpib_scan_hits: Vec<GpibScanHit>,
    pub gpib_scan_template_form: EndpointFormState,
    pub gpib_scanner_return_target: Option<GpibScannerReturnTarget>,
    pub gpib_scanner_last_assigned: Option<String>,
    pub replay_file_path_text: String,
    pub precheck_summary: Option<(bool, Vec<String>)>,
    pub console_target_is_meter: bool,
    pub console_cal_target_idx: usize,
    pub console_study_slot_idx: usize,
    pub console_custom_ep: EndpointFormState,
    pub console_query: String,
    pub console_last_reply: Option<Result<String, String>>,

    // Cal Data Vault
    pub vault_diff: Option<VaultComparison>,
    pub active_vs_prev_diff: Option<VaultComparison>,
    pub last_cal_backup_path: Option<PathBuf>,
    pub last_meter_backup_path: Option<PathBuf>,
    pub last_dmm_self_test: Option<(String, bool, String)>,
    pub dmm_self_test_history: Vec<(chrono::DateTime<chrono::Utc>, String, bool, String)>,
    pub last_d1281_selfcal_status: Option<(bool, String)>,
    // Fluke 5450A Resistance Calibrator state & workflows
    pub fluke5450a_state: Option<pandora_instruments::Fluke5450aLiveState>,
    pub fluke5450a_2w_short_input: String,
    pub fluke5450a_spcal_cardinal_idx: usize,
    pub fluke5450a_spcal_actual_input: String,
    pub fluke5450a_spcal_two_wire: bool,
    pub fluke5450a_spcal_armed: bool,
    pub fluke5450a_spcal_ref: pandora_core::Fluke5450aSpcalReference,
    pub fluke5450a_personality_input: String,
    pub fluke5450a_last_action_msg: Option<(bool, String)>,
    /// Toggle Calibration Results table Error column between `ppm` (false) and absolute SI units like `µV`/`µA`/`mΩ` (true).
    pub results_show_abs_units: bool,
    /// Fingerprint `(hash, filename)` of the last generated PDF certificate to detect duplicate unchanged exports.
    pub last_pdf_report_fingerprint: Option<(u64, String)>,
    /// Pending duplicate-report fingerprint awaiting explicit second click confirmation.
    pub duplicate_report_warn_fp: Option<u64>,
    // MIL 6010B DCC Resistance Bridge state
    pub mil6010b_ep_form: EndpointFormState,
    pub mil6010b_state: pandora_instruments::Mil6010bLiveState,
    pub mil6010b_samples: Vec<pandora_instruments::Mil6010bReading>,
    pub mil6010b_target_samples: usize,
    pub mil6010b_running: bool,
    pub mil6010b_last_status: Option<String>,
    pub include_u132_nvram: bool,
    pub diff_left_path: String,
    pub diff_right_path: String,
    pub restore_path: String,
    pub confirm_reset_tw_armed: bool,
    pub vault_cat_filter: usize,
    pub vault_changed_only: bool,

    // Activity & Fault Log
    pub activity_log: VecDeque<(DateTime<Utc>, LogLevel, String)>,
    pub last_saved_debug_log: Option<PathBuf>,

    // User-Defined Persistent Bench & Workflow Presets (gitignored local file)
    pub profiles_store: UserProfilesStore,
    pub profiles_path: Option<PathBuf>,
    pub bench_preset_name_input: String,
    pub workflow_preset_name_input: String,
    pub preset_status_note: Option<String>,

    // Multi-Unit 3458A CAL? 72 & U180 Background Monitor State
    pub cal72_slots: Vec<Cal72SlotUiState>,
    pub cal72_poll_mode: Cal72PollMode,
    pub cal72_interval_minutes: u32,
    pub cal72_sim_accel_secs: u32,
    pub cal72_run_noise_probe: bool,
    pub cal72_noise_nplc: f64,
    pub cal72_noise_samples: usize,
    pub cal72_run_aperture_probe: bool,
    pub cal72_auto_resume_on_launch: bool,
    pub cal72_io_timeout_secs: u32,
    pub cal72_acal_dcv_wait_secs: u32,
    pub cal72_acal_all_wait_secs: u32,
    pub cal72_drift_limit_ppm_day: f64,
    pub cal72_log_dir_text: String,
    pub cal72_active: bool,
    pub cal72_polling_now: bool,
    pub cal72_status_text: String,
    pub cal72_last_cycle_utc: Option<DateTime<Utc>>,
    pub cal72_next_due_utc: Option<DateTime<Utc>>,
    pub cal72_setup_open: bool,
    pub cal72_show_temp_decoupled: bool,
    pub cal72_show_sn18a_cone: bool,
    pub cal72_plot_x_days: bool,
    pub cal72_show_tempco_scatter: bool,
    pub cal72_noise_submode: usize,
    pub cal72_table_subtab: usize,
    pub cal72_highlight_row: Option<(usize, usize)>,
    pub cal72_scroll_to_highlight: bool,
    pub cal72_focus_annotation_row: Option<(usize, usize)>,
    pub cal72_selected_slot_idx: usize,
    pub cal72_import_slot_idx: usize,
    pub cal72_import_format: ExternalLogFormat,
    pub cal72_import_path_text: String,
    pub cal72_import_merge: bool,
    pub cal72_stack_per_unit_cards: bool,
    pub cal72_analyzer_subtab: usize,
    pub cal72_analyzer_spec: AnalysisWindowSpec,
    pub cal72_custom_start_days: f64,
    pub cal72_custom_end_days: f64,
    pub cal72_y_scale_preset: Option<f64>,
    pub cal72_custom_y_enabled: bool,
    pub cal72_custom_y_min: f64,
    pub cal72_custom_y_max: f64,
    pub cal72_custom_x_enabled: bool,
    pub cal72_custom_x_min: f64,
    pub cal72_custom_x_max: f64,
    pub cal72_plot_bounds_nonce: u64,
    pub cal72_pointer_over_plot: bool,
    pub cal72_bottom_right_chart: usize,
    pub cal72_monitor_constant_key: String,
    pub cal72_const_search_filter: String,
    pub cal72_const_populated_only: bool,
    pub cal72_file_browser_open: bool,
    pub cal72_browser_dir: PathBuf,
    pub cal72_thp_sensor: pandora_instruments::thp_sensor::ThpSensorConfig,
    pub cal72_recent_readings_count: usize,
    pub cal72_recent_table_open: bool,
    pub cal72_recent_unit_filter: Option<usize>,
    /// Shared global UTC Epoch / Origin timestamp applied across all 3458A meter slots.
    pub cal72_epoch_origin_utc: Option<DateTime<Utc>>,
    /// Editable UTC date/time text buffer for direct global Epoch / Origin entry.
    pub cal72_epoch_input_text: String,
    cal72_deep_cache: Option<(Cal72DeepCacheKey, DeepSlotAnalysis)>,

    // Global Panel & Drawer Layout State
    pub left_panel_collapsed: bool,
    pub options_drawer_open: bool,
    pub lab_config_ui: crate::panels::lab_config::LabConfigUiState,
    /// Simplified display mode hiding advanced workspace sections for beginners (functionality unchanged).
    pub novice_mode: bool,

    // Embedded Web Interface, Salted SHA-256 PIN Security & Configuration Menu State
    pub web_security: WebSecurityConfig,
    pub web_server_user_opt_in: bool,
    /// True when `--web` was passed on the command line for this run only (not saved to settings).
    pub cli_web_ephemeral: bool,
    pub shared_web: Arc<RwLock<SharedWebSnapshot>>,
    pub web_server_handle: Option<WebServerHandle>,
    pub web_last_error: Option<String>,
    /// Shared transport hub (same per-bus locks as the engine & 3458A monitor) for Service actions.
    pub transport_hub: pandora_transport::TransportHub,
    /// Set when an existing settings file failed to read/parse on launch; blocks silent overwrite.
    pub settings_load_failure: Option<crate::presets::SettingsLoadFailure>,
    pub settings_overwrite_confirmed: bool,
    /// Event-forwarder receiver wired to `ctx.request_repaint()` in desktop GUI mode.
    ui_event_rx: Option<std::sync::mpsc::Receiver<EngineEvent>>,
    pub config_modal_open: bool,
    pub web_server_not_running_modal_open: bool,
    pub config_new_pin_input: String,
    pub config_reveal_pin_input: bool,
    pub config_status_banner: Option<String>,
    pub config_bundle_modal_open: bool,
    pub config_bundle_is_import: bool,
    pub config_bundle_path_text: String,
    pub about_modal_open: bool,
    pub update_check_state: Arc<Mutex<UpdateUiState>>,
    pub wiring_guide_modal_open: bool,
    pub wiring_guide_tab: usize,
    pub help_reference: crate::panels::help_reference::HelpReferenceState,
    pub service_3458a: crate::panels::service_3458a::Service3458aState,
    pub datalogger_3458a: crate::panels::datalogger_3458a::Datalogger3458aState,

    // OS Background Service (`Windows Service` & `Linux systemd`) & LAN Discovery State
    pub detected_lan_ip: Option<String>,
    pub service_web_bind_text: String,
    pub service_working_dir_text: String,
    pub service_config_path_text: String,
    pub service_auto_start_boot: bool,
    pub service_allow_uac_elevation: bool,
    pub service_linux_user_mode: bool,
    pub service_linux_user_text: String,
    pub service_cached_state: OsServiceState,
    pub service_status_message: String,
    pub service_status_queried_once: bool,
    pub service_op_in_flight: bool,
    pub service_op_rx: Option<std::sync::mpsc::Receiver<OsServiceAsyncResult>>,
    pub service_preview_tab: usize,

    // Automated Visual QA Tour & Service/Linearity/AC Flatness Workspaces
    pub block_diagram: BlockDiagramState,
    pub driver_registry: pandora_instruments::ial::DriverRegistry,
    pub evaluation_profile: pandora_core::EvaluationProfile,
    pub last_recalc_summary: Option<pandora_core::RecalculationSummary>,
    pub service_linearity_ws: CalCheckAndLinearityWorkspace,
    pub deep_cal_analyzer: crate::panels::cal_deep_analyzer_ui::CalDeepAnalyzerPanel,
    pub ac_flatness_ws: AcFlatnessPanel,
    pub wbv_test_ws: AcFlatnessPanel,
    pub screenshot_tour: Option<ScreenshotTour>,
    pub last_central_panel_rect: Option<egui::Rect>,
    pub last_inner_split_bottom_rect: Option<egui::Rect>,
    pub last_bezel_heights: Option<(f32, f32)>,
    pub last_modal_rects: BTreeMap<&'static str, egui::Rect>,
}

impl eframe::App for Cal5700App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update_ui(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.persist_local_state();
    }
}

/// Stable record keys for a result list: row order and completion time do not enter into them.
pub fn result_record_keys(results: &[RangePointResult]) -> Vec<RecordKey> {
    pandora_core::record_key_parts(results)
        .into_iter()
        .map(|p| RecordKey::new(p.run, p.point, p.attempt, p.ordinal))
        .collect()
}

impl Cal5700App {
    pub fn new(channels: EngineChannels, start_in_sim: bool) -> Self {
        Self::new_for_flavor(AppFlavor::Cal57xx, channels, start_in_sim)
    }

    pub fn set_fullscreen(&mut self, ctx: &egui::Context, enabled: bool) {
        self.fullscreen_mode = enabled;
        self.fullscreen_sync_frames_skip = 3;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(enabled));
    }

    pub fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        let next = !self.fullscreen_mode;
        self.set_fullscreen(ctx, next);
    }

    pub fn set_capture_stage(&mut self, stage: pandora_core::protocol::CaptureStageMode) {
        self.config.capture_stage = stage;
    }

    pub fn sync_capture_stage_from_view(&mut self, as_returned: bool) {
        self.results_stage_as_returned = as_returned;
    }

    pub fn clear_fault_toast_on_new_run(&mut self) {
        self.detector_5790a_last_fault = None;
        if let Some(ref mut toast) = self.header_toast {
            if matches!(toast.level, LogLevel::Warn | LogLevel::Error) {
                toast.dismissed = true;
            }
        }
    }

    /// Returns `true` when the currently active calibrator model belongs to the Datron 4708/4808 family.
    /// In unified `Pandora-Calibration`, this follows the runtime-selected calibrator rather than
    /// a compile-time binary flavor.
    pub fn is_datron_active(&self) -> bool {
        self.config.calibrator_family.is_datron()
    }

    /// Returns `true` when the currently active calibrator model belongs to the Fluke 57xx family.
    pub fn is_fluke_active(&self) -> bool {
        self.config.calibrator_family.is_fluke()
    }

    /// Safely switches the active calibrator family/model at runtime in `Pandora-Calibration`:
    /// - Blocks switching while any campaign, sweep, or service operation is active.
    /// - Saves the outgoing model's GPIB endpoint, hardware options, and custom test points
    ///   into its dedicated `CalibratorSubProfile`.
    /// - Immediately disarms write-gates, HV unlock, and `confirm_reset_tw_armed`, and clears
    ///   runtime calibrator state without issuing any GPIB/VISA probe.
    /// - Restores the incoming model's saved sub-profile (or clean model defaults).
    pub fn switch_calibrator_family(&mut self, new_family: CalibratorFamily) -> bool {
        let old_family = self.config.calibrator_family;
        if old_family == new_family {
            return true;
        }
        if self.phase_status.3 || self.service_op_progress.is_some() {
            self.push_log(
                LogLevel::Warn,
                "Cannot switch calibrator while an operation or campaign is active. Stop/Standby first.".to_string(),
            );
            return false;
        }

        // 1. Save outgoing model sub-profile
        let old_profile = crate::presets::CalibratorSubProfile {
            calibrator_endpoint: self.cal_ep_form.clone(),
            calibrator_tag: self.config.user_tags.calibrator.clone(),
            current_post: self.config.current_post,
            datron_opt_20_acv: self.config.datron_opt_20_acv,
            datron_opt_30_hv_1000v: self.config.datron_opt_30_hv_1000v,
            datron_opt_40_current: self.config.datron_opt_40_current,
            datron_opt_50_resistance: self.config.datron_opt_50_resistance,
            datron_opt_60_current_10a: self.config.datron_opt_60_current_10a,
            datron_opt_70_wideband: self.config.datron_opt_70_wideband,
            custom_points: self.config.custom_points.clone(),
            gpib_default_query: self.console_query.clone(),
        };
        self.profiles_store
            .calibrator_sub_profiles
            .insert(old_family.sub_profile_key().to_string(), old_profile);

        // 2. Disarm all safety / write-gate / adjustment armed states & clear live telemetry
        self.config.perform_adjustment = false;
        self.config.allow_hv_above_100v = false;
        self.confirm_reset_tw_armed = false;
        self.calibrator_state = None;
        self.calibrator_unknown_reason = None;
        self.fluke5450a_state = None;
        self.fluke5450a_spcal_armed = false;
        self.active_meter_bezel_5790a = false;
        self.config.calibrator_family = new_family;
        if new_family.is_resistance_only() {
            self.fn_dcv = false;
            self.fn_acv = false;
            self.fn_dci = false;
            self.fn_aci = false;
            self.fn_ohm = self.config.has_reference_dmm();
            self.fn_ohm_2w = false;
            self.fn_ohm_dcc = false;
        } else if new_family.is_dcv_only() {
            self.fn_dcv = self.config.has_reference_dmm();
            self.fn_acv = false;
            self.fn_dci = false;
            self.fn_aci = false;
            self.fn_ohm = false;
            self.fn_ohm_2w = false;
            self.fn_ohm_dcc = false;
        } else if new_family.is_ac_only() {
            let ac_ref_on =
                self.config.has_reference_dmm() || self.config.has_ac_transfer_standard();
            self.fn_dcv = false;
            self.fn_acv = ac_ref_on;
            self.fn_dci = false;
            self.fn_aci = ac_ref_on;
            self.fn_ohm = false;
            self.fn_ohm_2w = false;
            self.fn_ohm_dcc = false;
        }
        if self.config.operation_mode.writes_nvm() {
            self.config.operation_mode = OperationMode::BasicCalibration;
        }

        // 3. Restore saved sub-profile for `new_family`, or apply clean model defaults (zero probing!)
        let start_in_sim = self.cal_ep_form.backend_idx == 4;
        if let Some(saved) = self
            .profiles_store
            .calibrator_sub_profiles
            .get(new_family.sub_profile_key())
            .cloned()
        {
            self.cal_ep_form = saved.calibrator_endpoint;
            self.config.user_tags.calibrator = saved.calibrator_tag;
            self.config.current_post = saved.current_post;
            self.config.datron_opt_20_acv = saved.datron_opt_20_acv;
            self.config.datron_opt_30_hv_1000v = saved.datron_opt_30_hv_1000v;
            self.config.datron_opt_40_current = saved.datron_opt_40_current;
            self.config.datron_opt_50_resistance = saved.datron_opt_50_resistance;
            self.config.datron_opt_60_current_10a = saved.datron_opt_60_current_10a;
            self.config.datron_opt_70_wideband = saved.datron_opt_70_wideband;
            if !saved.custom_points.is_empty() {
                self.config.custom_points = saved.custom_points;
            } else {
                self.reset_default_points_for_active_family();
            }
            if !saved.gpib_default_query.trim().is_empty() {
                self.console_query = saved.gpib_default_query;
            } else {
                self.console_query = if new_family.is_datron() {
                    "V3=".to_string()
                } else if new_family.is_fluke_5440() {
                    "GVRS".to_string()
                } else if new_family.is_fluke_5450a() {
                    "STAT;".to_string()
                } else {
                    "*IDN?".to_string()
                };
            }
        } else {
            self.cal_ep_form = if new_family.is_datron() {
                EndpointFormState::default_datron(start_in_sim)
            } else {
                EndpointFormState::default_calibrator(start_in_sim)
            };
            if new_family == CalibratorFamily::Datron4708 {
                self.cal_ep_form.sim_profile = "4708".to_string();
            } else if new_family == CalibratorFamily::Datron4808 {
                self.cal_ep_form.sim_profile = "4808".to_string();
            } else if new_family == CalibratorFamily::Datron4200A {
                self.cal_ep_form.sim_profile = "4200A".to_string();
            } else if new_family == CalibratorFamily::Fluke5440B {
                self.cal_ep_form.sim_profile = "Fluke5440B".to_string();
                self.cal_ep_form.sim_pad = 3;
                self.cal_ep_form.prologix_pad = 3;
                self.cal_ep_form.vxi11_pad = 3;
                self.cal_ep_form.usb_pad = 3;
                self.cal_ep_form.visa_resource = "GPIB0::3::INSTR".to_string();
            } else if new_family == CalibratorFamily::Fluke5450A {
                self.cal_ep_form.sim_profile = "Fluke5450A".to_string();
                self.cal_ep_form.sim_pad = 11;
                self.cal_ep_form.prologix_pad = 11;
                self.cal_ep_form.vxi11_pad = 11;
                self.cal_ep_form.usb_pad = 11;
                self.cal_ep_form.visa_resource = "GPIB0::11::INSTR".to_string();
            } else {
                self.cal_ep_form.sim_profile = new_family.sub_profile_key().to_string();
            }
            self.config.current_post = pandora_core::CurrentPostChoice::Aux;
            self.console_query = if new_family.is_datron() {
                "V3=".to_string()
            } else if new_family.is_fluke_5440() {
                "GVRS".to_string()
            } else if new_family.is_fluke_5450a() {
                "STAT;".to_string()
            } else {
                "*IDN?".to_string()
            };
            self.reset_default_points_for_active_family();
        }

        // If switching away from Fluke while on DeepCalAnalyzer, stay valid (works for all S/Ns).
        self.sync_config_from_forms();
        self.persist_local_state();
        self.push_log(
            LogLevel::Info,
            format!(
                "Switched active calibrator to {} (write-gates disarmed; no hardware probed until connect)",
                new_family.label()
            ),
        );
        true
    }

    pub fn is_fluke_5440_active(&self) -> bool {
        self.config.calibrator_family.is_fluke_5440()
    }

    pub fn is_fluke_5450a_active(&self) -> bool {
        self.config.calibrator_family.is_fluke_5450a()
    }

    fn reset_default_points_for_active_family(&mut self) {
        if self.config.calibrator_family.is_fluke_5440() {
            self.config.custom_points =
                pandora_core::protocol::default_editable_points_for_fluke5440b(
                    self.config.cal_spec_interval,
                );
        } else if self.config.calibrator_family.is_fluke_5450a() {
            self.config.custom_points =
                pandora_core::protocol::default_editable_points_for_fluke5450a(
                    self.config.cal_spec_interval,
                    false,
                );
        } else if self.config.calibrator_family.is_datron() {
            let dm = self.config.calibrator_family.to_datron_model();
            self.config.custom_points = pandora_core::protocol::default_editable_points_for_datron(
                dm,
                pandora_core::datron_specs::DatronSpecInterval::Year1,
                false,
            );
        } else {
            self.config.custom_points = pandora_core::default_editable_points_for_profile(
                pandora_core::manual_specs::VerificationPointProfile::ServiceManual,
            );
            pandora_core::backfill_missing_custom_point_functions(
                &mut self.config.custom_points,
                self.config.point_profile,
            );
        }
    }

    /// Opens the self-contained Integrated In-App Help & Wiring Manual directly inside the native GUI
    /// at the chapter matching `anchor` (zero external files or `file://` path dependencies!).
    pub fn open_wiring_help_guide(&mut self, _ctx: &egui::Context, anchor: &str) {
        let key = anchor.trim().trim_start_matches('#').to_ascii_lowercase();
        let is_datron = self.is_datron_active();
        self.wiring_guide_tab = match self.flavor {
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 if !is_datron => {
                if key.contains("model") {
                    11
                } else if key.contains("pentahose") {
                    7
                } else if key.contains("hexahose") {
                    8
                } else if key.contains("high-ohm") || key.contains("100m") || key.contains("10m") {
                    4
                } else if key.contains("hv") {
                    2
                } else if key.contains("shunt") {
                    6
                } else if key.contains("732") || key.contains("10v") {
                    9
                } else if key.contains("742") || key.contains("artifact") {
                    10
                } else if key.contains("aux") || key.contains("current") {
                    5
                } else if key.contains("4w") {
                    3
                } else if key.contains("2w") || key.contains("individual") {
                    1
                } else {
                    0 // Overview & Warm-Up
                }
            }
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                if key.contains("opt") || key.contains("4600") {
                    4
                } else if key.contains("sec") || key.contains("cal") || key.contains("w1") {
                    3
                } else if key.contains("hv") || key.contains("r2d2") {
                    2
                } else if key.contains("rs") || key.contains("shunt") || key.contains("current") {
                    1
                } else {
                    0 // 4708 vs 4808 Overview
                }
            }
            AppFlavor::Study3458a => {
                if key.contains("model") || key.contains("tier") || key.contains("hfl") {
                    5
                } else if key.contains("golden") || key.contains("ltz") || key.contains("2x2") {
                    1
                } else if key.contains("zoom") || key.contains("strata") {
                    2
                } else if key.contains("import") || key.contains("template") {
                    3
                } else if key.contains("service") || key.contains("web") || key.contains("systemd")
                {
                    4
                } else {
                    0 // Parallel Multi-Meter ACAL & Quick-Start
                }
            }
        };
        self.wiring_guide_modal_open = true;
    }

    /// Opens the printable Help guide in the default browser from a copy written under the system
    /// temporary folder. The embedded page is self-contained, so this never starts the embedded
    /// web server (the `/help` route is still served when the server is running for other reasons).
    pub fn open_printable_help_in_browser(&mut self, ctx: &egui::Context, anchor: &str) {
        let frag = if anchor.is_empty() || anchor.starts_with('#') {
            anchor.to_string()
        } else {
            format!("#{anchor}")
        };
        match write_printable_help_file(&printable_help_dir()) {
            Ok(path) => {
                let url = file_url_for_path(&path, &frag);
                ctx.open_url(egui::OpenUrl::new_tab(&url));
                self.push_log(
                    LogLevel::Info,
                    format!("Opened printable Help in browser -> {}", path.display()),
                );
            }
            Err(e) => {
                self.push_log(
                    LogLevel::Error,
                    format!("Could not write the printable Help page: {e}"),
                );
            }
        }
    }

    /// Returns the primary clickable HTTP URL (`http://127.0.0.1:6380` or custom IP:port).
    pub fn clickable_local_web_url(&self) -> String {
        let raw = self
            .web_running_bind()
            .unwrap_or_else(|| self.web_security.bind_addr.clone());
        let trimmed = raw.trim();
        if let Some(port) = trimmed.strip_prefix("0.0.0.0:") {
            format!("http://127.0.0.1:{port}")
        } else if let Some(port) = trimmed.strip_prefix("[::]:") {
            format!("http://127.0.0.1:{port}")
        } else if trimmed.is_empty() {
            format!("http://{}", self.flavor.default_web_bind())
        } else {
            format!("http://{trimmed}")
        }
    }

    /// When bound to `0.0.0.0:<port>`, returns `Some("http://<detected-lan-ip>:<port>")`.
    pub fn clickable_lan_web_url(&self) -> Option<String> {
        let raw = self
            .web_running_bind()
            .unwrap_or_else(|| self.web_security.bind_addr.clone());
        let port = raw
            .trim()
            .strip_prefix("0.0.0.0:")
            .or_else(|| raw.trim().strip_prefix("[::]:"))?;
        let lan_ip = self.detected_lan_ip.as_ref()?;
        Some(format!("http://{lan_ip}:{port}"))
    }

    pub fn open_gpib_bus_scanner(&mut self, from: GpibScannerReturnTarget) {
        self.gpib_scanner_return_target = Some(from);
        self.gpib_scanner_last_assigned = None;
        self.gpib_scan_template_form = match self.flavor {
            AppFlavor::Study3458a => self
                .cal72_slots
                .iter()
                .find(|s| s.enabled && s.ep_form.backend_idx != 4)
                .or_else(|| self.cal72_slots.first())
                .map(|s| s.ep_form.clone())
                .unwrap_or_else(|| self.meter_ep_form.clone()),
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                if self.meter_ep_form.backend_idx != 4 {
                    self.meter_ep_form.clone()
                } else if self.cal_ep_form.backend_idx != 4 {
                    self.cal_ep_form.clone()
                } else {
                    self.meter_ep_form.clone()
                }
            }
        };
        self.monitor_subtab = 1;
        match self.flavor {
            AppFlavor::Study3458a => self.drift_subview = DriftLabSubView::GpibBusMonitor,
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                self.active_workspace = WorkspaceTab::GpibMonitor;
            }
        }
    }

    pub fn return_from_gpib_scanner(&mut self) {
        match self.gpib_scanner_return_target.take() {
            Some(GpibScannerReturnTarget::MetersAndSchedule) => {
                self.drift_subview = DriftLabSubView::SetupAndSchedule;
            }
            Some(GpibScannerReturnTarget::BenchConnection) | None => match self.flavor {
                AppFlavor::Study3458a => self.drift_subview = DriftLabSubView::SetupAndSchedule,
                AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    self.active_workspace = WorkspaceTab::Connect;
                }
            },
        }
    }

    pub fn open_web_and_service_tab(&mut self) {
        self.options_drawer_open = true;
    }

    pub fn new_for_flavor(flavor: AppFlavor, channels: EngineChannels, start_in_sim: bool) -> Self {
        let cal_ep_form = match flavor {
            AppFlavor::Datron4708 => EndpointFormState::default_datron(start_in_sim),
            _ => EndpointFormState::default_calibrator(start_in_sim),
        };
        let meter_ep_form = EndpointFormState::default_meter(start_in_sim);
        let mut meter_5790a_form = EndpointFormState::default_meter(start_in_sim);
        if start_in_sim {
            meter_5790a_form.sim_profile = "Sim5790A".to_string();
            meter_5790a_form.sim_pad = 6;
        } else {
            meter_5790a_form.visa_resource = "GPIB0::6::INSTR".to_string();
        }
        let mut disciplined_dut_form = EndpointFormState::default_meter(start_in_sim);
        if start_in_sim {
            disciplined_dut_form.sim_profile = "3458a".to_string();
            disciplined_dut_form.sim_pad = 23;
        } else {
            disciplined_dut_form.visa_resource = "GPIB0::23::INSTR".to_string();
            disciplined_dut_form.vxi11_pad = 23;
            disciplined_dut_form.prologix_pad = 23;
            disciplined_dut_form.usb_pad = 23;
        }

        let mut config = RunConfiguration {
            calibrator_endpoint: cal_ep_form.to_endpoint(),
            meter_endpoint: meter_ep_form.to_endpoint(),
            calibrator_family: match flavor {
                AppFlavor::Datron4708 => CalibratorFamily::Datron4808,
                _ => CalibratorFamily::Fluke5720A,
            },
            point_profile: pandora_core::manual_specs::VerificationPointProfile::CustomTable,
            custom_points: match flavor {
                AppFlavor::Datron4708 => {
                    pandora_core::protocol::default_editable_points_for_datron(
                        pandora_instruments::DatronModel::Datron4808,
                        pandora_core::datron_specs::DatronSpecInterval::Year1,
                        false,
                    )
                }
                _ => pandora_core::default_editable_points_for_profile(
                    pandora_core::manual_specs::VerificationPointProfile::ServiceManual,
                ),
            },
            perform_adjustment: false,
            ..Default::default()
        };
        if !config.calibrator_family.is_datron() {
            pandora_core::backfill_missing_custom_point_functions(
                &mut config.custom_points,
                config.point_profile,
            );
        }

        let default_c72 = Cal72MonitorConfig::new_with_mode(start_in_sim);
        let default_limit = default_c72.drift_limit_ppm_per_day;
        let cal72_slots = default_c72
            .slots
            .iter()
            .map(|sc| Cal72SlotUiState {
                slot_id: sc.slot_id.clone(),
                label: sc.label.clone(),
                enabled: sc.enabled,
                visible_on_plot: true,
                ep_form: EndpointFormState::from_endpoint(&sc.endpoint),
                csv_path: sc.csv_override.clone(),
                samples: Vec::new(),
                analysis: analyze_slot_with_limit(&sc.slot_id, &[], default_limit),
                confirm_reset_armed: false,
                blank_display: sc.blank_display,
                keep_display_name: sc.keep_display_name,
                display_state: None,
                display_pending: false,
                epoch_origin_idx: None,
                epoch_origin_utc: None,
                cached_available_constants: Vec::new(),
                cached_epoch_samples: Vec::new(),
                last_fault: None,
            })
            .collect();

        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let default_svc_cfg = exe_dir.join(flavor.default_store_filename());
        let cur_user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "metrology".to_string());
        let detected_lan_ip = detect_primary_lan_ipv4();
        let top_area = match flavor {
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                TopFunctionalArea::Calibration
            }
            AppFlavor::Study3458a => TopFunctionalArea::DriftLab,
        };
        let web_security = WebSecurityConfig {
            bind_addr: flavor.default_web_bind().to_string(),
            ..Default::default()
        };

        Self {
            flavor,
            channels,
            theme_mode: ThemeMode::Dark,
            display_theme: DisplayTheme::ClassicTealVfd,
            fullscreen_mode: false,
            start_fullscreen: false,
            fullscreen_sync_frames_skip: 0,
            ui_zoom: 1.0,
            ui_font_family: crate::theme::UiFontFamily::BuiltIn,
            applied_ui_font: None,
            ui_font_size: crate::theme::DEFAULT_UI_FONT_SIZE,
            button_affordance: crate::theme::ButtonAffordanceStyle::default(),
            monochrome_verdicts: false,
            show_verdict_legend: false,
            zoom_controller: crate::theme::UiZoomController::default(),
            raw_scientific_readout: false,
            graph_time_axis_mode: pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch,
            style_dirty: true,
            top_area,
            active_workspace: if start_in_sim {
                WorkspaceTab::Workflow
            } else {
                WorkspaceTab::Connect
            },
            drift_subview: DriftLabSubView::StackedMonitor,
            fresh_session_modal_open: false,
            overlay_both_stages: false,
            config,
            cal_ep_form,
            meter_ep_form,
            meter_5790a_form,
            disciplined_dut_form,
            discovered_visa: Vec::new(),
            visa_scan_error: None,
            validation_results: std::collections::BTreeMap::new(),
            validation_pending: std::collections::BTreeSet::new(),
            sim_knobs: SimKnobs::default(),
            active_preset: ProcedurePreset::AsFoundVerify,
            custom_phases_override: false,
            phase_preflight: true,
            phase_zero: false,
            phase_ext_artifact: false,
            phase_wideband: false,
            phase_range_adj: false,
            phase_verification: true,
            phase_meter_3458a_artifact: false,
            fn_dcv: true,
            fn_acv: false,
            fn_ohm: true,
            fn_ohm_2w: false,
            fn_ohm_dcc: false,
            fn_dci: false,
            fn_aci: false,
            shunt_enabled: false,
            shunt_ohms_val: crate::limits::SHUNT_OHMS_DEFAULT,
            output_dir_text: "reports".to_string(),
            last_verify_mode: OperationMode::BasicCalibration,
            mode_profiles: std::collections::BTreeMap::new(),
            selected_adjustment_mode: OperationMode::ArtifactAdjustment57xx,
            adj_password_input: String::new(),
            adj_password_error: None,
            protocol_csv_path_text: String::new(),
            protocol_pps_path_text: String::new(),
            calibrator_state: None,
            meter_state: None,
            meter_vfd_state: None,
            meter_vfd_pending: false,
            meter_5790a_state: None,
            meter_1271_state: None,
            meter_1281_state: None,
            meter_4950_state: None,
            meter_8508a_state: None,
            meter_2001_state: None,
            meter_2002_state: None,
            meter_34420a_state: None,
            meter_182_state: None,
            meter_2182_state: None,
            meter_sdm3065x_state: None,
            detector_5790a_last_fault: None,
            active_meter_bezel_5790a: false,
            active_meter_bezel_mil6010b: false,
            latest_measured_freq_hz: None,
            calibrator_unknown_reason: None,
            aborted_banner: None,
            last_debug_bundle: None,
            show_pyvisa_drawer: false,
            show_signal_path_strip: false,
            phase_status: (None, "Ready".to_string(), 0.0, false),
            settling_countdown: None,
            pending_gate: None,
            pending_gate_context: Default::default(),
            network_lost_modal: None,
            network_recovery_busy: false,
            pre_import_config_backup: None,
            imported_config_diff: None,
            campaign_paused: false,
            service_op_progress: None,
            active_point_label: String::new(),
            live_burst_active: false,
            live_pre_samples: Vec::new(),
            live_post_samples: Vec::new(),
            completed_results: Vec::new(),
            resolved_plans: Vec::new(),
            run_index_base: 0,
            append_loaded_results: false,
            confirm_clear_results_armed: false,
            dataset_file_modal_open: false,
            dataset_file_modal_is_save: false,
            dataset_file_path_text: String::new(),
            pending_dataset_dialog: None,
            selected_result_idx: None,
            result_link: LinkedSelection::Follow,
            result_keys: Vec::new(),
            scroll_to_result: None,
            selected_result_indices: std::collections::BTreeSet::new(),
            result_selection_anchor: None,
            simulated_adjustment_steps: Vec::new(),
            header_toast: None,
            results_func_filter: "ALL".to_string(),
            results_grade_filter: 0,
            results_stage_as_returned: false,
            results_export_filename: crate::panels::export_data::DEFAULT_CALIBRATION_EXPORT_NAME
                .to_string(),
            last_export_banner: None,
            engine_storage_faults: std::collections::BTreeMap::new(),
            bus_storage_faults: Vec::new(),
            dismissed_storage_fault: None,
            storage_fault_seen: 0,
            suncal_reports: BTreeMap::new(),
            suncal_running_point: None,
            plot_tab: PlotsPanel::OVERVIEW,
            plot_y_ppm: true,
            plot_x_elapsed: false,
            live_burst_origin_utc: None,
            show_spec_lines: true,
            show_sigma_band: true,
            show_drift_line: true,
            show_temp_overlay: false,
            gum_hist_in_ppm: false,
            gum_view_mode: 1,
            monitor_subtab: 0,
            bus_events: VecDeque::new(),
            gpib_paused: false,
            gpib_target_filter: 0,
            gpib_dir_filter: 0,
            gpib_search: String::new(),
            journal_enabled: false,
            journal_path: "reports/gpib_session.jsonl".to_string(),
            gpib_scan_running: false,
            gpib_scan_progress: (0, 0),
            gpib_scan_max_pad: 30,
            gpib_scan_probe_idn: true,
            gpib_scan_hits: Vec::new(),
            gpib_scan_template_form: match flavor {
                AppFlavor::Datron4708 => EndpointFormState::default_datron(start_in_sim),
                _ => EndpointFormState::default_calibrator(start_in_sim),
            },
            gpib_scanner_return_target: None,
            gpib_scanner_last_assigned: None,
            replay_file_path_text: String::new(),
            precheck_summary: None,
            console_target_is_meter: matches!(flavor, AppFlavor::Study3458a),
            console_cal_target_idx: 0,
            console_study_slot_idx: 0,
            console_custom_ep: EndpointFormState::default_meter(start_in_sim),
            console_query: match flavor {
                AppFlavor::Study3458a => "ID?".to_string(),
                AppFlavor::Datron4708 => "V3=".to_string(),
                AppFlavor::Calibration | AppFlavor::Cal57xx => "*IDN?".to_string(),
            },
            console_last_reply: None,
            vault_diff: None,
            active_vs_prev_diff: None,
            last_cal_backup_path: None,
            last_meter_backup_path: None,
            last_dmm_self_test: None,
            dmm_self_test_history: Vec::new(),
            last_d1281_selfcal_status: None,
            fluke5450a_state: None,
            fluke5450a_2w_short_input: "0.025".to_string(),
            fluke5450a_spcal_cardinal_idx: 9,
            fluke5450a_spcal_actual_input: "10000.000".to_string(),
            fluke5450a_spcal_two_wire: false,
            fluke5450a_spcal_armed: false,
            fluke5450a_spcal_ref: pandora_core::Fluke5450aSpcalReference::Hp3458ADmm,
            fluke5450a_personality_input: "5450A".to_string(),
            fluke5450a_last_action_msg: None,
            results_show_abs_units: false,
            last_pdf_report_fingerprint: None,
            duplicate_report_warn_fp: None,
            mil6010b_ep_form: EndpointFormState::default_mil6010b(true),
            mil6010b_state: pandora_instruments::Mil6010bLiveState::default(),
            mil6010b_samples: Vec::new(),
            mil6010b_target_samples: 10,
            mil6010b_running: false,
            mil6010b_last_status: None,
            include_u132_nvram: false,
            diff_left_path: String::new(),
            diff_right_path: String::new(),
            restore_path: String::new(),
            confirm_reset_tw_armed: false,
            vault_cat_filter: 0,
            vault_changed_only: true,
            activity_log: VecDeque::new(),
            last_saved_debug_log: None,
            profiles_store: UserProfilesStore::with_factory_defaults_for_flavor(flavor),
            profiles_path: None,
            bench_preset_name_input: String::new(),
            workflow_preset_name_input: String::new(),
            preset_status_note: None,
            cal72_slots,
            cal72_poll_mode: default_c72.poll_mode,
            cal72_interval_minutes: default_c72.interval_minutes,
            cal72_sim_accel_secs: default_c72.sim_accelerated_secs,
            cal72_run_noise_probe: default_c72.run_noise_probe,
            cal72_noise_nplc: default_c72.noise_nplc,
            cal72_noise_samples: default_c72.noise_samples,
            cal72_run_aperture_probe: default_c72.run_aperture_linearity_probe,
            cal72_auto_resume_on_launch: default_c72.auto_resume_on_launch,
            cal72_io_timeout_secs: default_c72.io_timeout_secs,
            cal72_acal_dcv_wait_secs: default_c72.acal_dcv_wait_secs,
            cal72_acal_all_wait_secs: default_c72.acal_all_wait_secs,
            cal72_drift_limit_ppm_day: default_c72.drift_limit_ppm_per_day,
            cal72_log_dir_text: "cal72_logs".to_string(),
            cal72_active: false,
            cal72_polling_now: false,
            cal72_status_text: "Idle — configure 3458A addresses and click Start Session".into(),
            cal72_last_cycle_utc: None,
            cal72_next_due_utc: None,
            cal72_setup_open: true,
            cal72_show_temp_decoupled: true,
            cal72_show_sn18a_cone: false,
            cal72_plot_x_days: true,
            cal72_show_tempco_scatter: false,
            cal72_noise_submode: 0,
            cal72_table_subtab: 0,
            cal72_highlight_row: None,
            cal72_scroll_to_highlight: false,
            cal72_focus_annotation_row: None,
            cal72_selected_slot_idx: 0,
            cal72_import_slot_idx: 0,
            cal72_import_format: ExternalLogFormat::AutoDetect,
            cal72_import_path_text: String::new(),
            cal72_import_merge: true,
            cal72_stack_per_unit_cards: false,
            cal72_analyzer_subtab: 0,
            cal72_analyzer_spec: AnalysisWindowSpec::default(),
            cal72_custom_start_days: 0.0,
            cal72_custom_end_days: 10.0,
            cal72_y_scale_preset: None,
            cal72_custom_y_enabled: false,
            cal72_custom_y_min: -2.0,
            cal72_custom_y_max: 2.0,
            cal72_custom_x_enabled: false,
            cal72_custom_x_min: 0.0,
            cal72_custom_x_max: 10.0,
            cal72_plot_bounds_nonce: 0,
            cal72_pointer_over_plot: false,
            cal72_bottom_right_chart: 0,
            cal72_monitor_constant_key: "CAL72".to_string(),
            cal72_const_search_filter: String::new(),
            cal72_const_populated_only: false,
            cal72_file_browser_open: false,
            cal72_browser_dir: pandora_transport::exe_base_dir(),
            cal72_thp_sensor: default_c72.thp_sensor.clone(),
            cal72_recent_readings_count: 5,
            cal72_recent_table_open: true,
            cal72_recent_unit_filter: None,
            cal72_epoch_origin_utc: None,
            cal72_epoch_input_text: String::new(),
            cal72_deep_cache: None,
            left_panel_collapsed: false,
            options_drawer_open: false,
            lab_config_ui: crate::panels::lab_config::LabConfigUiState::default(),
            novice_mode: false,
            web_security,
            web_server_user_opt_in: false,
            cli_web_ephemeral: false,
            shared_web: Arc::new(RwLock::new(SharedWebSnapshot::new(flavor, start_in_sim))),
            web_server_handle: None,
            web_last_error: None,
            transport_hub: pandora_transport::TransportHub::new(),
            settings_load_failure: None,
            settings_overwrite_confirmed: false,
            ui_event_rx: None,
            config_modal_open: false,
            web_server_not_running_modal_open: false,
            config_new_pin_input: String::new(),
            config_reveal_pin_input: false,
            config_status_banner: None,
            config_bundle_modal_open: false,
            config_bundle_is_import: false,
            config_bundle_path_text: flavor.default_bundle_filename().to_string(),
            about_modal_open: false,
            update_check_state: Arc::new(Mutex::new(UpdateUiState::Idle)),
            wiring_guide_modal_open: false,
            wiring_guide_tab: 0,
            help_reference: crate::panels::help_reference::HelpReferenceState::default(),
            service_3458a: crate::panels::service_3458a::Service3458aState::default(),
            datalogger_3458a: crate::panels::datalogger_3458a::Datalogger3458aState::default(),
            detected_lan_ip,
            service_web_bind_text: flavor.default_lan_bind().to_string(),
            service_working_dir_text: exe_dir.display().to_string(),
            service_config_path_text: default_svc_cfg.display().to_string(),
            service_auto_start_boot: true,
            service_allow_uac_elevation: true,
            service_linux_user_mode: !cfg!(windows),
            service_linux_user_text: cur_user,
            service_cached_state: OsServiceState::Unknown("Not queried yet".into()),
            service_status_message:
                "Click 'Refresh Status' or 'Install' to configure background OS service.".into(),
            service_status_queried_once: false,
            service_op_in_flight: false,
            service_op_rx: None,
            service_preview_tab: 0,
            block_diagram: BlockDiagramState::default(),
            driver_registry: pandora_instruments::ial::DriverRegistry::with_builtin_drivers(),
            evaluation_profile: pandora_core::EvaluationProfile::default(),
            last_recalc_summary: None,
            service_linearity_ws: CalCheckAndLinearityWorkspace::default(),
            deep_cal_analyzer: crate::panels::cal_deep_analyzer_ui::CalDeepAnalyzerPanel::default(),
            ac_flatness_ws: AcFlatnessPanel::default(),
            wbv_test_ws: AcFlatnessPanel::new_wbv(),
            screenshot_tour: None,
            last_central_panel_rect: None,
            last_inner_split_bottom_rect: None,
            last_bezel_heights: None,
            last_modal_rects: BTreeMap::new(),
        }
    }

    pub fn sync_block_diagram(&mut self, force: bool) {
        let cal_ser = self.calibrator_state.as_ref().map(|c| c.serial.as_str());
        let ac_ser = self.meter_5790a_state.as_ref().map(|m| m.serial.as_str());
        let mil_active = self.config.has_dcc_bridge()
            || self.mil6010b_running
            || !self.mil6010b_samples.is_empty();
        self.block_diagram.sync_from_config(
            &self.config,
            cal_ser,
            self.config.has_ac_transfer_standard(),
            ac_ser,
            mil_active,
            force,
        );
    }

    /// Propagates Block Diagram edits (manual port wiring, instrument enable/disable, type/role,
    /// rename, serial number) back into `Bench Connection` (`self.config`) and
    /// `Calibration Parameters` (enabled test functions & `EvaluationProfile`) so all three
    /// workspaces remain continuously synchronized without any manual sync button.
    pub fn propagate_diagram_to_bench_and_params(&mut self) {
        // 1. Sync IAL bench_setup & footprint_inventory directly as the single source of truth.
        let had_dcc_before = self.config.has_dcc_bridge();
        self.config.bench_setup = Some(self.block_diagram.bench_setup.clone());
        self.config.footprint_inventory = Some(self.block_diagram.inventory.clone());

        let has_ac_transfer = self.config.has_ac_transfer_standard();
        self.config.meter_5790a_endpoint =
            (has_ac_transfer || self.config.use_5790a_for_acv || self.config.use_5790a_for_aci)
                .then(|| self.meter_5790a_form.to_endpoint());

        let has_dcc = self.config.has_dcc_bridge();
        self.config.mil6010b_endpoint = has_dcc.then(|| self.mil6010b_ep_form.to_endpoint());
        if has_dcc && !had_dcc_before {
            pandora_core::protocol::backfill_ohm_dcc_points(
                &mut self.config.custom_points,
                self.config.calibrator_family.is_datron(),
            );
        }

        // 1b. Dual-source DCC bridge: if a DCC bridge is active and a secondary resistance-sourcing
        // IAL calibrator (preferring `MeasurementReference` / `Standard` role, including a second
        // instance of the same model on a distinct address) is enabled in the bench setup, bind it
        // automatically to `mil6010b_rs_source` with its resolved endpoint, driver ID, and footprint.
        if has_dcc {
            let resolve_ep = |raw: Option<&str>| -> pandora_transport::EndpointConfig {
                let base = self.config.calibrator_endpoint.clone();
                let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
                    return base;
                };
                if s.eq_ignore_ascii_case("sim") || s.eq_ignore_ascii_case("simulated") {
                    return pandora_transport::EndpointConfig::Simulated {
                        profile: "5720a".to_string(),
                        pad: 5,
                    };
                }
                if let Ok(pad) = s.parse::<u8>() {
                    return match base {
                        pandora_transport::EndpointConfig::PrologixEthernet {
                            host,
                            port,
                            sad,
                            ..
                        } => pandora_transport::EndpointConfig::PrologixEthernet {
                            host,
                            port,
                            pad,
                            sad,
                        },
                        pandora_transport::EndpointConfig::PrologixUsb {
                            port_name,
                            baud_rate,
                            sad,
                            ..
                        } => pandora_transport::EndpointConfig::PrologixUsb {
                            port_name,
                            baud_rate,
                            pad,
                            sad,
                        },
                        pandora_transport::EndpointConfig::Vxi11Lan {
                            host,
                            interface,
                            sad,
                            ..
                        } => pandora_transport::EndpointConfig::Vxi11Lan {
                            host,
                            interface,
                            pad,
                            sad,
                        },
                        pandora_transport::EndpointConfig::Visa { .. } => {
                            pandora_transport::EndpointConfig::Visa {
                                resource: format!("GPIB0::{pad}::INSTR"),
                            }
                        }
                        other => other,
                    };
                }
                let up = s.to_ascii_uppercase();
                if up.starts_with("GPIB") || up.starts_with("TCPIP") || up.starts_with("ASRL") {
                    return pandora_transport::EndpointConfig::Visa {
                        resource: s.to_string(),
                    };
                }
                base
            };

            let primary_dut_fp = self
                .block_diagram
                .bench_setup
                .active_instances_by_role(pandora_instruments::ial::InstrumentType::Dut)
                .into_iter()
                .next()
                .map(|i| i.footprint_id.clone());

            let active_calibrators: Vec<_> = self
                .block_diagram
                .bench_setup
                .active_instances()
                .into_iter()
                .filter(|inst| primary_dut_fp.as_ref() != Some(&inst.footprint_id))
                .filter_map(|inst| {
                    let fp = self.block_diagram.inventory.get(&inst.footprint_id)?;
                    if fp.family != pandora_instruments::ial::InstrumentFamily::Calibrator {
                        return None;
                    }
                    let fam =
                        pandora_core::protocol::calibrator_family_for_driver_id(&fp.driver_id)?;
                    if fam.is_dcv_only() || fam.is_ac_only() {
                        return None;
                    }
                    Some((inst, fp, fam))
                })
                .collect();

            // Prefer an instrument explicitly assigned `MeasurementReference` or `Standard` role.
            let chosen = active_calibrators
                .iter()
                .find(|(inst, _, _)| {
                    matches!(
                        inst.instrument_type,
                        pandora_instruments::ial::InstrumentType::MeasurementReference
                            | pandora_instruments::ial::InstrumentType::Standard
                    )
                })
                .or_else(|| active_calibrators.first());

            self.config.mil6010b_rs_source =
                chosen.map(
                    |(inst, fp, fam)| pandora_core::protocol::Mil6010bRsSourceConfig {
                        enabled: true,
                        family: *fam,
                        endpoint: resolve_ep(inst.endpoint_override.as_deref()),
                        label: fp.display_tag.clone(),
                        driver_id: fp.driver_id.clone(),
                        footprint_id: Some(fp.footprint_id.as_str().to_string()),
                    },
                );
        } else {
            self.config.mil6010b_rs_source = None;
        }

        // 2. Propagate valid wired connections to enabled test functions in Calibration Parameters.
        let tests = self
            .block_diagram
            .derive_enabled_tests(self.config.calibrator_family);
        self.fn_dcv = tests.dcv;
        self.fn_acv = tests.acv;
        self.fn_dci = tests.dci;
        self.fn_aci = tests.aci;
        self.fn_ohm = tests.ohm_4w;
        self.fn_ohm_2w = tests.ohm_2w;
        self.fn_ohm_dcc = tests.ohm_dcc;

        // 3. Refresh EvaluationProfile & RunConfiguration IAL context immediately.
        self.sync_evaluation_profile_from_bench();
        self.config.bench_setup = Some(self.block_diagram.bench_setup.clone());
        self.config.footprint_inventory = Some(self.block_diagram.inventory.clone());
        self.config.evaluation_profile = Some(self.evaluation_profile.clone());
    }

    /// Synchronizes `evaluation_profile.footprint_profiles` so every active non-interconnect
    /// instrument in `block_diagram.bench_setup` has a valid `FootprintSpecProfile` while
    /// preserving any existing operator selections, attached certificates, and point overrides.
    pub fn sync_evaluation_profile_from_bench(&mut self) {
        use pandora_core::live_eval::{FootprintSpecProfile, FootprintSpecSelection};
        use pandora_instruments::ial::{InstrumentFamily, InstrumentType};

        for inst in self.block_diagram.bench_setup.active_instances() {
            if inst.instrument_type == InstrumentType::Auxiliary {
                continue;
            }
            let Some(fp) = self.block_diagram.inventory.get(&inst.footprint_id) else {
                continue;
            };
            if matches!(
                fp.family,
                InstrumentFamily::Interconnect | InstrumentFamily::Interface
            ) {
                continue;
            }
            let supported = crate::panels::cal_specs::supported_intervals_for_driver(
                &self.driver_registry,
                &fp.driver_id,
            );
            let preferred_iv = match inst.instrument_type {
                InstrumentType::Dut => self.config.cal_spec_interval,
                _ => self.config.ref_spec_interval,
            };
            let resolved_iv = if supported.iter().any(|(iv, _)| *iv == preferred_iv) {
                preferred_iv
            } else {
                supported
                    .iter()
                    .find(|(iv, _)| *iv == pandora_core::manual_specs::CalInterval::Year1)
                    .or_else(|| supported.first())
                    .map(|(iv, _)| *iv)
                    .unwrap_or(pandora_core::manual_specs::CalInterval::Year1)
            };

            let entry = self
                .evaluation_profile
                .footprint_profiles
                .entry(inst.footprint_id.clone())
                .or_insert_with(|| {
                    let mut p = FootprintSpecProfile::published(
                        inst.footprint_id.clone(),
                        fp.driver_id.clone(),
                        resolved_iv,
                    );
                    if fp.driver_id == "hp_3458a" {
                        p.meter_3458a_tier = Some(self.config.meter_ref_tier);
                    }
                    p
                });

            // Keep driver_id aligned if footprint metadata changed.
            if entry.driver_id != fp.driver_id {
                entry.driver_id = fp.driver_id.clone();
            }
            // Clamp published interval if the driver no longer supports it.
            if let FootprintSpecSelection::PublishedInterval(cur_iv) = entry.selection {
                if !supported.iter().any(|(iv, _)| *iv == cur_iv) {
                    entry.selection = FootprintSpecSelection::PublishedInterval(resolved_iv);
                }
            }
        }
    }

    /// Synchronizes the active 0.8.x IAL bench setup, footprint inventory, and evaluation profile
    /// onto `self.config` so `EngineWorker` campaigns and PDF/CSV/JSON reports carry live context.
    pub fn sync_ial_context_to_config(&mut self) {
        self.sync_block_diagram(false);
        self.sync_evaluation_profile_from_bench();
        self.config.bench_setup = Some(self.block_diagram.bench_setup.clone());
        self.config.footprint_inventory = Some(self.block_diagram.inventory.clone());
        self.config.evaluation_profile = Some(self.evaluation_profile.clone());
    }

    /// Runs global live post-capture uncertainty recalculation across Main Results (and Plots),
    /// DUT AC Flatness, WBV Test, and Linearity sweeps using `self.evaluation_profile`,
    /// preserving all per-point user overrides.
    pub fn recalculate_all_results(&mut self) -> pandora_core::RecalculationSummary {
        self.evaluation_profile.evaluated_at_utc = Utc::now();
        let mut summary = pandora_core::recalculate_all(
            &mut self.completed_results,
            &mut self.ac_flatness_ws.records,
            &mut self.service_linearity_ws.linearity.records,
            &self.evaluation_profile,
        );
        let wbv_summary = pandora_core::recalculate_all(
            &mut [],
            &mut self.wbv_test_ws.records,
            &mut [],
            &self.evaluation_profile,
        );
        summary.ac_flatness_points_updated += wbv_summary.ac_flatness_points_updated;
        summary.preserved_user_overrides += wbv_summary.preserved_user_overrides;

        // Refresh AC Flatness / WBV / Linearity chart bounds and web snapshot if active.
        if summary.ac_flatness_points_updated > 0 {
            self.ac_flatness_ws.reset_bounds_nonce =
                self.ac_flatness_ws.reset_bounds_nonce.wrapping_add(1);
            self.wbv_test_ws.reset_bounds_nonce =
                self.wbv_test_ws.reset_bounds_nonce.wrapping_add(1);
        }
        if summary.linearity_points_updated > 0 {
            self.service_linearity_ws.linearity.reset_bounds_nonce = self
                .service_linearity_ws
                .linearity
                .reset_bounds_nonce
                .wrapping_add(1);
        }
        if let Ok(mut g) = self.shared_web.write() {
            if summary.main_points_updated > 0 {
                g.completed_results = self.completed_results.clone();
            }
            if summary.ac_flatness_points_updated > 0 {
                g.ac_flatness_records = self.ac_flatness_ws.records.clone();
                g.wbv_records = self.wbv_test_ws.records.clone();
            }
            if summary.linearity_points_updated > 0 {
                g.linearity_records = self.service_linearity_ws.linearity.records.clone();
            }
        }
        self.last_recalc_summary = Some(summary.clone());
        summary
    }

    pub fn apply_block_diagram_connection_gate(&mut self, group: pandora_core::WiringGroup) {
        let cal_ser = self.calibrator_state.as_ref().map(|c| c.serial.as_str());
        let ac_ser = self.meter_5790a_state.as_ref().map(|m| m.serial.as_str());
        let mil_active = self.mil6010b_running || !self.mil6010b_samples.is_empty();
        self.block_diagram.apply_connection_gate(
            &self.config,
            cal_ser,
            self.config.has_ac_transfer_standard(),
            ac_ser,
            mil_active,
            group,
        );
    }

    pub fn trigger_update_check(&mut self, ctx: &egui::Context) {
        self.about_modal_open = true;
        crate::updater::spawn_update_check(
            self.flavor,
            Arc::clone(&self.update_check_state),
            ctx.clone(),
        );
    }

    pub fn jump_to_cal72_table_sample(&mut self, slot_idx: usize, sample_idx: usize) {
        if self.cal72_slots.is_empty() {
            return;
        }
        let clamped_slot = slot_idx.min(self.cal72_slots.len() - 1);
        let max_sample = self.cal72_slots[clamped_slot]
            .samples
            .len()
            .saturating_sub(1);
        let clamped_sample = sample_idx.min(max_sample);
        self.cal72_selected_slot_idx = clamped_slot;
        self.cal72_table_subtab = 2; // 3. Findings & CSV Log
        self.drift_subview = DriftLabSubView::TempcoAndTables;
        self.cal72_highlight_row = Some((clamped_slot, clamped_sample));
        self.cal72_scroll_to_highlight = true;
    }

    pub fn jump_to_cal72_annotate_sample(&mut self, slot_idx: usize, sample_idx: usize) {
        self.jump_to_cal72_table_sample(slot_idx, sample_idx);
        if let Some((sl, si)) = self.cal72_highlight_row {
            self.cal72_focus_annotation_row = Some((sl, si));
        }
    }

    pub fn set_cal72_sample_annotation(
        &mut self,
        slot_idx: usize,
        sample_idx: usize,
        raw_text: String,
    ) {
        let cleaned = {
            let t = raw_text.trim();
            (!t.is_empty()).then(|| t.to_string())
        };
        let Some(slot) = self.cal72_slots.get_mut(slot_idx) else {
            return;
        };
        let Some(sample) = slot.samples.get_mut(sample_idx) else {
            return;
        };
        if sample.annotation == cleaned {
            return;
        }
        sample.annotation = cleaned.clone();
        let slot_id = slot.slot_id.clone();
        let _ = self
            .channels
            .cmd_tx
            .send(EngineCommand::SetCal72SampleAnnotation {
                slot_id,
                sample_index: sample_idx,
                annotation: cleaned,
            });
    }

    /// Non-destructively captures the UTC timestamp of `sample_idx` (advancing past any `FAULT`
    /// placeholder row to the nearest valid sample) on `slot_idx` and applies it as the unified
    /// global Epoch / Origin across **all** meter slots.
    pub fn set_cal72_epoch_origin(&mut self, slot_idx: usize, sample_idx: usize) {
        let Some(slot) = self.cal72_slots.get(slot_idx) else {
            return;
        };
        if slot.samples.is_empty() {
            return;
        }
        let clamped_idx = sample_idx.min(slot.samples.len() - 1);
        let resolved_idx = if slot.samples[clamped_idx].has_valid_cal72() {
            Some(clamped_idx)
        } else {
            slot.samples[clamped_idx..]
                .iter()
                .position(|s| s.has_valid_cal72())
                .map(|rel| clamped_idx + rel)
        };
        let Some(valid_idx) = resolved_idx else {
            self.push_log(
                LogLevel::Warn,
                format!(
                    "{}: Cannot set Epoch / Origin on a FAULT-only tail with no valid measurement samples",
                    slot.label
                ),
            );
            return;
        };
        let epoch_utc = slot.samples[valid_idx].timestamp_utc;
        let slot_label = slot.label.clone();
        self.set_cal72_epoch_origin_utc(epoch_utc, Some((slot_label, valid_idx)));
    }

    /// Non-destructively applies a shared UTC timestamp (`epoch_utc`) as the unified Epoch / Origin
    /// across **all** loaded 3458A meter slots, re-anchoring every slot to its earliest valid
    /// (non-FAULT) sample at or after `epoch_utc`.
    pub fn set_cal72_epoch_origin_utc(
        &mut self,
        epoch_utc: DateTime<Utc>,
        source: Option<(String, usize)>,
    ) {
        let limit = self.cal72_drift_limit_ppm_day.clamp(0.005, 50.0);
        let ts_str = epoch_utc.format("%Y-%m-%d %H:%M:%S UTC").to_string();
        self.cal72_epoch_origin_utc = Some(epoch_utc);
        self.cal72_epoch_input_text = ts_str.clone();
        let mut synced_slots = 0usize;
        let mut total_eff_samples = 0usize;
        for slot in &mut self.cal72_slots {
            slot.epoch_origin_utc = Some(epoch_utc);
            slot.refresh_sample_caches();
            let eff_len = slot.epoch_samples().len();
            if !slot.samples.is_empty() {
                synced_slots += 1;
                total_eff_samples += eff_len;
            }
            slot.analysis = analyze_slot_with_limit(&slot.slot_id, slot.epoch_samples(), limit);
        }
        self.cal72_deep_cache = None;
        self.reset_plot_zoom();
        match source {
            Some((slot_label, valid_idx)) => {
                self.push_log(
                    LogLevel::Info,
                    format!(
                        "Set unified Epoch / Origin to {ts_str} (from {slot_label} Sample #{}) — synchronized {synced_slots} meter(s), {total_eff_samples} samples from t = 0",
                        valid_idx + 1
                    ),
                );
            }
            None => {
                self.push_log(
                    LogLevel::Info,
                    format!(
                        "Set unified Epoch / Origin to {ts_str} — synchronized {synced_slots} meter(s), {total_eff_samples} samples from t = 0"
                    ),
                );
            }
        }
    }

    /// Restores the shared Epoch / Origin back to each meter's original first recorded sample
    /// (`index 0`) across **all** slots in lockstep.
    pub fn reset_cal72_epoch_origin(&mut self, _slot_idx: Option<usize>) {
        let limit = self.cal72_drift_limit_ppm_day.clamp(0.005, 50.0);
        let had_global = self.cal72_epoch_origin_utc.take().is_some();
        self.cal72_epoch_input_text.clear();
        let mut reset_labels: Vec<String> = Vec::new();
        for slot in &mut self.cal72_slots {
            if slot.epoch_origin_utc.is_some() || slot.epoch_origin_idx.is_some() {
                slot.epoch_origin_utc = None;
                slot.epoch_origin_idx = None;
                slot.refresh_sample_caches();
                slot.analysis = analyze_slot_with_limit(&slot.slot_id, &slot.samples, limit);
                reset_labels.push(slot.label.clone());
            }
        }
        if had_global || !reset_labels.is_empty() {
            self.cal72_deep_cache = None;
            self.reset_plot_zoom();
            self.push_log(
                LogLevel::Info,
                format!(
                    "Reset unified Epoch / Origin to session start for: {}",
                    if reset_labels.is_empty() {
                        "all meters".to_string()
                    } else {
                        reset_labels.join(", ")
                    }
                ),
            );
        }
    }

    pub fn poll_service_op_results(&mut self) {
        let result = match self.service_op_rx.as_ref() {
            Some(rx) => match rx.try_recv() {
                Ok(res) => Some(Some(res)),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(None),
            },
            None => None,
        };
        if let Some(maybe_res) = result {
            self.service_op_rx = None;
            self.service_op_in_flight = false;
            if let Some(res) = maybe_res {
                self.service_cached_state = res.state;
                self.service_status_message = res.message;
                if let Some((lvl, msg)) = res.log_entry {
                    self.push_log(lvl, msg);
                }
            }
        }
    }

    pub fn execute_start_fresh_session(&mut self, start_immediately: bool) {
        match self.flavor {
            AppFlavor::Study3458a => {
                let cfg = self.build_cal72_config();
                self.cal72_deep_cache = None;
                for s in &mut self.cal72_slots {
                    s.confirm_reset_armed = false;
                }
                self.drift_subview = DriftLabSubView::StackedMonitor;
                self.persist_local_state();
                // Do not clear in-memory `s.samples` until the engine confirms the CSV archive
                // succeeded via `Cal72SlotUpdated` (prevents silent data loss if a CSV is locked!).
                let _ = self
                    .channels
                    .cmd_tx
                    .send(EngineCommand::ArchiveAndResetAllCal72 {
                        config: cfg,
                        start_immediately,
                    });
            }
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                if self.phase_status.3 {
                    self.channels.trigger_emergency_standby();
                }
                if !self.completed_results.is_empty() {
                    self.sync_config_from_forms();
                    self.sync_ial_context_to_config();
                    let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
                    let arch_dir = self.config.output_dir.join(format!("archive_{ts}"));
                    let _ = std::fs::create_dir_all(&arch_dir);
                    let bin = self.flavor.bin_name();
                    let csv_path = arch_dir.join(format!("{bin}_archived_{ts}.csv"));
                    let json_path = arch_dir.join(format!("{bin}_archived_{ts}.json"));
                    let _ = self.channels.cmd_tx.send(EngineCommand::ExportCsvJson {
                        results: self.completed_results.clone(),
                        csv_path,
                        json_path,
                        config: Some(self.config.clone()),
                    });
                }
                self.clear_all_data_results();
                self.pending_gate = None;
                self.settling_countdown = None;
                self.phase_status = (None, "Fresh session ready".into(), 0.0, false);
                {
                    let mut g = self.shared_web.write().unwrap_or_else(|e| e.into_inner());
                    g.completed_results.clear();
                    g.pending_gate = None;
                    g.settling_countdown = None;
                    g.phase_status = self.phase_status.clone();
                }
                self.push_log(
                    LogLevel::Info,
                    format!(
                        "Archived prior run points and started a fresh {} session.",
                        self.flavor.display_name()
                    ),
                );
            }
        }
    }

    pub fn open_deep_analyzer(&mut self, slot_idx: usize) {
        if slot_idx < self.cal72_slots.len() {
            self.top_area = TopFunctionalArea::DriftLab;
            self.cal72_selected_slot_idx = slot_idx;
            self.drift_subview = DriftLabSubView::UnitAnalyzer(slot_idx);
            self.reset_analyzer_window_for_slot(slot_idx);
        }
    }

    pub fn open_import_modal_for_format(&mut self, format: ExternalLogFormat) {
        self.top_area = TopFunctionalArea::DriftLab;
        self.cal72_import_format = format;
        self.cal72_file_browser_open = true;
    }

    pub fn save_import_format_template(&mut self, format: ExternalLogFormat) {
        let (filename, body) = generate_example_log_template(format);
        let base_dir = PathBuf::from(self.cal72_log_dir_text.trim());
        let dir = if !base_dir.as_os_str().is_empty() && std::fs::create_dir_all(&base_dir).is_ok()
        {
            base_dir
        } else {
            std::env::temp_dir()
        };
        let target = dir.join(filename);
        match std::fs::write(&target, body.as_bytes()) {
            Ok(()) => {
                let msg = format!(
                    "Saved {} import template -> {}",
                    format.menu_label(),
                    target.display()
                );
                self.cal72_status_text = msg.clone();
                self.push_log(LogLevel::Success, msg);
            }
            Err(e) => {
                let msg = format!("Could not write template {}: {e}", target.display());
                self.push_log(LogLevel::Error, msg);
            }
        }
    }

    pub fn recompute_all_slot_verdicts(&mut self) {
        let limit = self.cal72_drift_limit_ppm_day.clamp(0.005, 50.0);
        self.cal72_analyzer_spec.drift_limit_ppm_per_day = limit;
        self.cal72_deep_cache = None;
        for s in &mut self.cal72_slots {
            let analysis = analyze_slot_with_limit(&s.slot_id, s.epoch_samples(), limit);
            s.analysis = analysis;
        }
    }

    pub fn reset_plot_zoom(&mut self) {
        self.cal72_y_scale_preset = None;
        self.cal72_custom_y_enabled = false;
        self.cal72_custom_x_enabled = false;
        self.cal72_plot_bounds_nonce = self.cal72_plot_bounds_nonce.wrapping_add(1);
    }

    pub fn reset_analyzer_window_for_slot(&mut self, slot_idx: usize) {
        let span_days = self
            .cal72_slots
            .get(slot_idx)
            .and_then(|s| s.samples.last().map(|p| (p.elapsed_hours / 24.0).max(0.1)))
            .unwrap_or(10.0);
        self.cal72_custom_start_days = 0.0;
        self.cal72_custom_end_days = span_days;
        self.cal72_custom_x_min = 0.0;
        self.cal72_custom_x_max = span_days;
        self.cal72_analyzer_spec.mode = AnalysisWindowMode::FullSession;
        self.cal72_analyzer_spec.iso_target_temp_c = None;
        self.cal72_analyzer_spec.reference_temp_c = None;
        self.cal72_analyzer_spec.drift_limit_ppm_per_day = self.cal72_drift_limit_ppm_day;
        self.reset_plot_zoom();
        self.cal72_deep_cache = None;
    }

    pub fn get_or_compute_deep_analysis(&mut self, slot_idx: usize) -> DeepSlotAnalysis {
        let (cnt, last_ms, epoch_idx, epoch_utc_ms) = self
            .cal72_slots
            .get(slot_idx)
            .map(|s| {
                (
                    s.samples.len(),
                    s.samples
                        .last()
                        .map(|p| p.timestamp_utc.timestamp_millis())
                        .unwrap_or(0),
                    s.effective_epoch_idx(),
                    s.epoch_origin_utc.map(|t| t.timestamp_millis()),
                )
            })
            .unwrap_or((0, 0, 0, None));
        let key = (
            slot_idx,
            cnt,
            last_ms,
            epoch_idx,
            epoch_utc_ms,
            self.cal72_analyzer_spec.clone(),
        );
        if let Some((ref cached_k, ref cached_val)) = self.cal72_deep_cache {
            if cached_k == &key {
                return cached_val.clone();
            }
        }
        let computed = compute_deep_for_slot(self, slot_idx);
        self.cal72_deep_cache = Some((key, computed.clone()));
        computed
    }

    pub fn build_cal72_config(&self) -> Cal72MonitorConfig {
        Cal72MonitorConfig {
            slots: self
                .cal72_slots
                .iter()
                .map(|s| Cal72SlotConfig {
                    slot_id: s.slot_id.clone(),
                    label: s.label.clone(),
                    enabled: s.enabled,
                    endpoint: s.ep_form.to_endpoint(),
                    csv_override: None,
                    blank_display: s.blank_display,
                    keep_display_name: s.keep_display_name,
                })
                .collect(),
            poll_mode: self.cal72_poll_mode,
            interval_minutes: self.cal72_interval_minutes.max(1),
            sim_accelerated_secs: self.cal72_sim_accel_secs,
            run_noise_probe: self.cal72_run_noise_probe,
            noise_nplc: self.cal72_noise_nplc,
            noise_samples: self.cal72_noise_samples.clamp(3, 200),
            run_aperture_linearity_probe: self.cal72_run_aperture_probe,
            log_dir: pandora_transport::resolve_app_path(std::path::Path::new(
                self.cal72_log_dir_text.trim(),
            )),
            auto_resume_on_launch: self.cal72_auto_resume_on_launch,
            io_timeout_secs: self.cal72_io_timeout_secs.clamp(2, 4_294_967),
            acal_dcv_wait_secs: self.cal72_acal_dcv_wait_secs.clamp(10, 1800),
            acal_all_wait_secs: self.cal72_acal_all_wait_secs.clamp(30, 3600),
            drift_limit_ppm_per_day: self.cal72_drift_limit_ppm_day.clamp(0.005, 50.0),
            save_all_253_constants: Cal72MonitorConfig::save_all_253_default(),
            thp_sensor: self.cal72_thp_sensor.clone(),
            lab_config: self.config.lab_config.clone(),
        }
    }

    /// Keeps legacy `env_sensor`, `cal72_thp_sensor`, `ambient_temp_c`, and `user_tags.thp_sensor`
    /// synchronized with the unified `self.config.lab_config` (`pandora-environmentals`).
    pub fn sync_legacy_env_from_lab_config(&mut self) {
        let legacy_thp = self.config.lab_config.sensors.to_legacy_thp_config();
        self.config.env_sensor.enabled = legacy_thp.enabled;
        self.config.env_sensor.host = legacy_thp.host.clone();
        self.config.env_sensor.port = legacy_thp.port;
        self.cal72_thp_sensor = legacy_thp;
        if let Some(t) = self.config.lab_config.sensors.manual_fallback.temp_c {
            if (15.0..=35.0).contains(&t) {
                self.config.ambient_temp_c = t;
            }
        }
        if !self
            .config
            .lab_config
            .sensors
            .combined
            .sensor_tag
            .trim()
            .is_empty()
        {
            self.config.user_tags.thp_sensor =
                self.config.lab_config.sensors.combined.sensor_tag.clone();
        }
    }

    pub fn web_running_bind(&self) -> Option<String> {
        self.web_server_handle
            .as_ref()
            .map(|h| h.bound_addr.clone())
    }

    pub fn start_or_restart_web_server(&mut self) {
        if let Some(mut existing) = self.web_server_handle.take() {
            existing.stop();
        }
        self.sync_shared_web_security();
        let bind = if self.web_security.bind_addr.trim().is_empty() {
            self.flavor.default_web_bind().to_string()
        } else {
            self.web_security.bind_addr.trim().to_string()
        };
        match spawn_web_server_with_port_fallback(
            &bind,
            self.shared_web.clone(),
            self.channels.clone(),
        ) {
            Ok((handle, fallback_note)) => {
                let addr = handle.bound_addr.clone();
                self.web_server_handle = Some(handle);
                self.web_last_error = None;
                if let Some(note) = fallback_note {
                    self.push_log(LogLevel::Info, note);
                }
                self.push_log(
                    LogLevel::Success,
                    format!("Embedded Web UI listening on http://{addr}"),
                );
            }
            Err(e) => {
                self.web_last_error = Some(e.clone());
                self.push_log(LogLevel::Error, e);
            }
        }
    }

    pub fn stop_web_server(&mut self) {
        if let Some(mut existing) = self.web_server_handle.take() {
            let addr = existing.bound_addr.clone();
            existing.stop();
            self.web_last_error = None;
            self.push_log(LogLevel::Info, format!("Stopped embedded Web UI ({addr})"));
        }
    }

    pub fn build_snapshot_for_store(&mut self) -> LastSessionSnapshot {
        self.sync_config_from_forms();
        if self.config.lab_config.sensors.topology
            == pandora_environmentals::SensorTopology::Disabled
            && self.config.env_sensor.enabled
        {
            let legacy = pandora_environmentals::ThpSensorConfig {
                enabled: true,
                host: self.config.env_sensor.host.clone(),
                port: self.config.env_sensor.port,
                timeout_ms: 1500,
            };
            self.config
                .lab_config
                .sensors
                .apply_legacy_thp_config(&legacy, Some(&self.config.user_tags.thp_sensor));
        }
        LastSessionSnapshot {
            dark_theme: self.theme_mode == ThemeMode::Dark,
            display_theme: self.display_theme,
            start_fullscreen: self.start_fullscreen,
            ui_zoom: self.ui_zoom,
            ui_font_family: self.ui_font_family,
            ui_font_size: self.ui_font_size,
            button_affordance: self.button_affordance,
            monochrome_verdicts: self.monochrome_verdicts,
            raw_scientific_readout: self.raw_scientific_readout,
            graph_time_axis_mode: self.graph_time_axis_mode,
            left_panel_collapsed: self.left_panel_collapsed,
            cal72_recent_readings_count: self.cal72_recent_readings_count.clamp(1, 500),
            cal72_recent_table_open: self.cal72_recent_table_open,
            calibrator: self.cal_ep_form.clone(),
            meter: self.meter_ep_form.clone(),
            reference_dmm_enabled: self.config.has_reference_dmm(),
            meter_5790a: self.meter_5790a_form.clone(),
            ac_transfer_standard_enabled: self.config.has_ac_transfer_standard(),
            mil6010b: self.mil6010b_ep_form.clone(),
            dcc_bridge_enabled: self.config.has_dcc_bridge(),
            mil6010b_config: self.config.mil6010b_config.clone(),
            mil6010b_target_samples: self.mil6010b_target_samples.clamp(1, 5000),
            env_sensor: self.config.env_sensor.clone(),
            lab_config: Some(self.config.lab_config.clone()),
            user_tags: self.config.user_tags.clone(),
            keep_display_name: self.config.keep_display_name.clone(),
            use_5790a_for_acv: self.config.use_5790a_for_acv,
            use_5790a_for_aci: self.config.use_5790a_for_aci,
            meter_5790a_input: self.config.meter_5790a_input,
            meter_5790a_ext_guard: self.config.meter_5790a_ext_guard,
            meter_5790a_hires: self.config.meter_5790a_hires,
            meter_5790a_dfilt_mode: self.config.meter_5790a_dfilt_mode,
            meter_5790a_dfilt_restart: self.config.meter_5790a_dfilt_restart,
            pre_run_5790a_cmds: self.config.pre_run_5790a_cmds.clone(),
            operation_mode: self.config.operation_mode,
            io_timeout_secs: self.config.io_timeout_secs.clamp(1, 4_294_967),
            io_timeout_ms: self.config.io_timeout_ms,
            extended_standards: self.config.extended_standards.clone(),
            artifact_3458a: {
                let mut a = self.config.artifact_3458a.clone();
                // Never persist the HP 3458A calibration security code in plain text on disk.
                a.security_code.clear();
                a
            },
            meter_has_opt002: self.config.meter_has_opt002,
            meter_ref_tier: self.config.meter_ref_tier,
            meter_ocomp_mode: self.config.meter_ocomp_mode,
            meter_ocomp_delay_secs: self.config.meter_ocomp_delay_secs,
            meter_3458a_blank_display: self.config.meter_3458a_blank_display,
            shunt_enabled: self.shunt_enabled,
            shunt_ohms_val: self.shunt_ohms_val,
            artifact_10v_pos: self.config.artifact_10v_pos,
            artifact_10v_neg: self.config.artifact_10v_neg,
            artifact_10k_ohm: self.config.artifact_10k_ohm,
            artifact_1_ohm: self.config.artifact_1_ohm,
            fn_dcv: self.fn_dcv,
            fn_acv: self.fn_acv,
            fn_ohm: self.fn_ohm,
            fn_ohm_2w: self.fn_ohm_2w,
            fn_ohm_dcc: self.fn_ohm_dcc,
            fn_dci: self.fn_dci,
            fn_aci: self.fn_aci,
            nplc: self.config.nplc,
            readings_per_point: self.config.readings_per_point,
            discard_first_readings: self.config.discard_first_readings,
            ambient_temp_c: self.config.ambient_temp_c,
            cal_spec_interval: self.config.cal_spec_interval,
            ref_spec_interval: self.config.ref_spec_interval,
            output_dir_text: self.output_dir_text.clone(),
            cal72_log_dir_text: self.cal72_log_dir_text.clone(),
            cal72_monitor: Some(self.build_cal72_config()),
            service_schedule: self.service_linearity_ws.service.schedule_config.clone(),
            web_security: {
                let mut ws = self.web_security.clone();
                if self.cli_web_ephemeral {
                    ws.enabled = false;
                }
                ws
            },
            web_server_user_opt_in: if self.cli_web_ephemeral {
                false
            } else {
                self.web_server_user_opt_in
            },
            cable_harness: self.config.cable_harness,
            calibrator_family: Some(self.config.calibrator_family),
            datron_opt_20_acv: self.config.datron_opt_20_acv,
            datron_opt_30_hv_1000v: self.config.datron_opt_30_hv_1000v,
            datron_opt_40_current: self.config.datron_opt_40_current,
            datron_opt_50_resistance: self.config.datron_opt_50_resistance,
            datron_opt_60_current_10a: self.config.datron_opt_60_current_10a,
            datron_opt_70_wideband: self.config.datron_opt_70_wideband,
            capture_stage: self.config.capture_stage,
            global_soak_delay_secs: self.config.global_soak_delay_secs,
            primary_dmm: self.config.primary_dmm,
            fluke_5790_model: self.config.fluke_5790_model,
            keithley2002_nplc: self.config.keithley2002_nplc,
            keithley2002_autozero_type: self.config.keithley2002_autozero_type,
            keithley2002_line_sync: self.config.keithley2002_line_sync,
            keithley2002_ocomp: self.config.keithley2002_ocomp,
            keithley2001_nplc: self.config.keithley2001_nplc,
            keithley2001_ocomp: self.config.keithley2001_ocomp,
            keithley2001_preamp_1801: self.config.keithley2001_preamp_1801,
            datron1281_input_terminal: self.config.datron1281_input_terminal,
            datron1281_acv_hires: self.config.datron1281_acv_hires,
            datron1281_acv_coupling: self.config.datron1281_acv_coupling,
            datron1281_acv_filter: self.config.datron1281_acv_filter,
            datron1281_resolution: self.config.datron1281_resolution,
            datron1281_true_ohms: self.config.datron1281_true_ohms,
            datron1281_guard_mode: self.config.datron1281_guard_mode,
            datron1281_selfcorr: self.config.datron1281_selfcorr,
            datron1281_dc_filter: self.config.datron1281_dc_filter,
            datron1271_input_terminal: self.config.datron1271_input_terminal,
            datron1271_acv_hires: self.config.datron1271_acv_hires,
            datron1271_acv_coupling: self.config.datron1271_acv_coupling,
            datron1271_acv_filter: self.config.datron1271_acv_filter,
            datron1271_resolution: self.config.datron1271_resolution,
            datron1271_true_ohms: self.config.datron1271_true_ohms,
            datron1271_guard_mode: self.config.datron1271_guard_mode,
            datron1271_selfcorr: self.config.datron1271_selfcorr,
            datron4950_input_terminal: self.config.datron4950_input_terminal,
            datron4950_acv_hires: self.config.datron4950_acv_hires,
            datron4950_acv_coupling: self.config.datron4950_acv_coupling,
            datron4950_acv_filter: self.config.datron4950_acv_filter,
            datron4950_resolution: self.config.datron4950_resolution,
            datron4950_true_ohms: self.config.datron4950_true_ohms,
            datron4950_shunt_4953: self.config.datron4950_shunt_4953,
            datron4950_guard_mode: self.config.datron4950_guard_mode,
            datron4950_selfcorr: self.config.datron4950_selfcorr,
            fluke8508a_input_terminal: self.config.fluke8508a_input_terminal,
            fluke8508a_acv_hires: self.config.fluke8508a_acv_hires,
            fluke8508a_acv_coupling: self.config.fluke8508a_acv_coupling,
            fluke8508a_acv_filter: self.config.fluke8508a_acv_filter,
            fluke8508a_resolution: self.config.fluke8508a_resolution,
            fluke8508a_true_ohms: self.config.fluke8508a_true_ohms,
            fluke8508a_guard_mode: self.config.fluke8508a_guard_mode,
            keithley2001_preamp_filter: self.config.keithley2001_preamp_filter,
            hp34420a_function: self.config.hp34420a_function,
            hp34420a_nplc: self.config.hp34420a_nplc,
            hp34420a_filter_enabled: self.config.hp34420a_filter_enabled,
            hp34420a_filter_type: self.config.hp34420a_filter_type,
            hp34420a_zero_null_enabled: self.config.hp34420a_zero_null_enabled,
            hp34420a_polarity_reversal: self.config.hp34420a_polarity_reversal,
            keithley182_resolution: self.config.keithley182_resolution,
            keithley182_integration_rate: self.config.keithley182_integration_rate,
            keithley182_analog_filter: self.config.keithley182_analog_filter,
            keithley182_digital_filter: self.config.keithley182_digital_filter,
            keithley182_rel_enabled: self.config.keithley182_rel_enabled,
            keithley182_polarity_reversal: self.config.keithley182_polarity_reversal,
            keithley2182_channel: self.config.keithley2182_channel,
            keithley2182_analog_filter: self.config.keithley2182_analog_filter,
            keithley2182_digital_filter: self.config.keithley2182_digital_filter,
            keithley2182_rel_enabled: self.config.keithley2182_rel_enabled,
            keithley2182_polarity_reversal: self.config.keithley2182_polarity_reversal,
            siglent_sdm3065x_nplc: self.config.siglent_sdm3065x_nplc,
            point_profile: self.config.point_profile,
            custom_points: self.config.custom_points.clone(),
            novice_mode: self.novice_mode,
            selected_adjustment_mode: Some(self.selected_adjustment_mode),
            linearity_sweep: Some(self.service_linearity_ws.linearity.sweep.clone()),
            linearity_defaults_v2: true,
            ac_flatness_sweep: Some(self.ac_flatness_ws.sweep.clone()),
            wbv_test_sweep: Some(self.wbv_test_ws.sweep.clone()),
        }
    }

    /// Pulls any pending Web Console or MCP mutations from `self.shared_web` back into
    /// `Cal5700App`'s live config, form state, sweep panels, and completed results.
    pub fn sync_from_shared_web(&mut self) -> bool {
        struct PendingWebSync {
            run_config: Option<RunConfiguration>,
            ac_flatness: Option<(
                pandora_core::AcFlatnessSweepConfig,
                Vec<pandora_core::AcFlatnessPointRecord>,
                bool,
            )>,
            wbv: Option<(
                pandora_core::AcFlatnessSweepConfig,
                Vec<pandora_core::AcFlatnessPointRecord>,
                bool,
            )>,
            linearity: Option<(
                pandora_core::LinearitySweepConfig,
                Vec<pandora_core::LinearityPointRecord>,
                bool,
            )>,
            completed_results: Option<Vec<RangePointResult>>,
        }

        let pending = {
            let mut g = self.shared_web.write().unwrap_or_else(|e| e.into_inner());
            let run_config = if g.mcp_config_dirty {
                g.mcp_config_dirty = false;
                Some(g.run_config.clone())
            } else {
                None
            };
            let ac_flatness = if g.web_ac_flatness_dirty {
                g.web_ac_flatness_dirty = false;
                Some((
                    g.ac_flatness_config.clone(),
                    g.ac_flatness_records.clone(),
                    g.ac_flatness_running,
                ))
            } else {
                None
            };
            let wbv = if g.web_wbv_dirty {
                g.web_wbv_dirty = false;
                Some((g.wbv_config.clone(), g.wbv_records.clone(), g.wbv_running))
            } else {
                None
            };
            let linearity = if g.web_linearity_dirty {
                g.web_linearity_dirty = false;
                Some((
                    g.linearity_config.clone(),
                    g.linearity_records.clone(),
                    g.linearity_running,
                ))
            } else {
                None
            };
            let completed_results = if g.web_results_dirty {
                g.web_results_dirty = false;
                Some(g.completed_results.clone())
            } else {
                None
            };
            PendingWebSync {
                run_config,
                ac_flatness,
                wbv,
                linearity,
                completed_results,
            }
        };

        let mut changed = false;
        if let Some(mcp_cfg) = pending.run_config {
            self.cal_ep_form = EndpointFormState::from_endpoint(&mcp_cfg.calibrator_endpoint);
            self.meter_ep_form = EndpointFormState::from_endpoint(&mcp_cfg.meter_endpoint);
            self.config.calibrator_family = mcp_cfg.calibrator_family;
            self.config
                .set_reference_dmm_enabled(mcp_cfg.has_reference_dmm());
            if let Some(ref ep5790) = mcp_cfg.meter_5790a_endpoint {
                self.config
                    .set_ac_transfer_standard_enabled(true, Some(ep5790.clone()));
                self.meter_5790a_form = EndpointFormState::from_endpoint(ep5790);
            } else {
                self.config.set_ac_transfer_standard_enabled(false, None);
            }
            self.fn_dcv = mcp_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("DCV"));
            self.fn_acv = mcp_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("ACV"));
            self.fn_ohm = mcp_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("OHM"));
            self.fn_ohm_2w = mcp_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("OHM2W"));
            self.fn_ohm_dcc = mcp_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("OHM-DCC"));
            self.fn_dci = mcp_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("DCI"));
            self.fn_aci = mcp_cfg
                .enabled_functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case("ACI"));
            self.config.user_tags = mcp_cfg.user_tags.clone();
            self.config.keep_display_name = mcp_cfg.keep_display_name.clone();
            self.config.operation_mode = mcp_cfg.operation_mode;
            self.config.perform_adjustment = mcp_cfg.perform_adjustment;
            self.config.adjustments_unlocked = mcp_cfg.adjustments_unlocked;
            self.config.adjustment_dry_run = mcp_cfg.adjustment_dry_run;
            self.config.cal_spec_interval = mcp_cfg.cal_spec_interval;
            self.config.ref_spec_interval = mcp_cfg.ref_spec_interval;
            self.config.meter_has_opt002 = mcp_cfg.meter_has_opt002;
            self.config.meter_ref_tier = mcp_cfg.meter_ref_tier;
            self.config.meter_ocomp_mode = mcp_cfg.meter_ocomp_mode;
            self.config.current_post = mcp_cfg.current_post;
            self.config.datron_opt_20_acv = mcp_cfg.datron_opt_20_acv;
            self.config.datron_opt_30_hv_1000v = mcp_cfg.datron_opt_30_hv_1000v;
            self.config.datron_opt_40_current = mcp_cfg.datron_opt_40_current;
            self.config.datron_opt_50_resistance = mcp_cfg.datron_opt_50_resistance;
            self.config.datron_opt_60_current_10a = mcp_cfg.datron_opt_60_current_10a;
            self.config.datron_opt_70_wideband = mcp_cfg.datron_opt_70_wideband;
            self.config.artifact_10v_pos = mcp_cfg.artifact_10v_pos;
            self.config.artifact_10v_neg = mcp_cfg.artifact_10v_neg;
            self.config.artifact_10k_ohm = mcp_cfg.artifact_10k_ohm;
            self.config.artifact_1_ohm = mcp_cfg.artifact_1_ohm;
            self.config.lab_config = mcp_cfg.lab_config.clone();
            self.lab_config_ui
                .sync_buffers_from_config(&self.config.lab_config);
            self.config.nplc = mcp_cfg.nplc;
            self.config.ac_aperture_secs = mcp_cfg.ac_aperture_secs;
            self.config.readings_per_point = mcp_cfg.readings_per_point;
            self.config.discard_first_readings = mcp_cfg.discard_first_readings;
            self.config.allow_hv_above_100v = mcp_cfg.allow_hv_above_100v;
            self.config.enabled_functions = mcp_cfg.enabled_functions.clone();
            self.config.custom_points = mcp_cfg.custom_points.clone();
            self.config.point_profile = mcp_cfg.point_profile;
            self.config.pre_run_calibrator_cmds = mcp_cfg.pre_run_calibrator_cmds.clone();
            self.config.pre_run_meter_cmds = mcp_cfg.pre_run_meter_cmds.clone();
            self.config.use_5790a_for_acv = mcp_cfg.use_5790a_for_acv;
            self.config.use_5790a_for_aci = mcp_cfg.use_5790a_for_aci;
            self.config.keep_source_alive_5790a = mcp_cfg.keep_source_alive_5790a;
            self.config.fluke_5790_model = mcp_cfg.fluke_5790_model;
            self.config.meter_5790a_input = mcp_cfg.meter_5790a_input;
            self.config.meter_5790a_ext_guard = mcp_cfg.meter_5790a_ext_guard;
            self.config.meter_5790a_hires = mcp_cfg.meter_5790a_hires;
            self.config.meter_5790a_dfilt_mode = mcp_cfg.meter_5790a_dfilt_mode;
            self.config.meter_5790a_dfilt_restart = mcp_cfg.meter_5790a_dfilt_restart;
            self.config.capture_stage = mcp_cfg.capture_stage;
            self.results_stage_as_returned =
                mcp_cfg.capture_stage == pandora_core::protocol::CaptureStageMode::AsReturned;
            self.config.cable_harness = mcp_cfg.cable_harness;
            self.config.custom_ref_uncert_ppm = mcp_cfg.custom_ref_uncert_ppm;
            self.config.global_soak_delay_secs = mcp_cfg.global_soak_delay_secs;
            self.config.samples_to_settle = mcp_cfg.samples_to_settle;
            self.sync_config_from_forms();
            changed = true;
        }
        if let Some((sweep, records, running)) = pending.ac_flatness {
            self.ac_flatness_ws.sweep = sweep;
            self.ac_flatness_ws.records = records;
            self.ac_flatness_ws.running = running;
            self.ac_flatness_ws.sync_link();
            self.ac_flatness_ws.reset_bounds_nonce =
                self.ac_flatness_ws.reset_bounds_nonce.wrapping_add(1);
            changed = true;
        }
        if let Some((sweep, records, running)) = pending.wbv {
            self.wbv_test_ws.sweep = sweep;
            self.wbv_test_ws.records = records;
            self.wbv_test_ws.running = running;
            self.wbv_test_ws.sync_link();
            self.wbv_test_ws.reset_bounds_nonce =
                self.wbv_test_ws.reset_bounds_nonce.wrapping_add(1);
            changed = true;
        }
        if let Some((sweep, records, running)) = pending.linearity {
            self.service_linearity_ws.linearity.sweep = sweep;
            self.service_linearity_ws.linearity.records = records;
            self.service_linearity_ws.linearity.running = running;
            self.service_linearity_ws.linearity.sync_link();
            self.service_linearity_ws.linearity.reset_bounds_nonce = self
                .service_linearity_ws
                .linearity
                .reset_bounds_nonce
                .wrapping_add(1);
            changed = true;
        }
        if let Some(results) = pending.completed_results {
            self.completed_results = results;
            self.run_index_base = self.completed_results.len();
            self.resync_result_selection();
            if let Some(last_idx) = self.completed_results.len().checked_sub(1) {
                if self.selected_result_idx.is_none() {
                    self.selected_result_indices.clear();
                    self.selected_result_indices.insert(last_idx);
                    self.result_selection_anchor = Some(last_idx);
                }
            } else {
                self.selected_result_indices.clear();
                self.result_selection_anchor = None;
                self.selected_result_idx = None;
            }
            changed = true;
        }
        changed
    }

    pub fn sync_shared_web_security(&mut self) {
        self.sync_from_shared_web();
        let snap = self.build_snapshot_for_store();
        self.profiles_store.last_session = Some(snap);
        let mut redacted_store = self.profiles_store.clone();
        if let Some(ref mut ls) = redacted_store.last_session {
            ls.web_security = ls.web_security.redacted_for_export();
            ls.artifact_3458a.security_code.clear();
        }
        let export_json =
            serde_json::to_string_pretty(&redacted_store).unwrap_or_else(|_| "{}".into());
        let c72_cfg = self.build_cal72_config();
        let mut g = self.shared_web.write().unwrap_or_else(|e| e.into_inner());
        g.security = self.web_security.clone();
        g.run_config = self.config.clone();
        g.ac_flatness_config = self.ac_flatness_ws.sweep.clone();
        g.ac_flatness_running = self.ac_flatness_ws.running;
        g.wbv_config = self.wbv_test_ws.sweep.clone();
        g.wbv_running = self.wbv_test_ws.running;
        g.phase_wideband = self.phase_wideband;
        g.linearity_config = self.service_linearity_ws.linearity.sweep.clone();
        g.linearity_running = self.service_linearity_ws.linearity.running;
        g.campaign_paused = self.campaign_paused;
        g.cal72_config = c72_cfg;
        g.graph_time_axis_mode = self.graph_time_axis_mode;
        g.config_export_json = export_json;
        if let Some(ref p) = self.last_cal_backup_path {
            g.last_cal_backup_path = Some(p.clone());
        }
        if let Some(ref p) = self.last_meter_backup_path {
            g.last_meter_backup_path = Some(p.clone());
        }
    }

    pub fn apply_loaded_store(
        &mut self,
        store: UserProfilesStore,
        force_sim: bool,
        reload_engine_cal72: bool,
    ) {
        if let Some(ref snap) = store.last_session {
            self.theme_mode = snap.theme_mode();
            self.display_theme = snap.display_theme;
            self.start_fullscreen = snap.start_fullscreen;
            self.ui_zoom = snap.ui_zoom.clamp(0.75, 2.25);
            self.ui_font_family = snap.ui_font_family;
            self.ui_font_size = snap.ui_font_size.clamp(
                crate::theme::UI_FONT_SIZE_MIN,
                crate::theme::UI_FONT_SIZE_MAX,
            );
            self.button_affordance = snap.button_affordance;
            self.monochrome_verdicts = snap.monochrome_verdicts;
            self.raw_scientific_readout = snap.raw_scientific_readout;
            self.graph_time_axis_mode = snap.graph_time_axis_mode;
            self.left_panel_collapsed = snap.left_panel_collapsed;
            self.cal72_recent_readings_count = snap.cal72_recent_readings_count.clamp(1, 500);
            self.cal72_recent_table_open = snap.cal72_recent_table_open;
            self.style_dirty = true;
            if !force_sim {
                self.cal_ep_form = snap.calibrator.clone();
                self.meter_ep_form = snap.meter.clone();
                self.meter_5790a_form = snap.meter_5790a.clone();
                self.mil6010b_ep_form = snap.mil6010b.clone();
            }
            self.config
                .set_reference_dmm_enabled(snap.reference_dmm_enabled);
            self.config.set_ac_transfer_standard_enabled(
                snap.ac_transfer_standard_enabled,
                snap.ac_transfer_standard_enabled
                    .then(|| self.meter_5790a_form.to_endpoint()),
            );
            self.config.set_dcc_bridge_enabled(
                snap.dcc_bridge_enabled,
                snap.dcc_bridge_enabled
                    .then(|| self.mil6010b_ep_form.to_endpoint()),
            );
            self.config.mil6010b_config = snap.mil6010b_config.clone();
            self.mil6010b_target_samples = snap.mil6010b_target_samples.clamp(1, 5000);
            self.config.env_sensor = snap.env_sensor.clone();
            self.config.user_tags = snap.user_tags.clone();
            self.config.keep_display_name = snap.keep_display_name.clone();
            if let Some(ref lc) = snap.lab_config {
                self.config.lab_config = lc.clone();
                if self.config.lab_config.sensors.topology
                    == pandora_environmentals::SensorTopology::Disabled
                    && snap.env_sensor.enabled
                {
                    let legacy = pandora_environmentals::ThpSensorConfig {
                        enabled: true,
                        host: snap.env_sensor.host.clone(),
                        port: snap.env_sensor.port,
                        timeout_ms: 1500,
                    };
                    self.config
                        .lab_config
                        .sensors
                        .apply_legacy_thp_config(&legacy, Some(&snap.user_tags.thp_sensor));
                }
                self.lab_config_ui
                    .sync_buffers_from_config(&self.config.lab_config);
                self.sync_legacy_env_from_lab_config();
            } else {
                // Backward-compatible migration from legacy `.local.json` without `lab_config`
                let legacy_thp = if snap.env_sensor.enabled {
                    pandora_environmentals::ThpSensorConfig {
                        enabled: true,
                        host: snap.env_sensor.host.clone(),
                        port: snap.env_sensor.port,
                        timeout_ms: 1500,
                    }
                } else if let Some(ref c72) = snap.cal72_monitor {
                    c72.thp_sensor.clone()
                } else {
                    pandora_environmentals::ThpSensorConfig {
                        enabled: false,
                        host: snap.env_sensor.host.clone(),
                        port: snap.env_sensor.port,
                        timeout_ms: 1500,
                    }
                };
                self.config
                    .lab_config
                    .sensors
                    .apply_legacy_thp_config(&legacy_thp, Some(&snap.user_tags.thp_sensor));
                self.config.lab_config.sensors.manual_fallback.temp_c = Some(snap.ambient_temp_c);
                self.lab_config_ui
                    .sync_buffers_from_config(&self.config.lab_config);
            }
            self.config.use_5790a_for_acv = snap.use_5790a_for_acv;
            self.config.use_5790a_for_aci = snap.use_5790a_for_aci;
            self.config.meter_5790a_input = snap.meter_5790a_input;
            self.config.meter_5790a_ext_guard = snap.meter_5790a_ext_guard;
            self.config.meter_5790a_hires = snap.meter_5790a_hires;
            self.config.meter_5790a_dfilt_mode = snap.meter_5790a_dfilt_mode;
            self.config.meter_5790a_dfilt_restart = snap.meter_5790a_dfilt_restart;
            self.config.pre_run_5790a_cmds = snap.pre_run_5790a_cmds.clone();
            // Never persist unlocked NVM adjustments across restarts (#8).
            self.config.adjustments_unlocked = false;
            if snap.operation_mode.writes_nvm() {
                self.selected_adjustment_mode = snap.operation_mode;
                self.apply_operation_mode(OperationMode::BasicCalibration);
            } else {
                self.apply_operation_mode(snap.operation_mode);
            }
            self.config.io_timeout_secs = snap.io_timeout_secs.clamp(1, 4_294_967);
            self.config.io_timeout_ms = snap.io_timeout_ms.map(|ms| ms.max(1_000));
            self.config.extended_standards = snap.extended_standards.clone();
            crate::limits::bound_high_current_shunt(&mut self.config.extended_standards);
            self.config.artifact_3458a = snap.artifact_3458a.clone();
            crate::limits::bound_artifact_3458a(&mut self.config.artifact_3458a);
            self.config.meter_has_opt002 = snap.meter_has_opt002;
            self.config.meter_ref_tier = if snap.meter_ref_tier
                == pandora_core::manual_specs::Meter3458ARefTier::Standard
                && snap.meter_has_opt002
            {
                pandora_core::manual_specs::Meter3458ARefTier::Opt002
            } else {
                snap.meter_ref_tier
            };
            self.config.meter_ocomp_mode = snap.meter_ocomp_mode;
            self.config.meter_ocomp_delay_secs =
                crate::limits::bound_ocomp_delay_secs(snap.meter_ocomp_delay_secs);
            self.config.meter_3458a_blank_display = snap.meter_3458a_blank_display;
            self.shunt_enabled = snap.shunt_enabled;
            self.shunt_ohms_val = crate::limits::bound_shunt_ohms(snap.shunt_ohms_val);
            self.config.artifact_10v_pos = snap.artifact_10v_pos;
            self.config.artifact_10v_neg = snap.artifact_10v_neg;
            self.config.artifact_10k_ohm = snap.artifact_10k_ohm;
            self.config.artifact_1_ohm = snap.artifact_1_ohm;
            self.fn_dcv = snap.fn_dcv;
            self.fn_acv = snap.fn_acv;
            self.fn_ohm = snap.fn_ohm;
            self.fn_ohm_2w = snap.fn_ohm_2w;
            self.fn_ohm_dcc = snap.fn_ohm_dcc;
            self.fn_dci = snap.fn_dci;
            self.fn_aci = snap.fn_aci;
            self.config.nplc = crate::limits::bound_nplc(snap.nplc);
            self.config.readings_per_point =
                crate::limits::bound_readings_per_point(snap.readings_per_point);
            self.config.discard_first_readings = snap
                .discard_first_readings
                .min(self.config.readings_per_point.saturating_sub(1));
            self.config.ambient_temp_c = snap.ambient_temp_c;
            self.config.cal_spec_interval = snap.cal_spec_interval;
            self.config.ref_spec_interval = snap.ref_spec_interval;
            self.output_dir_text = snap.output_dir_text.clone();
            self.service_linearity_ws.service.schedule_config = snap.service_schedule.clone();
            if !snap.cal72_log_dir_text.trim().is_empty() {
                self.cal72_log_dir_text = snap.cal72_log_dir_text.clone();
            }
            if let Some(ref c72) = snap.cal72_monitor {
                Cal72MonitorConfig::set_save_all_253_default(c72.save_all_253_constants);
                self.cal72_poll_mode = c72.poll_mode;
                self.cal72_interval_minutes = c72.interval_minutes;
                self.cal72_sim_accel_secs = c72.sim_accelerated_secs;
                self.cal72_run_noise_probe = c72.run_noise_probe;
                self.cal72_noise_nplc = c72.noise_nplc;
                self.cal72_noise_samples = c72.noise_samples;
                self.cal72_run_aperture_probe = c72.run_aperture_linearity_probe;
                self.cal72_auto_resume_on_launch = c72.auto_resume_on_launch;
                self.cal72_io_timeout_secs = c72.io_timeout_secs.clamp(2, 4_294_967);
                self.cal72_acal_dcv_wait_secs = c72.acal_dcv_wait_secs.clamp(10, 1800);
                self.cal72_acal_all_wait_secs = c72.acal_all_wait_secs.clamp(30, 3600);
                self.cal72_drift_limit_ppm_day = c72.drift_limit_ppm_per_day.clamp(0.005, 50.0);
                self.cal72_analyzer_spec.drift_limit_ppm_per_day = self.cal72_drift_limit_ppm_day;
                self.cal72_thp_sensor = c72.thp_sensor.clone();
                if !c72.log_dir.as_os_str().is_empty() {
                    self.cal72_log_dir_text = c72.log_dir.display().to_string();
                }
                if !force_sim && !c72.slots.is_empty() {
                    let lim = self.cal72_drift_limit_ppm_day;
                    self.cal72_slots = c72
                        .slots
                        .iter()
                        .map(|sc| Cal72SlotUiState {
                            slot_id: sc.slot_id.clone(),
                            label: sc.label.clone(),
                            enabled: sc.enabled,
                            visible_on_plot: true,
                            ep_form: EndpointFormState::from_endpoint(&sc.endpoint),
                            csv_path: sc.csv_override.clone(),
                            samples: Vec::new(),
                            analysis: analyze_slot_with_limit(&sc.slot_id, &[], lim),
                            confirm_reset_armed: false,
                            blank_display: sc.blank_display,
                            keep_display_name: sc.keep_display_name,
                            display_state: None,
                            display_pending: false,
                            epoch_origin_idx: None,
                            epoch_origin_utc: self.cal72_epoch_origin_utc,
                            cached_available_constants: Vec::new(),
                            cached_epoch_samples: Vec::new(),
                            last_fault: None,
                        })
                        .collect();
                }
            }
            self.web_security = snap.web_security.clone();
            self.web_server_user_opt_in = snap.web_server_user_opt_in;
            if self.web_security.enabled && !self.web_server_user_opt_in {
                self.web_security.enabled = false;
            }
            self.config.cable_harness = snap.cable_harness;
            if let Some(saved_fam) = snap.calibrator_family {
                let fam_matches_flavor = match self.flavor {
                    AppFlavor::Calibration => true,
                    AppFlavor::Datron4708 => saved_fam.is_datron(),
                    AppFlavor::Cal57xx => !saved_fam.is_datron(),
                    AppFlavor::Study3458a => true,
                };
                if fam_matches_flavor {
                    self.config.calibrator_family = saved_fam;
                }
            }
            self.config.datron_opt_20_acv = snap.datron_opt_20_acv;
            self.config.datron_opt_30_hv_1000v = snap.datron_opt_30_hv_1000v;
            self.config.datron_opt_40_current = snap.datron_opt_40_current;
            self.config.datron_opt_50_resistance = snap.datron_opt_50_resistance;
            self.config.datron_opt_60_current_10a = snap.datron_opt_60_current_10a;
            self.config.datron_opt_70_wideband = snap.datron_opt_70_wideband;
            self.config.capture_stage = snap.capture_stage;
            self.results_stage_as_returned =
                snap.capture_stage == pandora_core::protocol::CaptureStageMode::AsReturned;
            self.config.global_soak_delay_secs =
                snap.global_soak_delay_secs.map(|v| v.clamp(0.0, 600.0));
            self.config.primary_dmm = snap.primary_dmm;
            self.config.fluke_5790_model = snap.fluke_5790_model;
            self.config.keithley2002_nplc = snap.keithley2002_nplc.clamp(0.01, 50.0);
            self.config.keithley2002_autozero_type = snap.keithley2002_autozero_type;
            self.config.keithley2002_line_sync = snap.keithley2002_line_sync;
            self.config.keithley2002_ocomp = snap.keithley2002_ocomp;
            self.config.keithley2001_nplc = snap.keithley2001_nplc.clamp(0.01, 10.0);
            self.config.keithley2001_ocomp = snap.keithley2001_ocomp;
            self.config.keithley2001_preamp_1801 = snap.keithley2001_preamp_1801;
            self.config.datron1281_input_terminal = snap.datron1281_input_terminal;
            self.config.datron1281_acv_hires = snap.datron1281_acv_hires;
            self.config.datron1281_acv_coupling = snap.datron1281_acv_coupling;
            self.config.datron1281_acv_filter = snap.datron1281_acv_filter;
            self.config.datron1281_resolution = snap.datron1281_resolution;
            self.config.datron1281_true_ohms = snap.datron1281_true_ohms;
            self.config.datron1281_guard_mode = snap.datron1281_guard_mode;
            self.config.datron1281_selfcorr = snap.datron1281_selfcorr;
            self.config.datron1281_dc_filter = snap.datron1281_dc_filter;
            self.config.datron1271_input_terminal = snap.datron1271_input_terminal;
            self.config.datron1271_acv_hires = snap.datron1271_acv_hires;
            self.config.datron1271_acv_coupling = snap.datron1271_acv_coupling;
            self.config.datron1271_acv_filter = snap.datron1271_acv_filter;
            self.config.datron1271_resolution = snap.datron1271_resolution;
            self.config.datron1271_true_ohms = snap.datron1271_true_ohms;
            self.config.datron1271_guard_mode = snap.datron1271_guard_mode;
            self.config.datron1271_selfcorr = snap.datron1271_selfcorr;
            self.config.datron4950_input_terminal = snap.datron4950_input_terminal;
            self.config.datron4950_acv_hires = snap.datron4950_acv_hires;
            self.config.datron4950_acv_coupling = snap.datron4950_acv_coupling;
            self.config.datron4950_acv_filter = snap.datron4950_acv_filter;
            self.config.datron4950_resolution = snap.datron4950_resolution;
            self.config.datron4950_true_ohms = snap.datron4950_true_ohms;
            self.config.datron4950_shunt_4953 = snap.datron4950_shunt_4953;
            self.config.datron4950_guard_mode = snap.datron4950_guard_mode;
            self.config.datron4950_selfcorr = snap.datron4950_selfcorr;
            self.config.fluke8508a_input_terminal = snap.fluke8508a_input_terminal;
            self.config.fluke8508a_acv_hires = snap.fluke8508a_acv_hires;
            self.config.fluke8508a_acv_coupling = snap.fluke8508a_acv_coupling;
            self.config.fluke8508a_acv_filter = snap.fluke8508a_acv_filter;
            self.config.fluke8508a_resolution = snap.fluke8508a_resolution;
            self.config.fluke8508a_true_ohms = snap.fluke8508a_true_ohms;
            self.config.fluke8508a_guard_mode = snap.fluke8508a_guard_mode;
            self.config.keithley2001_preamp_filter = snap.keithley2001_preamp_filter;
            self.config.hp34420a_function = snap.hp34420a_function;
            self.config.hp34420a_nplc = snap.hp34420a_nplc.clamp(0.02, 200.0);
            self.config.hp34420a_filter_enabled = snap.hp34420a_filter_enabled;
            self.config.hp34420a_filter_type = snap.hp34420a_filter_type;
            self.config.hp34420a_zero_null_enabled = snap.hp34420a_zero_null_enabled;
            self.config.hp34420a_polarity_reversal = snap.hp34420a_polarity_reversal;
            self.config.keithley182_resolution = snap.keithley182_resolution;
            self.config.keithley182_integration_rate = snap.keithley182_integration_rate;
            self.config.keithley182_analog_filter = snap.keithley182_analog_filter;
            self.config.keithley182_digital_filter = snap.keithley182_digital_filter;
            self.config.keithley182_rel_enabled = snap.keithley182_rel_enabled;
            self.config.keithley182_polarity_reversal = snap.keithley182_polarity_reversal;
            self.config.keithley2182_channel = snap.keithley2182_channel;
            self.config.keithley2182_analog_filter = snap.keithley2182_analog_filter;
            self.config.keithley2182_digital_filter = snap.keithley2182_digital_filter;
            self.config.keithley2182_rel_enabled = snap.keithley2182_rel_enabled;
            self.config.keithley2182_polarity_reversal = snap.keithley2182_polarity_reversal;
            self.config.siglent_sdm3065x_nplc = snap.siglent_sdm3065x_nplc.clamp(0.005, 100.0);
            self.config.point_profile = snap.point_profile;
            if !snap.custom_points.is_empty() {
                self.config.custom_points = snap.custom_points.clone();
            }
            self.novice_mode = snap.novice_mode;
            if let Some(adj_mode) = snap.selected_adjustment_mode {
                if adj_mode.writes_nvm() {
                    self.selected_adjustment_mode = adj_mode;
                }
            }
            if snap.linearity_defaults_v2 {
                if let Some(ref lin) = snap.linearity_sweep {
                    let mut restored = lin.clone();
                    if restored.function.trim().is_empty()
                        || (restored.start_pct_fs.abs() < 1e-6 && restored.stop_pct_fs.abs() < 1e-6)
                    {
                        restored = pandora_core::LinearitySweepConfig::default();
                    }
                    self.service_linearity_ws.linearity.sweep = restored;
                }
            } else {
                self.service_linearity_ws.linearity.sweep =
                    pandora_core::LinearitySweepConfig::default();
            }
            if let Some(ref ac) = snap.ac_flatness_sweep {
                self.ac_flatness_ws.sweep = ac.clone();
            }
            if let Some(ref wbv) = snap.wbv_test_sweep {
                self.wbv_test_ws.sweep = wbv.clone();
            }
            self.sync_config_from_forms();
        }
        self.profiles_store = store;
        self.sync_shared_web_security();

        if reload_engine_cal72 && self.flavor == AppFlavor::Study3458a {
            let _ = self
                .channels
                .cmd_tx
                .send(EngineCommand::LoadOrResumeCal72Session {
                    log_dir: pandora_transport::resolve_app_path(std::path::Path::new(
                        self.cal72_log_dir_text.trim(),
                    )),
                    allow_auto_resume: true,
                });
        }
        if self.web_security.enabled && reload_engine_cal72 && self.screenshot_tour.is_none() {
            self.start_or_restart_web_server();
        }
    }

    pub fn export_config_bundle(&mut self, path: &Path) -> Result<(), String> {
        let snap = self.build_snapshot_for_store();
        self.profiles_store.last_session = Some(snap);
        let mut export_copy = self.profiles_store.clone();
        if let Some(ref mut ls) = export_copy.last_session {
            ls.web_security = ls.web_security.redacted_for_export();
            ls.artifact_3458a.security_code.clear();
        }
        export_copy.save_to(path)?;
        self.sync_shared_web_security();
        self.push_log(
            LogLevel::Success,
            format!(
                "Exported portable configuration bundle (PIN & 3458A security code redacted) -> {}",
                path.display()
            ),
        );
        Ok(())
    }

    pub fn import_config_bundle(&mut self, path: &Path) -> Result<(), String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let loaded = UserProfilesStore::parse_text(&raw)
            .map_err(|e| format!("Invalid configuration JSON in {}: {e}", path.display()))?;
        // Preserve local Web bind & Control PIN posture so importing an untrusted portable bundle
        // cannot strip PIN authentication or silently expose `0.0.0.0` on the LAN.
        let preserved_web_security = self.web_security.clone();
        self.apply_loaded_store(loaded, false, true);
        self.web_security = preserved_web_security;
        self.persist_local_state();
        self.push_log(
            LogLevel::Success,
            format!(
                "Imported configuration bundle <- {} (preserved local Web PIN & bind)",
                path.display()
            ),
        );
        Ok(())
    }

    pub fn enable_local_persistence(
        &mut self,
        path: PathBuf,
        force_sim: bool,
        reload_engine_cal72: bool,
    ) {
        self.service_config_path_text = path.display().to_string();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                self.service_working_dir_text = parent.display().to_string();
            }
        }
        let (store, load_failure) =
            UserProfilesStore::load_for_flavor_with_status(&path, self.flavor);
        if let Some(ref fail) = load_failure {
            let backup_note = fail
                .backup_path
                .as_ref()
                .map(|p| format!(" Original copied to {}.", p.display()))
                .unwrap_or_default();
            self.push_log(
                LogLevel::Error,
                format!(
                    "Settings file {} could not be loaded ({}).{} Auto-save is paused until you confirm.",
                    fail.path.display(),
                    fail.reason,
                    backup_note
                ),
            );
        }
        self.settings_load_failure = load_failure;
        self.settings_overwrite_confirmed = false;
        self.profiles_path = Some(path);
        self.apply_loaded_store(store, force_sim, reload_engine_cal72);

        // Automatically and safely migrate any existing legacy/pre-pipe Pandora logs (including
        // rotated `.partNNNN` segments) across active log, diagnostics, reports, and session data
        // directories before opening this session's new log files.
        let mut migration_dirs = vec![
            PathBuf::from("diagnostics"),
            PathBuf::from("reports"),
            PathBuf::from("cal72_logs"),
        ];
        let cfg_out = self.output_dir_text.trim();
        if !cfg_out.is_empty() {
            migration_dirs.push(PathBuf::from(cfg_out));
        }
        let cfg_cal72 = self.cal72_log_dir_text.trim();
        if !cfg_cal72.is_empty() {
            migration_dirs.push(PathBuf::from(cfg_cal72));
        }
        let migration_report =
            pandora_core::log_migration::migrate_legacy_logs_in_dirs(&migration_dirs);

        // Enable the process-wide always-on 100 MiB rotating flight log and activity/fault log
        // next to the executable: one file per session, named after the session start, never
        // overwriting or deleting earlier sessions or rotated segments. A folder that cannot be
        // written is reported through the storage-fault state (polled each frame).
        let session_started = Utc::now();
        BusMonitor::start_flight_log_session(
            Path::new("diagnostics"),
            self.flavor.bin_name(),
            session_started,
        );
        pandora_transport::start_activity_log_session(
            Path::new("diagnostics"),
            self.flavor.bin_name(),
            session_started,
        );

        if !migration_report.migrated.is_empty() {
            self.push_log(
                LogLevel::Info,
                format!(
                    "Startup log migration converted {} legacy log file(s) to pipe-delimited (|) format (.pre-migration backups preserved).",
                    migration_report.migrated.len()
                ),
            );
        }
        for (failed_path, reason) in migration_report.errors {
            let msg = format!(
                "Startup log migration failed for {}: {reason}",
                failed_path.display()
            );
            pandora_transport::report_storage_fault(
                &format!("Log migration {}", failed_path.display()),
                msg.clone(),
            );
            self.push_log(LogLevel::Error, msg);
        }
    }

    /// Wires an event-driven wake-up forwarder for `EngineEvent`s and mutating Web/MCP requests
    /// so the window repaints immediately when state changes without a fixed 100 ms idle timer.
    pub fn attach_repaint_context(&mut self, ctx: egui::Context) {
        if self.ui_event_rx.is_none() {
            let (ui_tx, ui_rx) = std::sync::mpsc::channel();
            let engine_rx = self.channels.event_rx.clone();
            let wake_ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("pandora-ui-wake".into())
                .spawn(move || {
                    while let Ok(ev) = engine_rx.recv() {
                        if ui_tx.send(ev).is_err() {
                            break;
                        }
                        wake_ctx.request_repaint();
                    }
                });
            self.ui_event_rx = Some(ui_rx);
        }
        let web_ctx = ctx;
        if let Ok(mut g) = self.shared_web.write() {
            g.ui_wake = Some(crate::web_server::UiWakeHandle::new(move || {
                web_ctx.request_repaint();
            }));
        }
    }

    /// Computes the next scheduled repaint interval for the current frame.
    /// With event-driven wake-up, an idle web server asks for no fixed 100 ms redraw.
    pub fn compute_idle_repaint_delay(&self, received_any: bool) -> Option<std::time::Duration> {
        if received_any || self.phase_status.3 || self.service_op_progress.is_some() {
            Some(std::time::Duration::from_millis(33))
        } else if self.cal72_active {
            Some(std::time::Duration::from_secs(1))
        } else {
            None
        }
    }

    fn drain_pending_engine_events(&mut self) -> bool {
        let mut received_any = false;
        if let Some(ref rx) = self.ui_event_rx {
            let mut batch = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                batch.push(ev);
            }
            for ev in batch {
                self.handle_event(ev);
                received_any = true;
            }
        } else {
            let mut batch = Vec::new();
            while let Ok(ev) = self.channels.event_rx.try_recv() {
                batch.push(ev);
            }
            for ev in batch {
                self.handle_event(ev);
                received_any = true;
            }
        }
        received_any
    }

    /// Switches the global time-series X-axis mode (`Timestamp` vs `ElapsedSinceEpoch`),
    /// invalidates cached plot bounds so every chart re-fits immediately, syncs the web
    /// dashboard state, and persists the preference to `.local.json`.
    pub fn set_graph_time_axis_mode(&mut self, mode: pandora_core::GraphTimeAxisMode) {
        if self.graph_time_axis_mode == mode {
            return;
        }
        self.graph_time_axis_mode = mode;
        self.cal72_plot_bounds_nonce = self.cal72_plot_bounds_nonce.wrapping_add(1);
        self.datalogger_3458a.summary_force_x = false;
        self.persist_local_state();
    }

    pub fn persist_local_state(&mut self) {
        if self.settings_load_failure.is_some() && !self.settings_overwrite_confirmed {
            // Do not silently overwrite a settings file that failed to load on startup.
            self.sync_shared_web_security();
            return;
        }
        let Some(path) = self.profiles_path.clone() else {
            return;
        };
        let snap = self.build_snapshot_for_store();
        self.profiles_store.last_session = Some(snap);
        self.sync_shared_web_security();

        match self.profiles_store.save_to(&path) {
            Ok(()) => {
                self.engine_storage_faults.remove("Settings save");
            }
            Err(err) => {
                let msg = format!("Failed to save local settings to {}: {err}", path.display());
                self.engine_storage_faults
                    .insert("Settings save".to_string(), msg.clone());
                self.push_log(LogLevel::Error, msg);
            }
        }
    }

    /// Removes a 3458A monitor slot by index and reconciles all index-bearing UI state so stale
    /// slot indices can never point to a different meter after removal.
    pub fn remove_cal72_slot(&mut self, rem: usize) {
        if rem >= self.cal72_slots.len() || self.cal72_slots.len() <= 1 {
            return;
        }
        self.cal72_slots.remove(rem);
        let new_len = self.cal72_slots.len();
        if self.cal72_selected_slot_idx == rem {
            self.cal72_selected_slot_idx = 0;
        } else if self.cal72_selected_slot_idx > rem {
            self.cal72_selected_slot_idx -= 1;
        }
        if self.cal72_selected_slot_idx >= new_len {
            self.cal72_selected_slot_idx = 0;
        }
        if self.cal72_import_slot_idx == rem {
            self.cal72_import_slot_idx = 0;
        } else if self.cal72_import_slot_idx > rem {
            self.cal72_import_slot_idx -= 1;
        }
        if self.cal72_import_slot_idx >= new_len {
            self.cal72_import_slot_idx = 0;
        }
        if let Some(filter_idx) = self.cal72_recent_unit_filter {
            if filter_idx == rem {
                self.cal72_recent_unit_filter = None;
            } else if filter_idx > rem {
                self.cal72_recent_unit_filter = Some(filter_idx - 1);
            }
        }
        if let Some((hl_slot, hl_sample)) = self.cal72_highlight_row {
            if hl_slot == rem {
                self.cal72_highlight_row = None;
            } else if hl_slot > rem {
                self.cal72_highlight_row = Some((hl_slot - 1, hl_sample));
            }
        }
        self.cal72_deep_cache = None;
    }

    pub fn save_current_bench_preset(&mut self) {
        let trimmed = self.bench_preset_name_input.trim().to_string();
        if trimmed.is_empty() {
            self.preset_status_note = Some("Enter a preset name first.".into());
            return;
        }
        self.sync_config_from_forms();
        self.profiles_store.upsert_bench(SavedBenchPreset {
            name: trimmed.clone(),
            calibrator: self.cal_ep_form.clone(),
            meter: self.meter_ep_form.clone(),
            reference_dmm_enabled: self.config.has_reference_dmm(),
            meter_5790a: self.meter_5790a_form.clone(),
            ac_transfer_standard_enabled: self.config.has_ac_transfer_standard(),
            mil6010b: self.mil6010b_ep_form.clone(),
            dcc_bridge_enabled: self.config.has_dcc_bridge(),
            mil6010b_config: self.config.mil6010b_config.clone(),
            mil6010b_target_samples: self.mil6010b_target_samples.clamp(1, 5000),
            env_sensor: self.config.env_sensor.clone(),
            user_tags: self.config.user_tags.clone(),
            keep_display_name: self.config.keep_display_name.clone(),
            meter_has_opt002: self.config.meter_has_opt002,
            meter_ref_tier: self.config.meter_ref_tier,
            meter_ocomp_mode: self.config.meter_ocomp_mode,
            meter_ocomp_delay_secs: self.config.meter_ocomp_delay_secs,
            shunt_enabled: self.shunt_enabled,
            shunt_ohms_val: self.shunt_ohms_val,
            artifact_10v_pos: self.config.artifact_10v_pos,
            artifact_10v_neg: self.config.artifact_10v_neg,
            artifact_10k_ohm: self.config.artifact_10k_ohm,
            artifact_1_ohm: self.config.artifact_1_ohm,
            cable_harness: self.config.cable_harness,
        });
        self.persist_local_state();
        self.preset_status_note = Some(format!("Saved bench setup '{trimmed}'."));
    }

    pub fn apply_saved_bench_preset(&mut self, idx: usize) {
        if let Some(p) = self.profiles_store.bench_presets.get(idx).cloned() {
            self.bench_preset_name_input = p.name.clone();
            self.cal_ep_form = p.calibrator;
            self.meter_ep_form = p.meter;
            self.config
                .set_reference_dmm_enabled(p.reference_dmm_enabled);
            self.meter_5790a_form = p.meter_5790a;
            self.config.set_ac_transfer_standard_enabled(
                p.ac_transfer_standard_enabled,
                p.ac_transfer_standard_enabled
                    .then(|| self.meter_5790a_form.to_endpoint()),
            );
            self.mil6010b_ep_form = p.mil6010b;
            self.config.set_dcc_bridge_enabled(
                p.dcc_bridge_enabled,
                p.dcc_bridge_enabled
                    .then(|| self.mil6010b_ep_form.to_endpoint()),
            );
            self.config.mil6010b_config = p.mil6010b_config;
            self.mil6010b_target_samples = p.mil6010b_target_samples.clamp(1, 5000);
            self.config.env_sensor = p.env_sensor;
            self.config.user_tags = p.user_tags;
            self.config.keep_display_name = p.keep_display_name;
            self.config.meter_has_opt002 = p.meter_has_opt002;
            self.config.meter_ref_tier = if p.meter_ref_tier
                == pandora_core::manual_specs::Meter3458ARefTier::Standard
                && p.meter_has_opt002
            {
                pandora_core::manual_specs::Meter3458ARefTier::Opt002
            } else {
                p.meter_ref_tier
            };
            self.config.meter_ocomp_mode = p.meter_ocomp_mode;
            self.config.meter_ocomp_delay_secs =
                crate::limits::bound_ocomp_delay_secs(p.meter_ocomp_delay_secs);
            self.shunt_enabled = p.shunt_enabled;
            self.shunt_ohms_val = crate::limits::bound_shunt_ohms(p.shunt_ohms_val);
            self.config.artifact_10v_pos = p.artifact_10v_pos;
            self.config.artifact_10v_neg = p.artifact_10v_neg;
            self.config.artifact_10k_ohm = p.artifact_10k_ohm;
            self.config.artifact_1_ohm = p.artifact_1_ohm;
            self.config.cable_harness = p.cable_harness;
            self.sync_config_from_forms();
            self.persist_local_state();
            self.preset_status_note = Some(format!("Loaded bench setup '{}'.", p.name));
        }
    }

    pub fn delete_saved_bench_preset(&mut self, name: &str) {
        let target = name.trim().to_string();
        if self.profiles_store.delete_bench(&target) {
            self.persist_local_state();
            self.preset_status_note = Some(format!("Deleted bench setup '{target}'."));
        }
    }

    pub fn save_current_workflow_preset(&mut self) {
        let trimmed = self.workflow_preset_name_input.trim().to_string();
        if trimmed.is_empty() {
            self.preset_status_note = Some("Enter a workflow preset name first.".into());
            return;
        }
        self.profiles_store.upsert_workflow(SavedWorkflowPreset {
            name: trimmed.clone(),
            operation_mode: self.config.operation_mode,
            io_timeout_secs: self.config.io_timeout_secs.clamp(1, 4_294_967),
            io_timeout_ms: self.config.io_timeout_ms,
            phase_preflight: self.phase_preflight,
            phase_zero: self.phase_zero,
            phase_ext_artifact: self.phase_ext_artifact,
            phase_wideband: self.phase_wideband,
            phase_range_adj: self.phase_range_adj,
            phase_verification: self.phase_verification,
            phase_meter_3458a_artifact: self.phase_meter_3458a_artifact,
            fn_dcv: self.fn_dcv,
            fn_acv: self.fn_acv,
            fn_ohm: self.fn_ohm,
            fn_ohm_2w: self.fn_ohm_2w,
            fn_ohm_dcc: self.fn_ohm_dcc,
            fn_dci: self.fn_dci,
            fn_aci: self.fn_aci,
            use_5790a_for_acv: self.config.use_5790a_for_acv,
            use_5790a_for_aci: self.config.use_5790a_for_aci,
            meter_5790a_input: self.config.meter_5790a_input,
            meter_5790a_ext_guard: self.config.meter_5790a_ext_guard,
            meter_5790a_hires: self.config.meter_5790a_hires,
            meter_5790a_dfilt_mode: self.config.meter_5790a_dfilt_mode,
            meter_5790a_dfilt_restart: self.config.meter_5790a_dfilt_restart,
            pre_run_5790a_cmds: self.config.pre_run_5790a_cmds.clone(),
            perform_adjustment: self.config.perform_adjustment,
            nplc: self.config.nplc,
            readings_per_point: self.config.readings_per_point,
            discard_first_readings: self.config.discard_first_readings,
            ambient_temp_c: self.config.ambient_temp_c,
            cal_spec_interval: self.config.cal_spec_interval,
            ref_spec_interval: self.config.ref_spec_interval,
            meter_ref_tier: self.config.meter_ref_tier,
            meter_ocomp_mode: self.config.meter_ocomp_mode,
            meter_ocomp_delay_secs: self.config.meter_ocomp_delay_secs,
            output_dir_text: self.output_dir_text.clone(),
            cable_harness: self.config.cable_harness,
        });
        self.persist_local_state();
        self.preset_status_note = Some(format!("Saved workflow preset '{trimmed}'."));
    }

    pub fn apply_saved_workflow_preset(&mut self, idx: usize) {
        if let Some(p) = self.profiles_store.workflow_presets.get(idx).cloned() {
            self.workflow_preset_name_input = p.name.clone();
            self.config.operation_mode = p.operation_mode;
            self.config.io_timeout_secs = p.io_timeout_secs.clamp(1, 4_294_967);
            self.config.io_timeout_ms = p.io_timeout_ms.map(|ms| ms.max(1_000));
            self.active_preset = ProcedurePreset::Custom;
            self.custom_phases_override = true;
            self.phase_preflight = p.phase_preflight;
            self.phase_zero = p.phase_zero;
            self.phase_ext_artifact = p.phase_ext_artifact;
            self.phase_wideband = p.phase_wideband;
            self.phase_range_adj = p.phase_range_adj;
            self.phase_verification = p.phase_verification;
            self.phase_meter_3458a_artifact = p.phase_meter_3458a_artifact;
            self.fn_dcv = p.fn_dcv;
            self.fn_acv = p.fn_acv;
            self.fn_ohm = p.fn_ohm;
            self.fn_ohm_2w = p.fn_ohm_2w;
            self.fn_ohm_dcc = p.fn_ohm_dcc;
            self.fn_dci = p.fn_dci;
            self.fn_aci = p.fn_aci;
            self.config.use_5790a_for_acv = p.use_5790a_for_acv;
            self.config.use_5790a_for_aci = p.use_5790a_for_aci;
            self.config.meter_5790a_input = p.meter_5790a_input;
            self.config.meter_5790a_ext_guard = p.meter_5790a_ext_guard;
            self.config.meter_5790a_hires = p.meter_5790a_hires;
            self.config.meter_5790a_dfilt_mode = p.meter_5790a_dfilt_mode;
            self.config.meter_5790a_dfilt_restart = p.meter_5790a_dfilt_restart;
            self.config.pre_run_5790a_cmds = p.pre_run_5790a_cmds;
            if p.use_5790a_for_acv || p.use_5790a_for_aci {
                let ep = self.meter_5790a_form.to_endpoint();
                self.config.set_ac_transfer_standard_enabled(true, Some(ep));
            }
            self.config.perform_adjustment = p.perform_adjustment;
            self.config.nplc = crate::limits::bound_nplc(p.nplc);
            self.config.readings_per_point =
                crate::limits::bound_readings_per_point(p.readings_per_point);
            self.config.discard_first_readings = p
                .discard_first_readings
                .min(self.config.readings_per_point.saturating_sub(1));
            self.config.ambient_temp_c = p.ambient_temp_c;
            self.config.cal_spec_interval = p.cal_spec_interval;
            self.config.ref_spec_interval = p.ref_spec_interval;
            self.config.meter_ref_tier = p.meter_ref_tier;
            self.config.meter_ocomp_mode = p.meter_ocomp_mode;
            self.config.meter_ocomp_delay_secs =
                crate::limits::bound_ocomp_delay_secs(p.meter_ocomp_delay_secs);
            self.output_dir_text = p.output_dir_text;
            self.config.cable_harness = p.cable_harness;
            self.sync_config_from_forms();
            self.persist_local_state();
            self.preset_status_note = Some(format!("Loaded workflow preset '{}'.", p.name));
        }
    }

    pub fn delete_saved_workflow_preset(&mut self, name: &str) {
        let target = name.trim().to_string();
        if self.profiles_store.delete_workflow(&target) {
            self.persist_local_state();
            self.preset_status_note = Some(format!("Deleted workflow preset '{target}'."));
        }
    }

    pub fn palette(&self) -> Palette {
        Palette::for_mode(self.theme_mode)
    }

    pub fn apply_operation_mode(&mut self, mode: OperationMode) {
        let prev_mode = self.config.operation_mode;
        if prev_mode != mode {
            self.mode_profiles
                .insert(prev_mode as u8, ModeParamProfile::from_config(&self.config));
        }
        self.config.operation_mode = mode;
        if mode.writes_nvm() {
            self.selected_adjustment_mode = mode;
        } else {
            self.last_verify_mode = mode;
        }
        self.custom_phases_override = false;
        match mode {
            OperationMode::BasicCalibration
            | OperationMode::ExtendedCalibration
            | OperationMode::DisciplinedCalibration
            | OperationMode::QuickCheck => {
                self.active_preset = ProcedurePreset::AsFoundVerify;
                self.phase_preflight = true;
                self.phase_zero = false;
                self.phase_ext_artifact = false;
                self.phase_wideband = false;
                self.phase_range_adj = false;
                self.phase_verification = true;
                self.phase_meter_3458a_artifact = false;
                self.config.perform_adjustment = false;
                if let Some(saved) = self.mode_profiles.get(&(mode as u8)).cloned() {
                    saved.apply_to_config(&mut self.config);
                }
            }
            OperationMode::ArtifactAdjustment57xx => {
                self.active_preset = ProcedurePreset::FullChapter3Cal;
                self.phase_preflight = true;
                self.phase_zero = true;
                self.phase_ext_artifact = true;
                self.phase_wideband = false;
                self.phase_range_adj = false;
                self.phase_verification = false;
                self.phase_meter_3458a_artifact = false;
                self.config.perform_adjustment = true;
            }
            OperationMode::FullRangeAdjustment57xx => {
                self.active_preset = ProcedurePreset::RangeTrim3458A;
                self.phase_preflight = true;
                self.phase_zero = true;
                self.phase_ext_artifact = false;
                self.phase_wideband = false;
                self.phase_range_adj = true;
                self.phase_verification = false;
                self.phase_meter_3458a_artifact = false;
                self.config.perform_adjustment = true;
            }
            OperationMode::ArtifactAdjustment3458A => {
                self.active_preset = ProcedurePreset::Custom;
                self.phase_preflight = false;
                self.phase_zero = false;
                self.phase_ext_artifact = false;
                self.phase_wideband = false;
                self.phase_range_adj = false;
                self.phase_verification = false;
                self.phase_meter_3458a_artifact = true;
                self.config.perform_adjustment = true;
            }
        }
    }

    pub fn apply_preset(&mut self, preset: ProcedurePreset) {
        self.active_preset = preset;
        match preset {
            ProcedurePreset::AsFoundVerify => {
                self.apply_operation_mode(OperationMode::BasicCalibration);
            }
            ProcedurePreset::RangeTrim3458A => {
                self.apply_operation_mode(OperationMode::FullRangeAdjustment57xx);
            }
            ProcedurePreset::FullChapter3Cal => {
                self.apply_operation_mode(OperationMode::ArtifactAdjustment57xx);
                self.phase_range_adj = true;
                self.phase_verification = true;
                self.custom_phases_override = true;
            }
            ProcedurePreset::Custom => {
                self.custom_phases_override = true;
            }
        }
    }

    pub fn sync_config_from_forms(&mut self) {
        self.config.calibrator_endpoint = self.cal_ep_form.to_endpoint();
        self.config.meter_endpoint = self.meter_ep_form.to_endpoint();
        if !self.config.has_reference_dmm() {
            self.fn_ohm = false;
            self.fn_ohm_2w = false;
        }
        if !self.config.has_dcc_bridge() {
            self.fn_ohm_dcc = false;
        }
        // Only populate `meter_5790a_endpoint` when an AC transfer standard is explicitly enabled
        // in the IAL bench or selected for Alternate ACV/ACI. When both primary DMM and AC transfer
        // standard are disabled, keep `meter_5790a_endpoint` as `None` so calibrator-only checks &
        // backups never probe it.
        let need_5790a = self.config.has_ac_transfer_standard()
            || self.config.use_5790a_for_acv
            || self.config.use_5790a_for_aci;
        self.config.meter_5790a_endpoint = need_5790a.then(|| self.meter_5790a_form.to_endpoint());
        self.config.disciplined_dut_endpoint = (self.config.operation_mode
            == pandora_core::OperationMode::DisciplinedCalibration
            && self.config.disciplined_dut_enabled)
            .then(|| self.disciplined_dut_form.to_endpoint());
        let has_dcc = self.config.has_dcc_bridge();
        self.config.mil6010b_endpoint = has_dcc.then(|| self.mil6010b_ep_form.to_endpoint());
        if has_dcc {
            pandora_core::protocol::backfill_ohm_dcc_points(
                &mut self.config.custom_points,
                self.config.calibrator_family.is_datron(),
            );
        }
        self.config.io_timeout_secs = self.config.io_timeout_secs.clamp(1, 4_294_967);
        if let Some(ref mut ms) = self.config.io_timeout_ms {
            *ms = (*ms).max(1_000);
        }
        self.config.readings_per_point =
            crate::limits::bound_readings_per_point(self.config.readings_per_point);
        self.config.discard_first_readings = self
            .config
            .discard_first_readings
            .min(self.config.readings_per_point.saturating_sub(1));
        self.config.meter_has_opt002 =
            self.config.meter_ref_tier != pandora_core::manual_specs::Meter3458ARefTier::Standard;
        if !self.config.calibrator_family.is_datron() {
            pandora_core::backfill_missing_custom_point_functions(
                &mut self.config.custom_points,
                self.config.point_profile,
            );
        }
        let mut fns = Vec::new();
        if self.fn_dcv {
            fns.push("DCV".to_string());
        }
        if self.fn_acv {
            fns.push("ACV".to_string());
        }
        if self.fn_ohm {
            fns.push("OHM".to_string());
        }
        if self.fn_ohm_2w {
            fns.push("OHM2W".to_string());
        }
        if self.fn_ohm_dcc && self.config.has_dcc_bridge() {
            fns.push("OHM-DCC".to_string());
        }
        if self.fn_dci {
            fns.push("DCI".to_string());
        }
        if self.fn_aci {
            fns.push("ACI".to_string());
        }
        self.config.enabled_functions = fns;
        self.config.external_shunt_ohms = self.shunt_enabled.then_some(self.shunt_ohms_val);
        self.config.output_dir = PathBuf::from(self.output_dir_text.trim());
        self.sync_block_diagram(false);
        self.sync_evaluation_profile_from_bench();
    }

    pub fn selected_phases(&self) -> Vec<CalibrationPhase> {
        match self.config.operation_mode {
            OperationMode::BasicCalibration
            | OperationMode::ExtendedCalibration
            | OperationMode::DisciplinedCalibration
            | OperationMode::QuickCheck => {
                vec![CalibrationPhase::PerformanceVerification]
            }
            OperationMode::ArtifactAdjustment57xx => {
                vec![CalibrationPhase::ExternalArtifactCal]
            }
            OperationMode::FullRangeAdjustment57xx => {
                vec![
                    CalibrationPhase::ZeroCalibration,
                    CalibrationPhase::RangeAdjustment,
                ]
            }
            OperationMode::ArtifactAdjustment3458A => {
                vec![CalibrationPhase::Meter3458AArtifactCal]
            }
        }
    }

    pub fn capture_full_debug_bundle(&mut self) -> Result<PathBuf, String> {
        self.save_diagnostic_log_file()
    }

    /// Exports a complete plain-text diagnostic bundle (`.log`) containing app build info,
    /// configured endpoints & timeouts, live instrument state, full Activity & Fault Log,
    /// and the full chronological IEEE-488 GPIB bus trace.
    pub fn save_diagnostic_log_file(&mut self) -> Result<PathBuf, String> {
        use std::fmt::Write as _;
        self.sync_config_from_forms();

        let now = Utc::now();
        let ts_slug = now.format("%Y%m%d_%H%M%SZ");

        let out_dir = resolve_app_path(Path::new("diagnostics"));
        if !out_dir.exists() {
            let _ = std::fs::create_dir_all(&out_dir);
        }

        let filename = format!("{}_debug_{ts_slug}.log", self.flavor.bin_name());
        let out_path = out_dir.join(&filename);

        let mut buf = String::with_capacity(64 * 1024);
        let _ = writeln!(
            buf,
            "{}",
            pandora_transport::format_schema_version_header(
                pandora_transport::ACTIVITY_LOG_SCHEMA_VERSION
            )
        );
        let _ = writeln!(
            buf,
            "# {} [{}] Diagnostic & I/O Stream Log",
            self.flavor.display_name(),
            self.flavor.bin_name()
        );
        let _ = writeln!(
            buf,
            "# Generated UTC : {}",
            now.format("%Y-%m-%d %H:%M:%S%.3f UTC")
        );
        let _ = writeln!(
            buf,
            "# Version       : {} (git {})",
            APP_VERSION_TAG, APP_GIT_HASH
        );
        let _ = writeln!(
            buf,
            "# Host OS/Arch  : {} / {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );

        match self.flavor {
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                let _ = writeln!(buf, "[Configuration]");
                let _ = writeln!(
                    buf,
                    "Operation Mode    : {}",
                    self.config.operation_mode.title()
                );
                let _ = writeln!(buf, "Selected Phases   : {:?}", self.selected_phases());
                let _ = writeln!(
                    buf,
                    "Enabled Functions : {:?}",
                    self.config.enabled_functions
                );
                let eff_ms = self.config.effective_io_timeout_ms();
                let _ = writeln!(
                    buf,
                    "I/O Timeout [ms]  : {} ({:.1} s)",
                    eff_ms,
                    eff_ms as f64 / 1000.0
                );
                let _ = writeln!(
                    buf,
                    "Perform Adjust    : {}",
                    self.config.perform_adjustment
                );
                let _ = writeln!(
                    buf,
                    "Allow HV > {} V   : {}",
                    pandora_core::HV_GATE_THRESHOLD_V as u32,
                    self.config.allow_hv_above_100v
                );
                let _ = writeln!(
                    buf,
                    "Calibrator Target : {}",
                    self.config.calibrator_endpoint.bus_summary()
                );
                let dmm_kind = self.config.primary_dmm;
                let dmm_lbl = dmm_kind.label();
                let _ = writeln!(
                    buf,
                    "Reference Target  : {} ({} Enabled={})",
                    self.config.meter_endpoint.bus_summary(),
                    dmm_lbl,
                    self.config.has_reference_dmm()
                );
                let _ = writeln!(
                    buf,
                    "5790A Target      : {} (Enabled={})",
                    self.config
                        .meter_5790a_endpoint
                        .as_ref()
                        .map(|e| e.bus_summary())
                        .unwrap_or_else(|| "<disabled>".to_string()),
                    self.config.has_ac_transfer_standard()
                );
                let _ = writeln!(
                    buf,
                    "LAN THP Sensor    : enabled={} {}:{}",
                    self.config.env_sensor.enabled,
                    self.config.env_sensor.host,
                    self.config.env_sensor.port
                );
                if !self.config.user_tags.calibrator.trim().is_empty() {
                    let _ = writeln!(
                        buf,
                        "Calibrator Tag    : {}",
                        self.config.user_tags.calibrator.trim()
                    );
                }
                if !self.config.user_tags.meter_3458a.trim().is_empty() {
                    let _ = writeln!(
                        buf,
                        "Reference DMM Tag : {} ({})",
                        self.config.user_tags.meter_3458a.trim(),
                        dmm_lbl
                    );
                }
                if !self.config.user_tags.meter_5790a.trim().is_empty() {
                    let _ = writeln!(
                        buf,
                        "Fluke 5790A Tag   : {}",
                        self.config.user_tags.meter_5790a.trim()
                    );
                }
                if !self.config.user_tags.thp_sensor.trim().is_empty() {
                    let _ = writeln!(
                        buf,
                        "THP Sensor Tag    : {}",
                        self.config.user_tags.thp_sensor.trim()
                    );
                }
                let _ = writeln!(
                    buf,
                    "Ref DMM Settings  : {} • {} NPLC x {} reads (reject first {}, Ambient {:.1} C, Spec {:?})",
                    dmm_lbl,
                    self.config.nplc,
                    self.config.readings_per_point,
                    self.config.discard_first_readings,
                    self.config.ambient_temp_c,
                    self.config.ref_spec_interval,
                );
                let _ = writeln!(
                    buf,
                    "Active Status     : running={} progress={:.1}% step=\"{}\"",
                    self.phase_status.3,
                    self.phase_status.2 * 100.0,
                    self.phase_status.1
                );
                if let Some(ref c) = self.calibrator_state {
                    let _ = writeln!(
                        buf,
                        "Live Calibrator   : {:?} SN={} FW={} OPER={} RANGE={} OUT={} {} TEMP={:?} FAULT={:?}",
                        c.model,
                        c.serial,
                        c.firmware,
                        c.operate,
                        c.active_range,
                        c.output_value,
                        c.output_unit,
                        c.cal_temp_c,
                        c.last_fault
                    );
                } else {
                    let _ = writeln!(buf, "Live Calibrator   : <not polled>");
                }
                match dmm_kind {
                    pandora_core::PrimaryReferenceDmm::Hp3458A => {
                        if let Some(ref m) = self.meter_state {
                            let _ = writeln!(
                                buf,
                                "Live Ref DMM      : ID=\"{}\" FUNC={} RANGE={} NPLC={} TEMP={:?} ACAL_TEMP={:?}",
                                m.id_string,
                                m.active_function,
                                m.meter_range,
                                m.nplc,
                                m.internal_temp_c,
                                m.last_acal_temp_c
                            );
                        } else {
                            let _ = writeln!(buf, "Live Ref DMM      : <not polled>");
                        }
                    }
                    pandora_core::PrimaryReferenceDmm::Keithley2002 => {
                        if let Some(ref m) = self.meter_2002_state {
                            let _ = writeln!(
                                buf,
                                "Live Ref DMM      : Keithley {} SN={} FW={} FUNC={} RANGE={} NPLC={} OCOMP={}",
                                m.identity.model,
                                m.identity.serial,
                                m.identity.firmware_display_str(),
                                m.active_function.scpi_func_name(),
                                m.meter_range,
                                m.nplc,
                                m.ocomp_on
                            );
                        } else {
                            let _ = writeln!(buf, "Live Ref DMM      : <not polled>");
                        }
                    }
                    pandora_core::PrimaryReferenceDmm::Keithley2001 => {
                        if let Some(ref m) = self.meter_2001_state {
                            let _ = writeln!(
                                buf,
                                "Live Ref DMM      : Keithley {} SN={} FW={} FUNC={} RANGE={} NPLC={} OCOMP={}",
                                m.identity.model,
                                m.identity.serial,
                                m.identity.firmware_display_str(),
                                m.active_function.scpi_func_name(),
                                m.meter_range,
                                m.nplc,
                                m.ocomp_on
                            );
                        } else {
                            let _ = writeln!(buf, "Live Ref DMM      : <not polled>");
                        }
                    }
                    pandora_core::PrimaryReferenceDmm::SiglentSdm3065x => {
                        if let Some(ref m) = self.meter_sdm3065x_state {
                            let _ = writeln!(
                                buf,
                                "Live Ref DMM      : Siglent {} SN={} FW={} FUNC={} RANGE={} NPLC={}",
                                m.identity.model,
                                m.identity.serial,
                                m.identity.firmware,
                                m.active_function.scpi_conf_token(),
                                m.meter_range,
                                m.nplc
                            );
                        } else {
                            let _ = writeln!(buf, "Live Ref DMM      : <not polled>");
                        }
                    }
                    _ => {
                        let _ = writeln!(buf, "Live Ref DMM      : {}", dmm_lbl);
                    }
                }
            }
            AppFlavor::Study3458a => {
                let _ = writeln!(buf, "[3458aStudy Configuration]");
                let _ = writeln!(buf, "Daemon Active     : {}", self.cal72_active);
                let _ = writeln!(buf, "Poll Mode         : {:?}", self.cal72_poll_mode);
                let _ = writeln!(buf, "Interval [min]    : {}", self.cal72_interval_minutes);
                let _ = writeln!(buf, "I/O Timeout [s]   : {}", self.cal72_io_timeout_secs);
                let _ = writeln!(
                    buf,
                    "ACAL Waits [s]    : DCV={}s, ALL={}s",
                    self.cal72_acal_dcv_wait_secs, self.cal72_acal_all_wait_secs
                );
                let _ = writeln!(buf, "Status            : {}", self.cal72_status_text);
                for (i, s) in self.cal72_slots.iter().enumerate() {
                    let _ = writeln!(
                        buf,
                        "Slot #{} [{}] : enabled={} label=\"{}\" bus=\"{}\" samples={}",
                        i + 1,
                        s.slot_id,
                        s.enabled,
                        s.label,
                        s.ep_form.to_endpoint().bus_summary(),
                        s.samples.len()
                    );
                }
            }
        }

        let _ = writeln!(
            buf,
            "\n# [Activity & Fault Log — {} entries, chronological oldest -> newest]",
            self.activity_log.len()
        );
        let _ = writeln!(buf, "{}", pandora_transport::ACTIVITY_LOG_HEADER);
        for (ts, lvl, msg) in self.activity_log.iter().rev() {
            let lvl_str = format!("{lvl:?}");
            let _ = writeln!(
                buf,
                "{}",
                pandora_transport::format_activity_log_line(*ts, &lvl_str, msg)
            );
        }

        let _ = writeln!(
            buf,
            "\n# [I/O Stream Log — {} frames, chronological oldest -> newest]",
            self.bus_events.len()
        );
        let _ = writeln!(buf, "{}", pandora_transport::BUS_LOG_HEADER);
        for ev in self.bus_events.iter().rev() {
            let _ = writeln!(buf, "{}", pandora_transport::format_bus_event_pipe_line(ev));
        }

        std::fs::write(&out_path, buf.as_bytes())
            .map_err(|e| format!("Failed writing diagnostic log {}: {e}", out_path.display()))?;
        self.last_saved_debug_log = Some(out_path.clone());

        let ordered_bus: Vec<BusEvent> = self.bus_events.iter().rev().cloned().collect();
        let os_arch = format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH);
        let bundle = pandora_core::write_debug_capture_bundle_in_dir(
            None,
            self.flavor.bin_name(),
            APP_VERSION_TAG,
            APP_GIT_HASH,
            &os_arch,
            self.calibrator_state.as_ref(),
            self.meter_state.as_ref(),
            self.meter_5790a_state.as_ref(),
            self.aborted_banner.as_ref().map(|(r, _)| r.as_str()),
            &ordered_bus,
        )
        .map_err(|e| format!("Failed writing debug bundle: {e}"))?;

        self.last_debug_bundle = Some(bundle);

        self.push_log(
            LogLevel::Success,
            format!("Saved diagnostic log file -> {}", out_path.display()),
        );
        Ok(out_path)
    }

    pub fn formatted_calibrator_id(&self) -> String {
        let base = if let Some(ref c) = self.calibrator_state {
            format!(
                "{} SN {} (FW {})",
                pandora_core::model_display_str(c.model),
                c.serial,
                c.firmware
            )
        } else {
            self.config.calibrator_family.label().to_string()
        };
        let tag = self.config.user_tags.calibrator.trim();
        if tag.is_empty() {
            base
        } else {
            format!("{base} [{tag}]")
        }
    }

    pub fn formatted_meter_id(&self, prefer_5790a: bool) -> String {
        let use_5790a = prefer_5790a
            || (!self.config.has_reference_dmm() && self.config.has_ac_transfer_standard());
        if use_5790a {
            let base = self
                .meter_5790a_state
                .as_ref()
                .map(|m| format!("Fluke {} SN {}", m.model, m.serial))
                .unwrap_or_else(|| "Fluke 5790A AC Measurement Standard".to_string());
            let tag = self.config.user_tags.meter_5790a.trim();
            if tag.is_empty() {
                base
            } else {
                format!("{base} [{tag}]")
            }
        } else if !self.config.has_reference_dmm() {
            "Standalone (No Reference Meter)".to_string()
        } else {
            let base = self
                .meter_state
                .as_ref()
                .map(|m| m.id_string.clone())
                .unwrap_or_else(|| {
                    format!("{} Reference DMM", self.config.primary_dmm.short_label())
                });
            let tag = self.config.user_tags.meter_3458a.trim();
            if tag.is_empty() {
                base
            } else {
                format!("{base} [{tag}]")
            }
        }
    }

    /// Explicitly clears all captured calibration results, Suncal reports, and live sample buffers (#28).
    pub fn clear_all_data_results(&mut self) {
        self.completed_results.clear();
        self.resolved_plans.clear();
        self.suncal_reports.clear();
        self.suncal_running_point = None;
        self.result_link.follow_live();
        self.result_keys.clear();
        self.selected_result_idx = None;
        self.selected_result_indices.clear();
        self.result_selection_anchor = None;
        self.live_pre_samples.clear();
        self.live_post_samples.clear();
        self.active_point_label.clear();
        self.run_index_base = 0;
        self.confirm_clear_results_armed = false;
        self.shared_web
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .completed_results
            .clear();
    }

    /// Saves `completed_results` (with instrument identities, `user_tags`, and full capture
    /// `RunConfiguration`) to a portable `.json` dataset (#21).
    pub fn save_results_dataset_to_path(&mut self, path: &Path) -> Result<PathBuf, String> {
        self.sync_config_from_forms();
        self.sync_ial_context_to_config();
        let cal_id = self.formatted_calibrator_id();
        let meter_id = self.formatted_meter_id(false);
        let written = pandora_core::save_calibration_results_file_with_config(
            &self.completed_results,
            &cal_id,
            &meter_id,
            &self.config.user_tags,
            &self.resolved_plans,
            self.config.bench_setup.as_ref(),
            self.config.footprint_inventory.as_ref(),
            self.config.evaluation_profile.as_ref(),
            Some(&self.config),
            path,
        )?;
        let msg = format!(
            "Saved {} calibration point(s) -> {}",
            self.completed_results.len(),
            written.display()
        );
        self.last_export_banner = Some((true, msg.clone(), vec![written.clone()]));
        self.push_log(LogLevel::Success, msg);
        Ok(written)
    }

    /// Exports all captured RAW sample readings (kept + discarded + environmental) and full
    /// capture-time `RunConfiguration` for `completed_results` to a portable `.raw.json` file.
    pub fn export_raw_results_to_path(&mut self, path: &Path) -> Result<PathBuf, String> {
        self.sync_config_from_forms();
        self.sync_ial_context_to_config();
        let cal_id = self.formatted_calibrator_id();
        let meter_id = self.formatted_meter_id(false);
        let raw_file = pandora_core::PandoraRawDataFile::new(
            self.flavor.bin_name(),
            pandora_core::PandoraRawDataPayload::TestPointProtocol {
                calibrator_id: cal_id,
                meter_id,
                results: self.completed_results.clone(),
            },
        )
        .with_run_config(self.config.clone());
        let total_samples = raw_file.total_raw_samples;
        let written = pandora_core::save_raw_data_file(path, &raw_file)?;
        let msg = format!(
            "Exported RAW data ({} points, {} raw samples) -> {}",
            self.completed_results.len(),
            total_samples,
            written.display()
        );
        self.last_export_banner = Some((true, msg.clone(), vec![written.clone()]));
        self.push_log(LogLevel::Success, msg);
        Ok(written)
    }

    /// Applies an imported capture-time `RunConfiguration` into temporary app state, backs up
    /// the previous live config, syncs IAL & form controls, and records every differing item.
    pub fn apply_imported_config_with_diff(
        &mut self,
        imported: RunConfiguration,
        source_label: String,
    ) {
        self.sync_config_from_forms();
        self.sync_ial_context_to_config();
        let diffs = pandora_core::diff_run_configurations(&self.config, &imported);
        if self.pre_import_config_backup.is_none() {
            self.pre_import_config_backup = Some(Box::new(self.config.clone()));
        }
        self.config = imported;
        if let Some(bs) = self.config.bench_setup.clone() {
            self.block_diagram.bench_setup = bs;
        }
        if let Some(inv) = self.config.footprint_inventory.clone() {
            self.block_diagram.inventory = inv;
        }
        if let Some(ep) = self.config.evaluation_profile.clone() {
            self.evaluation_profile = ep;
        }
        self.cal_ep_form = EndpointFormState::from_endpoint(&self.config.calibrator_endpoint);
        self.meter_ep_form = EndpointFormState::from_endpoint(&self.config.meter_endpoint);
        self.imported_config_diff = Some((source_label, diffs));
    }

    /// Reverts the temporary imported configuration back to the backed-up live app configuration.
    pub fn restore_pre_import_config(&mut self) {
        if let Some(prev) = self.pre_import_config_backup.take() {
            self.config = *prev;
            if let Some(bs) = self.config.bench_setup.clone() {
                self.block_diagram.bench_setup = bs;
            }
            if let Some(inv) = self.config.footprint_inventory.clone() {
                self.block_diagram.inventory = inv;
            }
            if let Some(ep) = self.config.evaluation_profile.clone() {
                self.evaluation_profile = ep;
            }
            self.cal_ep_form = EndpointFormState::from_endpoint(&self.config.calibrator_endpoint);
            self.meter_ep_form = EndpointFormState::from_endpoint(&self.config.meter_endpoint);
            self.imported_config_diff = None;
            self.push_log(
                LogLevel::Info,
                "Restored previous live app configuration.".to_string(),
            );
        }
    }

    /// Imports RAW sample data from a `.raw.json` (or dataset `.json`) file into `completed_results`.
    pub fn import_raw_results_from_path(
        &mut self,
        path: &Path,
        append: bool,
    ) -> Result<usize, String> {
        let raw_file = pandora_core::load_raw_data_file(path)?;
        let imported_cfg = raw_file.run_config.map(|b| *b);
        let results = match raw_file.payload {
            pandora_core::PandoraRawDataPayload::TestPointProtocol { results, .. } => results,
            other => {
                return Err(format!(
                    "RAW file contains {:?} data; import it from that test workspace.",
                    std::mem::discriminant(&other)
                ));
            }
        };
        let loaded_count = results.len();
        let total_samples = raw_file.total_raw_samples;
        if !append {
            if let Some(cfg) = imported_cfg {
                self.apply_imported_config_with_diff(
                    cfg,
                    path.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.display().to_string()),
                );
            }
            self.completed_results = results;
            self.suncal_reports.clear();
            self.suncal_running_point = None;
            self.result_link.follow_live();
            self.result_keys.clear();
            self.selected_result_idx = None;
            self.selected_result_indices.clear();
            self.result_selection_anchor = None;
        } else {
            self.completed_results.extend(results);
        }
        for (idx, r) in self.completed_results.iter_mut().enumerate() {
            r.index = idx;
        }
        self.run_index_base = self.completed_results.len();
        self.resync_result_selection();
        if !self.completed_results.is_empty() && (!append || self.selected_result_idx.is_none()) {
            self.pin_result(0);
            self.selected_result_indices.clear();
            self.selected_result_indices.insert(0);
            self.result_selection_anchor = Some(0);
        }
        let msg = format!(
            "Imported RAW data ({loaded_count} points, {total_samples} raw samples) <- {}",
            path.display()
        );
        self.last_export_banner = Some((true, msg.clone(), vec![path.to_path_buf()]));
        self.push_log(LogLevel::Success, msg);
        Ok(loaded_count)
    }

    /// Loads `RangePointResult` records from a `.json` dataset, either replacing or appending (#21).
    pub fn load_results_dataset_from_path(
        &mut self,
        path: &Path,
        append: bool,
    ) -> Result<usize, String> {
        let (dataset, file_version) = pandora_core::load_calibration_results_file_upgraded(path)?;
        if file_version < pandora_core::record_upgrade::DATASET_SCHEMA_VERSION {
            self.push_log(
                LogLevel::Info,
                format!(
                    "{} was saved in an older file format (version {file_version}) and was upgraded in memory; the file itself is unchanged.",
                    path.display()
                ),
            );
        }
        let loaded_count = dataset.results.len();
        if !append {
            let source_label = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            let imported_cfg = if let Some(cfg) = dataset.run_config {
                *cfg
            } else {
                let mut synthesized = self.config.clone();
                synthesized.user_tags = dataset.user_tags.clone();
                if let Some(bs) = dataset.bench_setup.clone() {
                    synthesized.bench_setup = Some(bs);
                }
                if let Some(inv) = dataset.footprint_inventory.clone() {
                    synthesized.footprint_inventory = Some(inv);
                }
                if let Some(ep) = dataset.evaluation_profile.clone() {
                    synthesized.evaluation_profile = Some(ep);
                }
                synthesized
            };
            self.apply_imported_config_with_diff(imported_cfg, source_label);
            self.completed_results = dataset.results;
            self.resolved_plans = dataset.resolved_plans;
            self.suncal_reports.clear();
            self.suncal_running_point = None;
            self.result_link.follow_live();
            self.result_keys.clear();
            self.selected_result_idx = None;
            self.selected_result_indices.clear();
            self.result_selection_anchor = None;
        } else {
            self.completed_results.extend(dataset.results);
            for plan in dataset.resolved_plans {
                if !self.resolved_plans.iter().any(|p| p.run_id == plan.run_id) {
                    self.resolved_plans.push(plan);
                }
            }
        }
        for (idx, r) in self.completed_results.iter_mut().enumerate() {
            r.index = idx;
        }
        self.run_index_base = self.completed_results.len();
        self.resync_result_selection();
        if !self.completed_results.is_empty() && (!append || self.selected_result_idx.is_none()) {
            self.pin_result(0);
            self.selected_result_indices.clear();
            self.selected_result_indices.insert(0);
            self.result_selection_anchor = Some(0);
        }
        self.confirm_clear_results_armed = false;
        self.shared_web
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .completed_results = self.completed_results.clone();
        let mode_word = if append { "Appended" } else { "Loaded" };
        let msg = format!(
            "{mode_word} {loaded_count} calibration point(s) <- {} (total: {})",
            path.display(),
            self.completed_results.len()
        );
        self.last_export_banner = Some((true, msg.clone(), Vec::new()));
        self.push_log(LogLevel::Success, msg);
        Ok(loaded_count)
    }

    pub fn open_file_with_os_default(path: &Path) {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let mut s = resolved.to_string_lossy().replace('/', "\\");
            if let Some(stripped) = s.strip_prefix(r"\\?\") {
                s = stripped.to_string();
            }
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("cmd.exe")
                .creation_flags(CREATE_NO_WINDOW)
                .raw_arg(format!("/C start \"\" \"{s}\""))
                .spawn();
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(path).spawn();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = std::process::Command::new("xdg-open").arg(path).spawn();
        }
        #[cfg(not(any(target_os = "windows", unix)))]
        {
            let _ = path;
        }
    }

    /// Recomputes record keys after `completed_results` changed and re-resolves everything that
    /// refers to a row: the pinned record's position, the multi-row selection and its anchor.
    /// A pinned record that no longer exists returns the selection to following live.
    pub fn resync_result_selection(&mut self) {
        let new_keys = result_record_keys(&self.completed_results);
        let old_keys = std::mem::take(&mut self.result_keys);
        let positions: std::collections::HashMap<&RecordKey, usize> =
            new_keys.iter().enumerate().map(|(i, k)| (k, i)).collect();
        let remap = |i: usize| old_keys.get(i).and_then(|k| positions.get(k)).copied();
        self.selected_result_indices = self
            .selected_result_indices
            .iter()
            .filter_map(|&i| remap(i))
            .collect();
        self.result_selection_anchor = self.result_selection_anchor.and_then(remap);
        self.selected_result_idx = self.result_link.on_records_changed(&new_keys).index();
        self.result_keys = new_keys;
    }

    /// Pins the record at `idx`: plots and readouts describe it until `follow_live` is called.
    /// An out-of-range position is ignored.
    pub fn pin_result(&mut self, idx: usize) {
        if idx >= self.completed_results.len() {
            return;
        }
        self.result_keys = result_record_keys(&self.completed_results);
        self.result_link.pin(self.result_keys[idx].clone());
        self.selected_result_idx = Some(idx);
    }

    /// A click on a plot mark: pins that record, like a row click, and asks the results table to
    /// scroll to it. An out-of-range position is ignored.
    pub fn select_result_from_plot(&mut self, idx: usize) {
        if idx >= self.completed_results.len() {
            return;
        }
        self.pin_result(idx);
        self.result_selection_anchor = Some(idx);
        self.scroll_to_result = Some(idx);
    }

    /// Returns to following the newest record and scrolls the calibration results table to the last row.
    /// Never happens implicitly while a record is pinned.
    pub fn follow_live(&mut self) {
        self.result_link.follow_live();
        self.selected_result_idx = None;
        if let Some(last_idx) = self.completed_results.len().checked_sub(1) {
            self.scroll_to_result = Some(last_idx);
        }
    }

    /// Index of the point the Results & Plots views describe: the chosen row, else the latest.
    pub fn focused_result_idx(&self) -> Option<usize> {
        self.selected_result_idx
            .filter(|&i| i < self.completed_results.len())
            .or_else(|| self.completed_results.len().checked_sub(1))
    }

    fn suncal_yaml_path(&self, pt: &RangePointResult, as_returned: bool) -> PathBuf {
        let ts = Utc::now().format("%Y%m%d_%H%M%S");
        let stage = if as_returned {
            "as_returned"
        } else {
            "as_found"
        };
        self.config
            .output_dir
            .join(format!("suncal_pt{:02}_{stage}_{ts}.yaml", pt.index + 1))
    }

    pub fn export_suncal_yaml_only_for_point(&mut self, pt: &RangePointResult) {
        self.sync_config_from_forms();
        let as_returned = self.results_stage_as_returned;
        let yaml_path = self.suncal_yaml_path(pt, as_returned);
        match pandora_analysis::gum_mc::export_suncal_yaml_stage(pt, Some(as_returned), &yaml_path)
        {
            Ok(written) => {
                self.push_log(
                    LogLevel::Success,
                    format!("Exported Suncal YAML -> {}", written.display()),
                );
                self.last_export_banner = Some((
                    true,
                    format!("Exported Suncal YAML -> {}", written.display()),
                    vec![written],
                ));
            }
            Err(e) => {
                self.last_export_banner =
                    Some((false, format!("Suncal YAML export failed: {e}"), Vec::new()));
            }
        }
    }

    pub fn trigger_host_suncal_for_point(&mut self, pt: &RangePointResult) {
        if self.suncal_running_point.is_some() {
            return;
        }
        self.sync_config_from_forms();
        let as_returned = self.results_stage_as_returned;
        let yaml_path = self.suncal_yaml_path(pt, as_returned);
        let pt_clone = pt.clone();
        let key = (pt.index, as_returned);
        let (tx, rx) = std::sync::mpsc::channel();
        self.push_log(
            LogLevel::Info,
            format!(
                "Running host Sandia Suncal for Pt #{}: {} ({}) {}...",
                pt.index + 1,
                pt.clean_test_point(false),
                pt.human_function_name(),
                crate::panels::stage::stage_label(as_returned)
            ),
        );
        std::thread::spawn(move || {
            let res = pandora_analysis::gum_mc::export_suncal_yaml_stage(
                &pt_clone,
                Some(as_returned),
                &yaml_path,
            )
            .map_err(|e| format!("Failed writing Suncal YAML {}: {e}", yaml_path.display()))
            .and_then(|written| pandora_analysis::gum_mc::run_host_suncal_on_yaml(&written));
            let _ = tx.send(res);
        });
        self.suncal_running_point = Some((key, rx));
    }

    pub fn open_path_in_os_file_manager(path: &Path) {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let mut s = resolved.to_string_lossy().replace('/', "\\");
            if let Some(stripped) = s.strip_prefix(r"\\?\") {
                s = stripped.to_string();
            }
            let _ = std::process::Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{s}\""))
                .spawn();
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open")
                .arg("-R")
                .arg(path)
                .spawn();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let target = path.parent().unwrap_or(path);
            let _ = std::process::Command::new("xdg-open").arg(target).spawn();
        }
        #[cfg(not(any(target_os = "windows", unix)))]
        {
            let _ = path;
        }
    }

    /// Puts each newly failed bus journal write in the activity log as an Error (once per fault)
    /// and refreshes the standing fault list the header shows.
    pub fn poll_bus_storage_faults(&mut self) {
        for fault in pandora_transport::storage_faults_since(self.storage_fault_seen) {
            self.storage_fault_seen = self.storage_fault_seen.max(fault.seq);
            if fault.source.starts_with("Activity log") {
                self.record_activity_log_entry(Utc::now(), LogLevel::Error, fault.message, false);
            } else {
                self.push_log(LogLevel::Error, fault.message);
            }
        }
        self.bus_storage_faults = pandora_transport::storage_fault_snapshot();
    }

    /// One line naming every standing storage fault, or `None` when storage is healthy or dismissed.
    pub fn storage_fault_summary(&self) -> Option<String> {
        let mut parts: Vec<&str> = self
            .engine_storage_faults
            .values()
            .map(String::as_str)
            .collect();
        parts.extend(self.bus_storage_faults.iter().map(|f| f.message.as_str()));
        if parts.is_empty() {
            None
        } else {
            let summary = format!("STORAGE ERROR: {}", parts.join(" | "));
            if self.dismissed_storage_fault.as_deref() == Some(summary.as_str()) {
                None
            } else {
                Some(summary)
            }
        }
    }

    fn record_activity_log_entry(
        &mut self,
        timestamp: DateTime<Utc>,
        level: LogLevel,
        msg: String,
        persist_to_disk: bool,
    ) {
        if matches!(level, LogLevel::Success | LogLevel::Warn | LogLevel::Error) {
            self.header_toast = Some(HeaderToast {
                message: msg.clone(),
                level,
                created_at: std::time::Instant::now(),
                dismissed: false,
            });
        }
        if persist_to_disk {
            pandora_transport::append_activity_log_entry(timestamp, &format!("{level:?}"), &msg);
        }
        self.activity_log.push_front((timestamp, level, msg));
        while self.activity_log.len() > crate::web_server::MAX_RETAINED_ACTIVITY_LOG {
            self.activity_log.pop_back();
        }
    }

    pub fn push_log(&mut self, level: LogLevel, msg: String) {
        self.record_activity_log_entry(Utc::now(), level, msg, true);
    }

    /// Populates realistic metrology data for `--smoke` and `--capture-screenshots`.
    pub fn seed_demo_data(&mut self) {
        let is_datron_flavor = self.flavor == AppFlavor::Datron4708;
        self.calibrator_state = Some(CalibratorLiveState {
            updated_at: Utc::now(),
            model: if is_datron_flavor {
                CalibratorModel::Datron4808
            } else {
                CalibratorModel::Fluke5720A
            },
            serial: if is_datron_flavor {
                "Datron 4808".into()
            } else {
                "0000100".into()
            },
            firmware: if is_datron_flavor {
                "890088 - 06".into()
            } else {
                "V1.4+B+*".into()
            },
            operate: true,
            high_voltage_active: false,
            function: Some(pandora_instruments::CalFunction::DcVolts),
            output_value: 10.0,
            output_unit: "V".into(),
            frequency_hz: 0.0,
            active_range: if is_datron_flavor {
                "10 V".into()
            } else {
                "11 V".into()
            },
            range_locked: true,
            ext_sense: true,
            ext_guard: false,
            boost_5725a: false,
            cal_switch_enabled: Some(true),
            cal_temp_c: if is_datron_flavor { None } else { Some(23.1) },
            last_fault: None,
            state_certainty: pandora_instruments::HardwareStateCertainty::Verified,
            live_uncert_ppm: Some(3.5),
            cur_post: "NORMAL".into(),
        });
        self.meter_state = Some(Meter3458ALiveState {
            display_state: Some(pandora_instruments::Hp3458ADisplayState::On),
            updated_at: Utc::now(),
            id_string: "HP 3458A".into(),
            active_function: "DCV".into(),
            meter_range: 10.0,
            nplc: 10.0,
            aperture_secs: None,
            target_reads: 10,
            current_read_index: 8,
            latest_reading: Some(10.000_001_4),
            rolling_mean: Some(10.000_001_2),
            rolling_stdev: Some(0.000_000_8),
            spread_ppm: Some(0.24),
            rolling_median: Some(10.000_001_2),
            rolling_min: Some(10.000_000_1),
            rolling_max: Some(10.000_002_3),
            measured_sample_ms: Some(171.4),
            internal_temp_c: Some(31.4),
            last_acal_temp_c: Some(31.2),
            acv_mode: "SETACV SYNC".into(),
            lfilter_on: false,
            acband_hz: None,
            ocomp_on: false,
            delay_secs: None,
            state_certainty: pandora_instruments::HardwareStateCertainty::Verified,
        });
        if self.flavor == AppFlavor::Study3458a {
            self.phase_status = (None, "Ready".into(), 0.0, false);
            self.settling_countdown = None;
        } else if is_datron_flavor {
            self.phase_status = (
                Some(CalibrationPhase::PerformanceVerification),
                "Section 7 Verify: 10 V DCV (R6) [4/22]".into(),
                0.42,
                true,
            );
            self.settling_countdown = Some(("10 V DCV (R6)".into(), 2.4, 5.0));
        } else {
            self.phase_status = (
                Some(CalibrationPhase::RangeAdjustment),
                "Range Adjust: DC11V (10 V) [3/23]".into(),
                0.42,
                true,
            );
            self.settling_countdown = Some(("DC22V (10 V)".into(), 2.4, 5.0));
        }

        let pre_vals = [
            10.000_215, 10.000_219, 10.000_222, 10.000_218, 10.000_224, 10.000_221, 10.000_225,
            10.000_220,
        ];
        let post_vals = [
            10.000_001_5,
            9.999_999_4,
            10.000_000_8,
            10.000_001_2,
            9.999_999_8,
            10.000_000_4,
            10.000_001_1,
            10.000_000_6,
        ];
        self.active_point_label = "10 V".into();
        for (i, &v) in pre_vals.iter().enumerate() {
            self.live_pre_samples.push(LiveSampleEvent {
                point_label: "10 V".into(),
                function: "DCV".into(),
                stage: SampleStage::Pre,
                sample_index: i,
                target_samples: 8,
                elapsed_secs: i as f64 * 0.45,
                nominal: 10.0,
                raw_reading: v,
                error_ppm: ((v - 10.0) / 10.0) * 1e6,
                spec_ppm: 3.3,
                tur: Some(1.25),
                measured_freq_hz: None,
                meter_temp_c: Some(31.4),
                env_temp_c: Some(23.08),
                env_rh_pct: Some(44.2),
                env_pressure_hpa: Some(1013.2),
            });
        }
        for (i, &v) in post_vals.iter().enumerate() {
            self.live_post_samples.push(LiveSampleEvent {
                point_label: "10 V".into(),
                function: "DCV".into(),
                stage: SampleStage::Post,
                sample_index: i,
                target_samples: 8,
                elapsed_secs: i as f64 * 0.45,
                nominal: 10.0,
                raw_reading: v,
                error_ppm: ((v - 10.0) / 10.0) * 1e6,
                spec_ppm: 3.3,
                tur: Some(1.25),
                measured_freq_hz: None,
                meter_temp_c: Some(31.4),
                env_temp_c: Some(23.08),
                env_rh_pct: Some(44.2),
                env_pressure_hpa: Some(1013.2),
            });
        }

        let demo_points = [
            (
                "DCV", "DC220MV", "100 mV", 0.1, 0.1, "V", 8.0, 1.35, 18.4, 0.22,
            ),
            (
                "DCV", "DC2_2V", "1 V", 1.0, 1.0, "V", 3.7, 0.65, -14.2, -0.11,
            ),
            (
                "DCV", "DC11V", "10 V", 10.0, 10.0, "V", 3.3, 0.55, 22.1, 0.08,
            ),
            (
                "OHM", "OHM100", "100 Ω", 100.0, 100.00124, "OHM", 11.0, 2.55, 19.5, 0.35,
            ),
            (
                "OHM", "OHM10K", "10 kΩ", 10_000.0, 9999.9852, "OHM", 9.0, 2.05, -16.8, -0.14,
            ),
            (
                "OHM", "OHM19M", "19 MΩ", 19.0e6, 19.00024e6, "OHM", 47.0, 18.2, 31.0, 1.8,
            ),
        ];
        for (idx, (fn_c, rng, lbl, set_nom, uut_out, u, sp, ref_u, pre_p, post_p)) in
            demo_points.iter().enumerate()
        {
            let jitter = [
                -0.14_f64, 0.11, -0.08, 0.13, -0.06, 0.09, -0.11, 0.07, -0.05, 0.08,
            ];
            let pre_r: Vec<f64> = (0..10)
                .map(|k| {
                    let settle_tail = if k < 2 { (2 - k) as f64 * 0.45 } else { 0.0 };
                    let drift = if idx == 5 {
                        (k as f64 - 5.0) * 0.35
                    } else {
                        0.0
                    };
                    uut_out * (1.0 + (pre_p + settle_tail + drift + jitter[k]) * 1e-6)
                })
                .collect();
            let post_uut_out = *uut_out;
            let post_r: Vec<f64> = (0..10)
                .map(|k| {
                    let settle_tail = if k < 2 { (2 - k) as f64 * 0.30 } else { 0.0 };
                    post_uut_out * (1.0 + (post_p + settle_tail + jitter[9 - k] * 0.7) * 1e-6)
                })
                .collect();
            let sp_val: f64 = *sp;
            let pre_s = SampleBurstStats::compute_with_discard(*uut_out, pre_r, 2, Some(*ref_u));
            let post_s =
                SampleBurstStats::compute_with_discard(post_uut_out, post_r, 2, Some(*ref_u));
            let pct_pre = (pre_s.mean_ppm / sp_val.abs().max(1e-9)) * 100.0;
            let pct_post = (post_s.mean_ppm / sp_val.abs().max(1e-9)) * 100.0;
            let tur = pre_s.full_meas_uncert_ppm.map(|um| sp_val / um);
            self.completed_results.push(RangePointResult {
                index: idx,
                completed_at: Utc::now(),
                phase: CalibrationPhase::RangeAdjustment,
                function: (*fn_c).to_string(),
                range_token: (*rng).to_string(),
                point_label: (*lbl).to_string(),
                nominal_setpoint: Some(*set_nom),
                nominal: post_uut_out,
                unit: (*u).to_string(),
                freq_hz: 0.0,
                measured_freq_hz: None,
                spec_ppm: *sp,
                ref_uncert_ppm: Some(*ref_u),
                tur,
                pre_grade: SpecGrade::from_pct_of_spec(pct_pre),
                post_grade: (idx != 4).then(|| SpecGrade::from_pct_of_spec(pct_post)),
                pct_of_spec_pre: pct_pre,
                pct_of_spec_post: (idx != 4).then_some(pct_post),
                pre_stats: pre_s,
                // Point 5 was verified only: exercises the missing As-Returned presentation.
                post_stats: (idx != 4).then_some(post_s),
                applied_adjustment: Some(-uut_out * pre_p * 1e-6),
                notes: String::new(),
                spec_source: if is_datron_flavor {
                    "Datron 4808 (90 Days)".to_string()
                } else {
                    "UNCERT? live".to_string()
                },
                skipped_reason: None,
                env_temp_c: Some(23.08),
                env_rh_pct: Some(44.2),
                env_pressure_hpa: Some(1013.2),
                env_temp_std_c: Some(0.02),
                env_rh_std_pct: Some(0.15),
                env_pressure_std_hpa: Some(0.08),
                env_sample_count: 10,
                env_temp_samples_c: Vec::new(),
                env_rh_samples_pct: Vec::new(),
                env_pressure_samples_hpa: Vec::new(),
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
                capture_context: None,
                disciplined_audit: None,
                zero_null_offset: None,
            });
        }
        self.resync_result_selection();
        self.pin_result(2);
        self.selected_result_indices.clear();
        self.selected_result_indices.insert(2);
        self.result_selection_anchor = Some(2);

        self.vault_diff = Some(VaultComparison {
            left_label: "Active EEPROM (SN 0000100)".into(),
            right_label: "PREVIOUS Bank".into(),
            total_compared: 67,
            changed_count: 6,
            rows: vec![
                ConstantDiffRow {
                    id: Some(224),
                    name: "A6FJ".into(),
                    category: ConstantCategory::ExternalArtifactRef,
                    left_value: Some(-10.0000185),
                    right_value: Some(1.0),
                    abs_delta: Some(-11.0000185),
                    ppm_delta: None,
                    changed: true,
                },
                ConstantDiffRow {
                    id: Some(389),
                    name: "TW1".into(),
                    category: ConstantCategory::RangeTweakTw,
                    left_value: Some(1.0000184),
                    right_value: Some(1.0),
                    abs_delta: Some(0.0000184),
                    ppm_delta: Some(18.4),
                    changed: true,
                },
                ConstantDiffRow {
                    id: Some(390),
                    name: "TW2".into(),
                    category: ConstantCategory::RangeTweakTw,
                    left_value: Some(0.9999858),
                    right_value: Some(1.0),
                    abs_delta: Some(-0.0000142),
                    ppm_delta: Some(-14.2),
                    changed: true,
                },
                ConstantDiffRow {
                    id: Some(391),
                    name: "TW3".into(),
                    category: ConstantCategory::RangeTweakTw,
                    left_value: Some(1.0000221),
                    right_value: Some(1.0),
                    abs_delta: Some(0.0000221),
                    ppm_delta: Some(22.1),
                    changed: true,
                },
                ConstantDiffRow {
                    id: Some(406),
                    name: "TW18".into(),
                    category: ConstantCategory::RangeTweakTw,
                    left_value: Some(1.0000195),
                    right_value: Some(1.0),
                    abs_delta: Some(0.0000195),
                    ppm_delta: Some(19.5),
                    changed: true,
                },
                ConstantDiffRow {
                    id: Some(410),
                    name: "TW22".into(),
                    category: ConstantCategory::RangeTweakTw,
                    left_value: Some(0.9999832),
                    right_value: Some(1.0),
                    abs_delta: Some(-0.0000168),
                    ppm_delta: Some(-16.8),
                    changed: true,
                },
            ],
        });
        self.last_cal_backup_path = Some(PathBuf::from(
            "reports/0000100_20261203T120000Z.cal5700.json",
        ));
        self.restore_path = "reports/0000100_20261203T120000Z.cal5700.json".into();

        let ep_cal = EndpointConfig::PrologixEthernet {
            host: "192.0.2.50".into(),
            port: 1234,
            pad: 4,
            sad: None,
        };
        let ep_vxi_11 = EndpointConfig::Vxi11Lan {
            host: "192.0.2.10".into(),
            interface: "gpib0".into(),
            pad: 22,
            sad: None,
        };
        let ep_vxi_18 = EndpointConfig::Vxi11Lan {
            host: "192.0.2.10".into(),
            interface: "gpib0".into(),
            pad: 23,
            sad: None,
        };
        let tgt_cal = ep_cal.format_bus_target("Fluke 5720A", false);
        let tgt_m1 = ep_vxi_11.format_bus_target("3458A #1 (Opt 002 Golden)", true);
        let tgt_m3 = ep_vxi_18.format_bus_target("3458A #3 (U180 SN18A)", true);
        let demo_bus = [
            (
                1,
                "prologix-eth",
                tgt_cal.as_str(),
                BusDirection::AddrSwitch,
                "++addr 4",
                false,
                42,
            ),
            (
                2,
                "prologix-eth",
                tgt_cal.as_str(),
                BusDirection::Tx,
                "CAL_RNG DC11V, 10V; OPER; *WAI",
                true,
                185,
            ),
            (
                3,
                "prologix-eth",
                tgt_cal.as_str(),
                BusDirection::Tx,
                "OUT?",
                true,
                94,
            ),
            (
                4,
                "prologix-eth",
                tgt_cal.as_str(),
                BusDirection::Rx,
                "+1.0000000E+01,V,0",
                true,
                620,
            ),
            (
                5,
                "vxi11-lan",
                tgt_m1.as_str(),
                BusDirection::Tx,
                "INBUF ON; ACAL DCV",
                true,
                410,
            ),
            (
                6,
                "vxi11-lan",
                tgt_m3.as_str(),
                BusDirection::Tx,
                "INBUF ON; ACAL DCV",
                true,
                395,
            ),
            (
                7,
                "vxi11-lan",
                tgt_m1.as_str(),
                BusDirection::Tx,
                "CAL? 72",
                true,
                140,
            ),
            (
                8,
                "vxi11-lan",
                tgt_m1.as_str(),
                BusDirection::Rx,
                "+9.97711420E-01",
                true,
                1_850,
            ),
        ];
        for (seq, bk, tgt, dir, pay, eoi, us) in demo_bus.into_iter().rev() {
            self.bus_events.push_back(BusEvent {
                seq,
                timestamp: Utc::now(),
                backend: bk.into(),
                target: tgt.into(),
                direction: dir,
                payload: pay.into(),
                eoi,
                stb: None,
                elapsed_us: us,
            });
        }
        self.push_log(
            LogLevel::Success,
            "Connected: Fluke 5720A SN 0000100 (FW V1.4+B+*) + HP 3458A (REV 9,2)".into(),
        );
        self.push_log(
            LogLevel::Info,
            "Saved mandatory pre-campaign backup -> reports/0000100_20261203T120000Z.cal5700.json"
                .into(),
        );

        // Populate 10 days (40 cycles @ 6h) across 4 simulated 3458A units so `--smoke` and
        // `--capture-screenshots` exercise stacked drift/temp/noise/tempco plots and SN18A tables.
        let t0 = Utc::now() - chrono::Duration::days(10);
        let specs = [
            (
                0usize,
                "3458A #1 (Opt 002 Golden)",
                "MY45040325 REV 9,2",
                0.997_711_42,
                34.9,
                0.008,
                -0.11,
                0.0075,
                0.020,
            ),
            (
                1usize,
                "3458A #2 (Bench Std)",
                "US28031412 REV 9,2",
                0.998_104_15,
                36.8,
                -0.021,
                -0.24,
                0.0102,
                -0.045,
            ),
            (
                2usize,
                "3458A #3 (U180 SN18A)",
                "2823A09184 REV 8,2",
                0.996_892_30,
                38.2,
                0.480,
                -0.31,
                0.0285,
                0.410,
            ),
            (
                3usize,
                "3458A #4 (Warm Tempco)",
                "US28034099 REV 9,2",
                0.997_340_88,
                40.6,
                -0.038,
                -0.62,
                0.0138,
                0.085,
            ),
        ];
        for (idx, lbl, m_id, c0, base_t, alpha, beta, noise_base, ap_off) in specs {
            if let Some(slot) = self.cal72_slots.get_mut(idx) {
                slot.label = lbl.to_string();
                slot.enabled = true;
                slot.visible_on_plot = true;
                let mut samples = Vec::with_capacity(41);
                let vref_0 = 7.180_754_4 - (idx as f64) * 0.004_110;
                for k in 0..=40 {
                    let h = (k as f64) * 6.0;
                    let d = h / 24.0;
                    let phase = d * 2.0 * std::f64::consts::PI;
                    let dt = 1.35 * phase.sin() + 0.45 * (phase * 0.37).cos();
                    let jitter = (((k * 17 + idx * 7) % 11) as f64 - 5.0) * 0.006;
                    let temp_c = base_t + dt;
                    // Slot 0 includes an external 10V CAL adjustment step (-1.20 ppm on LTZ CAL? 2,1)
                    // at day 5.0 (`k == 20`), exercising LTZ step rescaling cleanly.
                    let ext_ltz_ppm = if idx == 0 && k >= 20 {
                        -1.20 - 0.018 * (d - 5.0)
                    } else {
                        -0.012 * d
                    };
                    let vref = vref_0 * (1.0 + ext_ltz_ppm * 1e-6);
                    let r40k = 39_999.871_4 * (1.0 + (0.014 * d) * 1e-6);
                    let step_jump = if idx == 2 && k >= 28 { -1.35 } else { 0.0 };
                    let quad_curv = if idx == 3 { -0.048 * dt * dt } else { 0.0 };
                    let hys = if idx == 3 { 0.055 * phase.cos() } else { 0.0 };
                    let circuit_ppm = alpha * d + beta * dt + quad_curv + hys + step_jump + jitter;
                    let raw_ppm = circuit_ppm + ext_ltz_ppm;
                    let cal72 = c0 * (1.0 + raw_ppm * 1e-6);
                    let n_jit = 1.0 + (((k * 13 + idx * 5) % 7) as f64 - 3.0) * 0.04;
                    let mut extra = BTreeMap::new();
                    for c_idx in 1..=253u16 {
                        let canon = pandora_core::canonical_constant_key_for_index(c_idx);
                        let val = match c_idx {
                            1 => r40k,
                            2 => vref,
                            3..=12 => ((c_idx as f64 - 7.5) * 1.2e-7) + dt * 2.0e-9,
                            13..=48 => ((c_idx as f64 - 30.0) * 1.5e-4) + dt * 1.0e-5,
                            49..=57 => ((c_idx as f64 - 53.0) * 2.0e-5) + dt * 4.0e-6,
                            58..=60 => base_t,
                            61 => 2048.0 + (idx as f64) * 3.0,
                            62..=69 => ((c_idx as f64 - 65.0) * 1.0e-12) + dt * 2.0e-13,
                            70 => 0.999_964_80 * (1.0 + (raw_ppm * 0.92) * 1e-6),
                            71 => 1.000_045_20 * (1.0 + (raw_ppm * 0.94) * 1e-6),
                            72 => cal72,
                            73 => cal72 * 1.000_142,
                            74 => cal72 * 0.999_918,
                            75..=92 => {
                                let base_g = 1.0 + ((c_idx as f64 - 83.0) * 18.5e-6);
                                base_g * (1.0 + (0.013 * d - 0.16 * dt + jitter) * 1e-6)
                            }
                            93..=100 => {
                                let base_i = 1.0 + ((c_idx as f64 - 96.5) * 24.0e-6);
                                base_i * (1.0 + (0.018 * d - 0.21 * dt + jitter) * 1e-6)
                            }
                            101 | 102 => 128.0 + ((c_idx + idx as u16) % 9) as f64,
                            103 => 1.000_210 * (1.0 + (raw_ppm * 0.85) * 1e-6),
                            104 | 105 => 1.2e-12 * (1.0 + 0.02 * dt),
                            106 => 10_000_120.0 * (1.0 - 3.5e-6 * dt),
                            107..=112 => 1.0 + ((c_idx as f64 - 109.5) * 1.5e-5) + jitter * 1e-6,
                            113..=174 => -1.20 + ((c_idx % 12) as f64) * 0.22 + jitter * 1e-6,
                            175 => temp_c - 0.05,
                            176 => temp_c - 0.06,
                            177 => temp_c - 0.08,
                            178..=204 => 2048.0 + ((c_idx % 17) as f64 - 8.0) * 6.0 + dt * 0.15,
                            205..=221 => ((c_idx as f64 - 213.0) * 2.5e-5) + dt * 1.2e-6,
                            222..=235 => {
                                let base_ac = 1.0 + ((c_idx as f64 - 228.0) * 42.0e-6);
                                base_ac * (1.0 + (0.022 * d - 0.31 * dt + jitter) * 1e-6)
                            }
                            236..=241 => ((c_idx as f64 - 238.5) * 3.0e-5) + dt * 1.5e-6,
                            242..=245 => {
                                1.000_012 * (1.0 + (0.010 * d - 0.12 * dt + jitter) * 1e-6)
                            }
                            246..=253 => 128.0 + ((c_idx - 246) as f64) * 7.0,
                            _ => 1.0,
                        };
                        extra.insert(canon, val);
                    }
                    extra.insert("CAL59_EXT_TEMP".into(), base_t);
                    samples.push(Cal72Sample {
                        timestamp_utc: t0 + chrono::Duration::hours((k as i64) * 6),
                        elapsed_hours: h,
                        slot_id: slot.slot_id.clone(),
                        meter_id: m_id.into(),
                        event_kind: "ACAL_DCV".into(),
                        temp_c,
                        temp_imputed: false,
                        cal72,
                        cal72_ppm: 0.0,
                        cal73: Some(cal72 * 1.000_142),
                        cal_40k_ohm: Some(r40k),
                        cal_7v_ref: Some(vref),
                        calnum: Some(if idx == 0 && k >= 20 { 43 } else { 42 }),
                        dcv_mean_v: Some(1.1e-8),
                        rms_noise_ppm: Some(noise_base * n_jit),
                        allan_dev_ppm: Some(noise_base * 0.72 * n_jit),
                        nplc1_vs_100_ppm: Some(ap_off + jitter * 1.5),
                        err_codes: String::new(),
                        extra_constants: extra,
                        env_temp_c: Some(23.05 + 0.04 * dt),
                        env_rh_pct: Some(44.2 + 0.25 * phase.sin()),
                        env_pressure_hpa: Some(1013.2 + 0.12 * phase.cos()),
                        calstr: "2026-11-15 DEMO CAL".into(),
                        annotation: None,
                    });
                }
                renormalize_samples(&mut samples);
                slot.analysis = analyze_slot_with_limit(
                    &slot.slot_id,
                    &samples,
                    self.cal72_drift_limit_ppm_day,
                );
                slot.samples = samples;
                slot.refresh_sample_caches();
            }
        }
        self.cal72_active = true;
        self.cal72_setup_open = false;
        self.cal72_selected_slot_idx = 2; // Focus SN18A U180 unit in findings/projections
        self.cal72_next_due_utc = Some(Utc::now() + chrono::Duration::minutes(214));
        self.cal72_status_text = "Background active — polled 4 units (10.0 d span)".into();

        // Seed realistic 21-point (-10 V .. +10 V) multi-meter Linearity Sweep demo curve
        {
            let is_datron = self.flavor == AppFlavor::Datron4708;
            let rng_tok = if is_datron { "R6" } else { "DC11V" };
            self.service_linearity_ws.linearity.sweep.range_token = rng_tok.to_string();
            let mut lin_pts = Vec::with_capacity(21);
            for si in 0..21usize {
                let pct = -100.0 + (si as f64) * 10.0;
                let nom = (pct / 100.0) * 10.0;
                let s_curve = 0.068 * (nom / 10.0 * std::f64::consts::PI).sin()
                    - 0.019 * (2.0 * nom / 10.0 * std::f64::consts::PI).sin();
                let aux_curve = -0.052 * (nom / 10.0 * std::f64::consts::PI).sin()
                    + 0.015 * (nom / 10.0 * std::f64::consts::PI).cos();
                let meas = nom + (s_curve + 0.35 * (nom / 10.0)) * 10.0 * 1e-6;
                let aux_meas = nom + (aux_curve + 0.28 * (nom / 10.0)) * 10.0 * 1e-6;
                lin_pts.push(pandora_core::LinearityPointRecord {
                    step_index: si,
                    sweep_order_index: si,
                    completed_at: Utc::now(),
                    function: "DCV".to_string(),
                    range_token: rng_tok.to_string(),
                    pct_full_scale: pct,
                    nominal: nom,
                    unit: "V".to_string(),
                    freq_hz: 0.0,
                    measured_mean: meas,
                    measured_median: meas,
                    raw_error_ppm_fs: ((meas - nom) / 10.0) * 1e6,
                    inl_residual_ppm_fs: s_curve,
                    stdev_ppm_fs: 0.018 + ((si % 3) as f64) * 0.005,
                    kept_samples: 12,
                    discarded_samples: 4,
                    meter_temp_c: Some(36.2 + (si as f64) * 0.01),
                    env_temp_c: Some(23.14),
                    env_rh_pct: Some(44.3),
                    env_pressure_hpa: Some(1013.1),
                    aux_readings: vec![pandora_core::LinearityMeterReading {
                        label: "HP 3458A #2 (HFL)".to_string(),
                        measured_mean: aux_meas,
                        raw_error_ppm_fs: ((aux_meas - nom) / 10.0) * 1e6,
                        inl_residual_ppm_fs: aux_curve,
                        stdev_ppm_fs: 0.015 + ((si % 2) as f64) * 0.004,
                        meter_temp_c: Some(35.8),
                        raw_readings: vec![aux_meas; 12],
                        discarded_readings: Vec::new(),
                    }],
                    raw_readings: vec![meas; 12],
                    discarded_readings: Vec::new(),
                    annotation: None,
                    spec_ppm: None,
                    ref_uncert_ppm: None,
                    tur: None,
                    pct_of_spec: None,
                    grade: None,
                    spec_source: None,
                    capture_context: None,
                });
            }
            pandora_core::compute_best_fit_inl_ppm_fs(&mut lin_pts, 10.0);
            self.service_linearity_ws.linearity.records = lin_pts;
        }

        // Seed realistic 18-point 2D AC Flatness demo curve (3 amplitudes × 6 frequencies)
        {
            let is_datron = self.flavor == AppFlavor::Datron4708;
            let amps = [1.0_f64, 3.0, 10.0];
            let freqs = [100.0_f64, 1_000.0, 10_000.0, 50_000.0, 100_000.0, 300_000.0];
            let mut ac_pts = Vec::with_capacity(amps.len() * freqs.len());
            let mut p_idx = 0usize;
            for (ai, &amp) in amps.iter().enumerate() {
                let rng_tok = if is_datron {
                    if amp <= 1.0 {
                        "R5"
                    } else {
                        "R6"
                    }
                } else if amp <= 2.2 {
                    "AC2.2V"
                } else {
                    "AC22V"
                };
                for (fi, &f_hz) in freqs.iter().enumerate() {
                    let mid_gain_ppm = 12.0 + (ai as f64) * 4.5;
                    let hf_rolloff_ppm = -0.000_000_001_4 * f_hz * f_hz + 0.000_06 * f_hz - 0.06;
                    let lf_droop_ppm = if f_hz < 250.0 { -4.2 } else { 0.0 };
                    let err_ppm = mid_gain_ppm + hf_rolloff_ppm + lf_droop_ppm;
                    let meas = amp * (1.0 + err_ppm * 1e-6);
                    let abs_err = meas - amp;
                    let err_pct = err_ppm * 1e-4;
                    let err_db = 20.0 * (meas / amp).log10();
                    let spec_ppm = if f_hz <= 10_000.0 {
                        65.0
                    } else if f_hz <= 100_000.0 {
                        140.0
                    } else {
                        420.0
                    };
                    ac_pts.push(pandora_core::AcFlatnessPointRecord {
                        point_index: p_idx,
                        amp_index: ai,
                        freq_index: fi,
                        completed_at: Utc::now(),
                        function: "ACV".to_string(),
                        range_token: rng_tok.to_string(),
                        programmed_amplitude: amp,
                        unit: "V".to_string(),
                        programmed_freq_hz: f_hz,
                        measured_freq_hz: Some(f_hz),
                        measured_mean: meas,
                        measured_median: meas,
                        abs_error: abs_err,
                        error_ppm: err_ppm,
                        error_pct: err_pct,
                        error_db: err_db,
                        flatness_vs_ref_ppm: None,
                        stdev_ppm: 1.8 + (fi as f64) * 0.45,
                        ref_uncert_ppm: Some(if f_hz <= 20_000.0 { 18.0 } else { 45.0 }),
                        uut_spec_ppm: Some(spec_ppm),
                        pct_of_spec: Some((err_ppm.abs() / spec_ppm) * 100.0),
                        kept_samples: 8,
                        discarded_samples: 2,
                        meter_temp_c: Some(31.4),
                        env_temp_c: Some(23.10),
                        env_rh_pct: Some(44.2),
                        env_pressure_hpa: Some(1013.2),
                        raw_readings: vec![meas; 8],
                        discarded_readings: Vec::new(),
                        is_reference_point: false,
                        annotation: None,
                        tur: None,
                        grade: None,
                        spec_source: None,
                        capture_context: None,
                    });
                    p_idx += 1;
                }
            }
            pandora_core::recompute_ac_flatness_relative_metrics(&mut ac_pts, 1_000.0);
            self.ac_flatness_ws.sweep.freq_stop_hz = 300_000.0;
            self.ac_flatness_ws.records = ac_pts;
        }
        self.run_index_base = self.completed_results.len();

        // Mirror seeded state into SharedWebSnapshot as well
        self.sync_shared_web_security();
        {
            let mut g = self.shared_web.write().unwrap_or_else(|e| e.into_inner());
            g.calibrator_state = self.calibrator_state.clone();
            g.meter_state = self.meter_state.clone();
            g.phase_status = self.phase_status.clone();
            g.settling_countdown = self.settling_countdown.clone();
            g.completed_results = self.completed_results.clone();
            g.completed_results_epoch = g.completed_results_epoch.wrapping_add(1).max(1);
            g.activity_log = self.activity_log.clone();
            g.cal72_active = self.cal72_active;
            g.cal72_next_due_utc = self.cal72_next_due_utc;
            g.cal72_status_text = self.cal72_status_text.clone();
            g.cal72_slots = self
                .cal72_slots
                .iter()
                .map(|s| WebSlotView {
                    slot_id: s.slot_id.clone(),
                    label: s.label.clone(),
                    enabled: s.enabled,
                    csv_path: s.csv_path.clone(),
                    samples: s.samples.clone(),
                    samples_epoch: 1,
                    analysis: s.analysis.clone(),
                })
                .collect();
        }
    }

    fn drive_screenshot_tour(&mut self, ctx: &egui::Context) {
        let mut received_img = None;
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Screenshot { image, .. } = ev {
                    received_img = Some(image.clone());
                }
            }
        });

        let Some(ref mut tour) = self.screenshot_tour else {
            return;
        };
        let mut tour_pin: Option<Option<usize>> = None;

        let cal57xx_plan: &[(ThemeMode, WorkspaceTab, usize, u8, &str)] = &[
            (
                ThemeMode::Dark,
                WorkspaceTab::Connect,
                PlotsPanel::OVERVIEW,
                0,
                "57xx_01_connect_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Workflow,
                PlotsPanel::OVERVIEW,
                0,
                "57xx_02_workflow_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::Workflow,
                PlotsPanel::OVERVIEW,
                0,
                "57xx_03_workflow_light.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::OVERVIEW,
                0,
                "57xx_04_overview_gauge_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::OVERVIEW,
                0,
                "57xx_05_overview_gauge_light.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                0,
                "57xx_06_sample_detail_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Vault,
                PlotsPanel::OVERVIEW,
                0,
                "57xx_09_service_linearity_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::ServiceAndLinearity,
                PlotsPanel::SAMPLES,
                0,
                "57xx_10_linearity_sweep_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Workflow,
                PlotsPanel::OVERVIEW,
                3,
                "57xx_07_fresh_session_modal_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Workflow,
                PlotsPanel::OVERVIEW,
                4,
                "57xx_08_pentahose_hexahose_modal_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::OVERVIEW,
                5,
                "57xx_11_gum_mc_jcgm101_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                6,
                "57xx_20_as_returned_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                6,
                "57xx_21_as_returned_light.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                7,
                "57xx_22_missing_as_returned_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                0,
                "57xx_23_sample_detail_light.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                8,
                "57xx_24_empty_results_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Adjustments,
                PlotsPanel::OVERVIEW,
                9,
                "57xx_30_adjust_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::Adjustments,
                PlotsPanel::OVERVIEW,
                9,
                "57xx_31_adjust_light.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Adjustments,
                PlotsPanel::OVERVIEW,
                10,
                "57xx_32_store_approval_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Workflow,
                PlotsPanel::OVERVIEW,
                13,
                "57xx_30_wiring_gate_dark.png",
            ),
        ];

        let datron_plan: &[(ThemeMode, WorkspaceTab, usize, u8, &str)] = &[
            (
                ThemeMode::Dark,
                WorkspaceTab::Connect,
                PlotsPanel::OVERVIEW,
                0,
                "datron_01_connect_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Workflow,
                PlotsPanel::OVERVIEW,
                0,
                "datron_02_workflow_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::Workflow,
                PlotsPanel::OVERVIEW,
                0,
                "datron_03_workflow_light.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::OVERVIEW,
                0,
                "datron_04_results_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::ServiceAndLinearity,
                PlotsPanel::OVERVIEW,
                0,
                "datron_05_linearity_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                6,
                "datron_20_as_returned_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                6,
                "datron_21_as_returned_light.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                7,
                "datron_22_missing_as_returned_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                0,
                "datron_23_sample_detail_light.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::GraphAndResults,
                PlotsPanel::SAMPLES,
                8,
                "datron_24_empty_results_dark.png",
            ),
            (
                ThemeMode::Dark,
                WorkspaceTab::Adjustments,
                PlotsPanel::OVERVIEW,
                9,
                "datron_30_adjust_dark.png",
            ),
            (
                ThemeMode::Light,
                WorkspaceTab::Adjustments,
                PlotsPanel::OVERVIEW,
                9,
                "datron_31_adjust_light.png",
            ),
        ];

        let study3458a_plan: &[(ThemeMode, DriftLabSubView, usize, bool, u8, &str)] = &[
            (
                ThemeMode::Dark,
                DriftLabSubView::StackedMonitor,
                0,
                false,
                0,
                "3458a_01_stacked_monitor_dark.png",
            ),
            (
                ThemeMode::Light,
                DriftLabSubView::StackedMonitor,
                0,
                false,
                0,
                "3458a_02_stacked_monitor_light.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::StackedMonitor,
                0,
                true,
                0,
                "3458a_03_small_multiples_dark.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::StackedMonitor,
                0,
                false,
                3,
                "3458a_04_fresh_session_modal_dark.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::UnitAnalyzer(0),
                0,
                false,
                0,
                "3458a_05_analyzer_drift_residuals_dark.png",
            ),
            (
                ThemeMode::Light,
                DriftLabSubView::UnitAnalyzer(2),
                0,
                false,
                0,
                "3458a_06_analyzer_drift_residuals_light.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::UnitAnalyzer(3),
                1,
                false,
                0,
                "3458a_07_analyzer_hysteresis_dark.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::UnitAnalyzer(2),
                2,
                false,
                0,
                "3458a_08_analyzer_projections_dark.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::SetupAndSchedule,
                0,
                false,
                0,
                "3458a_09_analyzer_allan_loglog_dark.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::GpibBusMonitor,
                0,
                false,
                0,
                "3458a_10_gpib_bus_monitor_dark.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::UnitAnalyzer(0),
                4,
                false,
                0,
                "3458a_12_all_253_constants_dark.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::UnitAnalyzer(0),
                0,
                false,
                11,
                "3458a_20_cursor_dark.png",
            ),
            (
                ThemeMode::Light,
                DriftLabSubView::UnitAnalyzer(0),
                0,
                false,
                11,
                "3458a_21_cursor_light.png",
            ),
            (
                ThemeMode::Dark,
                DriftLabSubView::UnitAnalyzer(0),
                0,
                false,
                12,
                "3458a_22_empty_history_dark.png",
            ),
        ];

        let total_steps = match self.flavor {
            AppFlavor::Calibration | AppFlavor::Cal57xx => cal57xx_plan.len(),
            AppFlavor::Datron4708 => datron_plan.len(),
            AppFlavor::Study3458a => study3458a_plan.len(),
        };

        if let Some(img) = received_img {
            let filename_opt = match self.flavor {
                AppFlavor::Calibration | AppFlavor::Cal57xx => {
                    cal57xx_plan.get(tour.step).map(|t| t.4)
                }
                AppFlavor::Datron4708 => datron_plan.get(tour.step).map(|t| t.4),
                AppFlavor::Study3458a => study3458a_plan.get(tour.step).map(|t| t.5),
            };
            if let Some(filename) = filename_opt {
                let path = tour.out_dir.join(filename);
                let _ = crate::screenshot::save_color_image_png(&img, &path);
            }
            tour.step += 1;
            tour.frames_waited = 0;
            tour.requested_this_step = false;
        }

        if tour.step >= total_steps {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        match self.flavor {
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                let active_plan = if self.config.calibrator_family.is_datron() {
                    datron_plan
                } else {
                    cal57xx_plan
                };
                let (t_mode, ws_tab, p_tab, modal_kind, _) = active_plan[tour.step];
                if ws_tab == WorkspaceTab::ServiceAndLinearity {
                    self.service_linearity_ws.active_subtab =
                        if self.flavor == AppFlavor::Datron4708 || p_tab == PlotsPanel::SAMPLES {
                            1
                        } else {
                            0
                        };
                }
                if self.theme_mode != t_mode {
                    self.theme_mode = t_mode;
                    self.style_dirty = true;
                }
                self.top_area = TopFunctionalArea::Calibration;
                self.active_workspace = ws_tab;
                self.plot_tab = p_tab;
                self.gum_view_mode = usize::from(modal_kind == 5);
                self.config_modal_open = modal_kind == 2;
                self.fresh_session_modal_open = modal_kind == 3;
                self.wiring_guide_modal_open = modal_kind == 4;
                if modal_kind == 4 {
                    self.wiring_guide_tab = 4; // 2W Guarded High-Resistance (>= 10 MOhm)
                }
                self.pending_gate = None;
                self.results_stage_as_returned = matches!(modal_kind, 6 | 7);
                match modal_kind {
                    6 => tour_pin = Some(Some(2)),
                    7 => tour_pin = Some(Some(4)),
                    8 => {
                        self.completed_results.clear();
                        tour_pin = Some(None);
                    }
                    9 | 10 => {
                        self.config.adjustments_unlocked = true;
                        // `tour` borrows part of `self`, so set the mode field directly.
                        self.config.operation_mode =
                            pandora_core::OperationMode::FullRangeAdjustment57xx;
                        self.selected_adjustment_mode =
                            pandora_core::OperationMode::FullRangeAdjustment57xx;
                        if modal_kind == 10 {
                            self.config.operation_mode =
                                pandora_core::OperationMode::ArtifactAdjustment57xx;
                            self.selected_adjustment_mode =
                                pandora_core::OperationMode::ArtifactAdjustment57xx;
                            self.pending_gate = Some((
                                1,
                                pandora_core::OperatorGate::ConfirmCalStore {
                                    shift_report: "Simulated shift report for visual QA".into(),
                                },
                            ));
                        }
                    }
                    13 => {
                        let group = pandora_core::WiringGroup::DmmVoltageLeads;
                        let (title, instructions) = pandora_core::describe_wiring_group(group);
                        self.pending_gate_context = pandora_core::GateContext {
                            calibrator: pandora_core::GateCalibrator::Fluke57xx,
                            standby_confirmed: true,
                            simulated: true,
                        };
                        self.pending_gate = Some((
                            1,
                            pandora_core::OperatorGate::WiringChange {
                                group,
                                title,
                                instructions,
                            },
                        ));
                    }
                    _ => {}
                }
            }
            AppFlavor::Study3458a => {
                let (t_mode, d_sub, an_tab, small_mult, modal_kind, _) = study3458a_plan[tour.step];
                if self.theme_mode != t_mode {
                    self.theme_mode = t_mode;
                    self.style_dirty = true;
                }
                self.top_area = TopFunctionalArea::DriftLab;
                self.drift_subview = d_sub;
                self.cal72_analyzer_subtab = an_tab;
                self.cal72_stack_per_unit_cards = small_mult;
                self.config_modal_open = modal_kind == 2;
                self.fresh_session_modal_open = modal_kind == 3;
                self.wiring_guide_modal_open = modal_kind == 4;
                if modal_kind == 4 {
                    self.wiring_guide_tab = 1; // 6-Wire Hexahose (+ V-GUARD / Shield + MFC AUX -> 3458A I)
                }
                self.pending_gate = None;
                if modal_kind == 11 {
                    ctx.data_mut(|d| {
                        d.insert_temp(egui::Id::new(("study_time_cursor", 0_usize)), 4.25_f64);
                    });
                }
                if modal_kind == 12 {
                    if let Some(slot) = self.cal72_slots.first_mut() {
                        slot.samples.clear();
                    }
                    self.cal72_plot_bounds_nonce = 999;
                }
            }
        }

        tour.frames_waited += 1;
        if tour.frames_waited >= 25 && !tour.requested_this_step {
            tour.requested_this_step = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        ctx.request_repaint();
        // `tour` borrows part of `self`; the selection helpers need the whole of it.
        match tour_pin {
            Some(Some(row)) => self.pin_result(row),
            Some(None) => {
                self.result_keys.clear();
                self.follow_live();
            }
            None => {}
        }
    }

    fn show_graph_and_results(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let avail = ui.available_height();
        let default_plot_h = if self.plot_tab == PlotsPanel::OVERVIEW && self.gum_view_mode == 0 {
            (avail * 0.46).clamp(300.0, 460.0)
        } else {
            (avail * 0.50).clamp(280.0, 480.0)
        };
        let plot_h_id = egui::Id::new("results_plots_chart_height_px");
        let mut plot_h = ui
            .ctx()
            .data_mut(|d| d.get_persisted::<f32>(plot_h_id))
            .unwrap_or(default_plot_h)
            .clamp(220.0, 900.0);
        let table_min_h = (avail - plot_h - 24.0).max(360.0);

        egui::ScrollArea::vertical()
            .id_salt("results_plots_page_vscroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = ui.available_width();
                ui.allocate_ui(egui::vec2(width, plot_h), |ui| {
                    PlotsPanel::show(self, ui, pal);
                });

                // Draggable horizontal resize handle so charts remain manually resizable.
                let (handle_rect, handle_resp) =
                    ui.allocate_exact_size(egui::vec2(width, 10.0), egui::Sense::click_and_drag());
                if handle_resp.hovered() || handle_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                if handle_resp.dragged() {
                    plot_h = (plot_h + handle_resp.drag_delta().y).clamp(220.0, 900.0);
                    ui.ctx().data_mut(|d| d.insert_persisted(plot_h_id, plot_h));
                }
                if handle_resp.double_clicked() {
                    plot_h = default_plot_h;
                    ui.ctx().data_mut(|d| d.insert_persisted(plot_h_id, plot_h));
                }
                let line_col = if handle_resp.dragged() {
                    pal.accent
                } else if handle_resp.hovered() {
                    pal.text_secondary
                } else {
                    pal.border
                };
                let cy = handle_rect.center().y;
                ui.painter().line_segment(
                    [
                        egui::pos2(handle_rect.left() + 8.0, cy),
                        egui::pos2(handle_rect.right() - 8.0, cy),
                    ],
                    egui::Stroke::new(1.5_f32, line_col),
                );
                let grip_w = 36.0;
                let cx = handle_rect.center().x;
                ui.painter().line_segment(
                    [
                        egui::pos2(cx - grip_w * 0.5, cy - 2.0),
                        egui::pos2(cx + grip_w * 0.5, cy - 2.0),
                    ],
                    egui::Stroke::new(1.5_f32, line_col),
                );
                ui.painter().line_segment(
                    [
                        egui::pos2(cx - grip_w * 0.5, cy + 2.0),
                        egui::pos2(cx + grip_w * 0.5, cy + 2.0),
                    ],
                    egui::Stroke::new(1.5_f32, line_col),
                );
                handle_resp.on_hover_text("Drag to resize chart height (double-click to reset)");

                ui.add_space(4.0);
                // Let ResultsPanel expand to its natural height inside the outer page scroll
                // so selection viewport clipping matches the true visible scroll window.
                ui.vertical(|ui| {
                    ui.set_min_width(width);
                    ui.set_min_height(table_min_h);
                    self.last_inner_split_bottom_rect = Some(ui.max_rect());
                    ResultsPanel::show(self, ui, pal);
                });
            });
    }

    /// Returns `true` when the active calibrator + meter combination supports Wideband AC (WBV):
    /// - Fluke 57xx: requires Fluke 5790A/B enabled with WBV option.
    /// - Datron 4808: requires Option 70 Wideband.
    /// - All other calibrators (4708, 4200A, 5440A/B, 5450A): not supported.
    pub fn wbv_option_available(&self) -> bool {
        use pandora_core::CalibratorFamily;
        match self.config.calibrator_family {
            CalibratorFamily::Datron4808 => self.config.datron_opt_70_wideband,
            CalibratorFamily::Fluke5700A
            | CalibratorFamily::Fluke5700Aep
            | CalibratorFamily::Fluke5720A
            | CalibratorFamily::Fluke5730A => {
                self.config.has_ac_transfer_standard()
                    && self.meter_5790a_state.as_ref().map_or(true, |s| s.has_wbnd)
            }
            _ => false,
        }
    }

    /// Returns `true` when the active calibrator supports AC Flatness sweeps (ACV/ACI).
    pub fn ac_flatness_available(&self) -> bool {
        !self.config.calibrator_family.is_dcv_only()
            && !self.config.calibrator_family.is_resistance_only()
    }

    /// Returns `true` when the active calibrator supports Linearity / INL sweeps.
    pub fn linearity_available(&self) -> bool {
        !self.config.calibrator_family.is_resistance_only()
    }

    /// Triggers the context-appropriate run from the global left-pane Start button.
    pub fn trigger_global_start(&mut self) {
        self.sync_config_from_forms();
        self.persist_local_state();
        match self.active_workspace {
            WorkspaceTab::ServiceAndLinearity => {
                for (m, form) in self
                    .service_linearity_ws
                    .linearity
                    .sweep
                    .aux_meters
                    .iter_mut()
                    .zip(self.service_linearity_ws.linearity.aux_forms.iter())
                {
                    m.endpoint = form.to_endpoint();
                }
                if self
                    .service_linearity_ws
                    .linearity
                    .sweep
                    .keep_data_on_reruns
                {
                    self.service_linearity_ws.linearity.rerun_base_len =
                        self.service_linearity_ws.linearity.records.len();
                } else {
                    self.service_linearity_ws.linearity.records.clear();
                    self.service_linearity_ws.linearity.rerun_base_len = 0;
                    self.service_linearity_ws.linearity.suncal_reports.clear();
                    self.service_linearity_ws.linearity.suncal_pending = None;
                }
                self.service_linearity_ws.linearity.link.follow_live();
                self.service_linearity_ws.linearity.sync_link();
                self.service_linearity_ws.linearity.running = true;
                self.campaign_paused = false;
                self.channels.set_paused(false);
                let _ = self
                    .channels
                    .cmd_tx
                    .send(EngineCommand::StartLinearitySweep {
                        config: self.config.clone(),
                        sweep: self.service_linearity_ws.linearity.sweep.clone(),
                    });
            }
            WorkspaceTab::AcFlatness | WorkspaceTab::WbvTest => {
                let is_datron = self.config.calibrator_family.is_datron();
                let ws = if self.active_workspace == WorkspaceTab::WbvTest {
                    &mut self.wbv_test_ws
                } else {
                    &mut self.ac_flatness_ws
                };
                if let Some(warn) = crate::panels::ac_flatness::validate_ac_flatness_freq_bounds(
                    &ws.sweep, is_datron,
                ) {
                    ws.status_banner = Some((false, warn, None));
                } else {
                    if ws.sweep.keep_data_on_reruns {
                        ws.rerun_base_len = ws.records.len();
                    } else {
                        ws.records.clear();
                        ws.rerun_base_len = 0;
                    }
                    ws.link.follow_live();
                    ws.sync_link();
                    ws.running = true;
                    self.campaign_paused = false;
                    self.channels.set_paused(false);
                    let _ = self
                        .channels
                        .cmd_tx
                        .send(EngineCommand::StartAcFlatnessSweep {
                            config: self.config.clone(),
                            sweep: ws.sweep.clone(),
                        });
                }
            }
            _ => {
                let phases = self.selected_phases();
                if phases.is_empty() {
                    self.push_log(
                        LogLevel::Warn,
                        "Select at least one procedure phase before starting.".to_string(),
                    );
                } else {
                    self.clear_fault_toast_on_new_run();
                    self.aborted_banner = None;
                    self.campaign_paused = false;
                    self.channels.set_paused(false);
                    self.phase_status = (None, "Starting run".into(), 0.0, false);
                    self.run_index_base = self.completed_results.len();
                    self.live_pre_samples.clear();
                    self.live_post_samples.clear();
                    self.sync_ial_context_to_config();
                    self.active_workspace = WorkspaceTab::BlockDiagram;
                    let _ = self.channels.cmd_tx.send(EngineCommand::StartCampaign {
                        config: self.config.clone(),
                        phases,
                    });
                }
            }
        }
    }

    fn show_left_rail(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        match self.top_area {
            TopFunctionalArea::Calibration => self.show_calibration_left_rail(ui, pal),
            TopFunctionalArea::DriftLab => self.show_drift_lab_left_rail(ui, pal),
        }
    }

    fn draw_rail_item(
        ui: &mut egui::Ui,
        pal: &Palette,
        selected: bool,
        label: &str,
        badge: Option<&str>,
        swatch: Option<Color32>,
    ) -> bool {
        let fill = if selected {
            pal.accent_soft_bg
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if selected {
            Stroke::new(1.5_f32, pal.accent)
        } else {
            Stroke::NONE
        };
        let resp = Frame::NONE
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(
                10,
                if ui.ctx().screen_rect().height() < 860.0 {
                    1
                } else {
                    2
                },
            ))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let badge_col = if selected {
                    pal.accent_fg()
                } else {
                    pal.text_secondary
                };
                let row = ui.horizontal(|ui| {
                    if let Some(sw) = swatch {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.5, sw);
                    }
                    let txt_col = if selected {
                        pal.accent_fg()
                    } else {
                        pal.text_primary
                    };
                    let short_lbl = if label.chars().count() > 26 {
                        let head: String = label.chars().take(25).collect();
                        format!("{head}…")
                    } else {
                        label.to_string()
                    };
                    // A wide badge (the backend name) goes under the label instead of over it.
                    let text_width = |text: &str, size: f32| {
                        ui.painter()
                            .layout_no_wrap(
                                text.to_string(),
                                egui::FontId::proportional(size),
                                txt_col,
                            )
                            .size()
                            .x
                    };
                    let beside = !badge.is_some_and(|b| {
                        // 22.0 is the pill's padding and the gap before it.
                        text_width(&short_lbl, 13.5) + text_width(b, 12.0) + 22.0
                            > ui.available_width()
                    });
                    ui.label(RichText::new(short_lbl).size(13.5).strong().color(txt_col));
                    if let Some(b_txt) = badge.filter(|_| beside) {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            draw_pill(ui, b_txt, badge_col, pal.card_bg);
                        });
                    }
                    badge.filter(|_| !beside)
                });
                if let Some(b_txt) = row.inner {
                    draw_pill(ui, b_txt, badge_col, pal.card_bg);
                }
            })
            .response
            .interact(egui::Sense::click());
        ui.add_space(1.5);
        resp.clicked()
    }

    fn novice_tab_summary(tab: WorkspaceTab) -> (&'static str, &'static str) {
        match tab {
            WorkspaceTab::Connect => (
                "Bench Connection",
                "Configure instrument addresses (GPIB, LAN/VXI-11, Prologix, USB), select your active calibrator and reference meter, and verify live communications.",
            ),
            WorkspaceTab::BlockDiagram => (
                "Block Diagram",
                "Interactive wiring diagram showing all active instruments and required point-to-point bench connections. Confirm cable changes here during stop gates.",
            ),
            WorkspaceTab::Workflow => (
                "Calibration Parameters",
                "Choose the calibration mode, As-Found / As-Returned stage, enabled electrical functions (DCV, ACV, Ohms, Current), and high-voltage unlock.",
            ),
            WorkspaceTab::GraphAndResults => (
                "Results & Plots",
                "Live Tolerance Gauge, sample plots, environmental history, and the full Calibration Results table with Pass/Fail verdicts and PDF report export.",
            ),
            WorkspaceTab::ServiceAndLinearity => (
                "Linearity",
                "Automated integral non-linearity (INL) sweep across a selected function and range with live plotting and PDF report export.",
            ),
            _ => (
                "Workspace",
                "Switch to this Pandora workspace view.",
            ),
        }
    }

    fn show_calibration_left_rail(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let rail_w = ui.available_width();
        let is_running = self.phase_status.3
            || self.service_linearity_ws.linearity.running
            || self.ac_flatness_ws.running
            || self.wbv_test_ws.running;
        let is_locked = is_running || self.service_op_progress.is_some();

        // Global context-aware Start / Pause / Stop bar directly above Reset All
        let start_context = match self.active_workspace {
            WorkspaceTab::ServiceAndLinearity => "Start Linearity Sweep",
            WorkspaceTab::AcFlatness => "Start AC Flatness Sweep",
            WorkspaceTab::WbvTest => "Start WBV Test Sweep",
            _ => "Start Calibration Sequence",
        };
        let btn_gap = 4.0;
        let third_w = ((rail_w - btn_gap * 2.0) / 3.0).max(52.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = btn_gap;
            let can_start = !is_locked
                && self.active_workspace != WorkspaceTab::Adjustments
                && self.active_workspace != WorkspaceTab::Vault;
            let start_fill = if can_start {
                pal.btn_start_fill()
            } else {
                pal.card_alt_bg
            };
            let start_fg = if can_start {
                Palette::contrast_fg(start_fill)
            } else {
                pal.text_muted
            };
            let start_btn =
                egui::Button::new(RichText::new("▶ Start").size(12.2).strong().color(start_fg))
                    .fill(start_fill)
                    .corner_radius(CornerRadius::same(6))
                    .min_size(egui::vec2(third_w, crate::theme::UNIFORM_CONTROL_HEIGHT));
            if ui
                .add_enabled(can_start, start_btn)
                .on_hover_text(start_context)
                .clicked()
            {
                self.trigger_global_start();
            }

            let can_pause = is_running || self.campaign_paused;
            let pause_fill = if can_pause {
                pal.btn_warn_fill()
            } else {
                pal.card_alt_bg
            };
            let pause_fg = if can_pause {
                Palette::contrast_fg(pause_fill)
            } else {
                pal.text_muted
            };
            let pause_lbl = if self.campaign_paused {
                "▶ Res."
            } else {
                "⏸ Pause"
            };
            let pause_btn =
                egui::Button::new(RichText::new(pause_lbl).size(12.0).strong().color(pause_fg))
                    .fill(pause_fill)
                    .corner_radius(CornerRadius::same(6))
                    .min_size(egui::vec2(third_w, crate::theme::UNIFORM_CONTROL_HEIGHT));
            if ui
                .add_enabled(can_pause, pause_btn)
                .on_hover_text("Pause or resume the active measurement run")
                .clicked()
            {
                let next = !self.campaign_paused;
                self.campaign_paused = next;
                self.channels.set_paused(next);
            }

            let can_stop = is_running || self.campaign_paused;
            let stop_fill = if can_stop {
                pal.btn_danger_fill()
            } else {
                pal.card_alt_bg
            };
            let stop_fg = if can_stop {
                Palette::contrast_fg(stop_fill)
            } else {
                pal.text_muted
            };
            let stop_btn =
                egui::Button::new(RichText::new("⏹ Stop").size(12.2).strong().color(stop_fg))
                    .fill(stop_fill)
                    .corner_radius(CornerRadius::same(6))
                    .min_size(egui::vec2(third_w, crate::theme::UNIFORM_CONTROL_HEIGHT));
            if ui
                .add_enabled(can_stop, stop_btn)
                .on_hover_text(if can_stop {
                    "Stop the active run and place calibrator in STANDBY"
                } else {
                    "No procedure is currently running (use Reset All below for emergency standby)"
                })
                .clicked()
            {
                self.service_linearity_ws.linearity.running = false;
                self.ac_flatness_ws.running = false;
                self.wbv_test_ws.running = false;
                self.campaign_paused = false;
                self.channels.set_paused(false);
                self.channels.trigger_emergency_standby();
            }
        });
        ui.add_space(3.0);

        let danger_fill = pal.btn_danger_fill();
        let stby_btn = egui::Button::new(
            RichText::new("Reset All (Esc)")
                .color(Palette::contrast_fg(danger_fill))
                .size(12.5)
                .strong(),
        )
        .fill(danger_fill)
        .stroke(Stroke::new(1.2_f32, Color32::from_rgb(252, 165, 165)))
        .corner_radius(CornerRadius::same(6))
        .min_size(egui::vec2(rail_w, crate::theme::UNIFORM_CONTROL_HEIGHT));
        let stby_resp = ui.add(stby_btn).on_hover_text(
            "Reset All: immediately aborts all running workers, drops outputs to STANDBY, sends dialect-specific GPIB Clear/Reset, and returns the app to Start/Idle",
        );
        crate::theme::novice_datatip(
            &stby_resp,
            self.novice_mode,
            "Reset All (Emergency Standby)",
            "Immediately stops any running calibration or sweep, puts the calibrator into safe STANDBY, clears the GPIB bus, and returns the app to Idle.",
        );
        if stby_resp.clicked() {
            self.channels.trigger_emergency_standby();
        }

        ui.add_space(3.0);
        let any_connected = self.calibrator_state.is_some()
            || self.meter_state.is_some()
            || self.meter_5790a_state.is_some();
        let rel_btn = egui::Button::new(
            RichText::new("Release Instruments to Local Control")
                .size(12.0)
                .strong()
                .color(if any_connected && !is_locked {
                    pal.text_primary
                } else {
                    pal.text_muted
                }),
        )
        .wrap_mode(egui::TextWrapMode::Wrap)
        .corner_radius(CornerRadius::same(6))
        .min_size(egui::vec2(rail_w, crate::theme::UNIFORM_CONTROL_HEIGHT));
        if ui
            .add_enabled(any_connected && !is_locked, rel_btn)
            .on_hover_text(
                "Places calibrator in STANDBY, parks 5790A at 1000 V, restores 3458A TARM AUTO, and sends IEEE-488 GTL to unlock front panels",
            )
            .clicked()
        {
            self.sync_config_from_forms();
            let _ = self.channels.cmd_tx.send(EngineCommand::DisconnectBench {
                config: self.config.clone(),
            });
        }

        ui.add_space(3.0);
        ui.separator();
        ui.add_space(2.0);

        let meter_ok = if self.config.has_reference_dmm() {
            self.meter_state.is_some()
        } else if self.config.has_ac_transfer_standard() {
            self.meter_5790a_state.is_some()
        } else {
            // Calibrator-only mode (both reference meters disabled)
            true
        };
        let both_connected = self.calibrator_state.is_some() && meter_ok;
        let proto_count = self
            .config
            .custom_points
            .iter()
            .filter(|p| p.enabled)
            .count();
        let conn_gate_pending = self
            .pending_gate
            .as_ref()
            .is_some_and(|(_, g)| g.is_connection_gate());
        let nav_items: [(WorkspaceTab, &str, Option<String>); 12] = [
            (
                WorkspaceTab::Connect,
                "Bench Connection",
                Some(if both_connected {
                    "Ready".to_string()
                } else {
                    self.cal_ep_form.backend_short_label().to_string()
                }),
            ),
            (
                WorkspaceTab::BlockDiagram,
                "Block Diagram",
                if conn_gate_pending {
                    Some("GATE".to_string())
                } else {
                    Some(format!(
                        "{} W",
                        self.block_diagram.active_netlist.edges.len()
                    ))
                },
            ),
            (
                WorkspaceTab::Workflow,
                "Calibration Parameters",
                self.phase_status
                    .3
                    .then(|| format!("{:.0}%", self.phase_status.2 * 100.0)),
            ),
            (
                WorkspaceTab::TestPointProtocol,
                "Test Points Editor",
                Some(format!("{proto_count}")),
            ),
            (
                WorkspaceTab::GraphAndResults,
                "Results & Plots",
                (!self.completed_results.is_empty())
                    .then(|| format!("{} pts", self.completed_results.len())),
            ),
            (
                WorkspaceTab::Adjustments,
                "Adjustments",
                Some(if self.config.adjustment_dry_run {
                    "DRY".to_string()
                } else if self.config.adjustments_unlocked {
                    "OPEN".to_string()
                } else {
                    "LOCK".to_string()
                }),
            ),
            (
                WorkspaceTab::ServiceAndLinearity,
                "Linearity",
                Some("INL".to_string()),
            ),
            (
                WorkspaceTab::AcFlatness,
                "AC Flatness",
                if self.ac_flatness_ws.records.is_empty() {
                    Some("2D".to_string())
                } else {
                    Some(format!("{} pts", self.ac_flatness_ws.records.len()))
                },
            ),
            (
                WorkspaceTab::WbvTest,
                "WBV Test",
                if self.wbv_test_ws.records.is_empty() {
                    Some("OPT03".to_string())
                } else {
                    Some(format!("{} pts", self.wbv_test_ws.records.len()))
                },
            ),
            (
                WorkspaceTab::Vault,
                "Service & Backups",
                Some(
                    self.vault_diff
                        .as_ref()
                        .map(|d| format!("{} Δ", d.changed_count))
                        .unwrap_or_else(|| "SVC".to_string()),
                ),
            ),
            (
                WorkspaceTab::DeepCalAnalyzer,
                "Deep Cal Analyzer",
                Some(if self.deep_cal_analyzer.discovered_stores.is_empty() {
                    "A/B".to_string()
                } else {
                    format!("{} S/N", self.deep_cal_analyzer.discovered_stores.len())
                }),
            ),
            (
                WorkspaceTab::GpibMonitor,
                "I/O Stream Log",
                (!self.bus_events.is_empty())
                    .then(|| crate::formatting::format_count_eng(self.bus_events.len())),
            ),
        ];

        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y *= 0.5;
            for (tab, label, badge) in nav_items {
                if self.novice_mode
                    && matches!(
                        tab,
                        WorkspaceTab::TestPointProtocol
                            | WorkspaceTab::Adjustments
                            | WorkspaceTab::AcFlatness
                            | WorkspaceTab::WbvTest
                            | WorkspaceTab::Vault
                            | WorkspaceTab::DeepCalAnalyzer
                            | WorkspaceTab::GpibMonitor
                    )
                {
                    continue;
                }
                if tab == WorkspaceTab::WbvTest && !self.wbv_option_available() {
                    if self.active_workspace == WorkspaceTab::WbvTest {
                        self.active_workspace = WorkspaceTab::Workflow;
                    }
                    continue;
                }
                if tab == WorkspaceTab::AcFlatness && !self.ac_flatness_available() {
                    if self.active_workspace == WorkspaceTab::AcFlatness {
                        self.active_workspace = WorkspaceTab::Workflow;
                    }
                    continue;
                }
                if tab == WorkspaceTab::ServiceAndLinearity && !self.linearity_available() {
                    if self.active_workspace == WorkspaceTab::ServiceAndLinearity {
                        self.active_workspace = WorkspaceTab::Workflow;
                    }
                    continue;
                }
                let (tip_title, tip_summary) = Self::novice_tab_summary(tab);
                let item_clicked = ui.scope(|ui| {
                    Self::draw_rail_item(
                        ui,
                        pal,
                        self.active_workspace == tab,
                        label,
                        badge.as_deref(),
                        None,
                    )
                });
                crate::theme::novice_datatip(
                    &item_clicked.response,
                    self.novice_mode,
                    tip_title,
                    tip_summary,
                );
                if item_clicked.inner {
                    self.active_workspace = tab;
                }
            }
        });

        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.add_space(8.0);
            let hw_busy = self.phase_status.3 || self.service_op_progress.is_some();
            let poll_resp = ui.add_enabled(
                !hw_busy,
                egui::Button::new(RichText::new("Poll Bench Status").strong()).min_size(
                    egui::vec2(ui.available_width(), crate::theme::UNIFORM_CONTROL_HEIGHT),
                ),
            );
            crate::theme::novice_datatip(
                &poll_resp,
                self.novice_mode,
                "Poll Bench Status",
                "Queries all enabled bench instruments over GPIB/LAN/USB to refresh their live connection state, firmware ID, and standby status.",
            );
            if poll_resp.clicked() {
                self.sync_config_from_forms();
                let _ = self.channels.cmd_tx.send(EngineCommand::ConnectAndPoll {
                    config: self.config.clone(),
                });
            }

            ui.add_space(8.0);
            Frame::NONE
                .fill(pal.card_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some((ref lbl, rem, tot)) = self.settling_countdown {
                        let frac = if tot > 0.0 {
                            ((tot - rem) / tot).clamp(0.0, 1.0) as f32
                        } else {
                            1.0
                        };
                        ui.add(egui::ProgressBar::new(frac).text(format!("{rem:.1}s / {tot:.0}s")));
                        ui.label(
                            RichText::new(format!("Settling {lbl}"))
                                .size(12.0)
                                .color(pal.weak),
                        );
                    } else {
                        ui.add(
                            egui::ProgressBar::new(self.phase_status.2.clamp(0.0, 1.0))
                                .animate(self.phase_status.3),
                        );
                        ui.label(
                            RichText::new(&self.phase_status.1)
                                .size(12.0)
                                .color(pal.text_secondary),
                        );
                    }
                    ui.label(
                        RichText::new("ACTIVE STATUS")
                            .size(11.0)
                            .strong()
                            .color(pal.text_muted),
                    );
                });
        });
    }

    fn show_drift_lab_left_rail(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        ui.add_space(4.0);

        let total_pts: usize = self.cal72_slots.iter().map(|s| s.samples.len()).sum();
        let stack_badge = if self.cal72_active {
            Some("LIVE".to_string())
        } else if total_pts > 0 {
            Some(format!("{total_pts} pts"))
        } else {
            None
        };
        if Self::draw_rail_item(
            ui,
            pal,
            self.drift_subview == DriftLabSubView::StackedMonitor,
            "Stacked Monitor",
            stack_badge.as_deref(),
            None,
        ) {
            self.drift_subview = DriftLabSubView::StackedMonitor;
        }

        let en_cnt = self.cal72_slots.iter().filter(|s| s.enabled).count();
        let setup_badge = format!("{en_cnt}/{} units", self.cal72_slots.len());
        if Self::draw_rail_item(
            ui,
            pal,
            self.drift_subview == DriftLabSubView::SetupAndSchedule,
            "Meters & Schedule",
            Some(&setup_badge),
            None,
        ) {
            self.drift_subview = DriftLabSubView::SetupAndSchedule;
        }

        let dl_badge = if self.datalogger_3458a.paused_for_acal {
            Some("ACAL".to_string())
        } else if self.datalogger_3458a.running {
            Some("RUN".to_string())
        } else {
            let n: usize = self
                .datalogger_3458a
                .samples_by_slot
                .values()
                .map(Vec::len)
                .sum();
            (n > 0).then(|| format!("{n}"))
        };
        if Self::draw_rail_item(
            ui,
            pal,
            self.drift_subview == DriftLabSubView::Datalogger,
            "Datalogger",
            dl_badge.as_deref(),
            None,
        ) {
            self.drift_subview = DriftLabSubView::Datalogger;
        }

        if Self::draw_rail_item(
            ui,
            pal,
            self.drift_subview == DriftLabSubView::TempcoAndTables,
            "Tempco & CSV Logs",
            None,
            None,
        ) {
            self.drift_subview = DriftLabSubView::TempcoAndTables;
        }

        let bus_badge = (!self.bus_events.is_empty())
            .then(|| crate::formatting::format_count_eng(self.bus_events.len()));
        if Self::draw_rail_item(
            ui,
            pal,
            self.drift_subview == DriftLabSubView::GpibBusMonitor,
            "I/O Stream Log",
            bus_badge.as_deref(),
            None,
        ) {
            self.drift_subview = DriftLabSubView::GpibBusMonitor;
        }

        if Self::draw_rail_item(
            ui,
            pal,
            self.drift_subview == DriftLabSubView::SessionAndImport,
            "Session & Data Import",
            None,
            None,
        ) {
            self.drift_subview = DriftLabSubView::SessionAndImport;
        }

        let adj_badge = if self.config.adjustment_dry_run {
            "DRY"
        } else if self.config.adjustments_unlocked {
            "OPEN"
        } else {
            "LOCK"
        };
        if Self::draw_rail_item(
            ui,
            pal,
            self.drift_subview == DriftLabSubView::Adjustment,
            "Adjustment",
            Some(adj_badge),
            None,
        ) {
            self.drift_subview = DriftLabSubView::Adjustment;
        }

        let svc_badge = if self.service_3458a.op_busy {
            "RUN"
        } else {
            "SVC"
        };
        if Self::draw_rail_item(
            ui,
            pal,
            self.drift_subview == DriftLabSubView::Service,
            "Service",
            Some(svc_badge),
            None,
        ) {
            self.drift_subview = DriftLabSubView::Service;
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        ui.label(
            RichText::new("UNIT DEEP ANALYZERS")
                .size(11.5)
                .strong()
                .color(pal.text_muted),
        );
        ui.add_space(4.0);

        let mut open_unit: Option<usize> = None;
        for i in 0..self.cal72_slots.len() {
            let sw = Cal72MonitorPanel::slot_color(i, pal.is_dark);
            let lbl = self.cal72_slots[i].label.clone();
            let short_v = match self.cal72_slots[i].analysis.verdict {
                pandora_core::U180HealthVerdict::CollectingBaseline => "BASE",
                pandora_core::U180HealthVerdict::WarmingUpNominal => "IDLE",
                pandora_core::U180HealthVerdict::ReferenceGrade => "REF",
                pandora_core::U180HealthVerdict::HealthyPass => "PASS",
                pandora_core::U180HealthVerdict::MarginalWatch => "WATCH",
                pandora_core::U180HealthVerdict::Sn18aDriftFail => "FAIL",
                pandora_core::U180HealthVerdict::CriticalHardwareFault => "ERR!",
            };
            let is_sel = self.drift_subview == DriftLabSubView::UnitAnalyzer(i);
            if Self::draw_rail_item(ui, pal, is_sel, &lbl, Some(short_v), Some(sw)) {
                open_unit = Some(i);
            }
        }
        if let Some(idx) = open_unit {
            self.open_deep_analyzer(idx);
        }
    }

    pub fn update_ui(&mut self, ctx: &egui::Context) {
        self.drive_screenshot_tour(ctx);

        // Adapt click jitter tolerance for touchscreen single-tap responsiveness:
        // expand to 20 pt while touch events are active, and keep 11 pt for mouse input.
        let saw_touch = ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Touch { .. }))
        });
        if saw_touch {
            ctx.options_mut(|opts| {
                opts.input_options.max_click_dist = 20.0;
                opts.input_options.max_click_duration = 0.8;
            });
        }

        // Global smooth multitouch pinch & Ctrl+MouseWheel UI scale control (#574-8, #678).
        let (zoom_dirty, zoom_persist) = self.zoom_controller.update(ctx, &mut self.ui_zoom);
        if zoom_dirty {
            self.style_dirty = true;
        }
        if zoom_persist {
            self.persist_local_state();
        }

        if self.applied_ui_font != Some(self.ui_font_family) {
            crate::theme::apply_ui_font(ctx, self.ui_font_family);
            self.applied_ui_font = Some(self.ui_font_family);
            self.style_dirty = true;
        }

        if self.style_dirty {
            crate::theme::apply_theme_with_options(
                ctx,
                self.theme_mode,
                self.ui_zoom,
                self.ui_font_size,
                self.button_affordance,
            );
            self.style_dirty = false;
        }

        self.poll_service_op_results();
        self.poll_bus_storage_faults();

        let mut received_any = self.drain_pending_engine_events();
        // If an attached Web Console or MCP client updated configuration/sweeps/results, mirror into GUI state:
        if self.sync_from_shared_web() {
            received_any = true;
        }
        if let Some((key, ref rx)) = self.suncal_running_point {
            match rx.try_recv() {
                Ok(Ok(art)) => {
                    self.suncal_running_point = None;
                    let msg = format!(
                        "Suncal PDF ready ({}) -> {}",
                        art.backend_used,
                        art.pdf_path.display()
                    );
                    self.suncal_reports
                        .insert(key, (art.yaml_path.clone(), art.pdf_path.clone()));
                    self.push_log(LogLevel::Success, msg.clone());
                    self.last_export_banner = Some((true, msg, vec![art.pdf_path, art.yaml_path]));
                    received_any = true;
                }
                Ok(Err(err_msg)) => {
                    self.suncal_running_point = None;
                    self.push_log(LogLevel::Warn, err_msg.clone());
                    self.last_export_banner = Some((false, err_msg, Vec::new()));
                    received_any = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.suncal_running_point = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(80));
                }
            }
        }
        if let Some(delay) = self.compute_idle_repaint_delay(received_any) {
            ctx.request_repaint_after(delay);
        }

        if self.fullscreen_sync_frames_skip > 0 {
            self.fullscreen_sync_frames_skip -= 1;
        } else if let Some(os_fs) = ctx.input(|i| i.viewport().fullscreen) {
            self.fullscreen_mode = os_fs;
        }

        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.toggle_fullscreen(ctx);
        }

        if !ctx.wants_keyboard_input()
            && ctx
                .input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::B))
        {
            self.left_panel_collapsed = !self.left_panel_collapsed;
            self.persist_local_state();
        }

        if !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            let energized_or_running = self.phase_status.3
                || self.service_op_progress.is_some()
                || self.calibrator_state.as_ref().is_some_and(|c| c.operate);
            if self.fullscreen_mode && !energized_or_running {
                self.set_fullscreen(ctx, false);
                self.push_log(LogLevel::Info, "Exited Full Screen mode (Esc)".to_string());
            } else {
                self.channels.trigger_emergency_standby();
                if self.fullscreen_mode {
                    self.set_fullscreen(ctx, false);
                }
                self.push_log(
                    LogLevel::Warn,
                    "Operator pressed Esc -> Reset All triggered".to_string(),
                );
            }
        }

        self.cal72_pointer_over_plot = false;
        let pal = self.palette();
        self.top_area = match self.flavor {
            AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                TopFunctionalArea::Calibration
            }
            AppFlavor::Study3458a => TopFunctionalArea::DriftLab,
        };

        // 1. Global Top Command Bar (Dark slate command bar across both Dark & Light modes)
        egui::TopBottomPanel::top("top_func_bar")
            .resizable(false)
            .frame(
                Frame::NONE
                    .fill(pal.top_bar_bg)
                    .inner_margin(Margin::symmetric(14, 7))
                    .stroke(Stroke::new(1.0_f32, pal.top_bar_border)),
            )
            .show(ctx, |ui| {
                HeaderPanel::show_top_functional_bar(self, ui, &pal);
            });

        if let Some(fail) = self.settings_load_failure.clone() {
            egui::TopBottomPanel::top("settings_load_failure_banner")
                .resizable(false)
                .frame(
                    Frame::NONE
                        .fill(Color32::from_rgb(125, 38, 28))
                        .inner_margin(Margin::symmetric(14, 6)),
                )
                .show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let backup_str = fail
                            .backup_path
                            .as_ref()
                            .map(|p| format!(" Backup saved to '{}'.", p.display()))
                            .unwrap_or_default();
                        ui.label(
                            RichText::new(format!(
                                "Settings file '{}' could not be loaded ({}).{} Auto-save is paused so your original file is not overwritten.",
                                fail.path.display(),
                                fail.reason,
                                backup_str
                            ))
                            .color(Color32::WHITE)
                            .strong(),
                        );
                        if ui.button("Confirm & Save New Settings").clicked() {
                            self.settings_overwrite_confirmed = true;
                            self.settings_load_failure = None;
                            self.persist_local_state();
                        }
                    });
                });
        }

        // 2. Calibration Instrument Bezels Deck (57xxCal & DatronCal)
        if self.flavor.is_calibrator_suite() {
            egui::TopBottomPanel::top("cal_readout_deck")
                .resizable(true)
                .default_height(178.0)
                .height_range(168.0..=300.0)
                .frame(
                    Frame::NONE
                        .fill(pal.rail_bg)
                        .inner_margin(Margin::symmetric(5, 6))
                        .stroke(Stroke::new(1.0_f32, pal.border)),
                )
                .show(ctx, |ui| {
                    HeaderPanel::show_calibration_deck(self, ui, &pal);
                });

            if self.show_signal_path_strip {
                egui::TopBottomPanel::top("signal_path_strip")
                    .resizable(false)
                    .frame(
                        Frame::NONE
                            .fill(pal.card_bg)
                            .inner_margin(Margin::symmetric(14, 8))
                            .stroke(Stroke::new(1.0_f32, pal.border)),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            let (sense_txt, guard_txt) = if let Some(cs) = &self.calibrator_state {
                                (
                                    if cs.ext_sense {
                                        "Sense: 4W"
                                    } else {
                                        "Sense: 2W"
                                    },
                                    if cs.ext_guard {
                                        "Guard: Ext"
                                    } else {
                                        "Guard: Int"
                                    },
                                )
                            } else {
                                ("Sense: ?", "Guard: ?")
                            };
                            let (zin_txt, cond_txt) = if let Some(ms) = &self.meter_state {
                                let is_high_z =
                                    ms.active_function == "DCV" && ms.meter_range <= 10.0;
                                let z = if is_high_z {
                                    "Z_in: >10 GΩ"
                                } else {
                                    "Z_in: 10 MΩ"
                                };
                                let mut conds = vec!["AZERO"];
                                if ms.ocomp_on {
                                    conds.push("OCOMP");
                                }
                                if ms.lfilter_on {
                                    conds.push("LFILTER");
                                }
                                (z, conds.join(" / "))
                            } else {
                                ("Z_in: ?", "Cond: ?".to_string())
                            };

                            let nplc_txt = if let Some(ms) = &self.meter_state {
                                format!("ADC: {} NPLC", ms.nplc)
                            } else {
                                "ADC: ?".to_string()
                            };

                            ui.label(RichText::new("[Source HI/LO]").strong().color(pal.good));
                            ui.label("->");
                            ui.label(
                                RichText::new(format!("[{} | {}]", sense_txt, guard_txt))
                                    .strong()
                                    .color(pal.accent_fg()),
                            );
                            ui.label("->");
                            ui.label(
                                RichText::new(format!("[3458A Front | {}]", zin_txt))
                                    .strong()
                                    .color(Color32::from_rgb(251, 191, 36)),
                            );
                            ui.label("->");
                            ui.label(
                                RichText::new(format!("[Cond: {}]", cond_txt))
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.label("->");
                            ui.label(
                                RichText::new(format!("[{}]", nplc_txt))
                                    .strong()
                                    .color(Color32::from_rgb(167, 243, 208)),
                            );
                        });
                    });
            }
        }

        // 3. Persistent (and hideable) Left Navigation Rail (never hijacked by plot subtabs!)
        if !self.left_panel_collapsed {
            let rail_id = match self.flavor {
                AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    "cal_workspace_rail"
                }
                AppFlavor::Study3458a => "drift_lab_rail",
            };
            egui::SidePanel::left(rail_id)
                .resizable(true)
                .default_width(235.0)
                .width_range(175.0..=620.0)
                .frame(
                    Frame::NONE
                        .fill(pal.rail_bg)
                        .inner_margin(Margin::symmetric(14, 10))
                        .stroke(Stroke::new(1.0_f32, pal.border)),
                )
                .show(ctx, |ui| {
                    ui.set_max_width(ui.available_width());
                    let needed = match self.flavor {
                        AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                            800.0
                        }
                        AppFlavor::Study3458a => 500.0 + 56.0 * self.cal72_slots.len() as f32,
                    };
                    let height = ui.available_height().max(needed);
                    // A floating scrollbar takes no width from the navigation labels.
                    ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
                    egui::ScrollArea::vertical()
                        .id_salt("left_rail_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                                ui.set_min_height(height);
                                self.show_left_rail(ui, &pal);
                            });
                        });
                });
        }

        // 3b. Slide-Out Global Options Drawer (docked right side when open)
        OptionsDrawerPanel::show(self, ctx, &pal);

        // 3c. Unified Lab Configuration Window (pandora-environmentals) + opt-in background weather
        self.lab_config_ui
            .tick_startup_sensor_probe(&self.config.lab_config);
        self.lab_config_ui
            .tick_background_weather(&self.config.lab_config);
        self.config.latest_weather = self.lab_config_ui.fresh_weather(&self.config.lab_config);
        if crate::panels::lab_config::show_lab_config_window(
            ctx,
            &mut self.config.lab_config,
            &mut self.lab_config_ui,
            &pal,
        ) {
            self.sync_legacy_env_from_lab_config();
            self.persist_local_state();
        }

        if self.show_pyvisa_drawer {
            egui::TopBottomPanel::bottom("scpi_pyvisa_drawer")
                .resizable(true)
                .default_height(175.0)
                .height_range(110.0..=360.0)
                .frame(
                    Frame::NONE
                        .fill(pal.rail_bg)
                        .inner_margin(Margin::symmetric(14, 8))
                        .stroke(Stroke::new(1.0_f32, pal.border)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("SCPI / PyVISA Snippet Drawer")
                                .strong()
                                .color(pal.text_primary),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Close").clicked() {
                                self.show_pyvisa_drawer = false;
                            }
                            if ui.button("Copy Raw SCPI Commands").clicked() {
                                let mut out = String::new();
                                for ev in self.bus_events.iter().rev() {
                                    if ev.direction == BusDirection::Tx {
                                        out.push_str(&ev.payload);
                                        out.push('\n');
                                    }
                                }
                                ui.ctx().copy_text(out);
                            }
                            if ui.button("Copy Python (PyVISA) Script").clicked() {
                                let mut out = String::new();
                                out.push_str("import pyvisa\nrm = pyvisa.ResourceManager()\n");
                                let ep_str = self.cal_ep_form.to_endpoint().bus_summary();
                                out.push_str(&format!("inst = rm.open_resource('{}')\n", ep_str));
                                for ev in self.bus_events.iter().rev() {
                                    if ev.direction == BusDirection::Tx {
                                        out.push_str(&format!(
                                            "inst.write('{}')\n",
                                            ev.payload.replace('\'', "\\'")
                                        ));
                                    }
                                }
                                ui.ctx().copy_text(out);
                            }
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for ev in self.bus_events.iter().rev() {
                            if ev.direction == BusDirection::Tx {
                                ui.label(RichText::new(&ev.payload).monospace());
                            }
                        }
                    });
                });
        }

        // 4. Active Full-Screen Functional Page Content
        self.last_inner_split_bottom_rect = None;
        self.last_modal_rects.clear();
        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(pal.app_bg)
                    .inner_margin(Margin::symmetric(18, 12)),
            )
            .show(ctx, |ui| {
                self.last_central_panel_rect = Some(ui.max_rect());
                // STATUS BANNER
                if let Some((reason, path)) = self.aborted_banner.clone() {
                    ui.add_space(4.0);
                    Frame::NONE
                        .fill(pal.hv_danger.gamma_multiply(0.22))
                        .stroke(Stroke::new(2.0_f32, pal.bad))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(16, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            // The reason has its own lines; the buttons wrap beneath it.
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("⚠ ABORTED due to {reason}"))
                                        .size(15.5)
                                        .strong()
                                        .color(pal.bad),
                                )
                                .wrap(),
                            );
                            ui.horizontal_wrapped(|ui| {
                                if let Some(ref p) = path {
                                    if ui
                                        .button(RichText::new("Open Diagnostics Folder").size(12.0))
                                        .clicked()
                                    {
                                        Cal5700App::open_path_in_os_file_manager(p);
                                    }
                                }
                                if ui
                                    .button(RichText::new("Capture Debug Bundle").size(12.0))
                                    .clicked()
                                {
                                    let _ = self.capture_full_debug_bundle();
                                }
                                if let Some(ref bundle) = self.last_debug_bundle {
                                    if ui
                                        .button(
                                            RichText::new("Copy Diagnostics and Full I/O Log")
                                                .size(12.0),
                                        )
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(bundle.clipboard_summary.clone());
                                    }
                                }
                                if ui.button(RichText::new("Dismiss").size(12.0)).clicked() {
                                    self.aborted_banner = None;
                                }
                            });
                        });
                    ui.add_space(8.0);
                }

                if self
                    .pending_gate
                    .as_ref()
                    .is_some_and(|(_, g)| g.is_connection_gate())
                    && self.active_workspace != WorkspaceTab::BlockDiagram
                {
                    Frame::NONE
                        .fill(pal.accent.gamma_multiply(0.18))
                        .stroke(Stroke::new(1.5_f32, pal.accent))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Connection gate waiting on Block Diagram")
                                        .strong()
                                        .size(13.5)
                                        .color(pal.text_primary),
                                );
                                if ui
                                    .button(
                                        RichText::new("Open Block Diagram ->")
                                            .strong()
                                            .color(pal.accent_fg()),
                                    )
                                    .clicked()
                                {
                                    self.active_workspace = WorkspaceTab::BlockDiagram;
                                }
                            });
                        });
                    ui.add_space(6.0);
                }

                // Unified workspace notification banner for PDF/CSV/JSON/dataset export & load status
                // (rendered consistently in the top notification rail rather than between content blocks).
                let mut clear_export_banner = false;
                if let Some((ok, ref msg, ref paths)) = self.last_export_banner {
                    let border_col = if ok { pal.good } else { pal.hv_danger };
                    let fill_col = if ok {
                        pal.good
                            .gamma_multiply(if pal.is_dark { 0.16 } else { 0.12 })
                    } else {
                        pal.hv_danger
                            .gamma_multiply(if pal.is_dark { 0.18 } else { 0.12 })
                    };
                    Frame::NONE
                        .fill(fill_col)
                        .stroke(Stroke::new(1.2_f32, border_col))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(12, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                crate::theme::draw_pill(
                                    ui,
                                    if ok { "DATA / REPORT" } else { "ERROR" },
                                    Color32::WHITE,
                                    border_col,
                                );
                                ui.label(
                                    RichText::new(msg)
                                        .size(12.8)
                                        .strong()
                                        .color(pal.text_primary),
                                );
                                if let Some(first) = paths.first() {
                                    if first.exists() && ui.button("Open File").clicked() {
                                        Cal5700App::open_file_with_os_default(first);
                                    }
                                    if let Some(parent) = first.parent() {
                                        if ui.button("Open Folder").clicked() {
                                            Cal5700App::open_file_with_os_default(parent);
                                        }
                                    }
                                }
                                if ui.button("Dismiss").clicked() {
                                    clear_export_banner = true;
                                }
                            });
                        });
                    ui.add_space(6.0);
                }
                if clear_export_banner {
                    self.last_export_banner = None;
                }

                match self.flavor {
                    AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                        match self.active_workspace {
                            WorkspaceTab::Connect => ConnectionPanel::show(self, ui, &pal),
                            WorkspaceTab::BlockDiagram => {
                                BlockDiagramPanel::show(self, ui, &pal);
                            }
                            WorkspaceTab::Workflow => {
                                SequencerPanel::show_calibration_settings(self, ui, &pal);
                            }
                            WorkspaceTab::TestPointProtocol => {
                                SequencerPanel::show_test_point_protocol(self, ui, &pal);
                            }
                            WorkspaceTab::GraphAndResults => {
                                self.show_graph_and_results(ui, &pal);
                            }
                            WorkspaceTab::Adjustments => {
                                SequencerPanel::show_adjustments(self, ui, &pal);
                            }
                            WorkspaceTab::ServiceAndLinearity => {
                                self.sync_config_from_forms();
                                self.service_linearity_ws.linearity.novice_mode = self.novice_mode;
                                self.service_linearity_ws.show_linearity_only(
                                    ui,
                                    &pal,
                                    &mut self.config,
                                    &self.channels,
                                    self.calibrator_state.as_ref(),
                                    self.meter_state.as_ref(),
                                    self.meter_5790a_state.as_ref(),
                                    self.phase_status.3 || self.service_op_progress.is_some(),
                                    self.campaign_paused,
                                );
                                self.last_inner_split_bottom_rect =
                                    self.service_linearity_ws.linearity.last_table_panel_rect;
                            }
                            WorkspaceTab::AcFlatness => {
                                self.sync_config_from_forms();
                                self.ac_flatness_ws.novice_mode = self.novice_mode;
                                self.ac_flatness_ws.show(
                                    ui,
                                    &pal,
                                    &mut self.config,
                                    &self.channels,
                                    self.calibrator_state.as_ref(),
                                    self.meter_state.as_ref(),
                                    self.meter_5790a_state.as_ref(),
                                    self.phase_status.3 || self.service_op_progress.is_some(),
                                    self.campaign_paused,
                                );
                                self.last_inner_split_bottom_rect =
                                    self.ac_flatness_ws.last_table_panel_rect;
                            }
                            WorkspaceTab::WbvTest => {
                                self.sync_config_from_forms();
                                self.wbv_test_ws.novice_mode = self.novice_mode;
                                self.wbv_test_ws.show(
                                    ui,
                                    &pal,
                                    &mut self.config,
                                    &self.channels,
                                    self.calibrator_state.as_ref(),
                                    self.meter_state.as_ref(),
                                    self.meter_5790a_state.as_ref(),
                                    self.phase_status.3 || self.service_op_progress.is_some(),
                                    self.campaign_paused,
                                );
                                self.last_inner_split_bottom_rect =
                                    self.wbv_test_ws.last_table_panel_rect;
                            }
                            WorkspaceTab::Vault => {
                                self.sync_config_from_forms();
                                egui::ScrollArea::vertical()
                                    .id_salt("service_and_backups_scroll")
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        self.service_linearity_ws.service.show(
                                            ui,
                                            &pal,
                                            &self.config,
                                            &self.channels,
                                            self.calibrator_state.as_ref(),
                                            &self.completed_results,
                                            self.phase_status.3
                                                || self.service_op_progress.is_some(),
                                        );
                                        ui.add_space(14.0);
                                        ui.separator();
                                        ui.add_space(10.0);
                                        VaultPanel::show(self, ui, &pal);
                                    });
                            }
                            WorkspaceTab::DeepCalAnalyzer => {
                                let out_dir = PathBuf::from(self.output_dir_text.trim());
                                let active_model = self
                                    .calibrator_state
                                    .as_ref()
                                    .map(|c| format!("{:?}", c.model))
                                    .unwrap_or_else(|| {
                                        self.config.calibrator_family.label().to_string()
                                    });
                                let active_serial = self
                                    .calibrator_state
                                    .as_ref()
                                    .map(|c| c.serial.clone())
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or_else(|| "UNKNOWN".to_string());
                                self.deep_cal_analyzer.show(
                                    ui,
                                    &pal,
                                    &out_dir,
                                    &self.service_linearity_ws.service.history_rows,
                                    &self.service_linearity_ws.service.cal_history_rows,
                                    &active_model,
                                    &active_serial,
                                );
                            }
                            WorkspaceTab::DccBridge => {
                                self.active_workspace = WorkspaceTab::Workflow;
                                SequencerPanel::show_calibration_settings(self, ui, &pal);
                            }
                            WorkspaceTab::GpibMonitor => GpibMonitor::show(self, ui, &pal),
                        }
                    }
                    AppFlavor::Study3458a => match self.drift_subview {
                        DriftLabSubView::GpibBusMonitor => GpibMonitor::show(self, ui, &pal),
                        _ => Cal72MonitorPanel::show(self, ui, &pal),
                    },
                }
            });

        // 5. Interactive Vector Wiring, Safety, and System/Web/PIN Configuration Modals
        Modals::show(self, ctx, &pal);
        ConfigModal::show(self, ctx, &pal);
        self.show_dataset_file_fallback_modal(ctx, &pal);
    }

    fn show_dataset_file_fallback_modal(&mut self, ctx: &egui::Context, pal: &Palette) {
        if !self.dataset_file_modal_open {
            return;
        }
        let title = if self.dataset_file_modal_is_save {
            "Save Calibration Data (.json)"
        } else {
            "Load Calibration Data (.json)"
        };
        let mut open = self.dataset_file_modal_open;
        let mut trigger_confirm = false;
        let mut trigger_cancel = false;
        if let Some(win_resp) = egui::Window::new(title)
            .id(egui::Id::new("dataset_file_fallback_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size(egui::vec2(540.0, 170.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(516.0);
                ui.set_max_width(516.0);
                ui.label(
                    RichText::new("Dataset JSON file path:")
                        .size(13.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.dataset_file_path_text)
                        .desired_width(510.0)
                        .font(egui::FontId::monospace(12.5)),
                );
                if !self.dataset_file_modal_is_save {
                    ui.add_space(4.0);
                    ui.checkbox(
                        &mut self.append_loaded_results,
                        "Append data to existing results table",
                    );
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let action_lbl = if self.dataset_file_modal_is_save {
                        "Save JSON"
                    } else {
                        "Load JSON"
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(action_lbl)
                                    .size(13.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.accent)
                            .min_size(egui::vec2(128.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .clicked()
                    {
                        trigger_confirm = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Cancel").size(13.0))
                                .min_size(egui::vec2(96.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .clicked()
                    {
                        trigger_cancel = true;
                    }
                });
            })
        {
            self.last_modal_rects
                .insert("dataset_file", win_resp.response.rect);
        }
        if trigger_cancel {
            open = false;
        } else if trigger_confirm {
            let p = PathBuf::from(self.dataset_file_path_text.trim());
            let res = if self.dataset_file_modal_is_save {
                self.save_results_dataset_to_path(&p).map(|_| ())
            } else {
                let append = self.append_loaded_results;
                self.load_results_dataset_from_path(&p, append).map(|_| ())
            };
            match res {
                Ok(()) => {
                    open = false;
                }
                Err(err) => {
                    self.last_export_banner = Some((false, err, Vec::new()));
                }
            }
        }
        self.dataset_file_modal_open = open;
    }

    pub fn handle_event(&mut self, mut ev: EngineEvent) {
        if let EngineEvent::PointCompleted(ref mut pt) = ev {
            pt.index = self.completed_results.len();
        }
        self.shared_web
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .apply_engine_event(&ev);
        match ev {
            EngineEvent::VisaResourcesDiscovered(res) => match res {
                Ok(list) => {
                    self.push_log(
                        LogLevel::Info,
                        format!("Host VISA scan discovered {} resource(s)", list.len()),
                    );
                    self.visa_scan_error = None;
                    self.discovered_visa = list;
                }
                Err(e) => {
                    self.visa_scan_error = Some(e.clone());
                    self.push_log(LogLevel::Warn, format!("Host VISA scan: {e}"));
                }
            },
            EngineEvent::InstrumentValidated { target_key, result } => {
                self.validation_pending.remove(&target_key);
                self.validation_results.insert(target_key, result);
            }
            EngineEvent::InstrumentDisplayRestored {
                target_key,
                ok,
                message,
            } => {
                self.validation_pending.remove(&target_key);
                if let Some(r) = self.validation_results.get_mut(&target_key) {
                    if ok {
                        r.display_label_written = None;
                    } else {
                        r.warnings.push(message);
                    }
                }
            }
            EngineEvent::Bus(ev) => {
                if !self.gpib_paused {
                    self.bus_events.push_front(ev);
                    while self.bus_events.len() > crate::web_server::MAX_RETAINED_BUS_EVENTS {
                        self.bus_events.pop_back();
                    }
                }
            }
            EngineEvent::Log {
                timestamp,
                level,
                message,
            } => {
                self.record_activity_log_entry(timestamp, level, message, true);
            }
            EngineEvent::CalibratorState(s) => {
                if s.state_certainty == HardwareStateCertainty::Verified {
                    self.calibrator_unknown_reason = None;
                }
                self.calibrator_state = Some(s);
            }
            EngineEvent::MeterState(s) => {
                if self.phase_status.3 {
                    self.active_meter_bezel_5790a = false;
                }
                if s.display_state.is_some() {
                    self.meter_vfd_state = s.display_state;
                    self.meter_vfd_pending = false;
                }
                self.meter_state = Some(s);
            }
            EngineEvent::MeterDisplayState(state) => {
                self.meter_vfd_state = state;
                self.meter_vfd_pending = false;
                if let Some(ref mut m) = self.meter_state {
                    m.display_state = state;
                }
            }
            EngineEvent::Meter5790AState(s) => {
                self.config.fluke_5790_model =
                    pandora_instruments::Fluke5790Model::from_idn_model(&s.model);
                if s.status_code == 0 && s.state_certainty == HardwareStateCertainty::Verified {
                    self.detector_5790a_last_fault = None;
                }
                if s.latest_freq_hz > 0.0 {
                    self.latest_measured_freq_hz = Some(s.latest_freq_hz);
                }
                if self.phase_status.3
                    || self.meter_state.is_none()
                    || !self.config.has_reference_dmm()
                {
                    self.active_meter_bezel_5790a = true;
                }
                self.meter_5790a_state = Some(s);
            }
            EngineEvent::Datron1271State(s) => {
                self.meter_1271_state = Some(s);
            }
            EngineEvent::Datron1281State(s) => {
                self.meter_1281_state = Some(s);
            }
            EngineEvent::Datron1281SelfcalCompleted { passed, message } => {
                self.last_d1281_selfcal_status = Some((passed, message));
            }
            EngineEvent::Mil6010bState(s) => {
                self.mil6010b_state = s;
            }
            EngineEvent::Mil6010bSample(rdg) => {
                self.mil6010b_samples.push(rdg);
                self.active_meter_bezel_mil6010b = true;
                self.active_meter_bezel_5790a = false;
            }
            EngineEvent::Mil6010bRunFinished {
                sample_count: _,
                message,
            } => {
                self.mil6010b_running = false;
                self.mil6010b_last_status = Some(message);
            }
            EngineEvent::Datron4950State(s) => {
                self.meter_4950_state = Some(s);
            }
            EngineEvent::Fluke8508aState(s) => {
                self.meter_8508a_state = Some(s);
            }
            EngineEvent::Keithley2001State(s) => {
                if !s.preamp_1801_firmware_supported {
                    self.config.keithley2001_preamp_1801 = false;
                }
                self.meter_2001_state = Some(s);
            }
            EngineEvent::Keithley2002State(s) => {
                self.meter_2002_state = Some(s);
            }
            EngineEvent::Hp34420aState(s) => {
                self.meter_34420a_state = Some(s);
            }
            EngineEvent::Keithley182State(s) => {
                self.meter_182_state = Some(s);
            }
            EngineEvent::Keithley2182State(s) => {
                self.meter_2182_state = Some(s);
            }
            EngineEvent::SiglentSdm3065xState(s) => {
                self.meter_sdm3065x_state = Some(s);
            }
            EngineEvent::BenchDisconnected => {
                self.live_burst_active = false;
                self.calibrator_state = None;
                self.meter_state = None;
                self.meter_1271_state = None;
                self.meter_1281_state = None;
                self.meter_4950_state = None;
                self.meter_8508a_state = None;
                self.meter_2001_state = None;
                self.meter_2002_state = None;
                self.meter_34420a_state = None;
                self.meter_182_state = None;
                self.meter_2182_state = None;
                self.meter_sdm3065x_state = None;
                self.meter_vfd_state = None;
                self.meter_vfd_pending = false;
                self.meter_5790a_state = None;
                self.detector_5790a_last_fault = None;
                self.active_meter_bezel_5790a = false;
                self.latest_measured_freq_hz = None;
                self.settling_countdown = None;
                self.campaign_paused = false;
                self.service_op_progress = None;
                self.phase_status = (None, "Disconnected (Local)".into(), 0.0, false);
            }
            EngineEvent::PhaseStatus {
                phase,
                step_title,
                progress_0_to_1,
                running,
            } => {
                if running && !self.phase_status.3 {
                    self.aborted_banner = None;
                    self.clear_fault_toast_on_new_run();
                }
                self.phase_status = (phase, step_title, progress_0_to_1, running);
                if !running {
                    self.settling_countdown = None;
                }
            }
            EngineEvent::SettlingCountdown {
                point_label,
                remaining_secs,
                total_secs,
            } => {
                if remaining_secs <= 0.02 {
                    self.settling_countdown = None;
                } else {
                    self.settling_countdown = Some((point_label, remaining_secs, total_secs));
                }
            }
            EngineEvent::GatePending {
                gate_id,
                gate,
                context,
            } => {
                // A pending gate belongs to the live run, never to an aborted one.
                if self.aborted_banner.take().is_some() {
                    self.phase_status = (None, "Waiting at a prompt".into(), 0.0, false);
                }
                let is_conn_gate = gate.is_connection_gate();
                let wiring_grp = gate.wiring_group();
                self.pending_gate_context = context;
                self.pending_gate = Some((gate_id, gate));
                if is_conn_gate {
                    if let Some(grp) = wiring_grp {
                        self.apply_block_diagram_connection_gate(grp);
                    }
                    if self.flavor != AppFlavor::Study3458a {
                        self.active_workspace = WorkspaceTab::BlockDiagram;
                    }
                }
            }
            EngineEvent::LiveSample(sample) => {
                self.live_burst_active = true;
                self.latest_measured_freq_hz = sample.measured_freq_hz;
                if self.active_point_label != sample.point_label {
                    self.active_point_label = sample.point_label.clone();
                    self.live_pre_samples.clear();
                    self.live_post_samples.clear();
                    self.live_burst_origin_utc = Some(chrono::Utc::now());
                }
                if self.live_burst_origin_utc.is_none() {
                    self.live_burst_origin_utc = Some(chrono::Utc::now());
                }
                match sample.stage {
                    SampleStage::Pre | SampleStage::Settling => {
                        if sample.sample_index == 0 {
                            self.live_pre_samples.clear();
                            self.live_post_samples.clear();
                            self.live_burst_origin_utc = Some(chrono::Utc::now());
                        }
                        self.live_pre_samples.push(sample);
                    }
                    SampleStage::Post => {
                        if sample.sample_index == 0 {
                            self.live_post_samples.clear();
                        }
                        self.live_post_samples.push(sample);
                    }
                }
            }
            EngineEvent::RunPlanResolved(plan) => {
                self.resolved_plans.retain(|p| p.run_id != plan.run_id);
                self.resolved_plans.push(plan);
            }
            EngineEvent::PointCompleted(res) => {
                self.live_burst_active = false;
                pandora_core::protocol::merge_point_result_for_stage(
                    &mut self.completed_results,
                    res,
                    self.config.capture_stage,
                );
                for (idx, r) in self.completed_results.iter_mut().enumerate() {
                    r.index = idx;
                }
                self.results_stage_as_returned = self.config.capture_stage
                    == pandora_core::protocol::CaptureStageMode::AsReturned;
                self.resync_result_selection();
                if let Some(last_idx) = self.completed_results.len().checked_sub(1) {
                    let follows = self
                        .result_keys
                        .get(last_idx)
                        .is_some_and(|k| self.result_link.on_new_record(k));
                    if follows {
                        self.selected_result_indices.insert(last_idx);
                        self.result_selection_anchor = Some(last_idx);
                    }
                }
                self.shared_web
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .completed_results = self.completed_results.clone();
            }
            EngineEvent::ManualQueryReply { reply, .. } => {
                self.console_last_reply = Some(reply);
            }
            EngineEvent::CalibratorBackupSaved {
                path,
                active_vs_prev_diff,
                active_vs_default_diff,
                ..
            } => {
                let p_str = path.display().to_string();
                if self.diff_left_path.is_empty() {
                    self.diff_left_path = p_str.clone();
                }
                if self.restore_path.is_empty() {
                    self.restore_path = p_str;
                }
                self.last_cal_backup_path = Some(path);
                self.active_vs_prev_diff = Some(active_vs_prev_diff);
                self.vault_diff = Some(active_vs_default_diff);
            }
            EngineEvent::MeterBackupSaved { json_path, .. } => {
                self.last_meter_backup_path = Some(json_path);
            }
            EngineEvent::GenericDmmBackupSaved { json_path, .. } => {
                self.last_meter_backup_path = Some(json_path);
            }
            EngineEvent::VaultDiffReady(diff) => {
                self.vault_diff = Some(diff);
            }
            EngineEvent::ReportGenerated {
                path,
                additional_paths,
            } => {
                let mut all_paths = vec![path.clone()];
                all_paths.extend(additional_paths.clone());
                let msg = if additional_paths.is_empty() {
                    format!("PDF certificate saved to {}", path.display())
                } else {
                    format!(
                        "Saved As-Found ({}) + As-Returned ({}) PDF certificates",
                        path.display(),
                        additional_paths[0].display()
                    )
                };
                self.last_export_banner = Some((true, msg.clone(), all_paths));
                self.push_log(LogLevel::Success, msg);
            }
            EngineEvent::ExportCompleted {
                csv_path,
                json_path,
            } => {
                let msg = format!(
                    "Saved CSV ({}) & JSON ({})",
                    csv_path.display(),
                    json_path.display()
                );
                self.last_export_banner = Some((true, msg.clone(), vec![csv_path, json_path]));
                self.push_log(LogLevel::Success, msg);
            }
            EngineEvent::CampaignFinished { summary, .. } => {
                self.campaign_paused = false;
                self.service_op_progress = None;
                self.run_index_base = self.completed_results.len();
                if self.aborted_banner.is_none() {
                    // Never auto-unlock adjustments on campaign finish (#8) — password required.
                    self.phase_status.3 = false;
                    self.phase_status.1 = summary;
                    self.settling_countdown = None;
                }
            }
            EngineEvent::CampaignAborted {
                reason,
                auto_bundle_path,
            } => {
                self.campaign_paused = false;
                self.service_op_progress = None;
                self.header_toast = Some(HeaderToast {
                    message: format!("ABORTED: {reason}"),
                    level: LogLevel::Warn,
                    created_at: std::time::Instant::now(),
                    dismissed: false,
                });
                self.aborted_banner = Some((reason.clone(), auto_bundle_path));
                self.phase_status.0 = None;
                self.phase_status.1 = format!("ABORTED due to {reason}");
                self.phase_status.3 = false;
                self.settling_countdown = None;
            }
            EngineEvent::InstrumentStateUnknown { target, reason } => {
                if target == "calibrator" || target == "all" {
                    if let Some(ref mut c) = self.calibrator_state {
                        c.state_certainty = HardwareStateCertainty::Unknown {
                            reason: reason.clone(),
                        };
                    } else {
                        self.calibrator_unknown_reason = Some(reason.clone());
                    }
                }
                if target == "meter_3458a" || target == "all" {
                    if let Some(ref mut m) = self.meter_state {
                        m.state_certainty = HardwareStateCertainty::Unknown {
                            reason: reason.clone(),
                        };
                    }
                }
                if target == "meter_5790a" || target == "all" {
                    if let Some(ref mut m) = self.meter_5790a_state {
                        m.state_certainty = HardwareStateCertainty::Unknown { reason };
                    }
                }
            }
            EngineEvent::Cal72SessionLoaded {
                config,
                active,
                next_due_utc,
                slot_data,
            } => {
                if let Some(cfg) = config {
                    Cal72MonitorConfig::set_save_all_253_default(cfg.save_all_253_constants);
                    self.cal72_poll_mode = cfg.poll_mode;
                    self.cal72_interval_minutes = cfg.interval_minutes;
                    self.cal72_sim_accel_secs = cfg.sim_accelerated_secs;
                    self.cal72_run_noise_probe = cfg.run_noise_probe;
                    self.cal72_noise_nplc = cfg.noise_nplc;
                    self.cal72_noise_samples = cfg.noise_samples;
                    self.cal72_run_aperture_probe = cfg.run_aperture_linearity_probe;
                    self.cal72_auto_resume_on_launch = cfg.auto_resume_on_launch;
                    self.cal72_io_timeout_secs = cfg.io_timeout_secs.clamp(2, 4_294_967);
                    self.cal72_acal_dcv_wait_secs = cfg.acal_dcv_wait_secs.clamp(10, 1800);
                    self.cal72_acal_all_wait_secs = cfg.acal_all_wait_secs.clamp(30, 3600);
                    self.cal72_drift_limit_ppm_day = cfg.drift_limit_ppm_per_day.clamp(0.005, 50.0);
                    self.cal72_analyzer_spec.drift_limit_ppm_per_day =
                        self.cal72_drift_limit_ppm_day;
                    self.cal72_thp_sensor = cfg.thp_sensor.clone();
                    self.cal72_log_dir_text = cfg.log_dir.display().to_string();
                    let lim = self.cal72_drift_limit_ppm_day;
                    self.cal72_slots = cfg
                        .slots
                        .iter()
                        .map(|sc| Cal72SlotUiState {
                            slot_id: sc.slot_id.clone(),
                            label: sc.label.clone(),
                            enabled: sc.enabled,
                            visible_on_plot: true,
                            ep_form: EndpointFormState::from_endpoint(&sc.endpoint),
                            csv_path: sc.csv_override.clone(),
                            samples: Vec::new(),
                            analysis: analyze_slot_with_limit(&sc.slot_id, &[], lim),
                            confirm_reset_armed: false,
                            blank_display: sc.blank_display,
                            keep_display_name: sc.keep_display_name,
                            display_state: None,
                            display_pending: false,
                            epoch_origin_idx: None,
                            epoch_origin_utc: None,
                            cached_available_constants: Vec::new(),
                            cached_epoch_samples: Vec::new(),
                            last_fault: None,
                        })
                        .collect();
                }
                self.cal72_epoch_origin_utc = None;
                self.cal72_epoch_input_text.clear();
                let mut any_samples = false;
                for (slot_id, csv_path, samples, analysis) in slot_data {
                    if !samples.is_empty() {
                        any_samples = true;
                    }
                    if let Some(s) = self.cal72_slots.iter_mut().find(|x| x.slot_id == slot_id) {
                        s.csv_path = Some(csv_path);
                        s.samples = samples;
                        s.epoch_origin_utc = None;
                        s.epoch_origin_idx = None;
                        s.refresh_sample_caches();
                        s.analysis = analysis;
                    }
                }
                if any_samples {
                    self.cal72_setup_open = false;
                }
                self.cal72_active = active;
                self.cal72_next_due_utc = next_due_utc;
            }
            EngineEvent::Cal72SlotDisplayState {
                slot_id,
                display_state,
            } => {
                if let Some(s) = self.cal72_slots.iter_mut().find(|x| x.slot_id == slot_id) {
                    s.display_state = display_state;
                    s.display_pending = false;
                }
            }
            EngineEvent::Cal72SlotFault {
                slot_id,
                timestamp_utc,
                message,
                ..
            } => {
                if let Some(s) = self.cal72_slots.iter_mut().find(|x| x.slot_id == slot_id) {
                    s.last_fault = Some((timestamp_utc, message));
                }
            }
            EngineEvent::DataloggerSamples { samples } => {
                for sample in samples {
                    self.datalogger_3458a
                        .samples_by_slot
                        .entry(sample.slot_id.clone())
                        .or_default()
                        .push(sample);
                }
            }
            EngineEvent::DataloggerStatus {
                running,
                paused_for_acal,
                status,
            } => {
                self.datalogger_3458a.running = running;
                self.datalogger_3458a.paused_for_acal = paused_for_acal;
                self.datalogger_3458a.status = status;
            }
            EngineEvent::Cal72SlotUpdated {
                slot_id,
                csv_path,
                samples,
                analysis,
            } => {
                if !samples.is_empty() {
                    self.cal72_setup_open = false;
                }
                if let Some(s) = self.cal72_slots.iter_mut().find(|x| x.slot_id == slot_id) {
                    s.csv_path = Some(csv_path);
                    s.samples = samples;
                    if s.samples.last().is_some_and(|p| p.has_valid_cal72()) {
                        s.last_fault = None;
                    }
                    s.epoch_origin_utc = self.cal72_epoch_origin_utc;
                    if s.epoch_origin_utc.is_none()
                        && s.epoch_origin_idx
                            .is_some_and(|idx| idx == 0 || idx >= s.samples.len())
                    {
                        s.epoch_origin_idx = None;
                    }
                    s.refresh_sample_caches();
                    if s.has_custom_epoch() {
                        let reanchored_analysis = analyze_slot_with_limit(
                            &s.slot_id,
                            s.epoch_samples(),
                            self.cal72_drift_limit_ppm_day.clamp(0.005, 50.0),
                        );
                        s.analysis = reanchored_analysis;
                    } else {
                        s.analysis = analysis;
                    }
                    self.cal72_deep_cache = None;
                }
            }
            EngineEvent::Cal72Status {
                active,
                polling_now,
                status_text,
                last_cycle_utc,
                next_due_utc,
            } => {
                self.cal72_active = active;
                self.cal72_polling_now = polling_now;
                self.cal72_status_text = status_text;
                self.cal72_last_cycle_utc = last_cycle_utc;
                self.cal72_next_due_utc = next_due_utc;
            }
            EngineEvent::CalCheckCompleted(summary) => {
                self.service_op_progress = None;
                let out_dir = PathBuf::from(self.output_dir_text.trim());
                let is_cal_shifts = summary.is_cal_report;
                let isolated_rows: Vec<pandora_core::CalCheckHistoryRow> = summary
                    .shifts
                    .iter()
                    .filter(|s| s.shift_ppm_or_val.is_finite())
                    .map(|s| pandora_core::CalCheckHistoryRow {
                        captured_at_utc: summary.captured_at_utc.clone(),
                        model: summary.model.clone(),
                        serial: summary.serial.clone(),
                        firmware: summary.firmware.clone(),
                        cal_date: summary.cal_date.clone(),
                        zero_date: summary.zero_date.clone(),
                        cal_days: summary.cal_days,
                        cal_temp_c: summary.cal_temp_c,
                        constant_or_range: s.constant_or_range.clone(),
                        shift_ppm_or_val: s.shift_ppm_or_val,
                        fault_count: summary.faults.len(),
                    })
                    .collect();
                if !isolated_rows.is_empty() {
                    let _ = pandora_core::append_rows_to_isolated_sn_store(
                        &out_dir,
                        &summary.model,
                        &summary.serial,
                        is_cal_shifts,
                        &isolated_rows,
                    );
                }
                self.service_linearity_ws
                    .service
                    .on_calcheck_completed(summary, &out_dir);
                self.deep_cal_analyzer.refresh_stores(&out_dir);
            }
            EngineEvent::SelfTestCompleted {
                status_code,
                faults,
            } => {
                self.service_op_progress = None;
                self.service_linearity_ws
                    .service
                    .on_self_test_completed(status_code, faults);
            }
            EngineEvent::LinearityPointCompleted(rec) => {
                self.service_linearity_ws.linearity.on_point_completed(rec);
            }
            EngineEvent::LinearitySweepCompleted { records, aborted } => {
                self.campaign_paused = false;
                self.service_linearity_ws
                    .linearity
                    .on_sweep_completed(records, aborted);
                if self
                    .service_linearity_ws
                    .linearity
                    .sweep
                    .keep_data_on_reruns
                {
                    let shared_recs = self
                        .shared_web
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .linearity_records
                        .clone();
                    if shared_recs.len() > self.service_linearity_ws.linearity.records.len() {
                        self.service_linearity_ws.linearity.records = shared_recs;
                        self.service_linearity_ws.linearity.sync_link();
                    }
                }
            }
            EngineEvent::AcFlatnessPointCompleted(rec) => {
                if rec.function.eq_ignore_ascii_case("WBV")
                    || rec.function.eq_ignore_ascii_case("WB")
                    || rec.function.eq_ignore_ascii_case("WIDEBAND")
                {
                    self.wbv_test_ws.on_point_completed(rec);
                } else {
                    self.ac_flatness_ws.on_point_completed(rec);
                }
            }
            EngineEvent::AcFlatnessSweepCompleted { records, aborted } => {
                self.campaign_paused = false;
                let is_wbv = self.wbv_test_ws.running
                    || records.first().is_some_and(|r| {
                        r.function.eq_ignore_ascii_case("WBV")
                            || r.function.eq_ignore_ascii_case("WB")
                            || r.function.eq_ignore_ascii_case("WIDEBAND")
                    });
                if is_wbv {
                    self.wbv_test_ws.on_sweep_completed(records, aborted);
                    if self.wbv_test_ws.sweep.keep_data_on_reruns {
                        let shared_recs = self
                            .shared_web
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .wbv_records
                            .clone();
                        if shared_recs.len() > self.wbv_test_ws.records.len() {
                            self.wbv_test_ws.records = shared_recs;
                            self.wbv_test_ws.sync_link();
                        }
                    }
                } else {
                    self.ac_flatness_ws.on_sweep_completed(records, aborted);
                    if self.ac_flatness_ws.sweep.keep_data_on_reruns {
                        let shared_recs = self
                            .shared_web
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .ac_flatness_records
                            .clone();
                        if shared_recs.len() > self.ac_flatness_ws.records.len() {
                            self.ac_flatness_ws.records = shared_recs;
                            self.ac_flatness_ws.sync_link();
                        }
                    }
                }
            }
            EngineEvent::Fluke5790ASelfTestDone(res) => match res {
                Ok(r) => {
                    let ok = r.passed;
                    let msg = format!(
                        "{} Self-Test {}: *TST?={}, {} fault(s)",
                        r.model,
                        if ok { "PASSED" } else { "FAILED" },
                        r.tst_code,
                        r.faults.len()
                    );
                    self.service_linearity_ws.service.last_5790_self_test = Some(r);
                    self.service_linearity_ws.service.status_banner = Some((ok, msg, None));
                }
                Err(e) => {
                    self.service_linearity_ws.service.status_banner =
                        Some((false, format!("5790A/B Self-Test failed: {e}"), None));
                }
            },
            EngineEvent::ServiceScheduleStatus(status) => {
                self.service_linearity_ws
                    .service
                    .on_service_schedule_status(status);
            }
            EngineEvent::Fluke5790ACalReportDone(res) => match res {
                Ok(r) => {
                    let msg = format!(
                        "{} Calibration Report read (cal date {}, {:.1}s)",
                        r.model, r.cal_date, r.elapsed_secs
                    );
                    self.service_linearity_ws.service.last_5790_cal_report = Some(r);
                    self.service_linearity_ws.service.status_banner = Some((true, msg, None));
                }
                Err(e) => {
                    self.service_linearity_ws.service.status_banner = Some((
                        false,
                        format!("5790A/B Calibration Report failed: {e}"),
                        None,
                    ));
                }
            },
            EngineEvent::Fluke5790ADcZeroDone(res) => match res {
                Ok(r) => {
                    let ok = r.passed;
                    let msg = format!(
                        "{} DC Zero (CAL_ZERO) {}: {} fault(s)",
                        r.model,
                        if ok { "PASSED" } else { "FAILED" },
                        r.faults.len()
                    );
                    self.service_linearity_ws.service.last_5790_dc_zero = Some(r);
                    self.service_linearity_ws.service.status_banner = Some((ok, msg, None));
                }
                Err(e) => {
                    self.service_linearity_ws.service.status_banner =
                        Some((false, format!("5790A/B DC Zero failed: {e}"), None));
                }
            },
            EngineEvent::Fluke5450aState(st) => {
                self.fluke5450a_state = Some(st);
            }
            EngineEvent::Fluke5450aTwoWireEnhancementDone(res) => match res {
                Ok(r) => {
                    let msg = format!(
                        "2-Wire Enhancement stored ({:.6} Ω; verified {:?} Ω — valid 24 h)",
                        r.entered_short_ohms, r.verified_short_ohms
                    );
                    self.fluke5450a_last_action_msg = Some((true, msg.clone()));
                    self.push_log(LogLevel::Success, format!("Fluke 5450A: {msg}"));
                }
                Err(e) => {
                    self.fluke5450a_last_action_msg = Some((false, e.clone()));
                    self.push_log(
                        LogLevel::Error,
                        format!("Fluke 5450A 2-Wire Enhancement failed: {e}"),
                    );
                }
            },
            EngineEvent::Fluke5450aReferenceMeasured(res) => match res {
                Ok((nom, meas, src)) => {
                    self.fluke5450a_spcal_actual_input = format!("{meas:.8}");
                    let msg = format!(
                        "Measured {nom} Ω via {src}: {meas:.8} Ω (populated Actual field — review & arm to write SPCAL EAROM)"
                    );
                    self.fluke5450a_last_action_msg = Some((true, msg.clone()));
                    self.push_log(LogLevel::Success, format!("Fluke 5450A: {msg}"));
                }
                Err(e) => {
                    self.fluke5450a_last_action_msg = Some((false, e.clone()));
                    self.push_log(
                        LogLevel::Error,
                        format!("Fluke 5450A SPCAL reference measurement failed: {e}"),
                    );
                }
            },
            EngineEvent::Fluke5450aSpcalAdjustDone(res) => {
                self.fluke5450a_spcal_armed = false;
                match res {
                    Ok(r) => {
                        let msg = format!(
                            "SPCAL EAROM updated ({} Ω {}): verified {:?} Ω (shift {})",
                            r.nominal_ohms,
                            if r.two_wire { "2W" } else { "4W" },
                            r.verified_ohms,
                            r.change_display
                        );
                        self.fluke5450a_last_action_msg = Some((true, msg.clone()));
                        self.push_log(LogLevel::Success, format!("Fluke 5450A: {msg}"));
                    }
                    Err(e) => {
                        self.fluke5450a_last_action_msg = Some((false, e.clone()));
                        self.push_log(
                            LogLevel::Error,
                            format!("Fluke 5450A SPCAL EAROM failed: {e}"),
                        );
                    }
                }
            }
            EngineEvent::PausedStateChanged { paused } => {
                self.campaign_paused = paused;
            }
            EngineEvent::StorageFault { source, message } => match message {
                Some(m) => {
                    self.engine_storage_faults.insert(source, m);
                }
                None => {
                    self.engine_storage_faults.remove(&source);
                }
            },
            EngineEvent::ResetAllCompleted { summary } => {
                self.campaign_paused = false;
                self.service_op_progress = None;
                self.pending_gate = None;
                self.cal72_active = false;
                self.cal72_polling_now = false;
                self.phase_status = (None, "Reset All completed — Idle".to_string(), 0.0, false);
                self.push_log(LogLevel::Warn, summary);
            }
            EngineEvent::ServiceOperationProgress {
                operation,
                elapsed_secs,
                estimated_total_secs,
                active,
            } => {
                if active {
                    let updated_existing = match self.service_op_progress.as_mut() {
                        Some(existing) if existing.operation == operation => {
                            existing.reported_elapsed_secs =
                                existing.reported_elapsed_secs.max(elapsed_secs);
                            existing.estimated_total_secs = estimated_total_secs;
                            true
                        }
                        _ => false,
                    };
                    if !updated_existing {
                        self.service_op_progress = Some(ServiceOpProgressState::new(
                            operation,
                            elapsed_secs,
                            estimated_total_secs,
                        ));
                    }
                } else {
                    self.service_op_progress = None;
                }
            }
            EngineEvent::Error { context, message } => {
                self.service_op_progress = None;
                let ctx_up = context.to_ascii_uppercase();
                if ctx_up.contains("PDF") || ctx_up.contains("CSV") || ctx_up.contains("JSON") {
                    self.last_export_banner =
                        Some((false, format!("{context} failed: {message}"), Vec::new()));
                }
                if pandora_transport::is_network_os_error_message(&message)
                    && self.network_lost_modal.is_none()
                {
                    self.network_lost_modal = Some((context.clone(), message.clone()));
                    self.network_recovery_busy = false;
                }
                self.push_log(LogLevel::Error, format!("{context}: {message}"));
            }
            EngineEvent::NetworkConnectionLost { context, error } => {
                self.network_lost_modal = Some((context, error));
                self.network_recovery_busy = false;
            }
            EngineEvent::NetworkRecoveryResolved { action, message } => {
                self.network_lost_modal = None;
                self.network_recovery_busy = false;
                if matches!(
                    action,
                    pandora_core::NetworkRecoveryAction::AbortOperations
                        | pandora_core::NetworkRecoveryAction::ResetEverything
                ) {
                    self.service_op_progress = None;
                    self.campaign_paused = false;
                    self.phase_status = (None, "Idle".into(), 0.0, false);
                }
                self.header_toast = Some(HeaderToast {
                    message,
                    level: if action == pandora_core::NetworkRecoveryAction::ReconnectAndResume {
                        LogLevel::Success
                    } else {
                        LogLevel::Warn
                    },
                    created_at: std::time::Instant::now(),
                    dismissed: false,
                });
            }
            EngineEvent::GpibScanProgress {
                current_pad,
                end_pad,
                latest_hit,
            } => {
                self.gpib_scan_progress = (current_pad, end_pad);
                if let Some(hit) = latest_hit {
                    self.gpib_scan_hits.push(hit);
                }
            }
            EngineEvent::GpibScanCompleted { hits, error } => {
                self.gpib_scan_running = false;
                self.gpib_scan_hits = hits;
                if let Some(e) = error {
                    self.push_log(LogLevel::Error, format!("GPIB Scan failed: {}", e));
                }
            }
            EngineEvent::PrecheckCompleted { ok, summary_lines } => {
                self.precheck_summary = Some((ok, summary_lines));
            }
            EngineEvent::BusInterfacesCleared { count: _, summary } => {
                self.detector_5790a_last_fault = None;
                self.header_toast = Some(HeaderToast {
                    message: summary.clone(),
                    level: LogLevel::Success,
                    created_at: std::time::Instant::now(),
                    dismissed: false,
                });
                self.push_log(LogLevel::Success, summary);
            }
            EngineEvent::DmmSelfTestDone {
                dmm_label,
                passed,
                summary,
            } => {
                self.last_dmm_self_test = Some((dmm_label.clone(), passed, summary.clone()));
                self.dmm_self_test_history
                    .insert(0, (chrono::Utc::now(), dmm_label, passed, summary.clone()));
                if self.dmm_self_test_history.len() > 30 {
                    self.dmm_self_test_history.truncate(30);
                }
                self.header_toast = Some(HeaderToast {
                    message: summary.clone(),
                    level: if passed {
                        LogLevel::Success
                    } else {
                        LogLevel::Warn
                    },
                    created_at: std::time::Instant::now(),
                    dismissed: false,
                });
                self.push_log(
                    if passed {
                        LogLevel::Success
                    } else {
                        LogLevel::Warn
                    },
                    summary,
                );
            }
            EngineEvent::Detector5790AFault { message } => {
                // Route Fluke 5790A errors strictly to the dedicated 5790A bezel + top-center toast,
                // NEVER into `calibrator_state.last_fault`.
                self.detector_5790a_last_fault = Some(message.clone());
                self.active_meter_bezel_5790a = true;
                self.push_log(LogLevel::Error, format!("5790A: {message}"));
            }
        }
    }
}

/// Folder under the system temporary folder that holds the printable Help copy.
pub fn printable_help_dir() -> PathBuf {
    std::env::temp_dir().join("pandora-help")
}

/// Writes the embedded printable Help page to `dir/wiring_help.html` (creating `dir` on demand and
/// overwriting any earlier copy) and returns the file path.
pub fn write_printable_help_file(dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("wiring_help.html");
    std::fs::write(&path, crate::web_server::WIRING_HELP_HTML)?;
    Ok(path)
}

/// Builds a `file://` URL for an absolute `path`, percent-encoding anything outside the
/// unreserved set, and appends `fragment` (empty or starting with `#`).
pub fn file_url_for_path(path: &Path, fragment: &str) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut url = String::from(if raw.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                url.push(char::from(b));
            }
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url.push_str(fragment);
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_help_file_content_equals_the_embedded_page() {
        let dir = std::env::temp_dir().join(format!("pandora-help-test-{}", std::process::id()));
        let first = write_printable_help_file(&dir).expect("first write");
        let second = write_printable_help_file(&dir).expect("overwrite");
        assert_eq!(first, second);
        assert_eq!(
            std::fs::read_to_string(&first).unwrap(),
            crate::web_server::WIRING_HELP_HTML
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            printable_help_dir(),
            std::env::temp_dir().join("pandora-help")
        );
    }

    #[test]
    fn file_urls_encode_spaces_and_keep_the_fragment() {
        assert_eq!(
            file_url_for_path(
                Path::new("C:\\Users\\A B\\pandora-help\\wiring_help.html"),
                "#models"
            ),
            "file:///C:/Users/A%20B/pandora-help/wiring_help.html#models"
        );
        assert_eq!(
            file_url_for_path(Path::new("/tmp/pandora-help/wiring_help.html"), ""),
            "file:///tmp/pandora-help/wiring_help.html"
        );
    }

    #[test]
    fn opening_printable_help_never_starts_the_web_server() {
        let ctx = egui::Context::default();
        for flavor in [
            AppFlavor::Cal57xx,
            AppFlavor::Datron4708,
            AppFlavor::Study3458a,
        ] {
            let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
            let mut app = Cal5700App::new_for_flavor(flavor, channels, true);
            assert!(app.web_server_handle.is_none());
            app.open_printable_help_in_browser(&ctx, "#models");
            assert!(app.web_server_handle.is_none());
            assert!(app.web_running_bind().is_none());
            let page = printable_help_dir().join("wiring_help.html");
            assert_eq!(
                std::fs::read_to_string(page).unwrap(),
                crate::web_server::WIRING_HELP_HTML
            );
        }
    }

    #[test]
    fn help_modal_instrument_reference_tab_renders_in_every_flavor() {
        use crate::panels::help_reference::{HelpDocKind, REFERENCE_TAB};
        let ctx = egui::Context::default();
        for flavor in [
            AppFlavor::Cal57xx,
            AppFlavor::Datron4708,
            AppFlavor::Study3458a,
        ] {
            let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
            let mut app = Cal5700App::new_for_flavor(flavor, channels, true);
            app.wiring_guide_modal_open = true;
            app.wiring_guide_tab = REFERENCE_TAB;
            for doc in HelpDocKind::ALL {
                app.help_reference.doc = doc;
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    app.update_ui(ctx);
                });
            }
            assert!(app.wiring_guide_modal_open);
            assert!(app.web_server_handle.is_none());
        }
    }

    #[test]
    fn headless_ui_renders_both_flavors_themes_and_modals_without_panic() {
        let ctx = egui::Context::default();
        for flavor in [
            AppFlavor::Cal57xx,
            AppFlavor::Datron4708,
            AppFlavor::Study3458a,
        ] {
            let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
            let mut app = Cal5700App::new_for_flavor(flavor, channels, true);
            app.seed_demo_data();
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                app.theme_mode = mode;
                app.style_dirty = true;
                match flavor {
                    AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                        for ws in WorkspaceTab::ALL_CALIBRATOR {
                            app.active_workspace = ws;
                            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                                app.update_ui(ctx);
                            });
                            if ws == WorkspaceTab::GraphAndResults {
                                app.plot_tab = PlotsPanel::OVERVIEW;
                                app.gum_view_mode = 1;
                                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                                    app.update_ui(ctx);
                                });
                                app.gum_view_mode = 0;
                                app.plot_tab = PlotsPanel::THP_ENV;
                                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                                    app.update_ui(ctx);
                                });
                            }
                        }
                    }
                    AppFlavor::Study3458a => {
                        for d_sub in [
                            DriftLabSubView::StackedMonitor,
                            DriftLabSubView::SetupAndSchedule,
                            DriftLabSubView::TempcoAndTables,
                            DriftLabSubView::GpibBusMonitor,
                            DriftLabSubView::UnitAnalyzer(2),
                        ] {
                            app.drift_subview = d_sub;
                            for sub in 0..4 {
                                app.cal72_analyzer_subtab = sub;
                                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                                    app.update_ui(ctx);
                                });
                            }
                        }
                    }
                }
                app.fresh_session_modal_open = true;
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    app.update_ui(ctx);
                });
                app.fresh_session_modal_open = false;
            }
            assert!(!app.completed_results.is_empty());
            assert!(!app.bus_events.is_empty());
        }
    }

    #[test]
    fn default_theme_is_dark_and_export_import_config_bundle_roundtrips() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new(channels, false);
        assert_eq!(app.theme_mode, ThemeMode::Dark);

        app.theme_mode = ThemeMode::Light;
        app.ui_zoom = 1.15;
        app.cal_ep_form.backend_idx = 1;
        app.cal_ep_form.prologix_host = "192.0.2.50".to_string();
        app.cal_ep_form.prologix_pad = 7;
        app.cal72_interval_minutes = 240;
        app.cal72_slots[0].label = "3458A Primary Lab Ref".to_string();
        app.web_security.bind_addr = "0.0.0.0:8750".to_string();
        app.web_security.set_pin("8462");

        let tmp = std::env::temp_dir().join("cal5700_bundle_roundtrip_test.json");
        let _ = std::fs::remove_file(&tmp);
        app.export_config_bundle(&tmp)
            .expect("export config bundle");

        let (ch2, _rx2, _tx2) = EngineChannels::dummy();
        let mut app2 = Cal5700App::new(ch2, false);
        assert_eq!(app2.theme_mode, ThemeMode::Dark);
        let raw = std::fs::read_to_string(&tmp).expect("read config bundle");
        assert!(
            !raw.contains("pin_sha256_hex") && !raw.contains("8462"),
            "Portable export bundle must redact PIN hash and salt"
        );
        app2.import_config_bundle(&tmp)
            .expect("import portable config bundle");

        assert_eq!(app2.theme_mode, ThemeMode::Light);
        assert!((app2.ui_zoom - 1.15).abs() < 1e-4);
        assert_eq!(app2.cal_ep_form.prologix_host, "192.0.2.50");
        assert_eq!(app2.cal_ep_form.prologix_pad, 7);
        assert_eq!(app2.cal72_interval_minutes, 240);
        assert_eq!(app2.cal72_slots[0].label, "3458A Primary Lab Ref");
        // Importing a portable bundle preserves local Web bind & Control PIN posture!
        assert_eq!(app2.web_security.bind_addr, "0.0.0.0:6380");
        assert!(!app2.web_security.has_pin());

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn operation_modes_and_save_diagnostic_log_file_work() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        app.seed_demo_data();

        for mode in OperationMode::ALL {
            app.apply_operation_mode(mode);
            assert_eq!(app.config.operation_mode, mode);
            assert!(!app.selected_phases().is_empty());
        }
        app.apply_operation_mode(OperationMode::ArtifactAdjustment3458A);
        assert_eq!(
            app.selected_phases(),
            vec![CalibrationPhase::Meter3458AArtifactCal]
        );

        let log_dir = std::env::temp_dir().join("cal5700_diag_log_export_test");
        let _ = std::fs::remove_dir_all(&log_dir);
        app.output_dir_text = log_dir.display().to_string();

        let saved_path = app
            .save_diagnostic_log_file()
            .expect("save diagnostic log file");
        assert!(saved_path.exists());
        let text = std::fs::read_to_string(&saved_path).expect("read diagnostic log");
        assert!(text.contains(
            "Pandora - 5700A / 5720A / 5730A Metrology [Pandora-57xx] Diagnostic & I/O Stream Log"
        ));
        assert!(text.contains("Artifact adjustment for 3458A"));
        assert!(text.contains("[Activity & Fault Log"));
        assert!(text.contains("[I/O Stream Log"));
        assert!(text.contains("CAL? 72"));

        let _ = std::fs::remove_dir_all(&log_dir);
    }

    #[test]
    fn multi_frame_layout_and_idle_repaint_converge_without_sliding() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        for flavor in [
            AppFlavor::Cal57xx,
            AppFlavor::Datron4708,
            AppFlavor::Study3458a,
        ] {
            let ctx = egui::Context::default();
            let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
            let mut app = Cal5700App::new_for_flavor(flavor, channels, true);
            app.seed_demo_data();
            // Ensure idle state so we also verify zero runaway 60-FPS repaint loops!
            app.phase_status.3 = false;
            app.cal72_active = false;
            app.show_signal_path_strip = true;
            app.show_pyvisa_drawer = true;

            let tabs: Vec<WorkspaceTab> = match flavor {
                AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708 => {
                    WorkspaceTab::ALL_CALIBRATOR.to_vec()
                }
                AppFlavor::Study3458a => vec![WorkspaceTab::Connect],
            };

            for ws in tabs {
                app.active_workspace = ws;
                let mut baseline_central: Option<egui::Rect> = None;
                let mut baseline_split: Option<egui::Rect> = None;
                for frame_idx in 0..40 {
                    let raw = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let out = ctx.run(raw, |ctx| {
                        app.update_ui(ctx);
                    });
                    if frame_idx == 3 {
                        baseline_central = app.last_central_panel_rect;
                        baseline_split = app.last_inner_split_bottom_rect;
                    }
                    if frame_idx == 39 {
                        // A background worker finishing (for example the OS service status
                        // query this tab starts) legitimately asks for one immediate repaint,
                        // and it can land on any frame. A spin asks on every frame. So a single
                        // immediate frame is allowed; a run of them is the fault.
                        let mut immediate = out
                            .viewport_output
                            .get(&egui::ViewportId::ROOT)
                            .is_some_and(|vp| vp.repaint_delay == std::time::Duration::ZERO);
                        let mut extra_frames = 0;
                        while immediate && extra_frames < 30 {
                            let raw = egui::RawInput {
                                screen_rect: Some(screen),
                                ..Default::default()
                            };
                            let again = ctx.run(raw, |ctx| {
                                app.update_ui(ctx);
                            });
                            immediate = again
                                .viewport_output
                                .get(&egui::ViewportId::ROOT)
                                .is_some_and(|vp| vp.repaint_delay == std::time::Duration::ZERO);
                            extra_frames += 1;
                        }
                        assert!(
                            !immediate,
                            "Idle UI must not spin in an immediate 0ms request_repaint() loop on {flavor:?} {ws:?}"
                        );
                    }
                    if frame_idx >= 4 {
                        let cur_c = app
                            .last_central_panel_rect
                            .expect("CentralPanel rect must be recorded");
                        let base_c = baseline_central.expect("baseline CentralPanel rect");
                        assert!(
                            (cur_c.min.y - base_c.min.y).abs() < 0.05
                                && (cur_c.max.y - base_c.max.y).abs() < 0.05
                                && (cur_c.min.x - base_c.min.x).abs() < 0.05
                                && (cur_c.max.x - base_c.max.x).abs() < 0.05,
                            "Layout drifted on {flavor:?} {ws:?} at frame {frame_idx}: baseline={base_c:?} vs current={cur_c:?}"
                        );
                        if let (Some(base_s), Some(cur_s)) =
                            (baseline_split, app.last_inner_split_bottom_rect)
                        {
                            assert!(
                                (cur_s.min.y - base_s.min.y).abs() < 0.05
                                    && (cur_s.max.y - base_s.max.y).abs() < 0.05,
                                "Inner split drifted on {flavor:?} {ws:?} at frame {frame_idx}: baseline={base_s:?} vs current={cur_s:?}"
                            );
                        }
                    }
                }
            }

            // Also verify EVERY floating modal window (About, Fresh Session, System Settings,
            // Config Bundle, Integrated Help, Safety Gate, File Browser) has ZERO horizontal or
            // vertical creep across 40 consecutive frames at both 100% and 115% fractional zoom!
            for zoom in [1.0_f32, 1.15_f32] {
                app.ui_zoom = zoom;
                app.style_dirty = true;
                app.about_modal_open = true;
                app.fresh_session_modal_open = true;
                app.config_modal_open = true;
                app.config_bundle_modal_open = true;
                app.wiring_guide_modal_open = true;
                app.cal72_file_browser_open = true;
                app.drift_subview = DriftLabSubView::TempcoAndTables;

                let mut base_modals: BTreeMap<&'static str, egui::Rect> = BTreeMap::new();
                for frame_idx in 0..40 {
                    let raw = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let _ = ctx.run(raw, |ctx| {
                        app.update_ui(ctx);
                    });
                    if frame_idx == 3 {
                        base_modals = app.last_modal_rects.clone();
                        assert!(
                            base_modals.contains_key("about"),
                            "About modal rect must be recorded"
                        );
                        assert!(
                            base_modals.contains_key("fresh_session"),
                            "Fresh session modal rect must be recorded"
                        );
                        assert!(
                            base_modals.contains_key("system_settings"),
                            "System settings modal rect must be recorded"
                        );
                        assert!(
                            base_modals.contains_key("config_bundle"),
                            "Config bundle modal rect must be recorded"
                        );
                        assert!(
                            base_modals.contains_key("wiring_help"),
                            "Wiring help modal rect must be recorded"
                        );
                    } else if frame_idx >= 4 {
                        for (name, base_r) in &base_modals {
                            let cur_r = app
                                .last_modal_rects
                                .get(name)
                                .unwrap_or_else(|| panic!("Missing modal rect {name}"));
                            assert!(
                                (cur_r.min.x - base_r.min.x).abs() < 0.05
                                    && (cur_r.max.x - base_r.max.x).abs() < 0.05
                                    && (cur_r.min.y - base_r.min.y).abs() < 0.05
                                    && (cur_r.max.y - base_r.max.y).abs() < 0.05,
                                "Modal '{name}' crept on {flavor:?} zoom={zoom} at frame {frame_idx}: baseline={base_r:?} vs current={cur_r:?}"
                            );
                        }
                    }
                }
                app.about_modal_open = false;
                app.fresh_session_modal_open = false;
                app.config_modal_open = false;
                app.config_bundle_modal_open = false;
                app.wiring_guide_modal_open = false;
                app.cal72_file_browser_open = false;
            }
        }
    }

    /// Regression test: concurrent file creation in `cal72_browser_dir` while the `config_bundle`
    /// modal is open must not cause per-frame directory re-reads or vertical modal creep.
    #[test]
    fn config_bundle_modal_rect_stays_stable_when_browser_dir_changes_mid_render() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        let ctx = egui::Context::default();
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        let temp_dir = std::env::temp_dir().join(format!(
            "pandora_config_bundle_modal_stable_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).expect("create temp browser dir");
        app.cal72_browser_dir = temp_dir.clone();
        app.ui_zoom = 1.15;
        app.style_dirty = true;
        app.config_bundle_modal_open = true;

        let mut baseline = None;
        for frame_idx in 0..32 {
            if frame_idx == 10 {
                // Simulate concurrent `.json` files appearing in the browsed directory.
                std::fs::write(temp_dir.join("concurrent_a.json"), "{}").expect("write a.json");
                std::fs::write(temp_dir.join("concurrent_b.json"), "{}").expect("write b.json");
            }
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                app.update_ui(ctx);
            });
            if frame_idx == 3 {
                baseline = app.last_modal_rects.get("config_bundle").copied();
                assert!(baseline.is_some(), "config_bundle rect must be recorded");
            } else if frame_idx >= 4 {
                let base_r = baseline.unwrap();
                let cur_r = *app
                    .last_modal_rects
                    .get("config_bundle")
                    .expect("config_bundle rect must remain recorded");
                assert!(
                    (cur_r.min.x - base_r.min.x).abs() < 0.05
                        && (cur_r.max.x - base_r.max.x).abs() < 0.05
                        && (cur_r.min.y - base_r.min.y).abs() < 0.05
                        && (cur_r.max.y - base_r.max.y).abs() < 0.05,
                    "config_bundle modal drifted at frame {frame_idx}: baseline={base_r:?} vs current={cur_r:?}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    /// Collects the visible text rectangles drawn by `shape` (clipped to `clip`), recursing into
    /// grouped shapes.
    fn stage_a_collect_text_rects(
        shape: &egui::Shape,
        clip: egui::Rect,
        out: &mut Vec<(String, egui::Rect)>,
    ) {
        match shape {
            egui::Shape::Text(t) => {
                // One rectangle per painted row, so a wrapped label's empty leading space is not
                // mistaken for ink.
                for row in &t.galley.rows {
                    let text: String = row.glyphs.iter().map(|g| g.chr).collect();
                    let rect = row
                        .visuals
                        .mesh_bounds
                        .translate(t.pos.to_vec2())
                        .intersect(clip);
                    if !text.trim().is_empty() && rect.width() > 0.0 && rect.height() > 0.0 {
                        out.push((text.trim().to_string(), rect));
                    }
                }
            }
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    stage_a_collect_text_rects(s, clip, out);
                }
            }
            _ => {}
        }
    }

    /// Design 4.1: at narrow widths the command bar moves optional commands to a second row, and
    /// its controls never draw over one another or outside the window. The rectangles are the text
    /// extents egui paints for the bar (labels, buttons and status pills), clipped as drawn.
    #[test]
    fn header_controls_do_not_overlap_at_narrow_window_widths() {
        for flavor in [
            AppFlavor::Cal57xx,
            AppFlavor::Datron4708,
            AppFlavor::Study3458a,
        ] {
            for running in [false, true] {
                for width in [640.0_f32, 800.0, 1024.0] {
                    let screen =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 960.0));
                    let ctx = egui::Context::default();
                    let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
                    let mut app = Cal5700App::new_for_flavor(flavor, channels, true);
                    app.seed_demo_data();
                    app.cal72_active = false;
                    app.phase_status = if running {
                        (
                            Some(CalibrationPhase::PerformanceVerification),
                            "Measuring 10 V".into(),
                            0.25,
                            true,
                        )
                    } else {
                        (None, "Idle".into(), 0.0, false)
                    };

                    let mut boxes: Vec<(String, egui::Rect)> = Vec::new();
                    let mut header = egui::Rect::NOTHING;
                    for _ in 0..5 {
                        let raw = egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        };
                        let out = ctx.run(raw, |ctx| {
                            app.update_ui(ctx);
                        });
                        header = egui::containers::panel::PanelState::load(
                            &ctx,
                            egui::Id::new("top_func_bar"),
                        )
                        .expect("top command bar must be laid out")
                        .rect;
                        let mut all = Vec::new();
                        for clipped in &out.shapes {
                            stage_a_collect_text_rects(&clipped.shape, clipped.clip_rect, &mut all);
                        }
                        boxes = all
                            .into_iter()
                            .filter(|(_, r)| header.contains(r.center()))
                            .collect();
                    }

                    let ctx_msg = format!("{flavor:?} running={running} width={width}");
                    assert!(
                        boxes.len() >= 3,
                        "header must paint its controls ({ctx_msg}): {boxes:?}"
                    );
                    for (name, rect) in &boxes {
                        assert!(
                            rect.min.x >= -0.5 && rect.max.x <= width + 0.5,
                            "header control {name:?} leaves the window ({ctx_msg}): {rect:?}"
                        );
                    }
                    for (i, (name_a, a)) in boxes.iter().enumerate() {
                        for (name_b, b) in &boxes[i + 1..] {
                            let overlap = a.intersect(*b);
                            assert!(
                                overlap.width() <= 0.5 || overlap.height() <= 0.5,
                                "header controls overlap ({ctx_msg}): {name_a:?} {a:?} vs {name_b:?} {b:?} (header {header:?})"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn inactive_5790a_reference_is_not_handed_to_the_engine() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        // A saved 5790A endpoint that is not selected for this run stays in the address book only.
        app.config.set_reference_dmm_enabled(true);
        app.config.use_5790a_for_acv = false;
        app.config.use_5790a_for_aci = false;
        app.config.set_ac_transfer_standard_enabled(false, None);
        app.sync_config_from_forms();
        assert!(
            app.config.meter_5790a_endpoint.is_none(),
            "an unselected 5790A must not be given to the engine"
        );
        // Selecting it creates the role.
        let ep5790 = app.meter_5790a_form.to_endpoint();
        app.config
            .set_ac_transfer_standard_enabled(true, Some(ep5790));
        app.sync_config_from_forms();
        assert!(app.config.meter_5790a_endpoint.is_some());
        app.config.set_ac_transfer_standard_enabled(false, None);
        app.sync_config_from_forms();
        assert!(app.config.meter_5790a_endpoint.is_none());
    }

    #[test]
    fn calibrator_only_mode_keeps_5790a_none_and_renders_all_tabs() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        let ctx = egui::Context::default();
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        app.config.set_reference_dmm_enabled(false);
        app.config.set_ac_transfer_standard_enabled(false, None);
        app.config.use_5790a_for_acv = false;
        app.config.use_5790a_for_aci = false;
        app.meter_state = None;
        app.meter_5790a_state = None;
        app.sync_config_from_forms();
        assert!(
            app.config.meter_5790a_endpoint.is_none(),
            "calibrator-only mode (both 3458A and 5790A disabled) must leave meter_5790a_endpoint as None"
        );

        for tab in WorkspaceTab::ALL_CALIBRATOR {
            app.active_workspace = tab;
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(raw, |c| app.update_ui(c));
            assert!(
                app.config.meter_5790a_endpoint.is_none(),
                "rendering tab {tab:?} in calibrator-only mode must not force-enable 5790A"
            );
        }
    }

    #[test]
    fn regression_v056_running_status_meter_toggle_and_gum_negative_point_zero_jump() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        let ctx = egui::Context::default();
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        app.seed_demo_data();
        let ep5790 = app.meter_5790a_form.to_endpoint();
        app.config
            .set_ac_transfer_standard_enabled(true, Some(ep5790));
        app.meter_5790a_state = Some(Fluke5790ALiveState {
            state_certainty: HardwareStateCertainty::Verified,
            updated_at: Utc::now(),
            model: "5790A".into(),
            serial: "0000100".into(),
            main_fw: "1.2".into(),
            inguard_fw: "1.1".into(),
            has_wbnd: true,
            active_input: "INPUT1".into(),
            active_range_v: 1000.0,
            range_locked: true,
            ext_guard: false,
            filter_mode: "FAST".into(),
            hires: true,
            extrig: false,
            isr: 0,
            latest_volts: 10.000_012,
            latest_freq_hz: 1_000.0,
            status_code: 0,
            live_uncert_ppm: Some(24.0),
        });

        // Add a -5 V point (>= 8 samples) and a 4-sample point (< 8 samples) to test GUM + MC views
        let mut neg_pt = app.completed_results[0].clone();
        neg_pt.index = app.completed_results.len();
        neg_pt.point_label = "-5 V".into();
        neg_pt.nominal_setpoint = Some(-5.0);
        neg_pt.nominal = -5.0;
        neg_pt.pre_stats = SampleBurstStats::compute_with_discard(
            -5.0,
            vec![
                -5.0000048, -5.0000051, -5.0000049, -5.0000052, -5.0000050, -5.0000047, -5.0000053,
                -5.0000050,
            ],
            0,
            Some(1.1),
        );
        app.completed_results.push(neg_pt);

        let mut short_pt = app.completed_results[0].clone();
        short_pt.index = app.completed_results.len();
        short_pt.point_label = "1 V (4 samples)".into();
        short_pt.pre_stats = SampleBurstStats::compute_with_discard(
            1.0,
            vec![1.000001, 1.000002, 1.0, 1.000001],
            0,
            Some(1.0),
        );
        app.completed_results.push(short_pt);

        app.active_workspace = WorkspaceTab::GraphAndResults;
        app.plot_tab = PlotsPanel::OVERVIEW;
        app.gum_view_mode = 1;
        app.gum_hist_in_ppm = false;

        // Establish idle baseline CentralPanel rect
        app.phase_status.3 = false;
        app.campaign_paused = false;
        app.active_meter_bezel_5790a = false;
        for _ in 0..4 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.update_ui(ctx),
            );
        }
        let idle_rect = app.last_central_panel_rect.expect("idle central rect");

        // Transition through Running -> Paused -> 5790A Active Bezel -> -5V GUM -> <8-sample GUM -> Linearity %FS
        for state_step in 0..5 {
            match state_step {
                0 => {
                    app.phase_status = (
                        Some(CalibrationPhase::PerformanceVerification),
                        "Verify: -5 V DCV [7/34]".into(),
                        0.2,
                        true,
                    );
                    let pinned = app.completed_results.len() - 2;
                    app.pin_result(pinned);
                }
                1 => {
                    app.campaign_paused = true;
                }
                2 => {
                    app.campaign_paused = false;
                    app.active_meter_bezel_5790a = true;
                    let pinned = app.completed_results.len() - 1;
                    app.pin_result(pinned);
                }
                3 => {
                    app.active_workspace = WorkspaceTab::ServiceAndLinearity;
                    app.service_linearity_ws.linearity.plot_x_pct_fs = true;
                    app.service_linearity_ws.linearity.show_error_bars = false;
                }
                _ => {
                    app.phase_status.3 = false;
                    app.active_meter_bezel_5790a = false;
                }
            }
            for _ in 0..4 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| app.update_ui(ctx),
                );
            }
            let cur_rect = app.last_central_panel_rect.expect("central rect");
            assert!(
                (cur_rect.min.y - idle_rect.min.y).abs() < 0.05
                    && (cur_rect.max.y - idle_rect.max.y).abs() < 0.05,
                "CentralPanel jumped vertically at state_step={state_step}: idle={idle_rect:?} vs cur={cur_rect:?}"
            );
        }
    }

    #[test]
    fn datron_flavor_defaults_presets_persistence_and_sim_connect_work() {
        // 1. Physical defaults for Datron4708 use PAD 16 & Datron4808
        let (dummy_ch, _, _) = EngineChannels::dummy();
        let mut app_hw = Cal5700App::new_for_flavor(AppFlavor::Datron4708, dummy_ch, false);
        assert_eq!(
            app_hw.config.calibrator_family,
            CalibratorFamily::Datron4808
        );
        assert_eq!(app_hw.cal_ep_form.visa_resource, "GPIB0::16::INSTR");
        assert_eq!(app_hw.cal_ep_form.prologix_pad, 16);
        assert_eq!(app_hw.cal_ep_form.sim_profile, "4808");
        assert!(app_hw.profiles_store.bench_presets[0]
            .name
            .contains("PAD 16 & 22"));

        // 2. Selecting Datron4708 & option flags round-trips through UserProfilesStore JSON
        app_hw.config.calibrator_family = CalibratorFamily::Datron4708;
        app_hw.config.datron_opt_60_current_10a = true;
        app_hw.config.datron_opt_70_wideband = true;
        let tmp_cfg = std::env::temp_dir().join("pandora_datron_roundtrip_test.local.json");
        let _ = std::fs::remove_file(&tmp_cfg);
        app_hw
            .export_config_bundle(&tmp_cfg)
            .expect("export Datron bundle");

        let (dummy_ch2, _, _) = EngineChannels::dummy();
        let mut app_restored = Cal5700App::new_for_flavor(AppFlavor::Datron4708, dummy_ch2, false);
        app_restored
            .import_config_bundle(&tmp_cfg)
            .expect("import Datron bundle");
        let _ = std::fs::remove_file(&tmp_cfg);
        assert_eq!(
            app_restored.config.calibrator_family,
            CalibratorFamily::Datron4708
        );
        assert!(app_restored.config.datron_opt_60_current_10a);
        assert!(app_restored.config.datron_opt_70_wideband);

        // 3. SharedWebSnapshot::new(Datron4708, true) & live engine ConnectAndPoll succeed on SimDatron4808
        let web_snap = SharedWebSnapshot::new(AppFlavor::Datron4708, true);
        assert_eq!(
            web_snap.run_config.calibrator_family,
            CalibratorFamily::Datron4808
        );
        assert!(matches!(
            web_snap.run_config.calibrator_endpoint,
            EndpointConfig::Simulated { ref profile, pad: 16 } if profile == "4808"
        ));

        let live_ch = pandora_core::spawn_engine();
        let mut app_sim = Cal5700App::new_for_flavor(AppFlavor::Datron4708, live_ch, true);
        app_sim.sync_config_from_forms();
        app_sim
            .channels
            .cmd_tx
            .send(EngineCommand::ConnectAndPoll {
                config: app_sim.config.clone(),
            })
            .expect("send ConnectAndPoll");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(Some(ev)) = app_sim
                .channels
                .recv_event_timeout(std::time::Duration::from_millis(50))
            {
                app_sim.handle_event(ev);
            }
            if app_sim.calibrator_state.is_some() && app_sim.meter_state.is_some() {
                break;
            }
        }
        let _ = app_sim.channels.cmd_tx.send(EngineCommand::Shutdown);
        let cs = app_sim
            .calibrator_state
            .expect("Datron SimBench calibrator_state populated");
        assert_eq!(cs.model, pandora_core::CalibratorModel::Datron4808);
        assert!(app_sim.meter_state.is_some());
    }

    #[test]
    fn snapshot_and_bench_preset_roundtrip_env_sensor_optional_3458a_and_user_tags() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, false);
        app.config.set_reference_dmm_enabled(false);
        let ep5790 = app.meter_5790a_form.to_endpoint();
        app.config
            .set_ac_transfer_standard_enabled(true, Some(ep5790));
        app.config.env_sensor.enabled = true;
        app.config.env_sensor.host = "192.0.2.88".to_string();
        app.config.env_sensor.port = 5025;
        app.config.user_tags.calibrator = "BENCH-CAL-A".to_string();
        app.config.user_tags.meter_3458a = "REF-DMM-1".to_string();
        app.config.user_tags.meter_5790a = "AC-STD-1".to_string();
        app.config.user_tags.thp_sensor = "LAB-THP-NORTH".to_string();

        app.bench_preset_name_input = "5790A + THP Bench".to_string();
        app.save_current_bench_preset();

        let tmp = std::env::temp_dir().join("pandora_v062_tags_thp_roundtrip.local.json");
        let _ = std::fs::remove_file(&tmp);
        app.export_config_bundle(&tmp)
            .expect("export v0.6.2 config bundle");

        let (ch2, _rx2, _tx2) = EngineChannels::dummy();
        let mut restored = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch2, false);
        assert!(restored.config.has_reference_dmm());
        restored
            .import_config_bundle(&tmp)
            .expect("import v0.6.2 config bundle");
        let _ = std::fs::remove_file(&tmp);

        assert!(!restored.config.has_reference_dmm());
        assert!(restored.config.has_ac_transfer_standard());
        assert!(
            !restored.fn_ohm,
            "OHM must be disabled when 3458A is disabled"
        );
        assert!(
            !restored.fn_ohm_2w,
            "OHM 2W must be disabled when 3458A is disabled"
        );
        assert!(restored.config.env_sensor.enabled);
        assert_eq!(restored.config.env_sensor.host, "192.0.2.88");
        assert_eq!(restored.config.env_sensor.port, 5025);
        assert_eq!(restored.config.user_tags.calibrator, "BENCH-CAL-A");
        assert_eq!(restored.config.user_tags.meter_3458a, "REF-DMM-1");
        assert_eq!(restored.config.user_tags.meter_5790a, "AC-STD-1");
        assert_eq!(restored.config.user_tags.thp_sensor, "LAB-THP-NORTH");

        // Verify saved bench preset also restores all fields cleanly
        restored.config.set_reference_dmm_enabled(true);
        restored.config.env_sensor.enabled = false;
        restored.config.user_tags.calibrator.clear();
        let preset_idx = restored
            .profiles_store
            .bench_presets
            .iter()
            .position(|p| p.name == "5790A + THP Bench")
            .expect("bench preset saved");
        restored.apply_saved_bench_preset(preset_idx);
        assert!(!restored.config.has_reference_dmm());
        assert!(restored.config.has_ac_transfer_standard());
        assert!(restored.config.env_sensor.enabled);
        assert_eq!(restored.config.env_sensor.host, "192.0.2.88");
        assert_eq!(restored.config.user_tags.calibrator, "BENCH-CAL-A");
        assert_eq!(restored.config.user_tags.meter_5790a, "AC-STD-1");
    }

    #[test]
    fn adjustments_stay_locked_after_campaign_finish_and_across_reload() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        assert!(!app.config.adjustments_unlocked);

        app.handle_event(EngineEvent::CampaignFinished {
            summary: "Completed Basic Calibration (6 points)".into(),
            aborted: false,
        });
        assert!(
            !app.config.adjustments_unlocked,
            "CampaignFinished must never auto-unlock adjustments without password (#8)"
        );

        // Even if unlocked in-session and in an NVM-writing mode, reload must re-lock
        app.config.adjustments_unlocked = true;
        app.apply_operation_mode(OperationMode::ArtifactAdjustment57xx);
        let snap = app.build_snapshot_for_store();
        let store = UserProfilesStore {
            last_session: Some(snap),
            ..Default::default()
        };

        let (ch2, _rx2, _tx2) = EngineChannels::dummy();
        let mut reloaded = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch2, true);
        reloaded.apply_loaded_store(store, true, false);
        assert!(!reloaded.config.adjustments_unlocked);
        assert!(!reloaded.config.operation_mode.writes_nvm());
    }

    #[test]
    fn snapshot_loader_holds_nplc_shunt_and_3458a_artifacts_to_the_gui_limits() {
        use crate::limits::*;
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        let base = app.build_snapshot_for_store();
        let load = |edit: &dyn Fn(&mut LastSessionSnapshot)| {
            let mut snap = base.clone();
            edit(&mut snap);
            let store = UserProfilesStore {
                last_session: Some(snap),
                ..Default::default()
            };
            let (ch, _rx, _tx) = EngineChannels::dummy();
            let mut loaded = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch, true);
            loaded.apply_loaded_store(store, true, false);
            loaded
        };

        let out = load(&|s| {
            s.nplc = 5000.0;
            s.shunt_ohms_val = 250.0;
            s.artifact_3458a.exact_10v = 99.0;
            s.artifact_3458a.exact_10k_ohm = 1.0;
        });
        assert_eq!(out.config.nplc, NPLC_MAX);
        assert_eq!(out.shunt_ohms_val, SHUNT_OHMS_MAX);
        assert_eq!(out.config.artifact_3458a.exact_10v, ARTIFACT_10V_MAX);
        assert_eq!(
            out.config.artifact_3458a.exact_10k_ohm,
            ARTIFACT_10K_OHM_MIN
        );

        let out = load(&|s| {
            s.nplc = 0.0;
            s.shunt_ohms_val = 0.0;
        });
        assert_eq!(out.config.nplc, NPLC_MIN);
        assert_eq!(out.shunt_ohms_val, SHUNT_OHMS_MIN);

        let out = load(&|s| {
            s.nplc = f64::NAN;
            s.shunt_ohms_val = f64::NAN;
            s.artifact_3458a.exact_10v = f64::NAN;
            s.artifact_3458a.exact_10k_ohm = f64::INFINITY;
        });
        assert_eq!(out.config.nplc, NPLC_DEFAULT);
        assert_eq!(out.shunt_ohms_val, SHUNT_OHMS_DEFAULT);
        assert_eq!(out.config.artifact_3458a.exact_10v, 10.0);
        assert_eq!(
            out.config.artifact_3458a.exact_10k_ohm,
            ARTIFACT_10K_OHM_MAX
        );

        let out = load(&|s| {
            s.nplc = 25.0;
            s.shunt_ohms_val = 0.25;
            s.artifact_3458a.exact_10v = 10.000_123;
            s.artifact_3458a.exact_10k_ohm = 10_000.015;
        });
        assert_eq!(out.config.nplc, 25.0);
        assert_eq!(out.shunt_ohms_val, 0.25);
        assert_eq!(out.config.artifact_3458a.exact_10v, 10.000_123);
        assert_eq!(out.config.artifact_3458a.exact_10k_ohm, 10_000.015);
    }

    #[test]
    fn snapshot_loader_holds_readings_ocomp_delay_and_high_current_shunt_to_the_gui_limits() {
        use crate::limits::*;
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        let base = app.build_snapshot_for_store();
        let load = |edit: &dyn Fn(&mut LastSessionSnapshot)| {
            let mut snap = base.clone();
            edit(&mut snap);
            let store = UserProfilesStore {
                last_session: Some(snap),
                ..Default::default()
            };
            let (ch, _rx, _tx) = EngineChannels::dummy();
            let mut loaded = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch, true);
            loaded.apply_loaded_store(store, true, false);
            loaded
        };

        let out = load(&|s| {
            s.readings_per_point = 5_000_000;
            s.meter_ocomp_delay_secs = 8.0;
            s.extended_standards.high_current_shunt_ohms = 5000.0;
        });
        assert_eq!(out.config.readings_per_point, READINGS_PER_POINT_MAX);
        assert_eq!(out.config.meter_ocomp_delay_secs, OCOMP_DELAY_MAX_SECS);
        assert_eq!(
            out.config.extended_standards.high_current_shunt_ohms,
            HIGH_CURRENT_SHUNT_OHMS_MAX
        );

        let out = load(&|s| {
            s.readings_per_point = 0;
            s.meter_ocomp_delay_secs = -1.0;
            s.extended_standards.high_current_shunt_ohms = 0.0;
        });
        assert_eq!(out.config.readings_per_point, READINGS_PER_POINT_MIN);
        assert_eq!(out.config.meter_ocomp_delay_secs, OCOMP_DELAY_MIN_SECS);
        assert_eq!(
            out.config.extended_standards.high_current_shunt_ohms,
            HIGH_CURRENT_SHUNT_OHMS_MIN
        );

        let out = load(&|s| {
            s.meter_ocomp_delay_secs = f64::NAN;
            s.extended_standards.high_current_shunt_ohms = f64::NAN;
        });
        assert_eq!(out.config.meter_ocomp_delay_secs, OCOMP_DELAY_DEFAULT_SECS);
        assert_eq!(out.config.extended_standards.high_current_shunt_ohms, 0.1);

        let out = load(&|s| {
            s.readings_per_point = 50_000;
            s.meter_ocomp_delay_secs = 3.5;
            s.extended_standards.high_current_shunt_ohms = 0.25;
        });
        assert_eq!(out.config.readings_per_point, 50_000);
        assert_eq!(out.config.meter_ocomp_delay_secs, 3.5);
        assert_eq!(out.config.extended_standards.high_current_shunt_ohms, 0.25);
    }

    #[test]
    fn second_campaign_and_dataset_load_preserve_results_until_explicit_clear() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        app.seed_demo_data();
        let first_count = app.completed_results.len();
        assert!(first_count >= 6);

        let mut extra_pt = app.completed_results[0].clone();
        extra_pt.index = 0; // Engine starts a second campaign at index 0
        extra_pt.point_label = "2.2 V".to_string();
        app.handle_event(EngineEvent::PointCompleted(extra_pt));
        app.handle_event(EngineEvent::CampaignFinished {
            summary: "Second run done".into(),
            aborted: false,
        });

        assert_eq!(app.completed_results.len(), first_count + 1);
        assert_eq!(
            app.completed_results.last().unwrap().index,
            first_count,
            "Appended campaign points must receive sequential unique indices"
        );

        // Save dataset, clear all results explicitly, then test replace vs append load
        let ds_path = std::env::temp_dir().join("pandora_v062_dataset_save_load.json");
        let _ = std::fs::remove_file(&ds_path);
        app.save_results_dataset_to_path(&ds_path)
            .expect("save dataset JSON");

        app.clear_all_data_results();
        assert!(app.completed_results.is_empty());
        assert!(app.selected_result_idx.is_none());

        let loaded_n = app
            .load_results_dataset_from_path(&ds_path, false)
            .expect("load replace");
        assert_eq!(loaded_n, first_count + 1);
        assert_eq!(app.completed_results.len(), first_count + 1);
        assert_eq!(app.selected_result_idx, Some(0));

        let appended_n = app
            .load_results_dataset_from_path(&ds_path, true)
            .expect("load append");
        assert_eq!(appended_n, first_count + 1);
        assert_eq!(app.completed_results.len(), (first_count + 1) * 2);
        for (i, r) in app.completed_results.iter().enumerate() {
            assert_eq!(r.index, i);
        }
        let _ = std::fs::remove_file(&ds_path);
    }

    #[test]
    fn migrated_legacy_store_ui_transitions_5790a_ohm2w_pause_and_arity() {
        // 1. Legacy v0.5.x `.local.json` without `meter_3458a_enabled`, `user_tags`, `env_sensor`,
        //    and with a pre-OHM2W custom point table must backfill `OHM2W` rows on load (#29)
        //    and keep adjustments strictly locked (#8).
        let legacy_json = r#"{
          "bench_presets": [],
          "workflow_presets": [],
          "last_session": {
            "dark_theme": true,
            "ui_zoom": 1.0,
            "calibrator": {
              "backend_idx": 3,
              "vxi11_host": "192.0.2.12",
              "vxi11_interface": "gpib0",
              "vxi11_pad": 20,
              "sim_profile": "fluke5720a",
              "sim_pad": 4
            },
            "meter": {
              "backend_idx": 3,
              "vxi11_host": "192.0.2.12",
              "vxi11_interface": "gpib0",
              "vxi11_pad": 11,
              "sim_profile": "hp3458a",
              "sim_pad": 22
            },
            "fn_dcv": false,
            "fn_acv": false,
            "fn_ohm": true,
            "fn_dci": false,
            "fn_aci": false,
            "custom_points": [
              {
                "enabled": true,
                "function": "DCV",
                "range_token": "DC11V",
                "point_label": "10 V",
                "nominal": 10.0,
                "unit": "V",
                "freq_hz": 0.0
              }
            ]
          }
        }"#;
        let tmp = std::env::temp_dir().join("pandora_legacy_v05x_migration_test.local.json");
        std::fs::write(&tmp, legacy_json).unwrap();
        let loaded_store = UserProfilesStore::load_for_flavor(&tmp, AppFlavor::Cal57xx);
        let _ = std::fs::remove_file(&tmp);

        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        app.apply_loaded_store(loaded_store, true, false);

        assert!(!app.config.adjustments_unlocked);
        assert!(
            app.config
                .custom_points
                .iter()
                .any(|p| p.function == "OHM2W"),
            "Legacy custom_points table must auto-backfill OHM2W rows (#29)"
        );

        // 2. Standalone 5790A mode (#7): disabling 3458A clears OHM & OHM2W, while enabling 5790A ACV
        //    activates ACV points without requiring 3458A.
        app.fn_ohm = true;
        app.fn_ohm_2w = true;
        app.config.set_reference_dmm_enabled(false);
        let ep5790 = app.meter_5790a_form.to_endpoint();
        app.config
            .set_ac_transfer_standard_enabled(true, Some(ep5790));
        app.config.use_5790a_for_acv = true;
        app.fn_acv = true;
        app.sync_config_from_forms();
        assert!(!app.fn_ohm && !app.fn_ohm_2w);
        assert!(app.config.enabled_functions.iter().any(|f| f == "ACV"));
        assert!(!app.config.enabled_functions.iter().any(|f| f == "OHM"));
        assert!(!app.config.enabled_functions.iter().any(|f| f == "OHM2W"));

        // 3. Pause -> Resume state transition keeps engine run active while toggling `campaign_paused` (#14).
        app.phase_status = (
            Some(CalibrationPhase::PerformanceVerification),
            "Measuring 10 V".into(),
            0.25,
            true,
        );
        app.handle_event(EngineEvent::PausedStateChanged { paused: true });
        assert!(app.campaign_paused);
        assert!(
            app.phase_status.3,
            "phase_status.3 must stay active while paused so Pause/Resume toggles in place"
        );
        app.handle_event(EngineEvent::PausedStateChanged { paused: false });
        assert!(!app.campaign_paused);
        assert!(app.phase_status.3);

        // 4. Bare `CAL_SHIFT?` on `Sim5720AState` raises Fault 2201 ("Invalid Number Of Parameters") (#26, #27),
        //    matching real Fluke 5720A hardware, whereas 2-parameter `CAL_SHIFT? CHECK, DC11V` succeeds.
        let hub = pandora_transport::TransportHub::new();
        let mut sim = hub
            .open_session(
                "5720a",
                pandora_transport::EndpointConfig::Simulated {
                    profile: "fluke5720a".into(),
                    pad: 4,
                },
                pandora_transport::WriteGateMode::ReadOnly,
            )
            .expect("open simulated 5720a");
        let t = std::time::Duration::from_millis(50);
        let err_bare = sim.query("CAL_SHIFT?", t);
        assert!(
            err_bare.is_err(),
            "Bare CAL_SHIFT? must time out silently and queue Fault 2201"
        );
        sim.clear().expect("clear desync after timeout");
        let fault_str = sim.query("FAULT?", t).unwrap();
        assert_eq!(fault_str.trim(), "2201");
        let ok_two_arg = sim.query("CAL_SHIFT? CHECK, DC11V", t).unwrap();
        assert!(ok_two_arg.contains("DC11V") && ok_two_arg.contains("PPM"));
    }

    #[test]
    #[ignore = "requires private PANDORA_TEST_CORPUS outside public repo"]
    fn private_bench_corpus_regression_suite() {
        let corpus_var = std::env::var("PANDORA_TEST_CORPUS").unwrap_or_else(|_| {
            panic!("PANDORA_TEST_CORPUS must point to the private Pandora-TestCorpus folder")
        });
        let corpus = PathBuf::from(corpus_var.trim());
        assert!(
            corpus.is_dir(),
            "PANDORA_TEST_CORPUS directory does not exist: {}",
            corpus.display()
        );

        // 1. Real Fluke 5720A `CAL_RPT? CHECK` and `CAL_RPT? CAL` reports (located by suffix, no serials in source)
        let fluke_cap_dir = corpus.join("captures/fluke57xx");
        let find_capture = |needle: &str| -> PathBuf {
            std::fs::read_dir(&fluke_cap_dir)
                .expect("read captures/fluke57xx")
                .filter_map(|e| e.ok().map(|d| d.path()))
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|s| s.contains(needle))
                })
                .unwrap_or_else(|| panic!("Missing capture matching `{needle}` in corpus"))
        };
        let rpt_check_path = find_capture("_cal_rpt_check_20261211_060611Z.txt");
        let rpt_cal_path = find_capture("_cal_rpt_cal_20261211_061118Z.txt");
        let raw_check = std::fs::read_to_string(&rpt_check_path).expect("read CAL_RPT? CHECK");
        let raw_cal = std::fs::read_to_string(&rpt_cal_path).expect("read CAL_RPT? CAL");

        let shifts_check = pandora_instruments::fluke5700::parse_calcheck_shifts(&raw_check);
        assert!(
            shifts_check.len() >= 100,
            "Expected >= 100 shift rows from real CAL_RPT? CHECK, got {}",
            shifts_check.len()
        );
        for s in &shifts_check {
            assert!(
                s.shift_ppm_or_val.abs() < 10_000.0,
                "Header/serial leaked into CAL_RPT? CHECK shifts: {s:?}"
            );
        }

        let shifts_cal = pandora_instruments::fluke5700::parse_calcheck_shifts(&raw_cal);
        assert!(
            shifts_cal.len() >= 105,
            "Expected >= 105 shift rows (including InternalRefs) from real CAL_RPT? CAL, got {}",
            shifts_cal.len()
        );
        for s in &shifts_cal {
            assert!(
                s.shift_ppm_or_val.abs() < 10_000.0,
                "Header/serial leaked into CAL_RPT? CAL shifts: {s:?}"
            );
        }
        let find_shift = |key: &str| -> f64 {
            shifts_cal
                .iter()
                .find(|e| e.constant_or_range == key)
                .unwrap_or_else(|| panic!("Missing {key} in parsed CAL_RPT? CAL shifts"))
                .shift_ppm_or_val
        };
        assert!((find_shift("REF_6.5V") - (-1.33)).abs() < 1e-6);
        assert!((find_shift("REF_13V") - (-0.53)).abs() < 1e-6);
        assert!((find_shift("REF_10K") - (-1.74)).abs() < 1e-6);
        assert!((find_shift("REF_1OHM") - (-75.73)).abs() < 1e-6);
        assert!((find_shift("REF_1.9OHM") - (-64.17)).abs() < 1e-6);
        assert!((find_shift("DCV 220 mV (+FS)") - 9.04).abs() < 1e-6);
        assert!((find_shift("DCV 220 mV (-FS)") - (-9.13)).abs() < 1e-6);
        assert!((find_shift("OHM 1 Ω") - (-75.73)).abs() < 1e-6);
        assert!((find_shift("OHM 100 MΩ") - 1.11).abs() < 1e-6);

        // 2. Real Datron 4808 + Fluke 5720A debug bus logs: verify real V3=/IDN/ISR/OUT replies parse cleanly
        let datron_bundle = std::fs::read_to_string(
            corpus.join("captures/datron/DatronCal_auto_fault_20261209_021600Z.bundle.log"),
        )
        .expect("read Datron bundle log");
        assert!(datron_bundle.contains("890198/8-1.1"));
        assert_eq!(
            pandora_instruments::datron4708::DatronModel::try_from_firmware_v3("890198/8-1.1"),
            Some(pandora_instruments::datron4708::DatronModel::Datron4808)
        );
        let mut parsed_rx_readings = 0usize;
        for line in datron_bundle.lines() {
            if let Some((_, rx_part)) = line.split_once("Rx (") {
                if let Some((_, payload_raw)) = rx_part.split_once("): ") {
                    let clean = payload_raw
                        .trim_end_matches("[EOI]")
                        .trim()
                        .replace("\\r\\n", "")
                        .trim()
                        .to_string();
                    if clean.ends_with('V') {
                        let num = clean.trim_end_matches('V').trim();
                        assert!(
                            num.parse::<f64>().is_ok(),
                            "Unparseable Datron V0= reply: {clean}"
                        );
                        parsed_rx_readings += 1;
                    } else if clean.contains('E') && !clean.contains(',') && !clean.contains('"') {
                        assert!(
                            clean.parse::<f64>().is_ok(),
                            "Unparseable 3458A DMM reading: {clean}"
                        );
                        parsed_rx_readings += 1;
                    }
                }
            }
        }
        assert!(
            parsed_rx_readings >= 30,
            "Expected >= 30 real bus readings in Datron bundle, got {parsed_rx_readings}"
        );

        // 3. Reconstruct tester's exact v0.6.0 failing -19 mV dataset (`typea` of 29 readings) and run real `suncalf`
        let v060_yaml = std::fs::read_to_string(
            corpus.join("captures/fluke57xx/suncal_pt08_v060_regression_20261211_054913.yaml"),
        )
        .expect("read v0.6.0 regression YAML");
        let typea_slice = v060_yaml
            .split("typea: [")
            .nth(1)
            .and_then(|s| s.split(']').next())
            .expect("extract typea array");
        let real_29_readings: Vec<f64> = typea_slice
            .split(',')
            .map(|t| t.trim().parse::<f64>().expect("float reading"))
            .collect();
        assert_eq!(real_29_readings.len(), 29);

        let pre_stats =
            SampleBurstStats::compute_with_discard(-0.019, real_29_readings, 0, Some(9.145));
        let pt_real = RangePointResult {
            index: 7,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: "DC220MV".to_string(),
            point_label: "-19 mV".to_string(),
            nominal_setpoint: Some(-0.019),
            nominal: -0.019,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_freq_hz: None,
            spec_ppm: 25.05,
            ref_uncert_ppm: Some(9.145),
            tur: Some(2.74),
            pre_stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 21.9,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "24h".to_string(),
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
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        };
        let fixed_yaml = std::env::temp_dir().join("pandora_corpus_pt08_fixed.yaml");
        pandora_analysis::gum_mc::export_suncal_yaml_stage(&pt_real, Some(false), &fixed_yaml)
            .expect("export fixed YAML for pt08");
        let art = pandora_analysis::gum_mc::run_host_suncal_on_yaml(&fixed_yaml)
            .expect("real suncalf must succeed on tester's 29-sample -19 mV dataset");
        assert!(art.pdf_path.is_file());
        let _ = std::fs::remove_file(&fixed_yaml);
        let _ = std::fs::remove_file(&art.pdf_path);
        if let Some(hp) = art.html_path {
            let _ = std::fs::remove_file(hp);
        }

        // 4. Real HP 3458A `CAL? 72` CSV logs (`slot_1_cal72.csv` + `legacy_3458a_bigbin1.csv`)
        let slot1_samples = pandora_core::cal72_monitor::load_slot_csv(
            &corpus.join("captures/hp3458a/slot_1_cal72.csv"),
            "slot_1",
        )
        .expect("load real slot_1_cal72.csv");
        assert!(!slot1_samples.is_empty());
        let slot1_analysis = pandora_core::cal72_monitor::analyze_slot("slot_1", &slot1_samples);
        assert_eq!(slot1_analysis.sample_count, slot1_samples.len());

        let legacy_samples = pandora_core::cal72_monitor::ingest_external_log(
            &corpus.join("captures/hp3458a/legacy_3458a_bigbin1.csv"),
            "slot_legacy",
        )
        .expect("ingest legacy_3458a_bigbin1.csv");
        assert!(legacy_samples.len() >= 200);
        let legacy_analysis =
            pandora_core::cal72_monitor::analyze_slot("slot_legacy", &legacy_samples);
        assert!(legacy_analysis
            .tempco_ppm_per_c
            .expect("legacy tempco computed")
            .is_finite());

        // 5. Real `.local.json` state files (`tester_57xxCal_v05x.local.json` & `bench_cal5700.local.json`):
        //    verify schema migration, `OHM2W` backfill, strict adjustment lock, and multi-frame UI stability.
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        for cfg_rel in [
            "configs/tester_57xxCal_v05x.local.json",
            "configs/bench_cal5700.local.json",
        ] {
            let cfg_path = corpus.join(cfg_rel);
            let store = UserProfilesStore::load_for_flavor(&cfg_path, AppFlavor::Cal57xx);
            let (ch, _rx, _tx) = EngineChannels::dummy();
            let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch, false);
            app.apply_loaded_store(store, false, false);
            assert!(
                !app.config.adjustments_unlocked,
                "Loaded {cfg_rel} must never unlock adjustments"
            );
            assert!(
                app.config
                    .custom_points
                    .iter()
                    .any(|p| p.function == "OHM2W"),
                "Loaded {cfg_rel} must contain backfilled OHM2W custom points"
            );

            for ws in WorkspaceTab::ALL_CALIBRATOR {
                app.active_workspace = ws;
                let mut base_rect = None;
                for f_idx in 0..8 {
                    let raw = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let _ = ctx.run(raw, |ctx| {
                        app.update_ui(ctx);
                    });
                    if f_idx == 2 {
                        base_rect = app.last_central_panel_rect;
                    } else if f_idx >= 3 {
                        let b = base_rect.unwrap();
                        let c = app.last_central_panel_rect.unwrap();
                        assert!(
                            (c.min.y - b.min.y).abs() < 0.05 && (c.max.y - b.max.y).abs() < 0.05,
                            "Layout drift on real profile {cfg_rel} {ws:?}: {b:?} -> {c:?}"
                        );
                    }
                }
            }
        }

        // 6. Real Fluke 5790A bus log (`Pandora-57xx_debug_20261211_055303Z.log`):
        //    verify 4-field `+`-joined firmware (`FLUKE,5790A,...,1.7+1.2`) and `RANGE?` / `DFILT?` frames.
        let log_5790 = std::fs::read_to_string(
            corpus.join("captures/fluke57xx/Pandora-57xx_debug_20261211_055303Z.log"),
        )
        .expect("read real 5790A debug log");
        let idn_5790_line = log_5790
            .lines()
            .find(|l| l.contains("FLUKE,5790A,"))
            .expect("find real 5790A *IDN? rx line");
        let idn_payload = idn_5790_line
            .split("FLUKE,5790A,")
            .nth(1)
            .and_then(|s| s.split("\\n").next())
            .expect("extract 5790A IDN tail");
        let idn_fields: Vec<&str> = idn_payload.split(',').collect();
        assert_eq!(
            idn_fields.len(),
            2,
            "Real 5790A returned 4-field IDN (serial, main+inguard): {idn_payload}"
        );
        let (m_fw, ig_fw) = idn_fields[1]
            .split_once('+')
            .expect("real 5790A FW uses main+inguard");
        let st_5790 = pandora_instruments::Fluke5790ALiveState {
            state_certainty: pandora_instruments::HardwareStateCertainty::Verified,
            updated_at: Utc::now(),
            model: "5790A".into(),
            serial: idn_fields[0].into(),
            main_fw: m_fw.into(),
            inguard_fw: ig_fw.into(),
            has_wbnd: true,
            active_input: "INPUT1".into(),
            active_range_v: 1000.0,
            range_locked: true,
            ext_guard: true,
            filter_mode: "MEDIUM".into(),
            hires: false,
            extrig: true,
            isr: 0,
            latest_volts: 0.0,
            latest_freq_hz: 0.0,
            status_code: 0,
            live_uncert_ppm: None,
        };
        assert_eq!(st_5790.firmware_display(), "1.7+1.2");

        // 7. Real 6,732-line Wavetek/Datron 4808 + HP 3458A calibration trace (`example_wavetek4808_calrun_vs_3458.py`):
        //    verify `RS2` `1000 V` `R8` and `100 MOhm` `R9` use `S0=` local sense (`remote_sense == false`).
        let w4808_trace = std::fs::read_to_string(
            corpus.join("captures/datron/example_wavetek4808_calrun_vs_3458.py"),
        )
        .expect("read real Wavetek 4808 calibration trace");
        assert!(w4808_trace.lines().count() > 6000);
        assert!(
            w4808_trace.contains("HWR[2]: R9=") && w4808_trace.contains("HWR[2]: R8="),
            "Wavetek 4808 trace must cover R8 (1000 V) and R9 (100 MOhm)"
        );
        let datron_ver = pandora_core::datron_specs::generate_datron_verification_table(
            pandora_instruments::DatronModel::Datron4808,
            pandora_core::datron_specs::DatronSpecInterval::Days90,
            &[],
            pandora_instruments::datron4708::DatronResistanceRangeBase::R2ToR9,
            true,
        );
        for pt in &datron_ver {
            if pt.lead_setup == pandora_core::datron_specs::DatronLeadSetup::Rs2HighVoltage
                || (pt.datron_function
                    == pandora_instruments::datron4708::DatronFunction::Resistance
                    && pt.range_code == 9)
            {
                assert!(
                    !pt.remote_sense && !pt.output_request.remote_sense,
                    "Datron 4808 point {} must enforce S0= local sense per bench trace",
                    pt.point_id
                );
            }
        }

        // 8. Replay the three 2026-12-12 Datron 4808 hardware debug captures:
        //    (a) `Pandora-Datron_debug_20261212_013045Z.log`: 100 V ACV (`F1 R7`) forced back to `R6`
        //        when `S1=` was sent (`V2=R6F1O1G0S1`) -> verify `S0=` keeps `R7` on `SimDatronState` and `Datron4708Driver`!
        //    (b) `Pandora-Datron_debug_20261212_014234Z.log`: DCV Linearity on `R6` (`10 V`) stuck at `+10 V`
        //        when `M6.7880000e+00=` overflowed the 7.5-digit `19,999,999` BCD count register ->
        //        verify `format_datron_m_for_range` formats fixed-point `M6.788000=` (`<= 19,999,999` counts) and updates `V0=`!
        //    (c) `Pandora-Datron_debug_20261212_022203Z.log`: `F2=` DCI sent on unit without Option 40 / during
        //        `O0=` relay turnaround -> verify `Datron4708Driver` awaits `standby()` and diagnoses `Option 40` `Error 3`!
        let log_acv_r7 = std::fs::read_to_string(
            corpus.join("captures/datron/Pandora-Datron_debug_20261212_013045Z.log"),
        )
        .expect("read 013045Z Datron ACV R7 debug log");
        assert!(
            log_acv_r7.contains("V2=R6F1O1G0S1") && log_acv_r7.contains("expected R7, got R6"),
            "013045Z log must document the R7+S1 -> R6 hardware coercion"
        );
        let log_lin_bcd = std::fs::read_to_string(
            corpus.join("captures/datron/Pandora-Datron_debug_20261212_014234Z.log"),
        )
        .expect("read 014234Z Datron DCV linearity debug log");
        assert!(
            log_lin_bcd.contains("M6.7880000e+00="),
            "014234Z log must document 8-digit scientific M token overflow on 10V R6"
        );
        let m_fixed = pandora_instruments::datron4708::format_datron_m_for_range(
            pandora_instruments::datron4708::DatronFunction::DcVolts,
            6,
            6.788,
        );
        assert_eq!(
            m_fixed, "+6.788",
            "10 V R6 fixed-point mantissa trims trailing zeros without scientific e+00"
        );
        let m_sub_lsb = pandora_instruments::datron4708::format_datron_m_for_range(
            pandora_instruments::datron4708::DatronFunction::DcVolts,
            6,
            6.7881239,
        );
        assert_eq!(
            m_sub_lsb, "+6.788124",
            "10 V R6 has 1 µV LSB (6 decimals) -> 6,788,124 BCD counts <= 19,999,999"
        );

        let log_f2_opt40 = std::fs::read_to_string(
            corpus.join("captures/datron/Pandora-Datron_debug_20261212_022203Z.log"),
        )
        .expect("read 022203Z Datron F2 DCI debug log");
        assert!(
            log_f2_opt40.contains("expected DcCurrent, got DcVolts"),
            "022203Z log must document F2 DCI rejection when Option 40 is absent"
        );

        let hub = pandora_transport::TransportHub::new();
        {
            let mut sb = hub.sim_bench.lock();
            sb.datron.is_4808 = true;
            sb.datron.opt_current_installed = false;
        }
        let ep_dat = pandora_transport::EndpointConfig::Simulated {
            profile: "datron4808".into(),
            pad: 16,
        };
        let mut sess = hub
            .open_session_with_timeout(
                "Datron4808",
                ep_dat,
                pandora_transport::WriteGateMode::VerificationOutput,
                std::time::Duration::from_secs(5),
            )
            .expect("open simulated Datron 4808");
        let mut drv = pandora_instruments::datron4708::Datron4708Driver::new(&mut *sess);
        let _ = drv.identify().expect("identify Datron 4808");

        // Verify 100 V ACV (`R7`) programs cleanly with `S0=` and stays on `R7`!
        let acv_100 = drv
            .program_and_verify_output(&pandora_instruments::datron4708::DatronOutputRequest::acv(
                7, 100.0, 1000.0, false, true,
            ))
            .expect("100 V ACV R7 with S0= must stay on R7");
        assert_eq!(acv_100.status.range_code, 7);
        assert!(!acv_100.status.remote_sense);

        // Verify DCV Linearity step `6.788 V` on `R6` updates `V0=` to `6.788 V`, never sticking at `10 V`!
        let _ = drv
            .program_and_verify_output(&pandora_instruments::datron4708::DatronOutputRequest::dcv(
                6, 10.0, true, true,
            ))
            .expect("10 V R6 step");
        let lin_6788 = drv
            .program_and_verify_output(&pandora_instruments::datron4708::DatronOutputRequest::dcv(
                6, 6.788, true, true,
            ))
            .expect("6.788 V R6 linearity step");
        assert!(
            (lin_6788.readback_value - 6.788).abs() < 1e-5,
            "V0= readback must update to 6.788 V, got {}",
            lin_6788.readback_value
        );

        // Verify missing Option 40 produces an explicit Option 40 diagnostic on `F2=` DCI!
        let dci_err = drv
            .program_and_verify_output(&pandora_instruments::datron4708::DatronOutputRequest::dci(
                1, 100.0e-6, true,
            ))
            .expect_err("F2 DCI without Option 40 must fail with clear diagnostic");
        let err_txt = dci_err.to_string();
        assert!(
            err_txt.contains("Option 40"),
            "Expected Option 40 diagnostic in error, got: {err_txt}"
        );
        drop(drv);
        drop(sess);

        // 9. Replay the three 2026-12-12 Fluke 57xx + 5790A captures:
        //    (a) `Pandora-57xx_debug_20261212_031039Z.log` & `Pandora-57xx_debug_20261212_054038Z.log`:
        //        verify `MEAS?` timeout + `1308 "488.2 INTERRUPTED Query"` traces exist and that
        //        `Fluke5790ADriver::force_reset_and_park_1000v` clears the bus, drains up to 16 FIFO
        //        errors, and parks the 5790A on `RANGE 1000` (`1000.0 V`, locked)!
        //    (b) `Pandora-57xx_data_20261212_050534.json`: load all 76 real ACV transfer points into
        //        `Cal5700App`, render every plot tab, and verify equal-height VFD bezels!
        let log_5790_0310 = std::fs::read_to_string(
            corpus.join("captures/fluke57xx/Pandora-57xx_debug_20261212_031039Z.log"),
        )
        .expect("read 031039Z 57xx+5790A timeout log");
        assert!(
            log_5790_0310.contains("MEAS?") && log_5790_0310.contains("RANGE 0.002200 V"),
            "031039Z log must capture 2.2 mV MEAS? timeout state"
        );
        let log_5790_0540 = std::fs::read_to_string(
            corpus.join("captures/fluke57xx/Pandora-57xx_debug_20261212_054038Z.log"),
        )
        .expect("read 054038Z 57xx+5790A interrupted-query log");
        assert!(
            log_5790_0540.contains("INTERRUPTED Query"),
            "054038Z log must document 1308 488.2 INTERRUPTED Query without prior clear"
        );

        {
            let mut sb = hub.sim_bench.lock();
            sb.fluke5790a.range_val = 0.0022;
            sb.fluke5790a.locked = true;
            for i in 0..5 {
                sb.fluke5790a
                    .errors
                    .push_back((1308 + i, "488.2 INTERRUPTED Query".to_string()));
            }
        }
        let ep_5790 = pandora_transport::EndpointConfig::Simulated {
            profile: "Sim5790A".into(),
            pad: 6,
        };
        let sess_5790 = hub
            .open_session_with_timeout(
                "Fluke 5790A",
                ep_5790,
                pandora_transport::WriteGateMode::VerificationOutput,
                std::time::Duration::from_secs(5),
            )
            .expect("open simulated Fluke 5790A");
        let mut drv_5790 = pandora_instruments::fluke5790a::Fluke5790ADriver::new(sess_5790);
        let parked = drv_5790
            .force_reset_and_park_1000v(pandora_instruments::fluke5790a::Fluke5790AInput::Input1)
            .expect("force_reset_and_park_1000v must recover and park on 1000 V");
        assert!(
            (parked.active_range_v - 1000.0).abs() < 1e-6 && parked.range_locked,
            "5790A must be parked on locked 1000 V range, got {:?}",
            parked
        );
        assert!(
            hub.sim_bench.lock().fluke5790a.errors.is_empty(),
            "force_reset_and_park_1000v must drain the entire 5790A error FIFO"
        );
        drop(drv_5790);

        let data_050534_path =
            corpus.join("captures/fluke57xx/Pandora-57xx_data_20261212_050534.json");
        let (ch57, _rx57, _tx57) = EngineChannels::dummy();
        let mut app57 = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch57, true);
        app57
            .load_results_dataset_from_path(&data_050534_path, false)
            .expect("load 76-point 2026-12-12 57xx+5790A dataset JSON");
        assert_eq!(app57.completed_results.len(), 76);
        app57.active_workspace = WorkspaceTab::GraphAndResults;
        let ctx57 = egui::Context::default();
        let screen57 = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        for p_tab in 0..5 {
            app57.plot_tab = p_tab;
            let _ = ctx57.run(
                egui::RawInput {
                    screen_rect: Some(screen57),
                    ..Default::default()
                },
                |ctx| app57.update_ui(ctx),
            );
            let (cal_h, ref_h) = app57
                .last_bezel_heights
                .expect("rendered VFD bezel heights");
            assert!(
                (cal_h - ref_h).abs() < 0.05,
                "Bezel height mismatch on real 050534 dataset tab {p_tab}: {cal_h} vs {ref_h}"
            );
        }
    }

    #[test]
    fn gpib_scanner_return_navigation_and_vfd_display_themes_converge() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        for flavor in [AppFlavor::Cal57xx, AppFlavor::Datron4708] {
            let (ch, _rx, _tx) = EngineChannels::dummy();
            let mut app = Cal5700App::new_for_flavor(flavor, ch, true);
            app.seed_demo_data();

            // Verify Scan GPIB opens scanner and Return brings user straight back to Connect:
            app.active_workspace = WorkspaceTab::Connect;
            app.open_gpib_bus_scanner(GpibScannerReturnTarget::BenchConnection);
            assert_eq!(app.active_workspace, WorkspaceTab::GpibMonitor);
            assert_eq!(app.monitor_subtab, 1);
            app.return_from_gpib_scanner();
            assert_eq!(app.active_workspace, WorkspaceTab::Connect);
            assert!(app.gpib_scanner_return_target.is_none());

            // Verify all 4 VFD/LCD display themes have 0.00 px vertical drift:
            let ctx = egui::Context::default();
            for disp in DisplayTheme::ALL {
                app.display_theme = disp;
                let mut base_rect = None;
                for f_idx in 0..8 {
                    let raw = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let _ = ctx.run(raw, |ctx| {
                        app.update_ui(ctx);
                    });
                    if f_idx == 2 {
                        base_rect = app.last_central_panel_rect;
                    } else if f_idx >= 3 {
                        let b = base_rect.unwrap();
                        let c = app.last_central_panel_rect.unwrap();
                        assert!(
                            (c.min.y - b.min.y).abs() < 0.05 && (c.max.y - b.max.y).abs() < 0.05,
                            "Display theme {disp:?} drifted on {flavor:?}: {b:?} -> {c:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn section2_live_sample_chart_quantizes_and_ratchets_without_jumping() {
        assert_eq!(SequencerPanel::quantize_live_y_half_span(0.0), 0.5);
        assert_eq!(SequencerPanel::quantize_live_y_half_span(0.12), 0.5);
        assert_eq!(SequencerPanel::quantize_live_y_half_span(0.62), 0.75);
        assert_eq!(SequencerPanel::quantize_live_y_half_span(1.1), 1.5);
        assert_eq!(SequencerPanel::quantize_live_y_half_span(3.4), 5.0);
        assert_eq!(SequencerPanel::quantize_live_y_half_span(18.2), 20.0);

        let (ch, _rx, _tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch, true);
        app.active_workspace = WorkspaceTab::Workflow;
        app.phase_status = (
            Some(CalibrationPhase::PerformanceVerification),
            "Verifying 0 V DCV".into(),
            0.1,
            true,
        );
        app.live_pre_samples.clear();
        app.live_post_samples.clear();

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));

        // Frame 0..3: active run with 0 samples yet -> card already present!
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.update_ui(ctx),
            );
        }
        let base_rect = app.last_central_panel_rect.unwrap();

        // Stream 6 live samples one-by-one, including settling spike then tiny noise:
        let errs = [4.2, -1.8, 0.14, -0.09, 0.05, -0.02];
        for (i, &eppm) in errs.iter().enumerate() {
            app.handle_event(EngineEvent::LiveSample(LiveSampleEvent {
                point_label: "10 V".into(),
                function: "DCV".into(),
                stage: if i == 0 {
                    SampleStage::Settling
                } else {
                    SampleStage::Pre
                },
                sample_index: i,
                target_samples: 6,
                elapsed_secs: (i as f64) * 0.2,
                nominal: 10.0,
                raw_reading: 10.0 * (1.0 + eppm * 1e-6),
                error_ppm: eppm,
                spec_ppm: 2.5,
                tur: Some(4.5),
                measured_freq_hz: None,
                meter_temp_c: Some(31.4),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
            }));
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.update_ui(ctx),
            );
            let cur_rect = app.last_central_panel_rect.unwrap();
            assert!(
                (cur_rect.min.y - base_rect.min.y).abs() < 0.05,
                "CentralPanel shifted during live sample #{i}"
            );
            // Live sample readings strip was removed from Calibration Parameters.
            let ratchet = ctx.data(|d| {
                d.get_temp::<(String, usize, f64)>(egui::Id::new("seq_inline_live_y_ratchet"))
            });
            assert!(
                ratchet.is_none(),
                "Calibration Parameters should not render inline live sample readings strip"
            );
        }
    }

    #[test]
    fn results_table_row_click_selects_test_across_text_columns() {
        let (ch, _rx, _tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch, true);
        app.seed_demo_data();
        app.active_workspace = WorkspaceTab::GraphAndResults;
        app.pin_result(0);

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        for _ in 0..4 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| app.update_ui(ctx),
            );
        }

        // Locate the actual cell after layout, including the copy toolbar and theme spacing.
        let row = 2usize;
        let pos = ctx
            .data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("results-test-point", row))))
            .expect("rendered Test Point")
            .center();
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );
        assert_eq!(app.selected_result_idx, Some(row));
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::Copy],
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );
        let copied: Vec<_> = output
            .platform_output
            .commands
            .into_iter()
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(copied, [app.completed_results[row].clean_test_point(false)]);
    }

    /// Runs one frame of the whole app and returns any text it asked the system to copy.
    fn results_frame(
        ctx: &egui::Context,
        app: &mut Cal5700App,
        events: Vec<egui::Event>,
    ) -> Vec<String> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        )
        .platform_output
        .commands
        .into_iter()
        .filter_map(|c| match c {
            egui::OutputCommand::CopyText(s) => Some(s),
            _ => None,
        })
        .collect()
    }

    fn results_click(ctx: &egui::Context, app: &mut Cal5700App, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        results_frame(ctx, app, vec![egui::Event::PointerMoved(pos), button(true)]);
        results_frame(ctx, app, vec![button(false)]);
        results_frame(ctx, app, vec![]);
        results_frame(ctx, app, vec![]);
    }

    fn results_header_rect(ctx: &egui::Context, col: usize) -> egui::Rect {
        ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("results-test-header", col))))
            .expect("rendered header")
    }

    fn results_cell_center(ctx: &egui::Context, row: usize) -> egui::Pos2 {
        ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("results-test-point", row))))
            .expect("rendered Test Point")
            .center()
    }

    #[test]
    fn sorting_the_results_table_changes_only_the_view() {
        let mut app = app_with_points(5);
        app.active_workspace = WorkspaceTab::GraphAndResults;
        let ctx = egui::Context::default();
        for _ in 0..4 {
            results_frame(&ctx, &mut app, vec![]);
        }
        let n = app.completed_results.len();
        let procedure: Vec<(usize, String)> = app
            .completed_results
            .iter()
            .map(|r| (r.index, r.clean_test_point(false)))
            .collect();
        let digests: Vec<u64> = app.result_keys.iter().map(RecordKey::digest).collect();
        assert!(
            procedure.windows(2).all(|w| w[0].0 < w[1].0),
            "test needs distinct, increasing point numbers: {procedure:?}"
        );
        let sort_state = || {
            ctx.data(|d| {
                d.get_temp::<pandora_datavisualization::GridState>(egui::Id::new(
                    "results-test-grid",
                ))
            })
        };

        // Dragging the edge between two headers resizes the column and never sorts.
        let (h0, h1) = (results_header_rect(&ctx, 0), results_header_rect(&ctx, 1));
        let edge = egui::pos2((h0.right() + h1.left()) / 2.0, h0.center().y);
        let moved = edge + egui::vec2(25.0, 0.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        results_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(edge)]);
        results_frame(&ctx, &mut app, vec![button(edge, true)]);
        results_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(moved)]);
        results_frame(&ctx, &mut app, vec![button(moved, false)]);
        results_frame(&ctx, &mut app, vec![]);
        assert!(
            results_header_rect(&ctx, 1).left() > h1.left() + 10.0,
            "edge drag resized column 0"
        );
        assert_eq!(sort_state().and_then(|s| s.sort), None);
        // A drag that starts inside a header cell is not a click either.
        let inside = results_header_rect(&ctx, 2).center();
        results_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(inside)]);
        results_frame(&ctx, &mut app, vec![button(inside, true)]);
        let away = inside + egui::vec2(12.0, 0.0);
        results_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(away)]);
        results_frame(&ctx, &mut app, vec![button(away, false)]);
        results_frame(&ctx, &mut app, vec![]);
        assert_eq!(sort_state().and_then(|s| s.sort), None);

        // Select the record in view row 1.
        results_click(&ctx, &mut app, results_cell_center(&ctx, 1));
        assert_eq!(app.selected_result_idx, Some(1));
        let selected_point = procedure[1].1.clone();

        // First click on "#": ascending, which for this column is still procedure order.
        let header = results_header_rect(&ctx, 0).center();
        results_click(&ctx, &mut app, header);
        let state = sort_state().expect("grid state");
        assert_eq!(
            state.sort.map(|s| (s.column, s.direction)),
            Some((0, pandora_datavisualization::SortDirection::Ascending))
        );
        assert_eq!(
            app.selected_result_idx,
            Some(1),
            "a header click keeps the selection"
        );

        // Second click: descending. Displayed order reverses, the data does not.
        results_click(&ctx, &mut app, header);
        let state = sort_state().unwrap();
        assert_eq!(
            state.sort.map(|s| s.direction),
            Some(pandora_datavisualization::SortDirection::Descending)
        );
        let now: Vec<(usize, String)> = app
            .completed_results
            .iter()
            .map(|r| (r.index, r.clean_test_point(false)))
            .collect();
        assert_eq!(now, procedure, "completed_results keeps procedure order");
        let digests_now: Vec<u64> = app.result_keys.iter().map(RecordKey::digest).collect();
        assert_eq!(digests_now, digests, "record ids are unchanged");
        // The grid selection followed the record: it sits in view row n - 2 now.
        assert_eq!(state.focused_cell, Some((n - 2, 2)));
        assert_eq!(app.selected_result_idx, Some(1));
        let copied = results_frame(&ctx, &mut app, vec![egui::Event::Copy]);
        assert_eq!(copied, [selected_point], "copy takes the selected record");

        // View row 0 now shows the last record; navigating from it moves in displayed order.
        results_click(&ctx, &mut app, results_cell_center(&ctx, 0));
        assert_eq!(app.selected_result_idx, Some(n - 1));
        let down = egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let copied = results_frame(&ctx, &mut app, vec![down]);
        assert!(copied.is_empty());
        let copied = results_frame(&ctx, &mut app, vec![egui::Event::Copy]);
        assert_eq!(copied, [procedure[n - 2].1.clone()], "next displayed row");

        // Third click restores procedure order, still without touching the data.
        results_click(&ctx, &mut app, header);
        assert_eq!(sort_state().and_then(|s| s.sort), None);
        results_click(&ctx, &mut app, results_cell_center(&ctx, 0));
        assert_eq!(app.selected_result_idx, Some(0));
        let now: Vec<(usize, String)> = app
            .completed_results
            .iter()
            .map(|r| (r.index, r.clean_test_point(false)))
            .collect();
        assert_eq!(now, procedure);
    }

    #[test]
    fn fullscreen_toggle_escape_exit_and_persistence_work() {
        let (ch, _rx, _tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch, true);
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));

        assert!(!app.fullscreen_mode);
        assert!(!app.start_fullscreen);

        // 1. F11 enters Full Screen:
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::Key {
                    key: egui::Key::F11,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );
        assert!(app.fullscreen_mode);

        // 2. Escape while idle exits Full Screen cleanly:
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| app.update_ui(ctx),
        );
        assert!(!app.fullscreen_mode);

        // 3. `start_fullscreen` persists across snapshot round-trip:
        app.start_fullscreen = true;
        let snap = app.build_snapshot_for_store();
        assert!(snap.start_fullscreen);
        let mut store = UserProfilesStore::with_factory_defaults_for_flavor(AppFlavor::Cal57xx);
        store.last_session = Some(snap);
        let json = serde_json::to_string(&store).unwrap();
        let reloaded: UserProfilesStore = serde_json::from_str(&json).unwrap();
        let (ch2, _, _) = EngineChannels::dummy();
        let mut app2 = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, ch2, true);
        app2.apply_loaded_store(reloaded, true, false);
        assert!(app2.start_fullscreen);
    }

    #[test]
    fn v066_multi_row_copy_toast_hv_gate_and_dry_run_converge() {
        for flavor in [AppFlavor::Cal57xx, AppFlavor::Datron4708] {
            let (ch, _rx, tx) = EngineChannels::dummy();
            let mut app = Cal5700App::new_for_flavor(flavor, ch, true);
            app.seed_demo_data();
            let ctx = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));

            // 1. CaptureStageMode is decoupled between Calibration Settings & Results/Plots view
            app.results_stage_as_returned = false;
            app.set_capture_stage(pandora_core::protocol::CaptureStageMode::AsReturned);
            assert!(!app.results_stage_as_returned);
            app.sync_capture_stage_from_view(true);
            assert!(app.results_stage_as_returned);
            assert_eq!(
                app.config.capture_stage,
                pandora_core::protocol::CaptureStageMode::AsReturned
            );
            app.sync_capture_stage_from_view(false);
            assert!(!app.results_stage_as_returned);
            assert_eq!(
                app.config.capture_stage,
                pandora_core::protocol::CaptureStageMode::AsReturned
            );

            // 2. Top-center toast popup renders with 0.0 px height shift on central panel
            app.active_workspace = WorkspaceTab::GraphAndResults;
            for _ in 0..4 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| app.update_ui(ctx),
                );
            }
            let baseline_rect = app.last_central_panel_rect.expect("baseline central rect");
            let _ = tx.send(EngineEvent::Log {
                timestamp: Utc::now(),
                level: LogLevel::Warn,
                message: "Header toast popup stability test".to_string(),
            });
            for _ in 0..4 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| app.update_ui(ctx),
                );
            }
            assert!(app.header_toast.is_some(), "Warn log must surface toast");
            let toast_rect = app.last_central_panel_rect.expect("toast central rect");
            assert!(
                (toast_rect.min.y - baseline_rect.min.y).abs() < 0.05
                    && (toast_rect.max.y - baseline_rect.max.y).abs() < 0.05,
                "Header toast must never shift central panel rect: {baseline_rect:?} -> {toast_rect:?}"
            );

            // 3. Simulate Adjustment dry-run renders cleanly in 5. Adjustments while locked
            assert!(!app.config.adjustments_unlocked);
            app.simulated_adjustment_steps =
                pandora_core::protocol::simulate_adjustment_plan(&app.config);
            assert!(!app.simulated_adjustment_steps.is_empty());
            app.active_workspace = WorkspaceTab::Adjustments;
            for _ in 0..4 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| app.update_ui(ctx),
                );
            }

            // 4. ConfirmHighVoltage modal renders without drift
            let _ = tx.send(EngineEvent::GatePending {
                gate_id: 99,
                gate: OperatorGate::ConfirmHighVoltage {
                    max_voltage_v: 1000.0,
                    function: "DCV".to_string(),
                },
                context: pandora_core::protocol::GateContext {
                    calibrator: if flavor == AppFlavor::Datron4708 {
                        pandora_core::protocol::GateCalibrator::Datron
                    } else {
                        pandora_core::protocol::GateCalibrator::Fluke57xx
                    },
                    standby_confirmed: true,
                    simulated: true,
                },
            });
            for _ in 0..4 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| app.update_ui(ctx),
                );
            }
            assert!(app.pending_gate.is_some());
        }
    }

    #[test]
    fn storage_faults_reach_the_activity_log_once_and_stay_in_the_header_until_cleared() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        let marker = format!("gui_storage_fault_test_{}", std::process::id());
        let dir = std::env::temp_dir().join(&marker);
        let _ = std::fs::remove_dir_all(&dir);
        // A folder where the flight log file should be, so every append fails.
        let flight = dir.join("flight.jsonl");
        std::fs::create_dir_all(&flight).unwrap();
        let monitor = pandora_transport::BusMonitor::new();
        monitor.set_flight_log_path(Some(flight.clone()));
        monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "sim".to_string(),
            target: "FL5720A".to_string(),
            direction: BusDirection::Tx,
            payload: "*IDN?".to_string(),
            eoi: true,
            stb: None,
            elapsed_us: 5,
        });

        app.poll_bus_storage_faults();
        app.poll_bus_storage_faults();
        let entries = |app: &Cal5700App| {
            app.activity_log
                .iter()
                .filter(|(_, l, m)| *l == LogLevel::Error && m.contains(&marker))
                .count()
        };
        assert_eq!(entries(&app), 1, "one Error entry per fault, not per poll");
        let summary = app.storage_fault_summary().expect("flag is set");
        assert!(summary.starts_with("STORAGE ERROR") && summary.contains(&marker));

        // Engine-reported faults (record journal) join the flag and clear independently.
        app.handle_event(EngineEvent::StorageFault {
            source: "Record journal".into(),
            message: Some("Record journal not written".into()),
        });
        assert!(app
            .storage_fault_summary()
            .unwrap()
            .contains("Record journal not written"));
        app.handle_event(EngineEvent::StorageFault {
            source: "Record journal".into(),
            message: None,
        });
        assert!(!app
            .storage_fault_summary()
            .unwrap()
            .contains("Record journal"));

        // Once writes work again the bus fault clears.
        std::fs::remove_dir_all(&flight).unwrap();
        monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "sim".to_string(),
            target: "FL5720A".to_string(),
            direction: BusDirection::Tx,
            payload: "*IDN?".to_string(),
            eoi: true,
            stb: None,
            elapsed_us: 5,
        });
        app.poll_bus_storage_faults();
        assert!(app
            .bus_storage_faults
            .iter()
            .all(|f| !f.source.contains(&marker)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_retains_uncapped_bus_events_and_activity_log() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);

        let total_bus = 5_200usize;
        for i in 0..total_bus {
            app.handle_event(EngineEvent::Bus(BusEvent {
                seq: i as u64,
                timestamp: Utc::now(),
                backend: "sim".to_string(),
                target: "FL5720A".to_string(),
                direction: BusDirection::Tx,
                payload: format!("*IDN? {i}"),
                eoi: true,
                stb: None,
                elapsed_us: 5,
            }));
        }
        assert_eq!(app.bus_events.len(), total_bus);
        assert_eq!(app.bus_events.back().unwrap().payload, "*IDN? 0");
        assert_eq!(
            app.bus_events.front().unwrap().payload,
            format!("*IDN? {}", total_bus - 1)
        );

        let total_logs = 2_500usize;
        for i in 0..total_logs {
            app.push_log(LogLevel::Info, format!("Log entry {i}"));
        }
        assert_eq!(app.activity_log.len(), total_logs);
        assert_eq!(app.activity_log.back().unwrap().2, "Log entry 0");
        assert_eq!(
            app.activity_log.front().unwrap().2,
            format!("Log entry {}", total_logs - 1)
        );

        let dir =
            std::env::temp_dir().join(format!("pandora-uncapped-trace-{}", std::process::id()));
        app.output_dir_text = dir.display().to_string();
        let diagnostic = app.save_diagnostic_log_file().unwrap();
        let bundle = app.last_debug_bundle.as_ref().unwrap().clone();
        assert_eq!(
            diagnostic.parent().and_then(|p| p.file_name()),
            Some(std::ffi::OsStr::new("diagnostics"))
        );
        assert_eq!(
            bundle.json_path.parent().and_then(|p| p.file_name()),
            Some(std::ffi::OsStr::new("diagnostics"))
        );
        let events = BusMonitor::load_recorded_events(&bundle.json_path).unwrap();
        assert_eq!(events.len(), total_bus);
        assert!(events.iter().enumerate().all(|(i, e)| e.seq == i as u64));
        for text in [
            std::fs::read_to_string(&diagnostic).unwrap(),
            std::fs::read_to_string(&bundle.log_path).unwrap(),
            bundle.clipboard_summary.clone(),
        ] {
            let frames: Vec<_> = text
                .lines()
                .filter_map(|line| {
                    line.split_once("*IDN? ")
                        .and_then(|(_, v)| v.split('|').next())
                })
                .collect();
            assert_eq!(frames.len(), total_bus);
            assert_eq!(frames[0], "0");
            assert_eq!(frames[total_bus - 1], (total_bus - 1).to_string());
        }
        let _ = std::fs::remove_file(&diagnostic);
        let _ = std::fs::remove_file(&bundle.json_path);
        let _ = std::fs::remove_file(&bundle.log_path);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cal72_set_and_reset_epoch_origin_recalculates_non_destructively() {
        let mut app =
            Cal5700App::new_for_flavor(AppFlavor::Study3458a, pandora_core::spawn_engine(), true);
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut samples: Vec<Cal72Sample> = (0..6i64)
            .map(|day| {
                let cal72 = if day < 2 {
                    1.000_000_00 + (day as f64) * 0.000_005_00
                } else {
                    1.000_010_00
                };
                Cal72Sample {
                    timestamp_utc: t0 + chrono::Duration::days(day),
                    elapsed_hours: (day as f64) * 24.0,
                    slot_id: app.cal72_slots[0].slot_id.clone(),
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
                    calnum: Some(12),
                    rms_noise_ppm: Some(0.015),
                    allan_dev_ppm: Some(0.010),
                    nplc1_vs_100_ppm: Some(0.02),
                    err_codes: String::new(),
                    extra_constants: std::collections::BTreeMap::new(),
                    env_temp_c: None,
                    env_rh_pct: None,
                    env_pressure_hpa: None,
                    calstr: String::new(),
                    annotation: None,
                }
            })
            .collect();
        renormalize_samples(&mut samples);
        app.cal72_slots[0].samples = samples;
        app.recompute_all_slot_verdicts();

        let full_rate = app.cal72_slots[0].analysis.raw_ols_ppm_per_day.unwrap();
        assert!(full_rate > 1.0);
        assert!(!app.cal72_slots[0].has_custom_epoch());

        // Set Epoch / Origin at Sample #3 (index 2, Day 2)
        app.set_cal72_epoch_origin(0, 2);
        assert!(app.cal72_slots[0].has_custom_epoch());
        assert_eq!(app.cal72_slots[0].effective_epoch_idx(), 2);
        assert!(app.cal72_slots[0]
            .epoch_indicator_label()
            .unwrap()
            .contains("Sample #3"));
        assert_eq!(app.cal72_slots[0].samples.len(), 6); // Non-destructive!
        assert!(
            app.cal72_slots[0]
                .analysis
                .raw_ols_ppm_per_day
                .unwrap()
                .abs()
                < 1e-6
        );

        let deep = crate::panels::cal72_analyzer_ui::compute_deep_for_slot(&app, 0);
        assert_eq!(deep.points.len(), 4);
        assert!((deep.points[0].hours - 0.0).abs() < 1e-9);
        assert!((deep.points[0].raw_ppm - 0.0).abs() < 1e-9);

        // Verify get_or_compute_deep_analysis cache key includes effective_epoch_idx / epoch_origin_utc
        let cached_e2 = app.get_or_compute_deep_analysis(0);
        assert_eq!(cached_e2.points.len(), 4);
        // Mutate epoch_origin_utc directly without clearing cal72_deep_cache; cache must still miss!
        app.cal72_slots[0].epoch_origin_utc = Some(t0 + chrono::Duration::days(3));
        app.cal72_slots[0].refresh_sample_caches();
        let cached_e3 = app.get_or_compute_deep_analysis(0);
        assert_eq!(cached_e3.points.len(), 3);

        // Reset Epoch / Origin to Start restores original full-session drift
        app.reset_cal72_epoch_origin(Some(0));
        assert!(!app.cal72_slots[0].has_custom_epoch());
        assert!(app.cal72_epoch_origin_utc.is_none());
        assert!(
            (app.cal72_slots[0].analysis.raw_ols_ppm_per_day.unwrap() - full_rate).abs() < 1e-9
        );
    }

    #[test]
    fn cal72_unified_epoch_origin_syncs_all_meters_handles_late_start_and_excludes_faults() {
        let mut app =
            Cal5700App::new_for_flavor(AppFlavor::Study3458a, pandora_core::spawn_engine(), true);
        assert!(app.cal72_slots.len() >= 3);
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mk = |slot_id: &str, hours: i64, cal72: f64, kind: &str| Cal72Sample {
            timestamp_utc: t0 + chrono::Duration::hours(hours),
            elapsed_hours: hours as f64,
            slot_id: slot_id.into(),
            meter_id: "HP3458A".into(),
            event_kind: kind.into(),
            temp_c: 35.0,
            temp_imputed: false,
            cal72,
            cal72_ppm: 0.0,
            cal73: None,
            dcv_mean_v: None,
            cal_40k_ohm: Some(40_000.0),
            cal_7v_ref: Some(7.0),
            calnum: Some(12),
            rms_noise_ppm: Some(0.015),
            allan_dev_ppm: Some(0.010),
            nplc1_vs_100_ppm: Some(0.02),
            err_codes: String::new(),
            extra_constants: std::collections::BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };

        // Meter 1: samples at 0h, 24h, 48h, 72h, 96h
        let id0 = app.cal72_slots[0].slot_id.clone();
        let mut s0 = vec![
            mk(&id0, 0, 1.000_000_00, "ACAL_DCV"),
            mk(&id0, 24, 1.000_005_00, "ACAL_DCV"),
            mk(&id0, 48, 1.000_010_00, "ACAL_DCV"),
            mk(&id0, 72, 1.000_010_00, "ACAL_DCV"),
            mk(&id0, 96, 1.000_010_00, "ACAL_DCV"),
        ];
        renormalize_samples(&mut s0);
        app.cal72_slots[0].samples = s0;

        // Meter 2: has a FAULT row right at 48h and valid samples at 0h, 24h, 50h, 74h, 98h
        let id1 = app.cal72_slots[1].slot_id.clone();
        let mut s1 = vec![
            mk(&id1, 0, 1.000_000_00, "ACAL_DCV"),
            mk(&id1, 24, 1.000_004_00, "ACAL_DCV"),
            mk(&id1, 48, f64::NAN, "FAULT"),
            mk(&id1, 50, 1.000_008_00, "ACAL_DCV"),
            mk(&id1, 74, 1.000_008_00, "ACAL_DCV"),
            mk(&id1, 98, 1.000_008_00, "ACAL_DCV"),
        ];
        renormalize_samples(&mut s1);
        app.cal72_slots[1].samples = s1;

        // Meter 3: started AFTER epoch (at 72h, 96h) — must remain completely intact!
        let id2 = app.cal72_slots[2].slot_id.clone();
        let mut s2 = vec![
            mk(&id2, 72, 1.000_020_00, "ACAL_DCV"),
            mk(&id2, 96, 1.000_021_00, "ACAL_DCV"),
        ];
        renormalize_samples(&mut s2);
        app.cal72_slots[2].samples = s2;
        app.recompute_all_slot_verdicts();

        // Set Epoch / Origin on Meter 1 at index 2 (48h = 2026-12-03 00:00:00 UTC)
        app.set_cal72_epoch_origin(0, 2);
        let expected_utc = t0 + chrono::Duration::hours(48);
        assert_eq!(app.cal72_epoch_origin_utc, Some(expected_utc));

        // Meter 1 anchored at index 2 (t = 0.0h)
        assert_eq!(app.cal72_slots[0].effective_epoch_idx(), 2);
        assert_eq!(app.cal72_slots[0].epoch_samples().len(), 3);
        assert!((app.cal72_slots[0].epoch_samples()[0].elapsed_hours - 0.0).abs() < 1e-9);
        assert!((app.cal72_slots[0].epoch_samples()[0].cal72_ppm - 0.0).abs() < 1e-9);

        // Meter 2 skips FAULT row at index 2 (48h) and anchors at valid index 3 (50h -> t = 2.0h)
        assert_eq!(app.cal72_slots[1].effective_epoch_idx(), 3);
        assert_eq!(app.cal72_slots[1].epoch_samples().len(), 3);
        assert!(app.cal72_slots[1].epoch_samples()[0].has_valid_cal72());
        assert!((app.cal72_slots[1].epoch_samples()[0].elapsed_hours - 2.0).abs() < 1e-9);
        assert!((app.cal72_slots[1].epoch_samples()[0].cal72_ppm - 0.0).abs() < 1e-9);
        assert!(
            app.cal72_slots[1]
                .analysis
                .raw_ols_ppm_per_day
                .unwrap()
                .abs()
                < 1e-6
        );

        // Meter 3 started after epoch (72h) -> keeps all 2 samples intact, aligned to shared epoch (t = 24.0h)
        assert_eq!(app.cal72_slots[2].effective_epoch_idx(), 0);
        assert_eq!(app.cal72_slots[2].epoch_samples().len(), 2);
        assert!((app.cal72_slots[2].epoch_samples()[0].elapsed_hours - 24.0).abs() < 1e-9);
        assert!((app.cal72_slots[2].epoch_samples()[0].cal72_ppm - 0.0).abs() < 1e-9);

        // Resetting from any slot clears the unified epoch across ALL meters in lockstep
        app.reset_cal72_epoch_origin(Some(1));
        assert!(app.cal72_epoch_origin_utc.is_none());
        for slot in app.cal72_slots.iter().take(3) {
            assert!(!slot.has_custom_epoch());
            assert_eq!(slot.epoch_origin_utc, None);
            assert_eq!(slot.epoch_origin_idx, None);
        }
        assert_eq!(app.cal72_slots[0].epoch_samples().len(), 5);
        assert_eq!(app.cal72_slots[1].epoch_samples().len(), 6);
        assert_eq!(app.cal72_slots[2].epoch_samples().len(), 2);
    }

    /// An app holding `n` distinct As-Found points, delivered through the event path.
    fn app_with_points(n: usize) -> Cal5700App {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        app.seed_demo_data();
        app.clear_all_data_results();
        app.set_capture_stage(pandora_core::protocol::CaptureStageMode::AsFound);
        for i in 0..n {
            app.handle_event(EngineEvent::PointCompleted(linked_test_point(i)));
        }
        app
    }

    fn linked_test_point(i: usize) -> RangePointResult {
        let mut probe =
            Cal5700App::new_for_flavor(AppFlavor::Cal57xx, EngineChannels::dummy().0, true);
        probe.seed_demo_data();
        let mut p = probe.completed_results[0].clone();
        p.nominal_setpoint = Some(1.0 + i as f64);
        p.nominal = 1.0 + i as f64;
        p.post_stats = None;
        p.post_grade = None;
        p.pct_of_spec_post = None;
        p.completed_at = Utc::now();
        p
    }

    #[test]
    fn pinned_result_survives_new_points_and_as_returned_merge() {
        let mut app = app_with_points(4);
        assert_eq!(app.selected_result_idx, None);
        app.pin_result(2);
        let pinned_key = app.result_keys[2].clone();
        let readout_before = app.focused_result_idx();
        assert_eq!(readout_before, Some(2));

        // A new As-Found point does not move the pin.
        app.handle_event(EngineEvent::PointCompleted(linked_test_point(4)));
        assert_eq!(app.completed_results.len(), 5);
        assert_eq!(app.selected_result_idx, Some(2));
        assert_eq!(app.focused_result_idx(), readout_before);
        assert_eq!(app.result_link.pinned(), Some(&pinned_key));

        // An As-Returned result merges into row 2, changing its completion time.
        let ids_before: Vec<u64> = app.result_keys.iter().map(RecordKey::digest).collect();
        let at_before = app.completed_results[2].completed_at;
        app.set_capture_stage(pandora_core::protocol::CaptureStageMode::AsReturned);
        let mut returned = linked_test_point(2);
        returned.completed_at = at_before + chrono::Duration::seconds(30);
        app.handle_event(EngineEvent::PointCompleted(returned));
        assert_eq!(app.completed_results.len(), 5, "merged into the row");
        assert!(app.completed_results[2].post_stats.is_some());
        assert_ne!(app.completed_results[2].completed_at, at_before);
        assert_eq!(app.selected_result_idx, Some(2));
        assert_eq!(app.result_link.pinned(), Some(&pinned_key));
        let ids_after: Vec<u64> = app.result_keys.iter().map(RecordKey::digest).collect();
        assert_eq!(
            ids_before, ids_after,
            "grid row ids do not depend on completion time"
        );
    }

    #[test]
    fn grid_selection_survives_an_as_returned_merge() {
        let mut app = app_with_points(4);
        let ids: Vec<u64> = app.result_keys.iter().map(RecordKey::digest).collect();
        let mut state = pandora_datavisualization::GridState::default();
        state.selected_rows.insert(2);
        state.mode = Some(pandora_datavisualization::SelectionMode::Row);
        state.active_record = Some(2);
        app.set_capture_stage(pandora_core::protocol::CaptureStageMode::AsReturned);
        let mut returned = linked_test_point(2);
        returned.completed_at = Utc::now() + chrono::Duration::seconds(30);
        app.handle_event(EngineEvent::PointCompleted(returned));
        let new_ids: Vec<u64> = app.result_keys.iter().map(RecordKey::digest).collect();
        pandora_datavisualization::remap_selection(&mut state, &ids, &new_ids);
        assert!(
            state.selected_rows.contains(&2),
            "row kept in the grid selection"
        );
        assert_eq!(state.active_record, Some(2));
        assert_eq!(
            state.mode,
            Some(pandora_datavisualization::SelectionMode::Row)
        );
    }

    #[test]
    fn follow_live_tracks_the_newest_record_again() {
        let mut app = app_with_points(3);
        app.pin_result(0);
        app.handle_event(EngineEvent::PointCompleted(linked_test_point(3)));
        assert_eq!(app.focused_result_idx(), Some(0));
        app.follow_live();
        assert_eq!(app.selected_result_idx, None);
        assert_eq!(app.focused_result_idx(), Some(3));
        app.handle_event(EngineEvent::PointCompleted(linked_test_point(4)));
        assert_eq!(app.focused_result_idx(), Some(4));
        assert!(
            app.selected_result_indices.contains(&4),
            "newest row auto-selected"
        );
    }

    #[test]
    fn dataset_load_append_keeps_the_pin_and_replace_selects_the_first_row() {
        let mut app = app_with_points(4);
        let path = std::env::temp_dir().join("pandora_linked_selection_roundtrip.json");
        let _ = std::fs::remove_file(&path);
        app.save_results_dataset_to_path(&path).expect("save");

        app.pin_result(2);
        let pinned_key = app.result_keys[2].clone();
        app.load_results_dataset_from_path(&path, true)
            .expect("append");
        assert_eq!(app.completed_results.len(), 8);
        assert_eq!(app.selected_result_idx, Some(2));
        assert_eq!(app.result_link.pinned(), Some(&pinned_key));
        let keys: std::collections::HashSet<_> = app.result_keys.iter().collect();
        assert_eq!(keys.len(), 8, "duplicated points keep distinct keys");

        app.pin_result(3);
        app.load_results_dataset_from_path(&path, false)
            .expect("replace");
        assert_eq!(app.completed_results.len(), 4);
        assert_eq!(app.selected_result_idx, Some(0));
        assert_eq!(app.result_link.pinned(), Some(&app.result_keys[0]));
        assert!(app.selected_result_indices.contains(&0));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn plot_click_pins_the_record_and_requests_a_scroll() {
        let mut app = app_with_points(4);
        assert_eq!(app.scroll_to_result, None);
        app.select_result_from_plot(1);
        assert_eq!(app.selected_result_idx, Some(1));
        assert_eq!(app.scroll_to_result, Some(1));
        assert_eq!(app.result_link.pinned(), Some(&app.result_keys[1]));
        // A later live result does not move it.
        app.handle_event(EngineEvent::PointCompleted(linked_test_point(4)));
        assert_eq!(app.selected_result_idx, Some(1));
        assert_eq!(app.focused_result_idx(), Some(1));
        // An out-of-range mark is ignored.
        app.select_result_from_plot(99);
        assert_eq!(app.selected_result_idx, Some(1));
        assert_eq!(app.scroll_to_result, Some(1));
        // Returning to live is explicit and scrolls the results table to the newest row.
        app.follow_live();
        assert_eq!(app.focused_result_idx(), Some(4));
        assert_eq!(app.scroll_to_result, Some(4));
    }

    #[test]
    fn plots_with_one_mark_per_result_render_with_a_pinned_record() {
        let mut app = seeded_for_plots();
        app.active_workspace = WorkspaceTab::GraphAndResults;
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0));
        for tab in [1, crate::panels::plots::PlotsPanel::THP_ENV] {
            app.plot_tab = tab;
            for pinned in [true, false] {
                if pinned {
                    app.pin_result(2);
                } else {
                    app.follow_live();
                }
                for _ in 0..3 {
                    let _ = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        },
                        |ctx| app.update_ui(ctx),
                    );
                }
            }
        }
        assert_eq!(app.selected_result_idx, None);
    }

    fn seeded_for_plots() -> Cal5700App {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        app.seed_demo_data();
        app
    }

    #[test]
    fn clearing_results_returns_to_follow() {
        let mut app = app_with_points(3);
        app.pin_result(1);
        app.clear_all_data_results();
        assert_eq!(app.selected_result_idx, None);
        assert!(!app.result_link.is_pinned());
        app.handle_event(EngineEvent::PointCompleted(linked_test_point(0)));
        assert_eq!(app.focused_result_idx(), Some(0));
        assert_eq!(app.selected_result_idx, None);
    }

    #[test]
    fn pinned_result_that_disappears_falls_back_to_follow() {
        let mut app = app_with_points(3);
        app.pin_result(1);
        app.completed_results.remove(1);
        app.resync_result_selection();
        assert_eq!(app.selected_result_idx, None);
        assert!(!app.result_link.is_pinned());
    }

    #[test]
    fn web_server_idle_asks_for_no_redraw_sooner_than_monitor_tick_and_cli_web_is_ephemeral() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Study3458a, channels, true);
        app.cal72_active = true;
        app.web_security.enabled = true;
        app.cli_web_ephemeral = true;

        // With web server on, monitor active, and no events, repaint interval is >= 1 s (no 100 ms idle loop).
        let delay = app.compute_idle_repaint_delay(false);
        assert_eq!(delay, Some(std::time::Duration::from_secs(1)));

        // With monitor inactive and no events, no periodic redraw is requested at all.
        app.cal72_active = false;
        assert_eq!(app.compute_idle_repaint_delay(false), None);

        // Ephemeral `--web` must not be persisted as enabled in the saved settings snapshot.
        let snap = app.build_snapshot_for_store();
        assert!(!snap.web_security.enabled);
        assert!(!snap.web_server_user_opt_in);
    }

    #[test]
    fn corrupt_settings_load_blocks_silent_overwrite_until_confirmed() {
        let dir = std::env::temp_dir().join(format!(
            "pandora_corrupt_settings_guard_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Pandora-3458A.local.json");
        std::fs::write(&path, "{ corrupt json").unwrap();

        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Study3458a, channels, true);
        app.enable_local_persistence(path.clone(), true, false);
        assert!(app.settings_load_failure.is_some());

        // Attempting to persist without confirmation must NOT clobber the original file.
        app.persist_local_state();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ corrupt json");

        // Once the user confirms, saving writes valid JSON atomically.
        app.settings_overwrite_confirmed = true;
        app.settings_load_failure = None;
        app.persist_local_state();
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("last_session"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn graph_time_axis_mode_defaults_to_elapsed_and_persists_roundtrip() {
        let dir = std::env::temp_dir().join("pandora_time_axis_persist_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Pandora-3458A.local.json");

        // 1. Fresh app defaults to GraphTimeAxisMode::ElapsedSinceEpoch
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Study3458a, channels, true);
        assert_eq!(
            app.graph_time_axis_mode,
            pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch
        );
        app.enable_local_persistence(path.clone(), true, false);

        // 2. Switching to Timestamp bumps plot nonce, syncs web state, and persists
        let nonce_before = app.cal72_plot_bounds_nonce;
        app.set_graph_time_axis_mode(pandora_core::GraphTimeAxisMode::Timestamp);
        assert_eq!(
            app.graph_time_axis_mode,
            pandora_core::GraphTimeAxisMode::Timestamp
        );
        assert_ne!(app.cal72_plot_bounds_nonce, nonce_before);
        assert_eq!(
            app.shared_web.read().unwrap().graph_time_axis_mode,
            pandora_core::GraphTimeAxisMode::Timestamp
        );

        // 3. Reloading into a fresh app restores Timestamp
        let (channels2, _cmd_rx2, _ev_tx2) = EngineChannels::dummy();
        let mut app2 = Cal5700App::new_for_flavor(AppFlavor::Study3458a, channels2, true);
        app2.enable_local_persistence(path.clone(), true, false);
        assert_eq!(
            app2.graph_time_axis_mode,
            pandora_core::GraphTimeAxisMode::Timestamp
        );

        // 4. Switching back to ElapsedSinceEpoch persists ElapsedSinceEpoch
        app2.set_graph_time_axis_mode(pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch);
        let (channels3, _cmd_rx3, _ev_tx3) = EngineChannels::dummy();
        let mut app3 = Cal5700App::new_for_flavor(AppFlavor::Study3458a, channels3, true);
        app3.enable_local_persistence(path.clone(), true, false);
        assert_eq!(
            app3.graph_time_axis_mode,
            pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_pin_on_running_lan_server_keeps_server_running() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Study3458a, channels, true);
        app.web_security.bind_addr = "0.0.0.0:0".to_string();
        app.web_security.set_pin("7391");
        app.sync_shared_web_security();
        app.start_or_restart_web_server();
        assert!(
            app.web_running_bind().is_some(),
            "LAN server with custom PIN should start: {:?}",
            app.web_last_error
        );

        // Clearing the PIN while bound to 0.0.0.0 must keep the LAN server running
        app.web_security.clear_pin();
        app.sync_shared_web_security();
        assert!(
            app.web_running_bind().is_some(),
            "LAN server must stay running when PIN is cleared"
        );
        assert!(app.web_last_error.is_none());
        app.stop_web_server();
    }

    #[test]
    fn web_mutations_sync_back_into_host_app() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut app = Cal5700App::new_for_flavor(AppFlavor::Cal57xx, channels, true);
        let ctx = egui::Context::default();

        // Simulate Web Console mutations across run_config, test points, sweeps, and results.
        {
            let mut g = app.shared_web.write().unwrap();
            g.run_config.point_profile =
                pandora_core::manual_specs::VerificationPointProfile::CustomTable;
            g.run_config.custom_points[0].value = 12.345;
            g.run_config.custom_points[0].freq_hz = 1234.0;
            g.run_config.pre_run_calibrator_cmds = "*RST".into();
            g.run_config.pre_run_meter_cmds = "PRESET NORM".into();
            g.run_config.enabled_functions = vec!["DCV".into(), "ACV".into(), "ACI".into()];
            g.run_config.meter_5790a_endpoint =
                Some(pandora_transport::EndpointConfig::Simulated {
                    profile: "Sim5790A".into(),
                    pad: 6,
                });
            g.run_config.use_5790a_for_acv = true;
            g.run_config.use_5790a_for_aci = true;
            g.run_config.keep_source_alive_5790a = true;
            g.run_config.fluke_5790_model = pandora_instruments::Fluke5790Model::Fluke5790B;
            g.run_config.meter_5790a_input = pandora_core::protocol::Meter5790AInputChoice::Input2;
            g.run_config.meter_5790a_ext_guard = true;
            g.run_config.meter_5790a_hires = false;
            g.run_config.meter_5790a_dfilt_mode = pandora_core::protocol::Meter5790ADfiltMode::Slow;
            g.run_config.meter_5790a_dfilt_restart =
                pandora_core::protocol::Meter5790ADfiltRestart::Coarse;
            g.run_config.capture_stage = pandora_core::protocol::CaptureStageMode::AsReturned;
            g.run_config.cable_harness = pandora_core::CableHarnessMode::Hexahose6WireGuard;
            g.run_config.cal_spec_interval = pandora_core::manual_specs::CalInterval::Year1;
            g.run_config.global_soak_delay_secs = Some(4.25);
            g.run_config.samples_to_settle = pandora_core::settling::SamplesToSettleConfig {
                enabled: true,
                window_samples: 8,
                threshold_ppm: Some(0.25),
            };
            g.mcp_config_dirty = true;

            g.ac_flatness_config.ref_meter = pandora_core::LinearityRefMeter::Fluke5790A;
            g.ac_flatness_config.keep_source_live = true;
            g.web_ac_flatness_dirty = true;

            g.wbv_config.keep_data_on_reruns = true;
            g.web_wbv_dirty = true;

            g.linearity_config.step_count = 11;
            g.linearity_config.keep_data_on_reruns = true;
            g.web_linearity_dirty = true;

            g.completed_results = vec![linked_test_point(0)];
            g.web_results_dirty = true;
        }

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            app.update_ui(ctx);
        });

        assert!((app.config.custom_points[0].value - 12.345).abs() < 1e-9);
        assert!((app.config.custom_points[0].freq_hz - 1234.0).abs() < 1e-9);
        assert_eq!(app.config.pre_run_calibrator_cmds, "*RST");
        assert_eq!(app.config.pre_run_meter_cmds, "PRESET NORM");
        assert!(app.fn_dcv && app.fn_acv && app.fn_aci);
        assert!(!app.fn_ohm && !app.fn_ohm_2w && !app.fn_dci);
        assert_eq!(
            app.config.enabled_functions,
            vec!["DCV".to_string(), "ACV".to_string(), "ACI".to_string()]
        );
        assert!(app.config.has_ac_transfer_standard());
        assert!(app.config.meter_5790a_endpoint.is_some());
        assert!(app.config.use_5790a_for_acv);
        assert!(app.config.use_5790a_for_aci);
        assert!(app.config.keep_source_alive_5790a);
        assert_eq!(
            app.config.fluke_5790_model,
            pandora_instruments::Fluke5790Model::Fluke5790B
        );
        assert_eq!(
            app.config.meter_5790a_input,
            pandora_core::protocol::Meter5790AInputChoice::Input2
        );
        assert!(app.config.meter_5790a_ext_guard);
        assert!(!app.config.meter_5790a_hires);
        assert_eq!(
            app.config.meter_5790a_dfilt_mode,
            pandora_core::protocol::Meter5790ADfiltMode::Slow
        );
        assert_eq!(
            app.config.meter_5790a_dfilt_restart,
            pandora_core::protocol::Meter5790ADfiltRestart::Coarse
        );
        assert_eq!(
            app.config.capture_stage,
            pandora_core::protocol::CaptureStageMode::AsReturned
        );
        assert!(app.results_stage_as_returned);
        assert_eq!(
            app.config.cable_harness,
            pandora_core::CableHarnessMode::Hexahose6WireGuard
        );
        assert_eq!(
            app.config.cal_spec_interval,
            pandora_core::manual_specs::CalInterval::Year1
        );
        assert_eq!(app.config.custom_ref_uncert_ppm, None);
        assert_eq!(app.config.global_soak_delay_secs, Some(4.25));
        assert!(app.config.samples_to_settle.enabled);
        assert_eq!(app.config.samples_to_settle.window_samples, 8);
        assert_eq!(app.config.samples_to_settle.threshold_ppm, Some(0.25));

        assert_eq!(
            app.ac_flatness_ws.sweep.ref_meter,
            pandora_core::LinearityRefMeter::Fluke5790A
        );
        assert!(app.ac_flatness_ws.sweep.keep_source_live);
        assert!(app.wbv_test_ws.sweep.keep_data_on_reruns);
        assert_eq!(app.service_linearity_ws.linearity.sweep.step_count, 11);
        assert!(app.service_linearity_ws.linearity.sweep.keep_data_on_reruns);
        assert_eq!(app.completed_results.len(), 1);

        // Subsequent sync_shared_web_security must preserve all synced values.
        app.sync_shared_web_security();
        {
            let g = app.shared_web.read().unwrap();
            assert!((g.run_config.custom_points[0].value - 12.345).abs() < 1e-9);
            assert_eq!(
                g.run_config.cable_harness,
                pandora_core::CableHarnessMode::Hexahose6WireGuard
            );
            assert!(g.ac_flatness_config.keep_source_live);
            assert_eq!(g.linearity_config.step_count, 11);
        }

        // Disabling 5790A from web must also clear meter_5790a_enabled on host app.
        {
            let mut g = app.shared_web.write().unwrap();
            g.run_config.meter_5790a_endpoint = None;
            g.run_config.use_5790a_for_acv = false;
            g.run_config.use_5790a_for_aci = false;
            g.mcp_config_dirty = true;
        }
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            app.update_ui(ctx);
        });
        assert!(!app.config.has_ac_transfer_standard());
        assert!(app.config.meter_5790a_endpoint.is_none());
    }

    #[test]
    fn service_op_progress_state_live_countdown_and_header_truncation() {
        // ACAL DCV with 35 s elapsed out of 150 s => 01:55 left, and suffix is never truncated.
        let svc =
            ServiceOpProgressState::new("HP 3458A Pre-Run ACAL (ACAL DCV)".to_string(), 35, 150);
        assert!(svc.is_acal_or_selfcal());
        assert!(!svc.is_overtime());
        assert!(svc.live_elapsed_secs() >= 35);
        assert!(svc.remaining_secs() <= 115);

        let narrow = svc.header_pill_text(22);
        assert!(
            narrow.ends_with(" left"),
            "narrow header pill must preserve countdown suffix, got: {narrow}"
        );
        assert!(narrow.chars().count() <= 22);

        // Overtime operation switches cleanly to "+MM:SS over".
        let overtime = ServiceOpProgressState::new("Primary 3458A ACAL ALL".to_string(), 800, 780);
        assert!(overtime.is_overtime());
        assert!(overtime.overtime_secs() >= 20);
        let over_pill = overtime.header_pill_text(30);
        assert!(
            over_pill.contains("over"),
            "overtime header pill should indicate overtime, got: {over_pill}"
        );

        // Non-ACAL calibrator operation is distinguished from ACAL/Selfcal.
        let cal_chk = ServiceOpProgressState::new("Fluke 5720A CAL_CHK".to_string(), 10, 60);
        assert!(!cal_chk.is_acal_or_selfcal());
        assert_eq!(ServiceOpProgressState::format_mm_ss(150), "02:30");
    }
}
