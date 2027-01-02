//! Shared instrument state snapshots, units formatting, and embedded reference documentation types.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub mod telemetry;
pub mod thp_sensor;
pub mod units;

pub use pandora_transport::TransportError;
pub use telemetry::{
    DiagnosticNotice, DiagnosticSeverity, InstrumentLiveTelemetry, TelemetryAuxField,
};
pub use units::{fluke_idn_has_5725a, human_calibrator_range_label};

/// Offline reference text for one instrument family (operation, communication, service),
/// embedded in the binary at build time so help browsing needs no network and no instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstrumentReferenceDocs {
    /// Display name of the instrument family.
    pub family: &'static str,
    pub operation_md: &'static str,
    pub communication_md: &'static str,
    pub service_md: &'static str,
}

/// Hardware state truthfulness indicator: never show cached values when hardware state is unverified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HardwareStateCertainty {
    #[default]
    Verified,
    LocalControlUnknown,
    Unknown {
        reason: String,
    },
}

/// HP 3458A offset-compensated ohms (`OCOMP`) policy (`OFF` or `ON`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MeterOcompMode {
    /// Disables `OCOMP` (`OCOMP OFF; DELAY -1`).
    Off,
    /// Enables `OCOMP ON` + configured `DELAY` on 3458A OCOMP-capable resistance ranges.
    #[default]
    #[serde(alias = "on_up_to_100k", alias = "on_up_to_10k")]
    On,
}

impl MeterOcompMode {
    pub const ALL: [Self; 2] = [Self::Off, Self::On];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::On => "ON",
        }
    }
}

/// Supported multifunction and precision calibrator models.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CalibratorModel {
    Fluke5700Aep,
    Fluke5700A,
    Fluke5720A,
    Fluke5730A,
    Fluke5440B,
    Fluke5450A,
    Datron4808,
    Datron4708,
    Datron4200A,
}

/// Primary electrical function active on the calibrator or reference DMM.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CalFunction {
    DcVolts,
    AcVolts,
    DcCurrent,
    AcCurrent,
    Resistance2W,
    Resistance4W,
    WidebandAc,
}

/// Real-time telemetry snapshot of the active calibrator for the Virtual Front Panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibratorLiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    #[serde(default)]
    pub live_uncert_ppm: Option<f64>,
    #[serde(default)]
    pub cur_post: String,
    pub updated_at: DateTime<Utc>,
    pub model: CalibratorModel,
    pub serial: String,
    pub firmware: String,
    pub operate: bool,
    pub high_voltage_active: bool,
    pub function: Option<CalFunction>,
    pub output_value: f64,
    pub output_unit: String,
    pub frequency_hz: f64,
    pub active_range: String,
    pub range_locked: bool,
    pub ext_sense: bool,
    pub ext_guard: bool,
    pub boost_5725a: bool,
    pub cal_switch_enabled: Option<bool>,
    pub cal_temp_c: Option<f64>,
    pub last_fault: Option<(u16, String)>,
}

impl CalibratorLiveState {
    /// Returns `true` when a Fluke 5725A amplifier is attached (`boost_5725a == true`) **and**
    /// is actively routed for the current range/output (1 kV ACV range or 11 A DCI/ACI current
    /// ranges / `5725A` current post). Returns `false` when the 5725A is merely present in
    /// standby/ready mode on standard mainframe ranges.
    pub fn is_5725a_actively_used(&self) -> bool {
        if !self.boost_5725a {
            return false;
        }
        let rng = self.active_range.to_ascii_uppercase();
        if rng.contains("5725") || rng.contains("11A") {
            return true;
        }
        let post_5725 = self.cur_post.to_ascii_uppercase().contains("5725");
        match self.function {
            Some(CalFunction::AcVolts) => {
                self.output_value.abs() > 220.0 || rng.contains("1100") || rng.contains("1000")
            }
            Some(CalFunction::DcCurrent | CalFunction::AcCurrent) => {
                post_5725 || self.output_value.abs() > 2.2
            }
            _ => false,
        }
    }
}

