//! Service, self-test, Selfcal, Characterization Adjustment, and History Data Storage helpers
//! for the Datron / Wavetek Model 4950 Multifunction Transfer Standard.

use super::{Datron4950Driver, Datron4950Error};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Calibration unlock scope for the Datron / Wavetek 4950 `ENBCAL` command.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Datron4950CalScope {
    /// Internal Selfcal (`ENBCAL SELF[,<pass>]` -> `*CAL?`).
    SelfCal,
    /// External standard characterization (`ENBCAL EXTNL[,<pass>]` -> `CAL?`).
    External,
    /// Special characterization / history mode (`ENBCAL SPECIAL[,<pass>]`).
    Special,
}

impl Datron4950CalScope {
    pub const fn token(self) -> &'static str {
        match self {
            Self::SelfCal => "SELF",
            Self::External => "EXTNL",
            Self::Special => "SPECIAL",
        }
    }
}

/// Outcome of an IEEE-488.2 `*TST?` self-test on the Datron 4950.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron4950SelfTestResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

/// Outcome of a Datron 4950 calibration / characterization step (`*CAL?` or `CAL? <val>`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron4950CalStepResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

/// Single characterized function/range point stored in the Datron 4950 history archive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Datron4950CharPointRecord {
    pub function: String,
    pub range_label: String,
    pub setup_cmd: String,
    pub certified_ref: f64,
    pub freq_hz: f64,
    #[serde(default)]
    pub pre_reading: Option<f64>,
    #[serde(default)]
    pub drift_ppm: Option<f64>,
    pub passed: bool,
}

/// One timestamped Wavetek / Datron 4950 characterization adjustment history record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Datron4950HistoryEntry {
    pub timestamp_utc: DateTime<Utc>,
    pub serial_number: String,
    pub cal_due_date: String,
    pub operator_note: String,
    #[serde(default)]
    pub ambient_temp_c: Option<f64>,
    #[serde(default)]
    pub ambient_rh_pct: Option<f64>,
    pub selfcal_before: bool,
    pub selfcal_after: bool,
    pub points: Vec<Datron4950CharPointRecord>,
}

/// Persistent JSON archive of Wavetek / Datron 4950 characterization history records.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Datron4950HistoryArchive {
    pub schema_version: u32,
    pub entries: Vec<Datron4950HistoryEntry>,
}

impl Datron4950HistoryArchive {
    pub const SCHEMA_VERSION: u32 = 1;

    /// Standard path under the Pandora output directory (`<output_dir>/datron4950_history/history.json`).
    pub fn default_path(output_dir: &Path) -> PathBuf {
        output_dir.join("datron4950_history").join("history.json")
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self {
                schema_version: Self::SCHEMA_VERSION,
                entries: Vec::new(),
            });
        }
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("read 4950 history `{}`: {e}", path.display()))?;
        let mut parsed: Self = serde_json::from_str(&raw)
            .map_err(|e| format!("parse 4950 history `{}`: {e}", path.display()))?;
        if parsed.schema_version == 0 {
            parsed.schema_version = Self::SCHEMA_VERSION;
        }
        Ok(parsed)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create 4950 history dir `{}`: {e}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize 4950 history: {e}"))?;
        std::fs::write(path, json)
            .map_err(|e| format!("write 4950 history `{}`: {e}", path.display()))
    }

    pub fn append_and_save(path: &Path, entry: Datron4950HistoryEntry) -> Result<Self, String> {
        let mut archive = Self::load(path).unwrap_or(Self {
            schema_version: Self::SCHEMA_VERSION,
            entries: Vec::new(),
        });
        archive.schema_version = Self::SCHEMA_VERSION;
        archive.entries.push(entry);
        archive.save(path)?;
        Ok(archive)
    }
}

