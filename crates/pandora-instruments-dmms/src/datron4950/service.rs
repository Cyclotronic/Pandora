//! Service, self-test, Certified Calibration, 2W Lead Characterization, Frequency Calibration,
//! and History Data Storage helpers for the Datron / Wavetek Model 4950 Multifunction Transfer
//! Standard.
//!
//! Strictly implements the documented Wavetek 4950 IEEE-488.2 Section 5 command set:
//! - `ENBCAL CERTIFIED` (Certified calibration only; factory `ENBCAL BASE` is never emitted)
//! - `CERT_AMB DEG20C` / `CERT_AMB DEG23C` and `CERT_AMB?`
//! - `DATE "yyyy-mmm-dd hr:nn"` and `DATE?` / `DATE? CERTIFIED` / `DATE? BASE`
//! - `TEMP?` / `TEMP? CERTIFIED` / `TEMP? BASE`
//! - `LEAD_NO "<sn>"` + `CHSE? LEAD` (2-wire Ohms lead resistance characterization)
//! - `SHUNT_NO "<sn>"` (external 10 A shunt serial number registration)
//! - `CAL_FREQ?` / `CAL_FREQ? <hz>` (300 Hz ±10% frequency calibration)
//! - `CAL?` / `CAL? <value>` (per-range certified gain/flatness calibration; `*CAL?` is not implemented on 4950)
//! - `EXIT` / `EXIT DATE` (exit Certified Calibration mode and optionally stamp date & internal temp)
//! - `CORRECTN CERTIFIED` / `CORRECTN BASE` (outside calibration mode)

use super::{Datron4950Driver, Datron4950Error};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Measurement correction table selector for the Wavetek / Datron 4950 (`CORRECTN`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Datron4950CorrectionMode {
    /// Applies Certified calibration corrections (`CORRECTN CERTIFIED`).
    Certified,
    /// Applies invariant factory Baseline corrections (`CORRECTN BASE`) for loop-integrity checks.
    Base,
}

impl Datron4950CorrectionMode {
    pub const fn token(self) -> &'static str {
        match self {
            Self::Certified => "CERTIFIED",
            Self::Base => "BASE",
        }
    }
}

/// Nominal ambient temperature recorded during Wavetek 4950 Certified Calibration (`CERT_AMB`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Datron4950CertAmbient {
    /// 20 °C nominal laboratory ambient (`CERT_AMB DEG20C`).
    Deg20C,
    /// 23 °C nominal laboratory ambient (`CERT_AMB DEG23C`).
    Deg23C,
}

impl Datron4950CertAmbient {
    pub const fn token(self) -> &'static str {
        match self {
            Self::Deg20C => "DEG20C",
            Self::Deg23C => "DEG23C",
        }
    }

    pub const fn degrees_c(self) -> u8 {
        match self {
            Self::Deg20C => 20,
            Self::Deg23C => 23,
        }
    }
}

/// Outcome of an IEEE-488.2 `*TST?` confidence self-test on the Datron 4950.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron4950SelfTestResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

/// Outcome of a Datron 4950 calibration / characterization step (`CAL?`, `CAL_FREQ?`, `CHSE? LEAD`).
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

