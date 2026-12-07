//! Typed instrument models, state snapshots, and ROM-verified protocol invariants
//! for Fluke 5700A / 5720A / 5730A (+ 5725A) and HP / Agilent / Keysight 3458A.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub mod datron4708;
pub mod fluke5700;
pub mod hp3458a;
pub mod rom_tables;
pub mod thp_sensor;
pub mod units;

pub use datron4708::DatronModel;

/// HP 3458A offset-compensated ohms (`OCOMP`) policy for 4-wire resistance measurements.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MeterOcompMode {
    /// Enables `OCOMP ON` + `DELAY` across all 3458A OCOMP-capable ranges (`10 Ω`..`100 kΩ`, i.e. `<= 120 kΩ`).
    #[default]
    OnUpTo100k,
    /// Enables `OCOMP ON` + `DELAY` only up through the `10 kΩ` range (`<= 12 kΩ`).
    OnUpTo10k,
    /// Disables `OCOMP` (`OCOMP OFF; DELAY -1`) on all resistance ranges.
    Off,
}

impl MeterOcompMode {
    pub const ALL: [Self; 3] = [Self::OnUpTo100k, Self::OnUpTo10k, Self::Off];

    pub const fn label(self) -> &'static str {
        match self {
            Self::OnUpTo100k => "ON (<= 100 kΩ ranges)",
            Self::OnUpTo10k => "ON (<= 10 kΩ ranges)",
            Self::Off => "OFF",
        }
    }
}

/// Supported Fluke multifunction calibrator models in the 5700 family.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CalibratorModel {
    Fluke5700A,
    Fluke5720A,
    Fluke5730A,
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

/// Real-time telemetry snapshot of the Fluke 5700/5720/5730A for the Virtual Front Panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibratorLiveState {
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

/// Real-time telemetry snapshot of the HP 3458A Reference DMM for the Virtual Front Panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meter3458ALiveState {
    pub updated_at: DateTime<Utc>,
    pub id_string: String,
    pub active_function: String,
    pub meter_range: f64,
    pub nplc: f64,
    pub target_reads: usize,
    pub current_read_index: usize,
    pub latest_reading: Option<f64>,
    pub rolling_mean: Option<f64>,
    pub rolling_stdev: Option<f64>,
    pub spread_ppm: Option<f64>,
    pub internal_temp_c: Option<f64>,
    pub last_acal_temp_c: Option<f64>,
}

impl Meter3458ALiveState {
    /// Returns `true` when the 3458A internal temperature has drifted >= 1.0 C since last `ACAL`.
    pub fn acal_recommended(&self) -> bool {
        match (self.internal_temp_c, self.last_acal_temp_c) {
            (Some(now), Some(acal)) => (now - acal).abs() >= 1.0,
            _ => true,
        }
    }
}

/// The five calibration constant storage sets inside Fluke 5700A/5720A V1.4 (`GETCCO` 1..5).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CalConstantSet {
    /// Set 1: Live working RAM (`0x60211E`, 436 doubles).
    Ram = 1,
    /// Set 2: Active committed EEPROM bank (`U13` `28C256` odd lane `0xC00001`).
    Eeprom = 2,
    /// Set 3: Factory ROM default table (`0x01B438`).
    Default = 3,
    /// Set 4: Alternate A/B EEPROM bank prior to last `CAL_STORE` (not present for `TW1..TW60`).
    Previous = 4,
    /// Set 5: Newly computed pre-commit RAM array (`0x602EC6`) populated during cal before `CAL_STORE`.
    CalCheck = 5,
}
