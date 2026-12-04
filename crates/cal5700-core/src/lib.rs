//! Calibration sequencer, live point statistics, backup/diff/restore vault, and reporting.

pub mod cal72_analyzer;
pub mod cal72_monitor;
pub mod engine;
pub mod manual_specs;
pub mod protocol;
pub mod report;
pub mod vault;

pub use cal72_analyzer::*;
pub use cal72_monitor::*;
pub use protocol::*;

/// Spawns the background calibration/GPIB engine worker thread and returns its UI channel handle.
pub fn spawn_engine() -> EngineChannels {
    engine::spawn_engine()
}

use cal5700_instruments::CalibratorModel;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Canonical ordered phases for calibrating and verifying a 5700-series calibrator
/// per Fluke 5700A/5720A Service Manual Rev 2 Chapter 3.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CalibrationPhase {
    /// Step 0: Identity, warm-up check, fault drain, 3458A `TEMP?` / `ACAL`, mandatory backup.
    PreflightAndBackup,
    /// Step 1: Zero calibration (`CAL_ZERO`) — required every 30 days and prior to verification/range cal.
    ZeroCalibration,
    /// Step 2: External Artifact Calibration (`CAL_TEMP`, `+10V`, `-10V`, `10kOhm`, `1Ohm`, `CAL_ADJ`, `CAL_SHIFT?`, `CAL_STORE`).
    ExternalArtifactCal,
    /// Step 3: Optional Wideband (`CAL_WBGAIN` / `CAL_WBFLAT`) and 5725A Amplifier (`BOOST`) calibration.
    WidebandAndBoostCal,
    /// Step 4: Closed-loop per-range multiplier adjustment (`TW1..TW60` via `CAL_RNG ... STORE`) against HP 3458A.
    RangeAdjustment,
    /// Step 5: Performance verification (SM Tables 3-16, 3-18, 3-20, 3-22/23) against live `UNCERT?` + 3458A TUR.
    PerformanceVerification,
}

/// Physical lead-connection group requiring an explicit operator confirmation gate before switching.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum WiringGroup {
    /// Disconnected / open terminals (used for `CAL_ZERO` and internal `CAL_ADJ`).
    OpenTerminals,
    /// External 10 V DC artifact (`Fluke 732B` via `5440A-7003` low-thermal spade lugs, normal/reversed).
    Artifact10V { reversed_polarity: bool },
    /// External 4-wire resistance artifact (`Fluke 742A-10k` or `742A-1`).
    ArtifactResistance4W { nominal_ohms: u32 },
    /// 5700/5720A `OUTPUT` (+ `SENSE` 4W) to 3458A Voltage input (`DCV` / `ACV`).
    DmmVoltageLeads,
    /// 5700/5720A `OUTPUT` + `SENSE` 4-wire low-thermal leads to 3458A `OHMF` (4W) / `OHM` (100 MOhm).
    DmmResistance4WLeads,
    /// 5700/5720A `AUX CURRENT` (or `5725A`) + `LO` to 3458A `I` terminal (<= 1 A) or precision current shunt (> 1 A).
    DmmCurrentLeads { external_shunt_ohms: Option<f64> },
}

/// Quality grade relative to the active specification limit.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SpecGrade {
    /// <= 30% of spec
    Good,
    /// <= 60% of spec
    Pass,
    /// <= 100% of spec
    Weak,
    /// <= 300% of spec
    Fail,
    /// > 300% of spec
    Bad,
}

impl SpecGrade {
    pub fn from_pct_of_spec(pct: f64) -> Self {
        let p = pct.abs();
        if p <= 30.0 {
            Self::Good
        } else if p <= 60.0 {
            Self::Pass
        } else if p <= 100.0 {
            Self::Weak
        } else if p <= 300.0 {
            Self::Fail
        } else {
            Self::Bad
        }
    }
}

/// Statistical summary of a multi-reading measurement burst (`NReads` at `NPLC`),
/// including linear drift detection (`|slope| * (n - 1) > stdev`) and `2.5 * stdev` outliers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleBurstStats {
    pub nominal: f64,
    pub readings: Vec<f64>,
    pub errors_ppm: Vec<f64>,
    pub mean: f64,
    pub mean_ppm: f64,
    pub stdev_ppm: f64,
    pub slope_ppm_per_read: f64,
    pub is_trending: bool,
    pub outlier_indices: Vec<usize>,
}

