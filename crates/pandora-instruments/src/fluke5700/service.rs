//! Fluke 5700A / 5720A / 5730A diagnostics, calibration check, range calibration and protected writes.

use super::{
    clean_cal_rpt_text, parse_calcheck_shifts, parse_fluke_cal_report, parse_state_reply,
    Fluke5700Driver, FlukeCalReportKind, FlukeError,
};
use crate::units::parse_out;
use crate::CalibratorModel;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlukeDiagScope {
    /// Full calibrator self-test (`*TST?` + `DIAG D5700` or `DIAG ALL` when 5725A is attached).
    FullMainframe { include_5725a: bool },
    /// Fluke 5725A Amplifier High-Voltage Diagnostics (`DIAG DV5725`).
    Amp5725Voltage,
    /// Fluke 5725A Amplifier High-Current Diagnostics (`DIAG DI5725`).
    Amp5725Current,
}

impl FlukeDiagScope {
    pub const fn diag_scpi_cmd(self) -> &'static str {
        match self {
            Self::FullMainframe {
                include_5725a: true,
            } => "DIAG ALL",
            Self::FullMainframe {
                include_5725a: false,
            } => "DIAG D5700",
            Self::Amp5725Voltage => "DIAG DV5725",
            Self::Amp5725Current => "DIAG DI5725",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::FullMainframe {
                include_5725a: true,
            } => "Analog & 5725A Module Self-Diagnostics (DIAG ALL)",
            Self::FullMainframe {
                include_5725a: false,
            } => "Analog Module Self-Diagnostics (DIAG D5700)",
            Self::Amp5725Voltage => "Fluke 5725A High-Voltage Diagnostics (DIAG DV5725)",
            Self::Amp5725Current => "Fluke 5725A High-Current Diagnostics (DIAG DI5725)",
        }
    }

    pub const fn estimated_total_secs(self) -> u64 {
        match self {
            Self::FullMainframe {
                include_5725a: true,
            } => 1200,
            Self::FullMainframe {
                include_5725a: false,
            } => 720,
            Self::Amp5725Voltage | Self::Amp5725Current => 420,
        }
    }

    pub const fn runs_digital_tst(self) -> bool {
        matches!(self, Self::FullMainframe { .. })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CalCheckShiftEntry {
    pub constant_or_range: String,
    pub shift_ppm_or_val: f64,
    #[serde(default)]
    pub zero_shift_text: String,
    #[serde(default)]
    pub abs_shift_text: String,
    #[serde(default)]
    pub shift_display: String,
    #[serde(default)]
    pub spec_text: String,
    #[serde(default)]
    pub pct_of_spec: Option<f64>,
    pub raw_line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalCheckExecution {
    pub captured_at_utc: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub cal_date: String,
    pub zero_date: String,
    pub cal_days: u32,
    pub cal_temp_c: f64,
    pub raw_report: String,
    pub shifts: Vec<CalCheckShiftEntry>,
    pub faults: Vec<(u16, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalCheckHistoryRow {
    pub captured_at_utc: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub cal_date: String,
    pub zero_date: String,
    pub cal_days: u32,
    pub cal_temp_c: f64,
    pub constant_or_range: String,
    pub shift_ppm_or_val: f64,
    pub fault_count: usize,
}

fn csv_escape_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn csv_split_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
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
        } else if c == ',' {
            fields.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    fields.push(cur.trim().to_string());
    fields
}

fn sanitize_filename_token(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Writes `<model>_<serial>_cal_rpt_<kind>_<stamp>.txt` containing the verbatim instrument report.
pub fn save_cal_report_text(
    dir: &Path,
    kind_tag: &str,
    exec: &CalCheckExecution,
) -> std::io::Result<PathBuf> {
    if !dir.as_os_str().is_empty() && !dir.exists() {
        std::fs::create_dir_all(dir)?;
    }
    let model_tok = sanitize_filename_token(&exec.model);
    let serial_tok = sanitize_filename_token(&exec.serial);
    let kind_clean = sanitize_filename_token(kind_tag);
    let stamp = Utc::now().format("%Y%m%d_%H%M%SZ");
    let path = dir.join(format!(
        "{model_tok}_{serial_tok}_cal_rpt_{kind_clean}_{stamp}.txt"
    ));
    let mut f = File::create(&path)?;
    writeln!(
        f,
        "# Captured UTC: {}\n# Instrument: {} SN {} (FW {})\n# CAL_DATE? CAL: {} | CAL_DATE? ZERO: {} | CAL_DAYS? CAL: {} | CAL_TEMP? CAL: {:.2} C\n",
        exec.captured_at_utc,
        exec.model,
        exec.serial,
        exec.firmware,
        exec.cal_date,
        exec.zero_date,
        exec.cal_days,
        exec.cal_temp_c
    )?;
    writeln!(f, "{}", exec.raw_report)?;
    f.flush()?;
    Ok(path)
}

fn append_cal_history_csv_with_suffix(
    dir: &Path,
    exec: &CalCheckExecution,
    suffix: &str,
) -> std::io::Result<PathBuf> {
    if !dir.as_os_str().is_empty() && !dir.exists() {
        std::fs::create_dir_all(dir)?;
    }
    let model_tok = sanitize_filename_token(&exec.model);
    let serial_tok = sanitize_filename_token(&exec.serial);
    let path = dir.join(format!("{model_tok}_{serial_tok}_{suffix}.csv"));
    let write_header = !path.exists()
        || std::fs::metadata(&path)
            .map(|m| m.len() == 0)
            .unwrap_or(true);

    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    let mut w = BufWriter::new(file);
    if write_header {
        writeln!(
            w,
            "captured_at_utc,model,serial,firmware,cal_date,zero_date,cal_days,cal_temp_c,constant_or_range,shift_ppm_or_val,fault_count"
        )?;
    }
    if exec.shifts.is_empty() {
        writeln!(
            w,
            "{},{},{},{},{},{},{},{:.2},SUMMARY,NO_SHIFTS,{}",
            csv_escape_field(&exec.captured_at_utc),
            csv_escape_field(&exec.model),
            csv_escape_field(&exec.serial),
            csv_escape_field(&exec.firmware),
            csv_escape_field(&exec.cal_date),
            csv_escape_field(&exec.zero_date),
            exec.cal_days,
            exec.cal_temp_c,
            exec.faults.len(),
        )?;
    } else {
        for s in &exec.shifts {
            writeln!(
                w,
                "{},{},{},{},{},{},{},{:.2},{},{:.6},{}",
                csv_escape_field(&exec.captured_at_utc),
                csv_escape_field(&exec.model),
                csv_escape_field(&exec.serial),
                csv_escape_field(&exec.firmware),
                csv_escape_field(&exec.cal_date),
                csv_escape_field(&exec.zero_date),
                exec.cal_days,
                exec.cal_temp_c,
                csv_escape_field(&s.constant_or_range),
                s.shift_ppm_or_val,
                exec.faults.len(),
            )?;
        }
    }
    w.flush()?;
    Ok(path)
}

/// Writes or appends `<model>_<serial>_calcheck_history.csv` in `dir`.
pub fn append_calcheck_csv(dir: &Path, exec: &CalCheckExecution) -> std::io::Result<PathBuf> {
    append_cal_history_csv_with_suffix(dir, exec, "calcheck_history")
}

/// Writes or appends `<model>_<serial>_cal_shifts_history.csv` in `dir` for `CAL_RPT? CAL` reports.
pub fn append_cal_shifts_csv(dir: &Path, exec: &CalCheckExecution) -> std::io::Result<PathBuf> {
    append_cal_history_csv_with_suffix(dir, exec, "cal_shifts_history")
}

/// Builds a [`CalCheckExecution`] and detected [`FlukeCalReportKind`] from a saved `CAL_RPT? CAL`
/// or `CAL_RPT? CHECK` ASCII report file (with or without Pandora `#` export headers).
pub fn build_calcheck_execution_from_text(
    raw_text: &str,
) -> (CalCheckExecution, FlukeCalReportKind) {
    let cleaned = clean_cal_rpt_text(raw_text);
    let parsed = parse_fluke_cal_report(&cleaned);
    let shifts = parsed
        .shifts
        .iter()
        .map(|row| CalCheckShiftEntry {
            constant_or_range: row.constant_or_range.clone(),
            shift_ppm_or_val: row.shift_ppm,
            zero_shift_text: row.zero_shift_text.clone(),
            abs_shift_text: row.abs_shift_text.clone(),
            shift_display: row.shift_display.clone(),
            spec_text: row.spec_text.clone(),
            pct_of_spec: row.pct_of_spec,
            raw_line: row.raw_line.clone(),
        })
        .collect();
    let captured_at_utc = if parsed.captured_at_utc.is_empty() {
        Utc::now().to_rfc3339()
    } else {
        parsed.captured_at_utc.clone()
    };
    let model = if parsed.model.is_empty() {
        "Fluke5720A".to_string()
    } else {
        parsed.model.clone()
    };
    let serial = if parsed.serial.is_empty() {
        "UNKNOWN".to_string()
    } else {
        parsed.serial.clone()
    };
    let exec = CalCheckExecution {
        captured_at_utc,
        model,
        serial,
        firmware: parsed.firmware,
        cal_date: parsed.main_cal_date,
        zero_date: parsed.zero_date,
        cal_days: parsed.cal_days.unwrap_or(0),
        cal_temp_c: parsed.main_cal_temp_c.unwrap_or(f64::NAN),
        raw_report: cleaned,
        shifts,
        faults: Vec::new(),
    };
    (exec, parsed.kind)
}

/// Loads historical rows from a `<model>_<serial>_calcheck_history.csv` file.
pub fn load_calcheck_csv(path: &Path) -> std::io::Result<Vec<CalCheckHistoryRow>> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for (idx, line_res) in reader.lines().enumerate() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if idx == 0 && trimmed.starts_with("captured_at_utc,") {
            continue;
        }
        let cols = csv_split_row(trimmed);
        if cols.len() < 10 {
            continue;
        }
        out.push(CalCheckHistoryRow {
            captured_at_utc: cols[0].clone(),
            model: cols[1].clone(),
            serial: cols[2].clone(),
            firmware: cols[3].clone(),
            cal_date: cols[4].clone(),
            zero_date: cols[5].clone(),
            cal_days: cols[6].parse::<u32>().unwrap_or(0),
            cal_temp_c: cols[7].parse::<f64>().unwrap_or(f64::NAN),
            constant_or_range: cols[8].clone(),
            shift_ppm_or_val: cols[9].parse::<f64>().unwrap_or(0.0),
            fault_count: cols
                .get(10)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0),
        });
    }
    Ok(out)
}

impl Fluke5700Driver {
    /// Drains the 5700/5720/5730A 16-slot FIFO fault queue (`FAULT?` until `0`) using `post_switch_timeout()`
    /// so slow internal relay/guard-crossing transitions after `OUT`, `OPER; *WAI`, or `CAL_RNG` never
    /// trip a premature 2-second VXI-11 read timeout.
    pub fn execute_cal_check_monitored<S, P>(
        &mut self,
        has_5725a: bool,
        mut should_abort: S,
        mut on_progress: P,
    ) -> Result<CalCheckExecution, FlukeError>
    where
        S: FnMut() -> bool,
        P: FnMut(u64, u64),
    {
        self.standby()?;
        if self.live_state.is_none() {
            let _ = self.identify();
        }
        // Auto-detect attached 5725A amplifier via *IDN? / *OPT? even if the caller's
        // current_post setting is Normal (5720A + 5725A CalCheck takes longer than 3600 s).
        if !has_5725a && !self.live_state.as_ref().is_some_and(|st| st.boost_5725a) {
            let _ = self.query_options();
        }
        let effective_5725a =
            has_5725a || self.live_state.as_ref().is_some_and(|st| st.boost_5725a);
        let max_secs: u64 = if effective_5725a { 4600 } else { 3600 };
        let is_sim = self.is_simulated_endpoint();
        let poll_interval = if is_sim {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(1000)
        };

        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();

        // Save prior DIAGFLT posture and arm DIAGFLT CONT so CalCheck continues past any
        // fault instead of halting/aborting on the first fault.
        let saved_diagflt = self
            .sess_mut()?
            .query("DIAGFLT?", t)
            .ok()
            .map(|s| s.trim().trim_matches('"').trim().to_ascii_uppercase())
            .filter(|s| matches!(s.as_str(), "HALT" | "ABORT" | "CONT"))
            .unwrap_or_else(|| "ABORT".to_string());
        let _ = self.sess_mut()?.write("DIAGFLT CONT", t);

        let mut all_faults: Vec<(u16, String)> = Vec::new();
        let poll_res: Result<(), FlukeError> = (|| {
            self.sess_mut()?.write("*CLS", t)?;
            self.sess_mut()?.write("*ESE 1", t)?;
            self.sess_mut()?.write("CAL_CHK; *OPC", t)?;

            let start = std::time::Instant::now();
            let mut auto_continues: usize = 0;
            loop {
                if should_abort() {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Cancelled);
                }

                let elapsed = start.elapsed().as_secs();
                if elapsed > max_secs {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Transport(
                        pandora_transport::TransportError::Timeout(Duration::from_secs(max_secs)),
                    ));
                }
                on_progress(elapsed, max_secs);

                // Out-of-band IEEE-488.1 Serial Poll (`SPOLL`): never interrupts `CAL_CHK`.
                // Match the session's read/write timeout (clamped to remaining budget) instead of
                // a short fixed 15 s STB cap, and retry transient non-desync gateway IoTimeouts
                // without asserting a shared-bus clear/IFC so sibling Pandora instances on the
                // same VXI-11 gateway remain undisturbed.
                let remaining = Duration::from_secs(max_secs.saturating_sub(elapsed).max(1));
                let stb_tmo = self.io_timeout.max(t).min(remaining);
                let stb = match self.sess_mut()?.read_stb_with_timeout(stb_tmo) {
                    Ok(v) => v,
                    Err(pandora_transport::TransportError::Timeout(_))
                        if start.elapsed().as_secs() < max_secs
                            && !self.sess_mut().map_or(true, |s| s.is_desync_suspected()) =>
                    {
                        std::thread::sleep(poll_interval);
                        continue;
                    }
                    Err(e) => {
                        let _ = self.sess_mut()?.clear();
                        return Err(FlukeError::Transport(e));
                    }
                };
                if (stb & 0x20) != 0 {
                    let _ = self.sess_mut()?.query("*ESR?", t);
                    break;
                }
                if (stb & 0x08) != 0 {
                    let step_faults = match self.drain_faults() {
                        Ok(f) => f,
                        Err(FlukeError::Transport(e)) => {
                            let _ = self.sess_mut()?.clear();
                            return Err(FlukeError::Transport(e));
                        }
                        Err(e) => return Err(e),
                    };
                    all_faults.extend(step_faults);
                    // If the calibrator paused on a fault despite DIAGFLT CONT, resume automatically.
                    if let Ok(state_raw) = self.sess_mut()?.query("STATE?", t_sw) {
                        let (gross, _substate) = parse_state_reply(&state_raw);
                        if gross == 2 {
                            if auto_continues < 64 {
                                auto_continues += 1;
                                self.sess_mut()?.write("*CLS", t)?;
                                self.sess_mut()?.write("*ESE 1", t)?;
                                self.sess_mut()?.write("DIAG CONT; *OPC", t)?;
                            } else {
                                let _ = self.sess_mut()?.clear();
                                break;
                            }
                        }
                    }
                }
                std::thread::sleep(poll_interval);
            }
            Ok(())
        })();

        // Always restore the prior DIAGFLT posture on every exit path.
        if let Ok(s) = self.sess_mut() {
            let _ = s.write(&format!("DIAGFLT {saved_diagflt}"), t);
        }
        poll_res?;

        if let Ok(trailing) = self.drain_faults() {
            all_faults.extend(trailing);
        }

        let cal_date = self
            .sess_mut()?
            .query("CAL_DATE? CAL", t)?
            .trim()
            .trim_matches('"')
            .to_string();
        let zero_date = self
            .sess_mut()?
            .query("CAL_DATE? ZERO", t)?
            .trim()
            .trim_matches('"')
            .to_string();
        let cal_days = self
            .sess_mut()?
            .query("CAL_DAYS? CAL", t)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let cal_temp_c = self
            .sess_mut()?
            .query("CAL_TEMP? CAL", t)
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(f64::NAN);

        let rpt_check = self
            .sess_mut()?
            .query("CAL_RPT? CHECK", t_sw.max(Duration::from_secs(60)))?;
        if let Ok(extra_faults) = self.drain_faults() {
            all_faults.extend(extra_faults);
        }

        let cleaned_report = clean_cal_rpt_text(&rpt_check);
        let shifts = parse_calcheck_shifts(&cleaned_report);

        let (model_str, serial, firmware) = match self.live_state.as_ref() {
            Some(st) => (
                format!("{:?}", st.model),
                st.serial.clone(),
                st.firmware.clone(),
            ),
            None => (
                "Fluke5720A".to_string(),
                "UNKNOWN".to_string(),
                String::new(),
            ),
        };

        Ok(CalCheckExecution {
            captured_at_utc: Utc::now().to_rfc3339(),
            model: model_str,
            serial,
            firmware,
            cal_date,
            zero_date,
            cal_days,
            cal_temp_c,
            raw_report: cleaned_report,
            shifts,
            faults: all_faults,
        })
    }

    /// Reads the stored `CAL_RPT? CHECK` (last CalCheck report) or `CAL_RPT? CAL` (last external
    /// artifact adjustment report) directly from the calibrator without running `CAL_CHK`.
    pub fn read_stored_cal_report(
        &mut self,
        check_set: bool,
    ) -> Result<CalCheckExecution, FlukeError> {
        if self.live_state.is_none() {
            let _ = self.identify();
        }
        let t = self.cmd_timeout();
        let rpt_timeout = self.post_switch_timeout().max(Duration::from_secs(60));
        let cmd = if check_set {
            "CAL_RPT? CHECK"
        } else {
            "CAL_RPT? CAL"
        };

        let cal_date = self
            .sess_mut()?
            .query("CAL_DATE? CAL", t)
            .unwrap_or_default()
            .trim()
            .trim_matches('"')
            .to_string();
        let zero_date = self
            .sess_mut()?
            .query("CAL_DATE? ZERO", t)
            .unwrap_or_default()
            .trim()
            .trim_matches('"')
            .to_string();
        let cal_days = self
            .sess_mut()?
            .query("CAL_DAYS? CAL", t)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let cal_temp_c = self
            .sess_mut()?
            .query("CAL_TEMP? CAL", t)
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(f64::NAN);

        let raw_rpt = self.sess_mut()?.query(cmd, rpt_timeout)?;
        let cleaned_report = clean_cal_rpt_text(&raw_rpt);
        let faults = self.drain_faults().unwrap_or_default();
        let shifts = parse_calcheck_shifts(&cleaned_report);

        let (model_str, serial, firmware) = match self.live_state.as_ref() {
            Some(st) => (
                format!("{:?}", st.model),
                st.serial.clone(),
                st.firmware.clone(),
            ),
            None => (
                "Fluke5720A".to_string(),
                "UNKNOWN".to_string(),
                String::new(),
            ),
        };

        Ok(CalCheckExecution {
            captured_at_utc: Utc::now().to_rfc3339(),
            model: model_str,
            serial,
            firmware,
            cal_date,
            zero_date,
            cal_days,
            cal_temp_c,
            raw_report: cleaned_report,
            shifts,
            faults,
        })
    }

    /// Executes routine `CAL_ZERO` internal zero calibration in `STBY` (~2.5–4 min, no rear
    /// `CALIBRATION` switch or password required per Series II Operators Manual p. 5-25),
    /// polling IEEE-488.1 `SPOLL` `ESB` (`0x20`) with live countdown callbacks and capturing
    /// post-zero dates, health metadata, and shift summary.
    pub fn execute_cal_zero_monitored<S, P>(
        &mut self,
        ambient_temp_c: Option<f64>,
        has_5725a: bool,
        mut should_abort: S,
        mut on_progress: P,
    ) -> Result<CalCheckExecution, FlukeError>
    where
        S: FnMut() -> bool,
        P: FnMut(u64, u64),
    {
        self.standby()?;
        if self.live_state.is_none() {
            let _ = self.identify();
        }
        let est_secs: u64 = if has_5725a { 280 } else { 250 };
        let max_secs: u64 = 420;
        let is_sim = self.is_simulated_endpoint();
        let poll_interval = if is_sim {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(1000)
        };

        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        if let Some(tc) = ambient_temp_c.filter(|v| v.is_finite() && (15.0..=35.0).contains(v)) {
            let _ = self.set_cal_temp(tc);
        }
        self.sess_mut()?.write("*CLS", t)?;
        self.sess_mut()?.write("*ESE 1", t)?;
        self.sess_mut()?.write("CAL_ZERO; *OPC", t_sw)?;

        let start = std::time::Instant::now();
        loop {
            if should_abort() {
                let _ = self.sess_mut()?.clear();
                let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
                return Err(FlukeError::Cancelled);
            }
            let elapsed = start.elapsed().as_secs();
            if elapsed > max_secs {
                let _ = self.sess_mut()?.clear();
                let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
                return Err(FlukeError::Transport(
                    pandora_transport::TransportError::Timeout(Duration::from_secs(max_secs)),
                ));
            }
            on_progress(elapsed, est_secs);

            let remaining = Duration::from_secs(max_secs.saturating_sub(elapsed).max(1));
            let stb_tmo = self.io_timeout.max(t).min(remaining);
            let stb = match self.sess_mut()?.read_stb_with_timeout(stb_tmo) {
                Ok(v) => v,
                Err(pandora_transport::TransportError::Timeout(_))
                    if start.elapsed().as_secs() < max_secs
                        && !self.sess_mut().map_or(true, |s| s.is_desync_suspected()) =>
                {
                    std::thread::sleep(poll_interval);
                    continue;
                }
                Err(e) => {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Transport(e));
                }
            };
            if (stb & 0x20) != 0 {
                break;
            }
            std::thread::sleep(poll_interval);
        }

        let _ = self.sess_mut()?.query("*ESR?", t);
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        let meta = self.snapshot_metadata()?;
        let cal_days = self
            .sess_mut()?
            .query("CAL_DAYS? CAL", t)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let zero_days = self
            .sess_mut()?
            .query("CAL_DAYS? ZERO", t)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);

        let (model_str, serial, firmware) = match self.live_state.as_ref() {
            Some(st) => (
                format!("{:?}", st.model),
                st.serial.clone(),
                st.firmware.clone(),
            ),
            None => (
                "Fluke5720A".to_string(),
                "UNKNOWN".to_string(),
                String::new(),
            ),
        };
        let raw_report = format!(
            "CAL_ZERO INTERNAL ZERO ADJUSTMENT COMPLETED\nInstrument: {model_str} SN {serial} (FW {firmware})\nCAL_DATE? ZERO: {} ({zero_days} days elapsed)\nCAL_DATE? CAL:  {} ({cal_days} days elapsed)\nCAL_TEMP? CAL:  {}\nCAL_INTV?:      {} days ({})\nISR?:           0x{:04X} (STBY={})",
            meta.cal_date_zero.trim_matches('"'),
            meta.cal_date_cal.trim_matches('"'),
            meta.cal_temp_cal_c
                .map(|v| format!("{v:.2} C"))
                .unwrap_or_else(|| "N/A".to_string()),
            meta.cal_interval_days,
            meta.cal_confidence,
            meta.isr,
            !meta.operate
        );

        Ok(CalCheckExecution {
            captured_at_utc: Utc::now().to_rfc3339(),
            model: model_str,
            serial,
            firmware,
            cal_date: meta.cal_date_cal.trim_matches('"').to_string(),
            zero_date: meta.cal_date_zero.trim_matches('"').to_string(),
            cal_days,
            cal_temp_c: meta.cal_temp_cal_c.unwrap_or(f64::NAN),
            raw_report,
            shifts: vec![CalCheckShiftEntry {
                constant_or_range: "CAL_ZERO".to_string(),
                shift_ppm_or_val: 0.0,
                raw_line: "Internal DC/Ohms zero calibration completed".to_string(),
                ..Default::default()
            }],
            faults,
        })
    }

    pub fn execute_self_test_monitored<S, P>(
        &mut self,
        mut should_abort: S,
        mut on_progress: P,
    ) -> Result<(i32, Vec<(u16, String)>), FlukeError>
    where
        S: FnMut() -> bool,
        P: FnMut(u64, u64),
    {
        self.standby()?;
        let max_secs: u64 = 300;
        let is_sim = self.is_simulated_endpoint();
        let poll_interval = if is_sim {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(1000)
        };

        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        self.sess_mut()?.write("*CLS", t)?;
        // `*TST?` is a sequential query that places `"0"` (pass) or `"1"` (fail) in the output
        // buffer when self-test finishes, asserting IEEE-488.2 `MAV` (`0x10`) in `STB`.
        self.sess_mut()?.write("*TST?", t)?;

        let start = std::time::Instant::now();
        loop {
            if should_abort() {
                let _ = self.sess_mut()?.clear();
                return Err(FlukeError::Cancelled);
            }

            let elapsed = start.elapsed().as_secs();
            if elapsed > max_secs {
                let _ = self.sess_mut()?.clear();
                return Err(FlukeError::Transport(
                    pandora_transport::TransportError::Timeout(Duration::from_secs(max_secs)),
                ));
            }
            on_progress(elapsed, max_secs);

            let stb = match self.sess_mut()?.read_stb() {
                Ok(v) => v,
                Err(e) => {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Transport(e));
                }
            };
            if (stb & 0x10) != 0 {
                break;
            }
            std::thread::sleep(poll_interval);
        }

        let reply = self.sess_mut()?.read_to_eoi(t_sw)?;
        let status_code = reply
            .trim()
            .parse::<i32>()
            .map_err(|e| FlukeError::Parse(format!("Unreadable *TST? reply ({reply:?}): {e}")))?;
        let faults = self.drain_faults()?;
        Ok((status_code, faults))
    }

    /// Executes self-diagnostics (`*TST?` + `DIAG D5700` / `DIAG ALL`, or dedicated 5725A
    /// `DIAG DV5725` / `DIAG DI5725`) with `DIAGFLT CONT` so all faults are captured without
    /// halting mid-run, polling hardware IEEE-488.1 `SPOLL` (`read_stb()`) non-invasively every
    /// `1000 ms` (`10 ms` in simulation). On any out-of-band transport error or timeout, clears
    /// the interface (e.g. VXI-11 DCL/clear) and returns immediately without issuing further
    /// commands that could stall the bus.
    pub fn execute_full_diagnostics_monitored<S, P, H>(
        &mut self,
        include_5725a: bool,
        should_abort: S,
        on_progress: P,
        on_fault_halt: H,
    ) -> Result<(i32, Vec<(u16, String)>), FlukeError>
    where
        S: FnMut() -> bool,
        P: FnMut(u64, u64, &str),
        H: FnMut(&[(u16, String)], &str) -> bool,
    {
        self.execute_diagnostics_monitored(
            FlukeDiagScope::FullMainframe { include_5725a },
            should_abort,
            on_progress,
            on_fault_halt,
        )
    }

    pub fn execute_diagnostics_monitored<S, P, H>(
        &mut self,
        scope: FlukeDiagScope,
        mut should_abort: S,
        mut on_progress: P,
        mut on_fault_halt: H,
    ) -> Result<(i32, Vec<(u16, String)>), FlukeError>
    where
        S: FnMut() -> bool,
        P: FnMut(u64, u64, &str),
        H: FnMut(&[(u16, String)], &str) -> bool,
    {
        self.standby()?;
        let is_sim = self.is_simulated_endpoint();
        let poll_interval = if is_sim {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(1000)
        };
        let est_total_secs: u64 = scope.estimated_total_secs();
        let max_secs: u64 = 2400;
        let tst_max_secs: u64 = 300;
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();

        let start = std::time::Instant::now();
        let mut tst_code: i32 = 0;
        let mut all_faults: Vec<(u16, String)> = Vec::new();

        if scope.runs_digital_tst() {
            on_progress(0, est_total_secs, "Digital CPU/ROM Self-Test (*TST?)");
            self.sess_mut()?.write("*CLS", t)?;
            self.sess_mut()?.write("*TST?", t)?;

            loop {
                if should_abort() {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Cancelled);
                }
                let elapsed = start.elapsed().as_secs();
                if elapsed > tst_max_secs {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Transport(
                        pandora_transport::TransportError::Timeout(Duration::from_secs(
                            tst_max_secs,
                        )),
                    ));
                }
                on_progress(elapsed, est_total_secs, "Digital CPU/ROM Self-Test (*TST?)");

                let stb = match self.sess_mut()?.read_stb() {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = self.sess_mut()?.clear();
                        return Err(FlukeError::Transport(e));
                    }
                };
                if (stb & 0x10) != 0 {
                    break;
                }
                std::thread::sleep(poll_interval);
            }

            let tst_reply = match self.sess_mut()?.read_to_eoi(t_sw) {
                Ok(r) => r,
                Err(e) => {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Transport(e));
                }
            };
            tst_code = tst_reply.trim().parse::<i32>().map_err(|e| {
                FlukeError::Parse(format!("Unreadable *TST? reply ({tst_reply:?}): {e}"))
            })?;
            all_faults.extend(self.drain_faults()?);
        }

        let diag_cmd = scope.diag_scpi_cmd();
        let running_desc = scope.description();
        on_progress(
            start.elapsed().as_secs(),
            est_total_secs,
            &format!("Starting {running_desc}..."),
        );

        // Save prior DIAGFLT setting, arm DIAGFLT CONT so all faults are captured across the full
        // diagnostic run, and start DIAG with *ESE 1 + *OPC so we monitor completion via
        // out-of-band IEEE-488.1 SPOLL without blocking on STATE?.
        let saved_diagflt = self
            .sess_mut()?
            .query("DIAGFLT?", t)
            .ok()
            .map(|s| s.trim().trim_matches('"').trim().to_ascii_uppercase())
            .filter(|s| matches!(s.as_str(), "HALT" | "ABORT" | "CONT"))
            .unwrap_or_else(|| "ABORT".to_string());

        self.sess_mut()?.write("DIAGFLT CONT", t)?;
        let run_res: Result<(i32, Vec<(u16, String)>), FlukeError> = (|| {
            self.sess_mut()?.write("*CLS", t)?;
            self.sess_mut()?.write("*ESE 1", t)?;
            self.sess_mut()?.write(&format!("{diag_cmd}; *OPC"), t)?;

            let mut auto_continues: usize = 0;
            loop {
                if should_abort() {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Cancelled);
                }

                let elapsed = start.elapsed().as_secs();
                if elapsed > max_secs {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Transport(
                        pandora_transport::TransportError::Timeout(Duration::from_secs(max_secs)),
                    ));
                }

                on_progress(elapsed, est_total_secs, running_desc);

                let stb = match self.sess_mut()?.read_stb() {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = self.sess_mut()?.clear();
                        return Err(FlukeError::Transport(e));
                    }
                };
                if (stb & 0x20) != 0 {
                    let _ = self.sess_mut()?.query("*ESR?", t);
                    break;
                }
                if (stb & 0x08) != 0 {
                    let step_faults = match self.drain_faults() {
                        Ok(f) => f,
                        Err(FlukeError::Transport(e)) => {
                            let _ = self.sess_mut()?.clear();
                            return Err(FlukeError::Transport(e));
                        }
                        Err(e) => return Err(e),
                    };
                    if !step_faults.is_empty() {
                        all_faults.extend(step_faults.iter().cloned());
                    }
                    // Check STATE? only if the instrument somehow halted despite DIAGFLT CONT.
                    if let Ok(state_raw) = self.sess_mut()?.query("STATE?", t_sw) {
                        let (gross, substate) = parse_state_reply(&state_raw);
                        if gross == 2 {
                            let step_desc = if substate.is_empty() {
                                "Self-diagnostics paused on fault"
                            } else {
                                substate.as_str()
                            };
                            on_progress(elapsed, est_total_secs, step_desc);
                            if auto_continues < 64 && on_fault_halt(&step_faults, step_desc) {
                                auto_continues += 1;
                                self.sess_mut()?.write("*CLS", t)?;
                                self.sess_mut()?.write("*ESE 1", t)?;
                                self.sess_mut()?.write("DIAG CONT; *OPC", t)?;
                            } else {
                                let _ = self.sess_mut()?.clear();
                                return Ok((1, all_faults.clone()));
                            }
                        }
                    }
                }

                std::thread::sleep(poll_interval);
            }

            if let Ok(trailing) = self.drain_faults() {
                all_faults.extend(trailing);
            }
            let final_code = if tst_code == 0 && all_faults.is_empty() {
                0
            } else {
                1
            };
            Ok((final_code, all_faults.clone()))
        })();

        // Always restore the prior DIAGFLT posture and return to STBY on every exit path
        // (normal completion, fault-halt stop, operator abort, timeout, or transport error).
        if let Ok(s) = self.sess_mut() {
            let _ = s.write(&format!("DIAGFLT {saved_diagflt}"), t);
        }
        let _ = self.standby();
        if run_res.is_ok() {
            on_progress(
                start.elapsed().as_secs(),
                est_total_secs,
                "Diagnostics Complete",
            );
        }
        run_res
    }

    pub fn unlock_5730a_if_needed(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        if !self
            .live_state
            .as_ref()
            .is_some_and(|st| st.model == CalibratorModel::Fluke5730A)
        {
            return Ok(());
        }
        if let Ok(sec) = self.sess_mut()?.query("CAL_SECURE?", t) {
            let s = sec.trim().trim_matches('"');
            if s == "0" || s.eq_ignore_ascii_case("OFF") {
                return Ok(());
            }
        }
        let Some(code) = self.cal_secure_passcode.clone() else {
            return Err(FlukeError::Safety(
                "Fluke 5730A calibration security is active (CAL_SECURE ON); enter the unit's configured 5730A CAL_SECURE passcode in '2. Calibrate & Verify'".to_string(),
            ));
        };
        let sanitized: String = code
            .chars()
            .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != ';')
            .collect();
        if sanitized.is_empty() {
            return Err(FlukeError::Safety(
                "Invalid empty Fluke 5730A CAL_SECURE passcode".to_string(),
            ));
        }
        // Fluke 5730A Operators Manual p. 6-21 & p. 6-5: CAL_SECURE passcode is a String
        // Program Data (SPD) argument and must always be quoted, including digits-only codes.
        let formatted_arg = format!("\"{sanitized}\"");
        self.sess_mut()?
            .write(&format!("CAL_SECURE OFF, {formatted_arg}"), t)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        let verify = self.sess_mut()?.query("CAL_SECURE?", t)?;
        let v_clean = verify.trim().trim_matches('"');
        if v_clean != "0" && !v_clean.eq_ignore_ascii_case("OFF") {
            return Err(FlukeError::Verification {
                expected: "CAL_SECURE? = 0 (OFF)".to_string(),
                actual: v_clean.to_string(),
            });
        }
        Ok(())
    }

    pub fn relock_5730a_if_needed(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        if !self
            .live_state
            .as_ref()
            .is_some_and(|st| st.model == CalibratorModel::Fluke5730A)
        {
            return Ok(());
        }
        self.sess_mut()?.write("CAL_SECURE ON", t)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        let verify = self.sess_mut()?.query("CAL_SECURE?", t)?;
        let v_clean = verify.trim().trim_matches('"');
        if v_clean != "1" && !v_clean.eq_ignore_ascii_case("ON") {
            return Err(FlukeError::Verification {
                expected: "CAL_SECURE? = 1 (ON)".to_string(),
                actual: v_clean.to_string(),
            });
        }
        Ok(())
    }

    pub fn set_cal_temp(&mut self, temp_c: f64) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        self.sess_mut()?
            .write(&format!("CAL_TEMP {temp_c:.2}"), t)?;
        if let Some(st) = &mut self.live_state {
            st.cal_temp_c = Some(temp_c);
        }
        Ok(())
    }

    /// Executes a long-running 57xx command using non-blocking `*CLS` + `*ESE 1` + `<cmd>; *OPC`
    /// followed by periodic IEEE-488.1 `SPOLL` (`ESB` `0x20`) polling with `read_stb_with_timeout`.
    /// This avoids holding a blocking VXI-11 `device_read` (`*OPC?`) across a shared LAN/GPIB
    /// gateway so concurrent Pandora instances addressing other PADs are never starved.
    fn run_long_opc_command(&mut self, cmd: &str, max_secs: u64) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        let is_sim = self.is_simulated_endpoint();
        let poll_interval = if is_sim {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(1000)
        };
        self.sess_mut()?.write("*CLS", t)?;
        self.sess_mut()?.write("*ESE 1", t)?;
        self.sess_mut()?
            .write(&format!("{cmd}; *OPC"), t_sw.max(Duration::from_secs(60)))?;

        let start = std::time::Instant::now();
        loop {
            let elapsed = start.elapsed().as_secs();
            if elapsed > max_secs {
                let _ = self.sess_mut()?.clear();
                return Err(FlukeError::Transport(
                    pandora_transport::TransportError::Timeout(Duration::from_secs(max_secs)),
                ));
            }
            let remaining = Duration::from_secs(max_secs.saturating_sub(elapsed).max(1));
            let stb_tmo = self.io_timeout.max(t).min(remaining);
            let stb = match self.sess_mut()?.read_stb_with_timeout(stb_tmo) {
                Ok(v) => v,
                Err(pandora_transport::TransportError::Timeout(_))
                    if start.elapsed().as_secs() < max_secs
                        && !self.sess_mut().map_or(true, |s| s.is_desync_suspected()) =>
                {
                    std::thread::sleep(poll_interval);
                    continue;
                }
                Err(e) => {
                    let _ = self.sess_mut()?.clear();
                    return Err(FlukeError::Transport(e));
                }
            };
            if (stb & 0x20) != 0 {
                let _ = self.sess_mut()?.query("*ESR?", t);
                break;
            }
            std::thread::sleep(poll_interval);
        }

        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn run_zero_cal(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        self.unlock_5730a_if_needed()?;
        let max_secs = self.io_timeout.as_secs().max(420);
        self.run_long_opc_command("CAL_ZERO", max_secs)
    }

    pub fn run_artifact_ref_step(&mut self, true_value: f64, unit: &str) -> Result<(), FlukeError> {
        self.unlock_5730a_if_needed()?;
        let max_secs = self.io_timeout.as_secs().max(300);
        let val_nr3 = crate::units::format_nr3(true_value, 8);
        self.run_long_opc_command(&format!("CAL_REF {val_nr3} {unit}"), max_secs)
    }

    pub fn run_cal_adj(&mut self) -> Result<(), FlukeError> {
        let max_secs = self.io_timeout.as_secs().max(600);
        self.run_long_opc_command("CAL_ADJ", max_secs)
    }

    pub fn run_cal_check(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        let chk_timeout = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(240))
        };
        self.sess_mut()?.write("CAL_CHK; *WAI", chk_timeout)?;
        let _ = self.sess_mut()?.query("*OPC?", chk_timeout)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    /// Executes full automated internal `CAL_CHK` (CalCheck) in `STBY`, drains `FAULT?` + `EXPLAIN?`,
    /// queries `CAL_DATE? CAL`, `CAL_DATE? ZERO`, `CAL_DAYS? CAL`, `CAL_TEMP? CAL`, and `CAL_RPT? CHECK`,
    /// and parses constant/range shift entries.
    pub fn execute_cal_check(&mut self) -> Result<CalCheckExecution, FlukeError> {
        self.standby()?;
        if self.live_state.is_none() {
            let _ = self.identify();
        }
        let is_sim = self.is_simulated_endpoint();
        let chk_timeout = if is_sim {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(240))
        };
        let t_sw = self.post_switch_timeout();
        let t = self.cmd_timeout();

        self.sess_mut()?.write("CAL_CHK; *WAI", chk_timeout)?;
        let _ = self.sess_mut()?.query("*OPC?", chk_timeout);
        let mut faults = self.drain_faults()?;

        let cal_date = self
            .sess_mut()?
            .query("CAL_DATE? CAL", t)?
            .trim()
            .trim_matches('"')
            .to_string();
        let zero_date = self
            .sess_mut()?
            .query("CAL_DATE? ZERO", t)?
            .trim()
            .trim_matches('"')
            .to_string();
        let cal_days = self
            .sess_mut()?
            .query("CAL_DAYS? CAL", t)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let cal_temp_c = self
            .sess_mut()?
            .query("CAL_TEMP? CAL", t)
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(f64::NAN);

        let rpt_check = self
            .sess_mut()?
            .query("CAL_RPT? CHECK", t_sw.max(Duration::from_secs(60)))?;
        if let Ok(extra_faults) = self.drain_faults() {
            faults.extend(extra_faults);
        }

        let cleaned_report = clean_cal_rpt_text(&rpt_check);
        let shifts = parse_calcheck_shifts(&cleaned_report);

        let (model_str, serial, firmware) = match self.live_state.as_ref() {
            Some(st) => (
                format!("{:?}", st.model),
                st.serial.clone(),
                st.firmware.clone(),
            ),
            None => (
                "Fluke5720A".to_string(),
                "UNKNOWN".to_string(),
                String::new(),
            ),
        };

        Ok(CalCheckExecution {
            captured_at_utc: Utc::now().to_rfc3339(),
            model: model_str,
            serial,
            firmware,
            cal_date,
            zero_date,
            cal_days,
            cal_temp_c,
            raw_report: cleaned_report,
            shifts,
            faults,
        })
    }

    /// Places the calibrator in `STBY`, executes internal `*TST?` self-diagnostics (`180 s` timeout on
    /// hardware, `5 s` on simulated endpoints), and drains `FAULT?` + `EXPLAIN?`.
    pub fn execute_self_test(&mut self) -> Result<(i32, Vec<(u16, String)>), FlukeError> {
        self.standby()?;
        let tst_timeout = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(180))
        };
        let reply = self.sess_mut()?.query("*TST?", tst_timeout)?;
        let status_code = reply.trim().parse::<i32>().unwrap_or(0);
        let faults = self.drain_faults()?;
        Ok((status_code, faults))
    }

    pub fn commit_cal_store(&mut self) -> Result<(), FlukeError> {
        self.unlock_5730a_if_needed()?;
        let t_sw = self.post_switch_timeout();
        let opc_t = self.io_timeout.max(Duration::from_secs(60));
        self.sess_mut()?.write("CAL_STORE; *WAI", t_sw)?;
        let _ = self.sess_mut()?.query("*OPC?", opc_t)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        if let Some(st) = &mut self.live_state {
            st.cal_switch_enabled = Some(true);
        }
        Ok(())
    }

    pub fn begin_range_cal(
        &mut self,
        range_token: &str,
        cal_value: f64,
        unit: &str,
        ext_sense: bool,
    ) -> Result<f64, FlukeError> {
        self.begin_range_cal_with_post(range_token, cal_value, unit, ext_sense, false)
    }

    /// Returns `(base_unit, full_scale_si, is_cardinal_ohm)` for a documented Fluke
    /// 5700A/5720A/5730A `CAL_RNG` range token.
    pub fn cal_rng_range_spec(range_token: &str) -> Option<(&'static str, f64, bool)> {
        match range_token.trim().to_ascii_uppercase().as_str() {
            "DC220MV" => Some(("V", 0.22, false)),
            "DC2_2V" => Some(("V", 2.2, false)),
            "DC11V" => Some(("V", 11.0, false)),
            "DC22V" => Some(("V", 22.0, false)),
            "DC220V" => Some(("V", 220.0, false)),
            "DC1100V" => Some(("V", 1100.0, false)),
            "AC2_2MV" => Some(("V", 0.0022, false)),
            "AC22MV" => Some(("V", 0.022, false)),
            "AC220MV" => Some(("V", 0.22, false)),
            "AC2_2V" => Some(("V", 2.2, false)),
            "AC22V" => Some(("V", 22.0, false)),
            "AC220V" => Some(("V", 220.0, false)),
            "AC1100V" => Some(("V", 1100.0, false)),
            "DC220UA" => Some(("A", 220e-6, false)),
            "DC2_2MA" => Some(("A", 2.2e-3, false)),
            "DC22MA" => Some(("A", 22e-3, false)),
            "DC220MA" => Some(("A", 220e-3, false)),
            "DC2_2A" => Some(("A", 2.2, false)),
            "DC11A" => Some(("A", 11.0, false)),
            "AC220UA" => Some(("A", 220e-6, false)),
            "AC2_2MA" => Some(("A", 2.2e-3, false)),
            "AC22MA" => Some(("A", 22e-3, false)),
            "AC220MA" => Some(("A", 220e-3, false)),
            "AC2_2A" => Some(("A", 2.2, false)),
            "AC11A" => Some(("A", 11.0, false)),
            "OHM1" => Some(("OHM", 1.0, true)),
            "OHM1_9" => Some(("OHM", 1.9, true)),
            "OHM10" => Some(("OHM", 10.0, true)),
            "OHM19" => Some(("OHM", 19.0, true)),
            "OHM100" => Some(("OHM", 100.0, true)),
            "OHM190" => Some(("OHM", 190.0, true)),
            "OHM1K" => Some(("OHM", 1e3, true)),
            "OHM1_9K" => Some(("OHM", 1.9e3, true)),
            "OHM10K" => Some(("OHM", 10e3, true)),
            "OHM19K" => Some(("OHM", 19e3, true)),
            "OHM100K" => Some(("OHM", 100e3, true)),
            "OHM190K" => Some(("OHM", 190e3, true)),
            "OHM1M" => Some(("OHM", 1e6, true)),
            "OHM1_9M" => Some(("OHM", 1.9e6, true)),
            "OHM10M" => Some(("OHM", 10e6, true)),
            "OHM19M" => Some(("OHM", 19e6, true)),
            "OHM100M" => Some(("OHM", 100e6, true)),
            _ => None,
        }
    }

    pub fn begin_range_cal_with_post(
        &mut self,
        range_token: &str,
        cal_value: f64,
        unit: &str,
        ext_sense: bool,
        cur_post_aux: bool,
    ) -> Result<f64, FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        if !cal_value.is_finite() {
            return Err(FlukeError::Safety(format!(
                "Non-finite CAL_RNG value `{cal_value}` for range `{range_token}`"
            )));
        }
        let eff_unit = if unit.trim().is_empty() {
            "OHM"
        } else {
            unit.trim()
        };
        // Documented CAL_RNG unit tokens with strict case-sensitive SI prefix scaling
        // (`m` = milli 1e-3, `M` = Mega 1e6). `OHMS` and `GOHM` are not valid CAL_RNG units.
        let (base_unit, si_value) = match eff_unit {
            "V" | "v" => ("V", cal_value),
            "mV" | "mv" => ("V", cal_value * 1e-3),
            "uV" | "uv" | "UV" => ("V", cal_value * 1e-6),
            "kV" | "kv" | "KV" => ("V", cal_value * 1e3),
            "MV" | "MAV" => ("V", cal_value * 1e6),
            "A" | "a" => ("A", cal_value),
            "mA" | "ma" => ("A", cal_value * 1e-3),
            "uA" | "ua" | "UA" => ("A", cal_value * 1e-6),
            "MA" | "MAA" => ("A", cal_value * 1e6),
            "OHM" | "Ohm" | "ohm" => ("OHM", cal_value),
            "mOHM" | "mohm" => ("OHM", cal_value * 1e-3),
            "kOHM" | "kOhm" | "kohm" | "KOHM" => ("OHM", cal_value * 1e3),
            "MOHM" | "MOhm" => ("OHM", cal_value * 1e6),
            other => {
                return Err(FlukeError::Safety(format!(
                    "Unsupported CAL_RNG unit `{other}` for range `{range_token}`"
                )));
            }
        };
        let (range_base_unit, range_fs, is_cardinal_ohm) = Self::cal_rng_range_spec(range_token)
            .ok_or_else(|| {
                FlukeError::Safety(format!("Unknown CAL_RNG range token `{range_token}`"))
            })?;
        if base_unit != range_base_unit {
            return Err(FlukeError::Safety(format!(
                "CAL_RNG unit `{eff_unit}` ({base_unit}) does not match range `{range_token}` ({range_base_unit})"
            )));
        }
        let frac = si_value.abs() / range_fs;
        if is_cardinal_ohm {
            if !(0.45 - 1e-9..=1.05 + 1e-9).contains(&frac) {
                return Err(FlukeError::Safety(format!(
                    "CAL_RNG `{range_token}` value {cal_value} {eff_unit} is outside nominal cardinal resistance {range_fs} OHM"
                )));
            }
        } else if !(0.45 - 1e-9..=0.95 + 1e-9).contains(&frac) {
            return Err(FlukeError::Safety(format!(
                "CAL_RNG `{range_token}` magnitude {cal_value} {eff_unit} ({:.1}% of {range_fs} {range_base_unit}) must be within 45% to 95% of range",
                frac * 100.0
            )));
        }
        let expected_freq = if range_token.trim().to_ascii_uppercase().starts_with("AC") {
            1000.0
        } else {
            0.0
        };
        self.validate_output_for_mode(base_unit, si_value, expected_freq)?;
        self.standby()?;
        self.unlock_5730a_if_needed()?;

        self.sess_mut()?.write("RANGELCK OFF; *WAI", t)?;
        self.disable_rcomp_if_applicable(t)?;
        self.sess_mut()?.write("EXTSENSE OFF; *WAI", t)?;

        let si_exp = crate::units::format_nr3(si_value, 8);
        let cal_cmd = format!("CAL_RNG {range_token}, {si_exp} {base_unit}; *WAI");
        self.sess_mut()?.write(&cal_cmd, t_sw)?;

        let read_range = self.sess_mut()?.query("RANGE?", t_sw)?.trim().to_string();
        let r_upper = read_range.to_ascii_uppercase();

        if base_unit == "A" {
            let auto_aux = cur_post_aux || si_value.abs() <= 2.2;
            let cp = if auto_aux {
                "CUR_POST AUX; *WAI"
            } else {
                "CUR_POST NORMAL; *WAI"
            };
            self.sess_mut()?.write(cp, t)?;
        }

        let is_unsupported_es = r_upper.starts_with("DC220MV")
            || r_upper.starts_with("AC2_2MV")
            || r_upper.starts_with("AC22MV")
            || r_upper.starts_with("WB")
            || (r_upper.starts_with("OHM") && si_value.abs() >= 50e6);
        let effective_ext_sense = if is_unsupported_es { false } else { ext_sense };

        if effective_ext_sense {
            self.sess_mut()?.write("EXTSENSE ON; *WAI", t)?;
        }

        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            let _ = self.standby();
            return Err(FlukeError::Faults(faults));
        }
        if let Some(st) = &mut self.live_state {
            st.last_fault = None;
        }

        let out_reply = self.sess_mut()?.query("OUT?", t_sw)?;
        let (stored_val, out_unit, freq) =
            parse_out(&out_reply).map_err(|e| FlukeError::Parse(e.to_string()))?;
        self.validate_output_for_mode(&out_unit, stored_val, freq)?;

        if base_unit == "A" {
            let cp_rb = self.sess_mut()?.query("CUR_POST?", t)?;
            let expected_cp = if cur_post_aux || si_value.abs() <= 2.2 {
                "AUX"
            } else {
                "NORMAL"
            };
            if !cp_rb.trim().eq_ignore_ascii_case(expected_cp) {
                let _ = self.standby();
                return Err(FlukeError::Verification {
                    expected: format!("CUR_POST {expected_cp}"),
                    actual: cp_rb.trim().to_string(),
                });
            }
        }

        self.operate()?;
        self.active_cal_rng_nominal = Some((out_unit.clone(), stored_val, freq));

        if let Some(st) = &mut self.live_state {
            st.operate = true;
            st.active_range = range_token.to_string();
            st.output_value = stored_val;
            st.output_unit = out_unit.clone();
            st.frequency_hz = freq;
            st.ext_sense = effective_ext_sense;
            st.high_voltage_active = out_unit.eq_ignore_ascii_case("V") && stored_val.abs() > 100.0;
            st.updated_at = Utc::now();
        }
        Ok(stored_val)
    }

    pub fn apply_range_cal_adjustment(
        &mut self,
        delta: f64,
        store: bool,
    ) -> Result<(), FlukeError> {
        self.preview_range_cal_trim(delta)?;
        if store {
            self.commit_range_cal_store()?;
        }
        Ok(())
    }

    pub fn preview_range_cal_trim(&mut self, delta: f64) -> Result<f64, FlukeError> {
        let Some((rng_unit, rng_nom, rng_freq)) = self.active_cal_rng_nominal.clone() else {
            let _ = self.standby();
            return Err(FlukeError::Safety(
                "Refused range adjustment: no active CAL_RNG session".to_string(),
            ));
        };
        let mut max_delta = (rng_nom.abs() * 0.005).max(1e-9);
        if rng_unit.eq_ignore_ascii_case("V") && rng_nom.abs() >= 999.0 {
            // At the 1000 V DC top point (`CAL_RNG DC1100V, 1000V`), cap INCR to ±0.5 V (500 ppm)
            // rather than ±5 V (0.5%) so a trim step can never push output to 1005 V.
            max_delta = max_delta.min(0.5);
        }
        if !delta.is_finite()
            || delta.abs() > max_delta
            || delta.abs() > pandora_transport::MAX_INCR_DELTA_ABS
        {
            let _ = self.standby();
            return Err(FlukeError::Safety(format!(
                "Refused range adjustment delta {delta}: exceeds ±{max_delta:.6e} on active {rng_nom} {rng_unit} range"
            )));
        }

        let projected_val = rng_nom + delta;
        let check_val = if !self.extended_standards_mode
            && rng_unit.eq_ignore_ascii_case("V")
            && rng_freq == 0.0
            && (rng_nom.abs() - 1000.0).abs() <= 0.5
            && projected_val.abs() <= 1000.5
        {
            projected_val.signum() * 1000.0
        } else {
            projected_val
        };
        if let Err(e) = self.validate_output_for_mode(&rng_unit, check_val, rng_freq) {
            let _ = self.standby();
            return Err(FlukeError::Safety(format!(
                "Projected output {projected_val} {rng_unit} @ {rng_freq} Hz exceeds bounds: {e}"
            )));
        }

        let t_cmd = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        if let Err(e) = self.sess_mut()?.write(&format!("INCR {delta:.8e}"), t_cmd) {
            let _ = self.standby();
            return Err(FlukeError::Transport(e));
        }
        if let Err(e) = self.sess_mut()?.write("CAL_RNG NULL; *WAI", t_sw) {
            let _ = self.standby();
            return Err(FlukeError::Transport(e));
        }
        let faults = match self.drain_faults() {
            Ok(f) => f,
            Err(e) => {
                let _ = self.standby();
                return Err(e);
            }
        };
        if !faults.is_empty() {
            let _ = self.standby();
            return Err(FlukeError::Faults(faults));
        }

        let out_reply = self.sess_mut()?.query("OUT?", t_sw)?;
        let (stored_val, out_unit, freq) =
            parse_out(&out_reply).map_err(|e| FlukeError::Parse(e.to_string()))?;
        self.validate_output_for_mode(&out_unit, stored_val, freq)?;

        Ok(stored_val)
    }

    pub fn commit_range_cal_store(&mut self) -> Result<(), FlukeError> {
        let t_sw = self.post_switch_timeout();
        if let Err(e) = self.sess_mut()?.write("CAL_RNG STORE; *WAI", t_sw) {
            let _ = self.standby();
            return Err(FlukeError::Transport(e));
        }
        let faults = match self.drain_faults() {
            Ok(f) => f,
            Err(e) => {
                let _ = self.standby();
                return Err(e);
            }
        };
        if !faults.is_empty() {
            let _ = self.standby();
            return Err(FlukeError::Faults(faults));
        }
        self.active_cal_rng_nominal = None;
        Ok(())
    }

    pub fn format_range_constants(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        self.unlock_5730a_if_needed()?;
        let fmt_t = self.io_timeout.max(Duration::from_secs(60));
        self.sess_mut()?.write("FORMAT RNG; *WAI", fmt_t)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }
}
