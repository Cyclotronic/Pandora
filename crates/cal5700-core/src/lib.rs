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
pub use engine::{describe_wiring_group, help_anchor_for_wiring_group};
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

/// Bench test-lead or multi-conductor harness style between the Fluke 5700/5720/5730A (MFC)
/// and the HP / Agilent / Keysight 3458A.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CableHarnessMode {
    /// Separate 2-wire voltage, 4-wire Kelvin resistance, and `MFC AUX -> 3458A I` lead setups.
    #[default]
    IndividualLeads,
    /// 5-conductor "pentahose" bundle (`OUTPUT HI/LO`, `SENSE HI/LO`, and `MFC AUX -> 3458A AMPS I`)
    /// covering `DCV <= 200 V`, `ACV <= 140 V RMS`, `OHM`, and `DCI/ACI <= 1.05 A` without swapping leads.
    Pentahose5Wire,
    /// 6-conductor "hexahose" bundle adding `MFC V-GUARD` / braided shield ground -> `3458A GUARD`.
    Hexahose6WireGuard,
}

impl CableHarnessMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::IndividualLeads => "Individual Leads (2W / 4W / AUX)",
            Self::Pentahose5Wire => "5-Wire Pentahose (AUX -> 3458A I)",
            Self::Hexahose6WireGuard => "6-Wire Hexahose (+ Guard / Shield)",
        }
    }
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
    /// 5700/5720A `OUTPUT HI/LO` 2-wire leads to 3458A `INPUT HI/LO` (`<= 200 V` peak).
    DmmVoltageLeads,
    /// High-voltage (`> 200 V` peak: `220 V / 1000 V` DC or `200 V..600 V` RMS AC) 2-wire setup
    /// requiring `3458A SENSE HI/LO` (`<= 200 V` pk rated) to be physically unplugged.
    DmmHighVoltage2WireLeads,
    /// 5700/5720A `OUTPUT` + `SENSE` 4-wire low-thermal leads to 3458A `OHMF` (4W) / `OHM` (100 MOhm).
    DmmResistance4WLeads,
    /// 5700/5720A `AUX CURRENT` + `LO` to 3458A `AMPS (I)` terminal (`<= 1.05 A`) or precision shunt (`> 1.05 A`).
    DmmCurrentLeads { external_shunt_ohms: Option<f64> },
    /// 5-conductor "pentahose" umbilical (`OUTPUT HI/LO`, `SENSE HI/LO`, plus `MFC AUX -> 3458A AMPS I`)
    /// for hands-free `DCV <= 200 V`, `ACV <= 140 V RMS`, `OHM`, and `DCI/ACI <= 1.05 A`.
    DmmPentahose5Wire,
    /// 6-conductor "hexahose" umbilical (5-wire pentahose plus `MFC V-GUARD / Shield -> 3458A GUARD`).
    DmmHexahose6Wire,
}

impl WiringGroup {
    /// True when the active gate is a `<= 200 V` peak / `<= 1.05 A` DMM step where the operator
    /// can choose or switch between `IndividualLeads`, `Pentahose5Wire`, and `Hexahose6WireGuard`.
    pub fn is_selectable_dmm_harness_group(self) -> bool {
        matches!(
            self,
            Self::DmmVoltageLeads
                | Self::DmmResistance4WLeads
                | Self::DmmCurrentLeads {
                    external_shunt_ohms: None
                }
                | Self::DmmPentahose5Wire
                | Self::DmmHexahose6Wire
        )
    }