/// One timestamped Wavetek / Datron 4950 Certified Calibration & Characterization history record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Datron4950HistoryEntry {
    pub timestamp_utc: DateTime<Utc>,
    pub serial_number: String,
    #[serde(default)]
    pub cal_due_date: String,
    pub operator_note: String,
    #[serde(default)]
    pub ambient_temp_c: Option<f64>,
    #[serde(default)]
    pub ambient_rh_pct: Option<f64>,
    #[serde(default)]
    pub cert_ambient_c: Option<u8>,
    #[serde(default)]
    pub cert_date_before: Option<String>,
    #[serde(default)]
    pub cert_date_after: Option<String>,
    #[serde(default)]
    pub base_date: Option<String>,
    #[serde(default)]
    pub internal_temp_c: Option<f64>,
    #[serde(default)]
    pub temp_delta_cert_c: Option<f64>,
    #[serde(default)]
    pub temp_delta_base_c: Option<f64>,
    #[serde(default)]
    pub lead_serial: Option<String>,
    #[serde(default)]
    pub lead_characterized: bool,
    #[serde(default)]
    pub freq_calibrated_hz: Option<f64>,
    #[serde(default)]
    pub selfcal_before: bool,
    #[serde(default)]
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
    pub const SCHEMA_VERSION: u32 = 2;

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

    /// Exports all stored 4950 characterization history records to a flat CSV ledger.
    pub fn export_csv(&self, path: &Path) -> Result<usize, String> {
        use std::fmt::Write as _;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create 4950 CSV dir `{}`: {e}", parent.display()))?;
        }
        let mut out = String::from(
            "timestamp_utc,serial_number,cert_date_after,base_date,cert_ambient_c,internal_temp_c,temp_delta_cert_c,lead_serial,lead_characterized,freq_calibrated_hz,function,range_label,certified_ref,freq_hz,pre_reading,drift_ppm,passed,operator_note\n",
        );
        let mut rows = 0usize;
        for entry in &self.entries {
            let note_esc = entry.operator_note.replace('"', "\"\"");
            let cert_after = entry.cert_date_after.as_deref().unwrap_or("");
            let base_dt = entry.base_date.as_deref().unwrap_or("");
            let cert_amb = entry
                .cert_ambient_c
                .map(|v| v.to_string())
                .unwrap_or_default();
            let int_t = entry
                .internal_temp_c
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default();
            let d_cert = entry
                .temp_delta_cert_c
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default();
            let lead_sn = entry.lead_serial.as_deref().unwrap_or("");
            let freq_cal = entry
                .freq_calibrated_hz
                .map(|v| format!("{v:.4}"))
                .unwrap_or_default();

            if entry.points.is_empty() {
                let _ = writeln!(
                    out,
                    "{},{},{},{},{},{},{},{},{},{},,,,,,,\"{}\"",
                    entry.timestamp_utc.to_rfc3339(),
                    entry.serial_number,
                    cert_after,
                    base_dt,
                    cert_amb,
                    int_t,
                    d_cert,
                    lead_sn,
                    entry.lead_characterized,
                    freq_cal,
                    note_esc
                );
                rows += 1;
            } else {
                for pt in &entry.points {
                    let pre = pt
                        .pre_reading
                        .map(|v| format!("{v:.9E}"))
                        .unwrap_or_default();
                    let drift = pt.drift_ppm.map(|v| format!("{v:.4}")).unwrap_or_default();
                    let _ = writeln!(
                        out,
                        "{},{},{},{},{},{},{},{},{},{},{},{},{:.9E},{:.3},{},{},{},\"{}\"",
                        entry.timestamp_utc.to_rfc3339(),
                        entry.serial_number,
                        cert_after,
                        base_dt,
                        cert_amb,
                        int_t,
                        d_cert,
                        lead_sn,
                        entry.lead_characterized,
                        freq_cal,
                        pt.function,
                        pt.range_label,
                        pt.certified_ref,
                        pt.freq_hz,
                        pre,
                        drift,
                        pt.passed,
                        note_esc
                    );
                    rows += 1;
                }
            }
        }
        std::fs::write(path, out)
            .map_err(|e| format!("write 4950 history CSV `{}`: {e}", path.display()))?;
        Ok(rows)
    }
}

impl Datron4950Driver {
    /// Executes IEEE-488.2 confidence self-test (`*TST?`) with MAV polling and drains errors.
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

    /// Executes IEEE-488.2 confidence self-test (`*TST?`) and drains any queued errors.
    pub fn run_self_test(&mut self) -> Result<Datron4950SelfTestResult, Datron4950Error> {
        self.run_self_test_cancellable(&AtomicBool::new(false))
    }