impl SampleBurstStats {
    pub fn compute(nominal: f64, readings: Vec<f64>) -> Self {
        let n = readings.len();
        if n == 0 {
            return Self {
                nominal,
                readings,
                errors_ppm: Vec::new(),
                mean: 0.0,
                mean_ppm: 0.0,
                stdev_ppm: 0.0,
                slope_ppm_per_read: 0.0,
                is_trending: false,
                outlier_indices: Vec::new(),
            };
        }
        let errors_ppm: Vec<f64> = if nominal.abs() > 0.0 {
            readings
                .iter()
                .map(|&r| ((r - nominal) / nominal) * 1e6)
                .collect()
        } else {
            vec![0.0; n]
        };
        let mean = readings.iter().sum::<f64>() / (n as f64);
        let mean_ppm = errors_ppm.iter().sum::<f64>() / (n as f64);
        let stdev_ppm = if n >= 2 {
            let var = errors_ppm
                .iter()
                .map(|&e| (e - mean_ppm).powi(2))
                .sum::<f64>()
                / ((n - 1) as f64);
            var.sqrt()
        } else {
            0.0
        };
        let (slope_ppm_per_read, is_trending) = if n >= 3 {
            let x_mean = ((n - 1) as f64) / 2.0;
            let x_var: f64 = (0..n).map(|i| ((i as f64) - x_mean).powi(2)).sum();
            let slope = if x_var > 0.0 {
                (0..n)
                    .map(|i| ((i as f64) - x_mean) * errors_ppm[i])
                    .sum::<f64>()
                    / x_var
            } else {
                0.0
            };
            let trending = stdev_ppm > 0.0 && (slope.abs() * ((n - 1) as f64) > stdev_ppm);
            (slope, trending)
        } else {
            (0.0, false)
        };
        let outlier_indices = if stdev_ppm > 0.0 {
            errors_ppm
                .iter()
                .enumerate()
                .filter_map(|(i, &e)| ((e - mean_ppm).abs() > 2.5 * stdev_ppm).then_some(i))
                .collect()
        } else {
            Vec::new()
        };
        Self {
            nominal,
            readings,
            errors_ppm,
            mean,
            mean_ppm,
            stdev_ppm,
            slope_ppm_per_read,
            is_trending,
            outlier_indices,
        }
    }
}

/// Versioned, SHA-256-verified backup bundle for a Fluke 5700/5720/5730A calibration state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibratorBackupManifest {
    pub schema_version: u32,
    pub captured_at: DateTime<Utc>,
    pub model: CalibratorModel,
    pub serial: String,
    pub firmware: String,
    pub options: Vec<String>,
    pub cal_dates: BTreeMap<String, String>,
    pub cal_temps_c: BTreeMap<String, f64>,
    pub cal_interval_days: u32,
    /// Active EEPROM bank constants (`CAL_CLST? CAL`, 435–436 named constants including `TW1..TW60`).
    pub active_constants: BTreeMap<String, f64>,
    /// Alternate A/B bank constants (`CAL_CLST? PREV`).
    pub previous_constants: BTreeMap<String, f64>,
    /// Optional Setup parameters (`CAL_SLST?`).
    pub setup_parameters: BTreeMap<String, String>,
    /// Optional SHA-256 of companion 32 KB `U13` raw `28C256` EEPROM image.
    pub raw_eeprom_bin_sha256: Option<String>,
    /// Integrity digest over canonicalized payload fields.
    pub payload_sha256: String,
}

/// Optional embedded HTTP/JSON web-interface & PIN security configuration,
/// persisted inside `cal5700.local.json` and portable `.cal5700-config.json` bundles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebSecurityConfig {
    /// Automatically start the embedded web interface on launch.
    pub enabled: bool,
    /// Socket bind address (`"127.0.0.1:8750"` for localhost only, or `"0.0.0.0:8750"` for LAN).
    pub bind_addr: String,
    /// Per-config salt (`hex`) used when hashing the operator's control unlock PIN.
    pub pin_salt_hex: String,
    /// Salted `SHA-256` digest (`hex`) of the operator's control unlock PIN (`None` = no PIN set).
    pub pin_sha256_hex: Option<String>,
}

impl Default for WebSecurityConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_addr: "127.0.0.1:8750".to_string(),
            pin_salt_hex: "63616c353730302d7765622d73616c74".to_string(),
            pin_sha256_hex: None,
        }
    }
}

impl WebSecurityConfig {
    pub fn has_pin(&self) -> bool {
        self.pin_sha256_hex
            .as_ref()
            .is_some_and(|h| !h.trim().is_empty())
    }

    pub fn clear_pin(&mut self) {
        self.pin_sha256_hex = None;
    }

    pub fn set_pin(&mut self, plaintext_pin: &str) {
        use sha2::{Digest, Sha256};
        let trimmed = plaintext_pin.trim();
        if trimmed.is_empty() {
            self.pin_sha256_hex = None;
            return;
        }
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or(42);
        let mut salt_hasher = Sha256::new();
        salt_hasher.update(b"cal5700-pin-salt:");
        salt_hasher.update(nanos.to_le_bytes());
        let salt = hex::encode(&salt_hasher.finalize()[..16]);
        self.pin_salt_hex = salt;
        self.pin_sha256_hex = Some(self.compute_digest(trimmed));
    }

    pub fn verify_pin(&self, candidate: &str) -> bool {
        let Some(ref expected) = self.pin_sha256_hex else {
            return true;
        };
        let actual = self.compute_digest(candidate.trim());
        if actual.len() != expected.len() {
            return false;
        }
        let mut diff = 0u8;
        for (&a, &b) in actual.as_bytes().iter().zip(expected.as_bytes().iter()) {
            diff |= a ^ b;
        }
        diff == 0
    }

    pub fn session_token(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"cal5700-web-session-v1:");
        h.update(self.pin_salt_hex.as_bytes());
        if let Some(ref ph) = self.pin_sha256_hex {
            h.update(b":");
            h.update(ph.as_bytes());
        }
        hex::encode(&h.finalize()[..24])
    }

    fn compute_digest(&self, pin: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"cal5700-pin-v1:");
        h.update(self.pin_salt_hex.as_bytes());
        h.update(b":");
        h.update(pin.as_bytes());
        hex::encode(h.finalize())
    }
}