    /// Maps a selectable DMM wiring group onto the operator's chosen [`CableHarnessMode`].
    pub fn for_harness_mode(self, mode: CableHarnessMode) -> Self {
        if !self.is_selectable_dmm_harness_group() {
            return self;
        }
        match mode {
            CableHarnessMode::Pentahose5Wire => Self::DmmPentahose5Wire,
            CableHarnessMode::Hexahose6WireGuard => Self::DmmHexahose6Wire,
            CableHarnessMode::IndividualLeads => match self {
                Self::DmmPentahose5Wire | Self::DmmHexahose6Wire => Self::DmmVoltageLeads,
                other => other,
            },
        }
    }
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

/// Two-sided 95% Student-t critical quantile `t_{0.975, df}` (exact lookup for `df = 1..=30`,
/// Peizer-Pratt / Cornish-Fisher fourth-order expansion for `df > 30` and fractional `df`).
pub fn student_t_crit_95(df: f64) -> f64 {
    if !df.is_finite() || df <= 1.0 {
        return 12.7062;
    }
    const TABLE_95: [f64; 30] = [
        12.7062, 4.3027, 3.1824, 2.7764, 2.5706, 2.4469, 2.3646, 2.3060, 2.2622, 2.2281, 2.2010,
        2.1788, 2.1604, 2.1448, 2.1314, 2.1199, 2.1098, 2.1009, 2.0930, 2.0860, 2.0796, 2.0739,
        2.0687, 2.0639, 2.0595, 2.0555, 2.0518, 2.0484, 2.0452, 2.0423,
    ];
    if df <= 30.0 {
        let lo = (df.floor() as usize).clamp(1, 30);
        let hi = (df.ceil() as usize).clamp(1, 30);
        let frac = df - (lo as f64);
        return TABLE_95[lo - 1] * (1.0 - frac) + TABLE_95[hi - 1] * frac;
    }
    let z = 1.959_963_984_540;
    let z3 = z * z * z;
    let z5 = z3 * z * z;
    z + (z3 + z) / (4.0 * df) + (5.0 * z5 + 16.0 * z3 + 3.0 * z) / (96.0 * df * df)
}

/// Two-sided 99% Student-t critical quantile `t_{0.995, df}` for burst linear-trend gating.
pub fn student_t_crit_99(df: f64) -> f64 {
    if !df.is_finite() || df <= 1.0 {
        return 63.6567;
    }
    const TABLE_99: [f64; 20] = [
        63.6567, 9.9248, 5.8409, 4.6041, 4.0321, 3.7074, 3.4995, 3.3554, 3.2498, 3.1693, 3.1058,
        3.0545, 3.0123, 2.9768, 2.9467, 2.9208, 2.8982, 2.8784, 2.8609, 2.8453,
    ];
    if df <= 20.0 {
        let lo = (df.floor() as usize).clamp(1, 20);
        let hi = (df.ceil() as usize).clamp(1, 20);
        let frac = df - (lo as f64);
        return TABLE_99[lo - 1] * (1.0 - frac) + TABLE_99[hi - 1] * frac;
    }
    let z = 2.575_829_303_549;
    let z2 = z * z;
    let z3 = z2 * z;
    let z5 = z3 * z2;
    z + (z3 + z) / (4.0 * df) + (5.0 * z5 + 16.0 * z3 + 3.0 * z) / (96.0 * df * df)
}

/// Statistical summary of a multi-reading measurement burst (`NReads` at `NPLC`),
/// using Hampel/MAD + leave-one-out studentized outlier detection (unmasked at `N <= 8`)
/// and a two-sided Student-`t` regression test for intra-burst settling drift.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleBurstStats {
    pub nominal: f64,
    pub readings: Vec<f64>,
    pub errors_ppm: Vec<f64>,
    pub mean: f64,
    pub mean_ppm: f64,
    pub stdev_ppm: f64,
    #[serde(default)]
    pub sem_ppm: f64,
    #[serde(default)]
    pub coverage_k95: f64,
    #[serde(default)]
    pub expanded_u_k2_ppm: f64,
    #[serde(default)]
    pub trimmed_mean_ppm: f64,
    pub slope_ppm_per_read: f64,
    #[serde(default)]
    pub slope_t_stat: f64,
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
                sem_ppm: 0.0,
                coverage_k95: 0.0,
                expanded_u_k2_ppm: 0.0,
                trimmed_mean_ppm: 0.0,
                slope_ppm_per_read: 0.0,
                slope_t_stat: 0.0,
                is_trending: false,
                outlier_indices: Vec::new(),
            };
        }
        // For zero nominal setpoints (e.g. `OHM0` 4W short or `0 V`), express deviations in
        // micro-units (`µV` / `µΩ`) so noise, drift, and outlier tests remain fully active.
        let errors_ppm: Vec<f64> = if nominal.abs() > 1e-15 {
            readings
                .iter()
                .map(|&r| ((r - nominal) / nominal.abs()) * 1e6)
                .collect()
        } else {
            readings.iter().map(|&r| (r - nominal) * 1e6).collect()
        };
        let nf = n as f64;
        let mean = readings.iter().sum::<f64>() / nf;
        let mean_ppm = errors_ppm.iter().sum::<f64>() / nf;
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
        let sem_ppm = if n >= 2 { stdev_ppm / nf.sqrt() } else { 0.0 };
        let coverage_k95 = if n >= 2 {
            student_t_crit_95((n - 1) as f64)
        } else {
            0.0
        };
        let expanded_u_k2_ppm = coverage_k95 * sem_ppm;

        // Student-t significance test on linear settling drift `e_i = a + b * i` (`df = n - 2`)
        let (slope_ppm_per_read, slope_t_stat, is_trending) = if n >= 4 {
            let x_mean = ((n - 1) as f64) * 0.5;
            let x_var: f64 = (0..n).map(|i| ((i as f64) - x_mean).powi(2)).sum();
            let slope = if x_var > 0.0 {
                (0..n)
                    .map(|i| ((i as f64) - x_mean) * (errors_ppm[i] - mean_ppm))
                    .sum::<f64>()
                    / x_var
            } else {
                0.0
            };
            let sse: f64 = (0..n)
                .map(|i| {
                    let pred = mean_ppm + slope * ((i as f64) - x_mean);
                    (errors_ppm[i] - pred).powi(2)
                })
                .sum();
            let s_res = (sse / ((n - 2) as f64)).sqrt();
            let se_slope = if x_var > 0.0 {
                s_res / x_var.sqrt()
            } else {
                0.0
            };
            let t_stat = if se_slope > 1e-15 {
                slope / se_slope
            } else if slope.abs() > 1e-12 {
                99.0_f64.copysign(slope)
            } else {
                0.0
            };
            let t_crit = student_t_crit_99((n - 2) as f64);
            let total_sweep = slope.abs() * ((n - 1) as f64);
            let trending = t_stat.abs() > t_crit && total_sweep > 1.5 * s_res.max(1e-9);
            (slope, t_stat, trending)
        } else {
            (0.0, 0.0, false)
        };

        // Unmasked Hampel / Modified-Z outlier detector (`3.5 * 1.4826 * MAD`) + leave-one-out
        // studentized fallback when quantized readings yield `MAD == 0` (`N >= 4`).
        let outlier_indices = if n >= 4 && stdev_ppm > 1e-12 {
            let mut sorted = errors_ppm.clone();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let med = if n % 2 == 1 {
                sorted[n / 2]
            } else {
                0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
            };
            let mut abs_devs: Vec<f64> = errors_ppm.iter().map(|&e| (e - med).abs()).collect();
            abs_devs.sort_by(|a, b| a.total_cmp(b));
            let mad = if n % 2 == 1 {
                abs_devs[n / 2]
            } else {
                0.5 * (abs_devs[n / 2 - 1] + abs_devs[n / 2])
            };
            let sigma_mad = 1.4826 * mad;
            errors_ppm
                .iter()
                .enumerate()
                .filter_map(|(i, &e)| {
                    if sigma_mad > 1e-12 {
                        ((e - med).abs() > 3.5 * sigma_mad).then_some(i)
                    } else {
                        // Leave-one-out mean & stdev when >=50% of burst readings are identical
                        let rem_n = (n - 1) as f64;
                        let rem_mean = (errors_ppm.iter().sum::<f64>() - e) / rem_n;
                        let rem_var = errors_ppm
                            .iter()
                            .enumerate()
                            .filter(|&(j, _)| j != i)
                            .map(|(_, &v)| (v - rem_mean).powi(2))
                            .sum::<f64>()
                            / ((n - 2).max(1) as f64);
                        let rem_sd = rem_var.sqrt().max(1e-9);
                        ((e - rem_mean).abs() > 5.0 * rem_sd && (e - rem_mean).abs() > 1e-6)
                            .then_some(i)
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let trimmed_mean_ppm = if outlier_indices.is_empty() || outlier_indices.len() >= n {
            mean_ppm
        } else {
            let kept: Vec<f64> = errors_ppm
                .iter()
                .enumerate()
                .filter(|(i, _)| !outlier_indices.contains(i))
                .map(|(_, &v)| v)
                .collect();
            kept.iter().sum::<f64>() / (kept.len() as f64)
        };

        Self {
            nominal,
            readings,
            errors_ppm,
            mean,
            mean_ppm,
            stdev_ppm,
            sem_ppm,
            coverage_k95,
            expanded_u_k2_ppm,
            trimmed_mean_ppm,
            slope_ppm_per_read,
            slope_t_stat,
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

/// Default TCP port for the embedded HTTP/JSON Web UI (`http://127.0.0.1:6380`).
pub const DEFAULT_WEB_PORT: u16 = 6380;
/// Factory-default Control Unlock PIN (`"901"`, with `"0901"` also accepted while at default).
pub const DEFAULT_WEB_PIN: &str = "901";

/// Optional embedded HTTP/JSON web-interface & PIN security configuration,
/// persisted inside `<app>.local.json` and portable `.config.json` bundles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebSecurityConfig {
    /// Automatically start the embedded web interface on launch.
    pub enabled: bool,
    /// Socket bind address (`"127.0.0.1:6380"` for localhost only, or `"0.0.0.0:6380"` for all interfaces).
    pub bind_addr: String,
    /// Per-config salt (`hex`) used when hashing the operator's control unlock PIN.
    pub pin_salt_hex: String,
    /// Salted `SHA-256` digest (`hex`) of the operator's control unlock PIN (`None` = no PIN set).
    pub pin_sha256_hex: Option<String>,
}

impl Default for WebSecurityConfig {
    fn default() -> Self {
        let mut cfg = Self {
            enabled: true,
            bind_addr: format!("127.0.0.1:{DEFAULT_WEB_PORT}"),
            pin_salt_hex: "63616c353730302d7765622d73616c74".to_string(),
            pin_sha256_hex: None,
        };
        cfg.pin_sha256_hex = Some(cfg.compute_digest(DEFAULT_WEB_PIN));
        cfg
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

    pub fn reset_default_pin(&mut self) {
        self.set_pin(DEFAULT_WEB_PIN);
    }

    pub fn is_using_default_pin(&self) -> bool {
        self.has_pin() && self.matches_exact(DEFAULT_WEB_PIN)
    }

    pub fn host_and_port(&self) -> (String, u16) {
        let trimmed = self.bind_addr.trim();
        if let Some((h, p_str)) = trimmed.rsplit_once(':') {
            if let Ok(port) = p_str.trim().parse::<u16>() {
                let host = h.trim();
                return (
                    if host.is_empty() {
                        "127.0.0.1".to_string()
                    } else {
                        host.to_string()
                    },
                    port,
                );
            }
        }
        (
            if trimmed.is_empty() {
                "127.0.0.1".to_string()
            } else {
                trimmed.to_string()
            },
            DEFAULT_WEB_PORT,
        )
    }

    pub fn set_host_and_port(&mut self, host: &str, port: u16) {
        let clean_host = host.trim();
        let h = if clean_host.is_empty() {
            "127.0.0.1"
        } else {
            clean_host
        };
        self.bind_addr = format!("{h}:{}", port.max(1));
    }

    pub fn is_all_interfaces(&self) -> bool {
        let (h, _) = self.host_and_port();
        matches!(h.as_str(), "0.0.0.0" | "::" | "[::]")
    }

    pub fn is_localhost(&self) -> bool {
        let (h, _) = self.host_and_port();
        h == "127.0.0.1" || h.eq_ignore_ascii_case("localhost") || h == "::1" || h == "[::1]"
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

    fn matches_exact(&self, candidate: &str) -> bool {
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

    pub fn verify_pin(&self, candidate: &str) -> bool {
        if !self.has_pin() {
            return true;
        }
        let trimmed = candidate.trim();
        if self.matches_exact(trimmed) {
            return true;
        }
        // Accept leading-zero 4-digit equivalent `"0901"` when PIN is `"901"`
        if trimmed == "0901" && self.matches_exact(DEFAULT_WEB_PIN) {
            return true;
        }
        false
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

#[cfg(test)]
mod burst_stats_tests {
    use super::*;

    #[test]
    fn sample_burst_stats_detects_single_outlier_at_n_le_8_without_masking() {
        // Under classical `|x - mean| > 2.5 * s`, Cauchy-Schwarz caps max Z at `(n-1)/sqrt(n) = 2.475`
        // for `n = 8`, masking every single-sample spike regardless of amplitude. Hampel/MAD catches it.
        let readings = vec![
            10.000_000_1,
            10.000_000_0,
            9.999_999_9,
            10.000_000_1,
            10.000_000_0,
            10.000_085_0, // +8.5 ppm single-reading glitch at N = 8
            10.000_000_0,
            9.999_999_9,
        ];
        let stats = SampleBurstStats::compute(10.0, readings);
        assert_eq!(stats.outlier_indices, vec![5]);
        assert!(stats.trimmed_mean_ppm.abs() < 0.02);
        assert!(stats.mean_ppm > 1.0);
    }

    #[test]
    fn sample_burst_stats_student_t_rejects_stationary_noise_and_flags_real_settling_ramp() {
        // Stationary alternating noise (`slope ≈ 0`) must NOT trigger `is_trending`
        let stationary = vec![
            10.000_001_0,
            9.999_999_0,
            10.000_000_8,
            9.999_999_2,
            10.000_001_1,
            9.999_998_9,
            10.000_000_9,
            9.999_999_1,
        ];
        let st = SampleBurstStats::compute(10.0, stationary);
        assert!(!st.is_trending);
        assert!(st.expanded_u_k2_ppm > st.sem_ppm * 2.2);

        // Monotonic thermal settling ramp (+0.25 ppm/read across 8 reads) MUST trigger `is_trending`
        let ramping: Vec<f64> = (0..8)
            .map(|i| 10.0 * (1.0 + (i as f64) * 0.25e-6))
            .collect();
        let tr = SampleBurstStats::compute(10.0, ramping);
        assert!(tr.is_trending);
        assert!((tr.slope_ppm_per_read - 0.25).abs() < 1e-4);

        // Zero-nominal 4W short (`0.0 Ohm`) still computes micro-unit stats cleanly
        let zero_short = vec![1.0e-7, 1.1e-7, 0.9e-7, 1.0e-7, 1.0e-7, 4.5e-6];
        let zs = SampleBurstStats::compute(0.0, zero_short);
        assert_eq!(zs.outlier_indices, vec![5]);
    }
}