impl Datron4950Driver {
    /// Executes IEEE-488.2 self-test (`*TST?`) with MAV polling and drains any queued errors.
    pub fn run_self_test_cancellable(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Datron4950SelfTestResult, Datron4950Error> {
        let _ = self.link.write("*CLS", self.io_timeout);
        let _ = self.drain_errors();
        let max_wait = Duration::from_secs(600);
        let raw = if self.is_simulated_endpoint() {
            self.link.query("*TST?", Duration::from_secs(5))?
        } else {
            self.link.write("*TST?", self.io_timeout)?;
            let start = Instant::now();
            loop {
                if cancel.load(Ordering::SeqCst) {
                    let _ = self.link.clear();
                    return Err(Datron4950Error::Parse(
                        "Datron 4950 `*TST?` cancelled by operator".into(),
                    ));
                }
                if start.elapsed() >= max_wait {
                    return Err(Datron4950Error::Parse(
                        "Datron 4950 `*TST?` timed out after 600s".into(),
                    ));
                }
                match self.link.read_stb() {
                    Ok(stb) => {
                        if (stb & 0x10) != 0 {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    Err(_) => break,
                }
            }
            let remaining = max_wait
                .saturating_sub(start.elapsed())
                .max(Duration::from_secs(15));
            self.link.read_to_eoi(remaining)?
        };
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        Ok(Datron4950SelfTestResult {
            passed: code == 0 && errors.is_empty(),
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Executes IEEE-488.2 self-test (`*TST?`) and drains any queued errors.
    pub fn run_self_test(&mut self) -> Result<Datron4950SelfTestResult, Datron4950Error> {
        self.run_self_test_cancellable(&AtomicBool::new(false))
    }

    /// Queries whether internal Selfcal corrections are applied (`SELFCORR?`).
    pub fn query_selfcorr(&mut self) -> Result<bool, Datron4950Error> {
        let raw = self.link.query("SELFCORR?", self.io_timeout)?;
        let up = raw.trim().to_ascii_uppercase();
        let enabled = up == "1" || up.contains("ON");
        self.live_state.selfcorr_enabled = enabled;
        self.live_state.updated_at = Utc::now();
        Ok(enabled)
    }

    /// Enables or disables internal Selfcal corrections (`SELFCORR ON` / `SELFCORR OFF`).
    pub fn set_selfcorr(&mut self, enable: bool) -> Result<(), Datron4950Error> {
        let cmd = if enable {
            "SELFCORR ON"
        } else {
            "SELFCORR OFF"
        };
        self.link.write(cmd, self.io_timeout)?;
        self.live_state.selfcorr_enabled = enable;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Unlocks Datron / Wavetek 4950 calibration memory (`ENBCAL <SELF|EXTNL|SPECIAL>[,<pass>]`).
    pub fn enable_calibration(
        &mut self,
        scope: Datron4950CalScope,
        passnumber: &str,
    ) -> Result<(), Datron4950Error> {
        let pass = passnumber.trim();
        let cmd = if pass.is_empty() {
            format!("ENBCAL {}", scope.token())
        } else {
            if !pass.chars().all(|c| c.is_ascii_digit()) || pass.len() > 6 {
                return Err(Datron4950Error::InvalidParameter(
                    "Datron 4950 ENBCAL passnumber must be empty or 1-6 numeric digits (0..999999)"
                        .into(),
                ));
            }
            format!("ENBCAL {},{}", scope.token(), pass)
        };
        self.link.write(&cmd, self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron4950Error::Errors(errors));
        }
        Ok(())
    }

    /// Exits Datron 4950 calibration mode and optionally stamps an 8-character calibration date
    /// (`EXITCAL` or `EXITCAL "<date>"`).
    pub fn exit_calibration(&mut self, date_stamp: Option<&str>) -> Result<(), Datron4950Error> {
        let cmd = match date_stamp.map(str::trim).filter(|s| !s.is_empty()) {
            Some(stamp) => {
                let sanitized: String = stamp
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '.' | ' '))
                    .take(8)
                    .collect();
                if sanitized.is_empty() {
                    "EXITCAL".to_string()
                } else {
                    format!("EXITCAL \"{sanitized}\"")
                }
            }
            None => "EXITCAL".to_string(),
        };
        self.link.write(&cmd, self.io_timeout)?;
        Ok(())
    }

    /// Re-locks Datron 4950 calibration memory (`EXITCAL`).
    pub fn disable_calibration(&mut self) -> Result<(), Datron4950Error> {
        self.exit_calibration(None)
    }

    /// Queries the Datron 4950 external calibration due date string (`EXT_DUE?`).
    pub fn query_ext_due(&mut self) -> Result<String, Datron4950Error> {
        let raw = self.link.query("EXT_DUE?", self.io_timeout)?;
        Ok(raw.trim().trim_matches('"').to_string())
    }

    /// Executes Datron 4950 internal Selfcal (`*CAL?`) and drains any queued errors.
    pub fn run_selfcal(&mut self) -> Result<Datron4950CalStepResult, Datron4950Error> {
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(900))
        };
        let raw = self.link.query("*CAL?", tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron4950Error::Errors(errors));
            }
            return Err(Datron4950Error::Parse(format!(
                "Datron 4950 *CAL? returned non-zero status `{}`",
                raw.trim()
            )));
        }
        Ok(Datron4950CalStepResult {
            passed,
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Executes one Datron 4950 characterization calibration step (`<setup_cmd>` -> `CAL?` or `CAL? <val>`).
    pub fn run_characterization_point(
        &mut self,
        setup_cmd: &str,
        certified_value: Option<f64>,
    ) -> Result<Datron4950CalStepResult, Datron4950Error> {
        let cal_cmd = match certified_value {
            None => "CAL?".to_string(),
            Some(v) => {
                if !v.is_finite() || v.abs() > 2.0e9 {
                    return Err(Datron4950Error::InvalidParameter(format!(
                        "certified standard value `{v}` is outside valid Datron 4950 range"
                    )));
                }
                if v == 0.0 {
                    "CAL?".to_string()
                } else {
                    format!("CAL? {v:.9E}")
                }
            }
        };
        self.link.write(setup_cmd, self.io_timeout)?;
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(300))
        };
        let raw = self.link.query(&cal_cmd, tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron4950Error::Errors(errors));
            }
            return Err(Datron4950Error::Parse(format!(
                "Datron 4950 `{cal_cmd}` returned non-zero status `{}`",
                raw.trim()
            )));
        }
        Ok(Datron4950CalStepResult {
            passed,
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    #[test]
    fn datron4950_history_archive_append_and_roundtrip() {
        let tmp =
            std::env::temp_dir().join(format!("pandora_4950_hist_test_{}", std::process::id()));
        let path = Datron4950HistoryArchive::default_path(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);

        let entry = Datron4950HistoryEntry {
            timestamp_utc: Utc::now(),
            serial_number: "SN-4950-001".into(),
            cal_due_date: "122927".into(),
            operator_note: "Lab primary 10V / 10k characterization".into(),
            ambient_temp_c: Some(23.1),
            ambient_rh_pct: Some(44.5),
            selfcal_before: true,
            selfcal_after: true,
            points: vec![Datron4950CharPointRecord {
                function: "DCV".into(),
                range_label: "10 V".into(),
                setup_cmd: "DCV 10,RESL7,FAST_OFF,FILT_ON".into(),
                certified_ref: 10.000_002,
                freq_hz: 0.0,
                pre_reading: Some(10.000_005),
                drift_ppm: Some(0.30),
                passed: true,
            }],
        };

        let saved = Datron4950HistoryArchive::append_and_save(&path, entry.clone())
            .expect("append_and_save");
        assert_eq!(saved.entries.len(), 1);
        let loaded = Datron4950HistoryArchive::load(&path).expect("load");
        assert_eq!(loaded, saved);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