    /// Selects Certified or Baseline measurement corrections (`CORRECTN CERTIFIED` / `CORRECTN BASE`).
    ///
    /// Must be called outside calibration mode (`CORRECTN` returns Error 1034/1035 in cal mode).
    pub fn set_correction_mode(
        &mut self,
        mode: Datron4950CorrectionMode,
    ) -> Result<(), Datron4950Error> {
        let cmd = format!("CORRECTN {}", mode.token());
        self.link.write(&cmd, self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron4950Error::Errors(errors));
        }
        self.live_state.selfcorr_enabled = mode == Datron4950CorrectionMode::Certified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Queries the recorded Certified Calibration ambient temperature (`CERT_AMB?` -> 20 or 23 °C).
    pub fn query_cert_ambient(&mut self) -> Result<u8, Datron4950Error> {
        let raw = self.link.query("CERT_AMB?", self.io_timeout)?;
        raw.trim().parse::<u8>().map_err(|_| {
            Datron4950Error::Parse(format!("invalid CERT_AMB? reply `{}`", raw.trim()))
        })
    }

    /// Records the nominal ambient temperature during Certified Calibration (`CERT_AMB DEG20C|DEG23C`).
    pub fn set_cert_ambient(
        &mut self,
        ambient: Datron4950CertAmbient,
    ) -> Result<(), Datron4950Error> {
        let cmd = format!("CERT_AMB {}", ambient.token());
        self.link.write(&cmd, self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron4950Error::Errors(errors));
        }
        Ok(())
    }

    /// Queries the Present (`None`), Certified (`Some(Certified)`), or Baseline (`Some(Base)`)
    /// calibration date (`DATE?`, `DATE? CERTIFIED`, `DATE? BASE`).
    pub fn query_date(
        &mut self,
        scope: Option<Datron4950CorrectionMode>,
    ) -> Result<String, Datron4950Error> {
        let cmd = match scope {
            None => "DATE?".to_string(),
            Some(m) => format!("DATE? {}", m.token()),
        };
        let raw = self.link.query(&cmd, self.io_timeout)?;
        Ok(raw.trim().trim_matches('"').to_string())
    }

    /// Sets the 4950 internal clock/calendar (`DATE "yyyy-mmm-dd hr:nn"`) while in Certified Cal mode.
    pub fn set_clock_date(&mut self, date_string: &str) -> Result<(), Datron4950Error> {
        let clean = date_string.trim().trim_matches('"');
        if clean.is_empty() {
            return Err(Datron4950Error::InvalidParameter(
                "DATE string cannot be empty (expected `yyyy-mmm-dd hr:nn`)".into(),
            ));
        }
        self.link
            .write(&format!("DATE \"{clean}\""), self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron4950Error::Errors(errors));
        }
        Ok(())
    }

    /// Queries internal temperature (`TEMP?`) or temperature difference since Certified/Baseline
    /// calibration (`TEMP? CERTIFIED`, `TEMP? BASE`) in °C.
    pub fn query_temp(
        &mut self,
        scope: Option<Datron4950CorrectionMode>,
    ) -> Result<f64, Datron4950Error> {
        let cmd = match scope {
            None => "TEMP?".to_string(),
            Some(m) => format!("TEMP? {}", m.token()),
        };
        let raw = self.link.query(&cmd, self.io_timeout)?;
        raw.trim()
            .parse::<f64>()
            .map_err(|_| Datron4950Error::Parse(format!("invalid `{cmd}` reply `{}`", raw.trim())))
    }

    /// Unlocks Wavetek / Datron 4950 Certified Calibration mode (`ENBCAL CERTIFIED`).
    ///
    /// Requires the rear-panel `CALIBRATION` switch set to `ENABLE`. Automatically clears Input
    /// Zero stores on the instrument. Factory `ENBCAL BASE` is intentionally never exposed.
    pub fn enable_certified_calibration(&mut self) -> Result<(), Datron4950Error> {
        self.link.write("ENBCAL CERTIFIED", self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron4950Error::Errors(errors));
        }
        Ok(())
    }

    /// Exits Wavetek / Datron 4950 Certified Calibration mode (`EXIT` or `EXIT DATE`).
    ///
    /// When `annotate_date` is true, sends `EXIT DATE`, which stamps the Certified calibration
    /// store with the current internal calendar date and internal sensor temperature.
    pub fn exit_calibration(&mut self, annotate_date: bool) -> Result<(), Datron4950Error> {
        let cmd = if annotate_date { "EXIT DATE" } else { "EXIT" };
        self.link.write(cmd, self.io_timeout)?;
        Ok(())
    }

    /// Re-locks Datron 4950 calibration mode without updating the date stamp (`EXIT`).
    pub fn disable_calibration(&mut self) -> Result<(), Datron4950Error> {
        self.exit_calibration(false)
    }

    /// Registers the 2-wire Ohms input lead serial number (`LEAD_NO "<sn>"`).
    pub fn set_lead_serial(&mut self, serial: &str) -> Result<(), Datron4950Error> {
        let clean: String = serial
            .trim()
            .trim_matches('"')
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
            .take(16)
            .collect();
        if clean.is_empty() {
            return Err(Datron4950Error::InvalidParameter(
                "LEAD_NO serial number cannot be empty".into(),
            ));
        }
        self.link
            .write(&format!("LEAD_NO \"{clean}\""), self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron4950Error::Errors(errors));
        }
        Ok(())
    }

    /// Characterizes the nominated 2-wire Ohms lead resistance (`CHSE? LEAD`) while in
    /// `ENBCAL CERTIFIED` mode with 2-wire Ohms selected and the input lead shorted.
    pub fn characterize_2w_lead(&mut self) -> Result<Datron4950CalStepResult, Datron4950Error> {
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(180))
        };
        let raw = self.link.query("CHSE? LEAD", tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron4950Error::Errors(errors));
            }
            return Err(Datron4950Error::Parse(format!(
                "Datron 4950 `CHSE? LEAD` returned non-zero status `{}`",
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

    /// Registers the companion Model 4953 external 10 A shunt serial number (`SHUNT_NO "<sn>"`).
    pub fn set_shunt_serial(&mut self, serial: &str) -> Result<(), Datron4950Error> {
        let clean: String = serial
            .trim()
            .trim_matches('"')
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
            .take(16)
            .collect();
        if clean.is_empty() {
            return Err(Datron4950Error::InvalidParameter(
                "SHUNT_NO serial number cannot be empty".into(),
            ));
        }
        self.link
            .write(&format!("SHUNT_NO \"{clean}\""), self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron4950Error::Errors(errors));
        }
        Ok(())
    }

    /// Triggers Wavetek 4950 frequency calibration (`CAL_FREQ?` or `CAL_FREQ? <hz>`, nominal
    /// 300 Hz ±10% at 1 V or 10 V AC) while in `ENBCAL CERTIFIED`.
    pub fn run_freq_calibration(
        &mut self,
        target_hz: Option<f64>,
    ) -> Result<Datron4950CalStepResult, Datron4950Error> {
        let cmd = match target_hz {
            None => "CAL_FREQ?".to_string(),
            Some(hz) => {
                if !hz.is_finite() || !(270.0..=330.0).contains(&hz) {
                    return Err(Datron4950Error::InvalidParameter(format!(
                        "Datron 4950 CAL_FREQ? target `{hz}` Hz must be within 270..=330 Hz (300 Hz ±10%)"
                    )));
                }
                format!("CAL_FREQ? {hz:.6}")
            }
        };
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(180))
        };
        let raw = self.link.query(&cmd, tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron4950Error::Errors(errors));
            }
            return Err(Datron4950Error::Parse(format!(
                "Datron 4950 `{cmd}` returned non-zero status `{}`",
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

    /// Executes one Datron 4950 Certified Calibration point (`<setup_cmd>` -> `CAL?` or `CAL? <val>`).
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
                    format!("CAL? {v:.7E}")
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
    use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};

    #[test]
    fn datron4950_history_archive_append_roundtrip_and_csv_export() {
        let tmp =
            std::env::temp_dir().join(format!("pandora_4950_hist_test_{}", std::process::id()));
        let path = Datron4950HistoryArchive::default_path(&tmp);
        let csv_path = tmp.join("datron4950_history.csv");
        let _ = std::fs::remove_dir_all(&tmp);

        let entry = Datron4950HistoryEntry {
            timestamp_utc: Utc::now(),
            serial_number: "SN-4950-001".into(),
            cal_due_date: "2027-DEC-29".into(),
            operator_note: "Lab primary 10V / 10k characterization".into(),
            ambient_temp_c: Some(23.1),
            ambient_rh_pct: Some(44.5),
            cert_ambient_c: Some(23),
            cert_date_before: Some("2026-DEC-15".into()),
            cert_date_after: Some("2027-JAN-02".into()),
            base_date: Some("1994-MAR-10".into()),
            internal_temp_c: Some(23.1),
            temp_delta_cert_c: Some(0.1),
            temp_delta_base_c: Some(-0.4),
            lead_serial: Some("LEAD-001".into()),
            lead_characterized: true,
            freq_calibrated_hz: Some(300.0),
            selfcal_before: false,
            selfcal_after: false,
            points: vec![Datron4950CharPointRecord {
                function: "DCV".into(),
                range_label: "10 V".into(),
                setup_cmd: "DCV 10,PCENT_100,LCL_GUARD".into(),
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

        let rows = loaded.export_csv(&csv_path).expect("export_csv");
        assert_eq!(rows, 1);
        let csv_text = std::fs::read_to_string(&csv_path).expect("read csv");
        assert!(csv_text.contains("SN-4950-001"));
        assert!(csv_text.contains("2027-JAN-02"));
        assert!(csv_text.contains("LEAD-001"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn datron4950_oem_certified_calibration_sequence_passes_gate_and_sim() {
        let hub = TransportHub::new();
        let sess = hub
            .open_session(
                "Datron 4950",
                EndpointConfig::Simulated {
                    profile: "datron4950".to_string(),
                    pad: 18,
                },
                WriteGateMode::MeterDatron4950CalUnlocked,
            )
            .expect("open sim 4950");
        let mut drv = Datron4950Driver::new(sess);
        assert_eq!(
            drv.query_date(Some(Datron4950CorrectionMode::Base))
                .expect("DATE? BASE"),
            "1994-MAR-10"
        );
        drv.enable_certified_calibration()
            .expect("ENBCAL CERTIFIED");
        drv.set_cert_ambient(Datron4950CertAmbient::Deg23C)
            .expect("CERT_AMB DEG23C");
        drv.set_clock_date("2027-JAN-02 12:00").expect("DATE");
        drv.set_lead_serial("L4950-A").expect("LEAD_NO");
        assert!(drv.characterize_2w_lead().expect("CHSE? LEAD").passed);
        assert!(
            drv.run_freq_calibration(Some(300.0))
                .expect("CAL_FREQ?")
                .passed
        );
        assert!(
            drv.run_characterization_point("DCV 10,PCENT_100,LCL_GUARD", Some(10.000_001))
                .expect("CAL?")
                .passed
        );
        drv.exit_calibration(true).expect("EXIT DATE");
        drv.set_correction_mode(Datron4950CorrectionMode::Certified)
            .expect("CORRECTN CERTIFIED");
        assert_eq!(drv.query_cert_ambient().expect("CERT_AMB?"), 23);
        assert!((drv.query_temp(None).expect("TEMP?") - 23.1).abs() < 0.01);
    }
}