/// HP/Agilent/Keysight 3458A front-panel VFD display control state (`DISP?`: `0`=OFF, `1`=ON, `2`=MSG, `3`=CLR).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Hp3458ADisplayState {
    Off,
    On,
    Msg,
    Clr,
}

impl Hp3458ADisplayState {
    pub fn from_disp_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Off),
            1 => Some(Self::On),
            2 => Some(Self::Msg),
            3 => Some(Self::Clr),
            _ => None,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "VFD OFF",
            Self::On => "VFD ON",
            Self::Msg => "VFD MSG",
            Self::Clr => "VFD CLR",
        }
    }
}

/// Real-time telemetry snapshot of the HP 3458A Reference DMM for the Virtual Front Panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meter3458ALiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    #[serde(default)]
    pub display_state: Option<Hp3458ADisplayState>,
    #[serde(default)]
    pub acv_mode: String,
    #[serde(default)]
    pub lfilter_on: bool,
    #[serde(default)]
    pub acband_hz: Option<(f64, f64)>,
    #[serde(default)]
    pub ocomp_on: bool,
    #[serde(default)]
    pub delay_secs: Option<f64>,
    pub updated_at: DateTime<Utc>,
    pub id_string: String,
    pub active_function: String,
    pub meter_range: f64,
    pub nplc: f64,
    /// Active HP 3458A aperture time in seconds (`APER`, `5e-7 ..= 1.0` s) when measuring ACV/ACI.
    #[serde(default)]
    pub aperture_secs: Option<f64>,
    pub target_reads: usize,
    pub current_read_index: usize,
    pub latest_reading: Option<f64>,
    pub rolling_mean: Option<f64>,
    pub rolling_stdev: Option<f64>,
    pub spread_ppm: Option<f64>,
    #[serde(default)]
    pub rolling_median: Option<f64>,
    #[serde(default)]
    pub rolling_min: Option<f64>,
    #[serde(default)]
    pub rolling_max: Option<f64>,
    #[serde(default)]
    pub measured_sample_ms: Option<f64>,
    pub internal_temp_c: Option<f64>,
    pub last_acal_temp_c: Option<f64>,
}

impl Meter3458ALiveState {
    /// Constructs an unverified `Meter3458ALiveState` carrying an explicit `Unknown` reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            display_state: None,
            acv_mode: "SETACV SYNC".to_string(),
            lfilter_on: false,
            acband_hz: None,
            ocomp_on: false,
            delay_secs: None,
            updated_at: Utc::now(),
            id_string: String::new(),
            active_function: "DCV".to_string(),
            meter_range: 10.0,
            nplc: 10.0,
            aperture_secs: None,
            target_reads: 0,
            current_read_index: 0,
            latest_reading: None,
            rolling_mean: None,
            rolling_stdev: None,
            spread_ppm: None,
            rolling_median: None,
            rolling_min: None,
            rolling_max: None,
            measured_sample_ms: None,
            internal_temp_c: None,
            last_acal_temp_c: None,
        }
    }

    /// Returns `true` when the 3458A internal temperature has drifted >= 1.0 C since last `ACAL`.
    pub fn acal_recommended(&self) -> bool {
        match (self.internal_temp_c, self.last_acal_temp_c) {
            (Some(now), Some(acal)) => (now - acal).abs() >= 1.0,
            _ => true,
        }
    }
}

/// Sanitizes an operator-configured display label for front-panel display commands:
/// strips control characters, quotes, and semicolons, trims whitespace, and truncates to
/// `max_chars` ASCII characters. Returns `None` if empty or `max_chars == 0`.
pub fn sanitize_display_label(label: &str, max_chars: usize) -> Option<String> {
    if max_chars == 0 {
        return None;
    }
    let cleaned: String = label
        .chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control() && *c != '\'' && *c != '"' && *c != ';')
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}
