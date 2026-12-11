use crate::units::{
    format_out, parse_and_normalize_uncert, parse_idn, parse_opt, parse_out, IsrState,
    NormalizedUncert,
};
use crate::{CalFunction, CalibratorLiveState, CalibratorModel};
use cal5700_transport::{GpibSession, TransportError};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FlukeError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Parse error: {0}")]
    Parse(String),
    #[error("Instrument fault(s): {0:?}")]
    Faults(Vec<(u16, String)>),
    #[error("Output readback verification failed: expected {expected}, got {actual}")]
    Verification { expected: String, actual: String },
    #[error("Safety violation: {0}")]
    Safety(String),
    #[error("Driver session already extracted")]
    SessionClosed,
    #[error("Operation cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrentPostSelection {
    Normal,
    #[default]
    Aux,
    Boost5725A,
}

impl CurrentPostSelection {
    pub const fn scpi_cmd(self) -> &'static str {
        match self {
            Self::Normal => "CUR_POST NORMAL",
            Self::Aux => "CUR_POST AUX",
            Self::Boost5725A => "CUR_POST IB5725",
        }
    }

    pub const fn expected_readback(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Aux => "AUX",
            Self::Boost5725A => "IB5725",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL (OUTPUT HI)",
            Self::Aux => "AUX (<= 2.2 A)",
            Self::Boost5725A => "IB5725 (5725A 11 A)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CalCheckShiftEntry {
    pub constant_or_range: String,
    pub shift_ppm_or_val: f64,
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

/// Parses `CAL_RPT? CHECK` and/or `CAL_SHIFT?` output lines into structured [`CalCheckShiftEntry`] records.
pub fn parse_calcheck_shifts(raw_report: &str) -> Vec<CalCheckShiftEntry> {
    let mut entries = Vec::new();
    for raw_line in raw_report.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("---")
            || trimmed.starts_with("===")
            || trimmed.eq_ignore_ascii_case("END")
        {
            continue;
        }
        let cleaned = trimmed.replace('"', "");
        let tokens: Vec<&str> = cleaned
            .split(|c: char| c == ',' || c == ';' || c == ':' || c.is_whitespace())
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.len() < 2 {
            continue;
        }
        // Look for the last parseable numeric token on the line (often shift in ppm or % of spec),
        // paired with a leading non-numeric identifier/range label.
        let mut found_num: Option<(usize, f64)> = None;
        for (idx, tok) in tokens.iter().enumerate().rev() {
            let candidate = tok
                .trim_end_matches("ppm")
                .trim_end_matches("PPM")
                .trim_end_matches('%');
            if let Ok(val) = candidate.parse::<f64>() {
                if val.is_finite() {
                    found_num = Some((idx, val));
                    break;
                }
            }
        }
        if let Some((num_idx, val)) = found_num {
            if num_idx > 0 {
                let label = tokens[..num_idx].join(" ");
                let up = label.to_ascii_uppercase();
                // Skip header/date metadata lines inside formatted reports
                if up.contains("DATE")
                    || up.contains("SERIAL")
                    || up.contains("MODEL")
                    || up.contains("VERSION")
                    || up.contains("DAYS")
                {
                    continue;
                }
                entries.push(CalCheckShiftEntry {
                    constant_or_range: label,
                    shift_ppm_or_val: val,
                    raw_line: trimmed.to_string(),
                });
            }
        }
    }
    entries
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

/// Writes or appends `<model>_<serial>_calcheck_history.csv` in `dir`.
pub fn append_calcheck_csv(dir: &Path, exec: &CalCheckExecution) -> std::io::Result<PathBuf> {
    if !dir.as_os_str().is_empty() && !dir.exists() {
        std::fs::create_dir_all(dir)?;
    }
    let model_tok = sanitize_filename_token(&exec.model);
    let serial_tok = sanitize_filename_token(&exec.serial);
    let path = dir.join(format!("{model_tok}_{serial_tok}_calcheck_history.csv"));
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
            "{},{},{},{},{},{},{},{:.2},SUMMARY,0.000000,{}",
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibratorMetadata {
    pub isr: u16,
    pub operate: bool,
    pub ext_sense: bool,
    pub ext_guard: bool,
    pub active_range: String,
    pub output_value: f64,
    pub output_unit: String,
    pub frequency_hz: f64,
    pub cal_date_cal: String,
    pub cal_date_zero: String,
    pub cal_temp_cal_c: Option<f64>,
    pub cal_temp_zero_c: Option<f64>,
    pub cal_interval_days: u32,
    pub cal_confidence: String,
    pub cur_post: String,
}

pub struct Fluke5700Driver {
    session: Option<Box<dyn GpibSession>>,
    live_state: Option<CalibratorLiveState>,
    armed_by_session: bool,
    active_cal_rng_nominal: Option<(String, f64, f64)>,
    io_timeout: Duration,
    extended_standards_mode: bool,
    cal_secure_passcode: Option<String>,
}

impl Fluke5700Driver {
    pub fn mark_state_unknown(&mut self, err: impl Into<String>) {
        if let Some(st) = &mut self.live_state {
            st.state_certainty = crate::HardwareStateCertainty::Unknown { reason: err.into() };
        }
    }

    pub fn reset_safe_after_fault(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
        let _ = self.sess_mut()?.write("*CLS", t);
        let _ = self.sess_mut()?.write("RANGELCK OFF; *WAI", t);
        let _ = self.sess_mut()?.write("EXTSENSE OFF; *WAI", t);
        let _ = self.sess_mut()?.write("EXTGUARD OFF; *WAI", t);
        let _ = self.sess_mut()?.write("CUR_POST NORMAL; *WAI", t);
        let _ = self.sess_mut()?.write("OUT 0 V, 0 HZ; *WAI", t_sw);
        while let Ok(st) = self.drain_faults() {
            if st.is_empty() {
                break;
            }
        }
        let _ = self.snapshot_metadata();
        Ok(())
    }
    pub fn new(session: Box<dyn GpibSession>) -> Self {
        Self {
            session: Some(session),
            live_state: None,
            armed_by_session: false,
            active_cal_rng_nominal: None,
            io_timeout: Duration::from_secs(12),
            extended_standards_mode: false,
            cal_secure_passcode: None,
        }
    }

    pub fn set_5730a_passcode(&mut self, passcode: Option<String>) {
        self.cal_secure_passcode = passcode
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(3));
        self
    }

    pub fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_secs(3));
    }

    pub fn set_extended_standards_mode(&mut self, enabled: bool) {
        self.extended_standards_mode = enabled;
    }

    fn cmd_timeout(&self) -> Duration {
        self.io_timeout.max(Duration::from_secs(6))
    }

    fn post_switch_timeout(&self) -> Duration {
        self.io_timeout.max(Duration::from_secs(15))
    }

    fn is_simulated_endpoint(&mut self) -> bool {
        self.sess_mut()
            .map(|s| format!("{:?}", s.endpoint()).contains("Simulated"))
            .unwrap_or(false)
    }

    /// Sets `EXTGUARD ON` or `EXTGUARD OFF` on the calibrator and verifies no faults are queued.
    pub fn set_ext_guard(&mut self, enabled: bool) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let cmd = if enabled {
            "EXTGUARD ON"
        } else {
            "EXTGUARD OFF"
        };
        self.sess_mut()?.write(cmd, t)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        if let Some(st) = &mut self.live_state {
            st.ext_guard = enabled;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    /// Selects the active current output terminal (`CUR_POST NORMAL`, `CUR_POST AUX`, or `CUR_POST IB5725`)
    /// and confirms terminal readback via `CUR_POST?` before energized tests.
    pub fn set_current_post(&mut self, post: CurrentPostSelection) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        self.sess_mut()?.write(post.scpi_cmd(), t)?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        let rb = self.sess_mut()?.query("CUR_POST?", t)?;
        let rb_clean = rb.trim().trim_matches('"');
        let expected = post.expected_readback();
        let matches_expected = rb_clean.eq_ignore_ascii_case(expected)
            || (post == CurrentPostSelection::Boost5725A && rb_clean.eq_ignore_ascii_case("BOOST"));
        if !matches_expected {
            return Err(FlukeError::Verification {
                expected: expected.to_string(),
                actual: rb_clean.to_string(),
            });
        }
        if let Some(st) = &mut self.live_state {
            st.cur_post = rb_clean.to_ascii_uppercase();
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    fn sess_mut(&mut self) -> Result<&mut (dyn GpibSession + 'static), FlukeError> {
        match self.session.as_mut() {
            Some(b) => Ok(&mut **b),
            None => Err(FlukeError::SessionClosed),
        }
    }

    pub fn live_state(&self) -> Option<&CalibratorLiveState> {
        self.live_state.as_ref()
    }

    pub fn session(&self) -> &dyn GpibSession {
        &**self
            .session
            .as_ref()
            .expect("Fluke5700Driver session still owned")
    }

    pub fn session_mut(&mut self) -> &mut (dyn GpibSession + 'static) {
        &mut **self
            .session
            .as_mut()
            .expect("Fluke5700Driver session still owned")
    }

    /// Extracts the underlying `GpibSession` without triggering Drop's `STBY` write.
    pub fn into_session(mut self) -> Box<dyn GpibSession> {
        self.live_state = None;
        self.armed_by_session = false;
        self.session
            .take()
            .expect("Fluke5700Driver session still owned")
    }

    /// Places the calibrator in verified `STBY; *WAI` and issues IEEE-488 `GTL` so the front panel unlocks.
    pub fn disconnect_local(&mut self) -> Result<(), FlukeError> {
        let t_sw = self.post_switch_timeout();
        let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
        self.armed_by_session = false;
        self.sess_mut()?.go_local()?;
        if let Some(st) = &mut self.live_state {
            st.operate = false;
            st.high_voltage_active = false;
            st.state_certainty = crate::HardwareStateCertainty::LocalControlUnknown;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    pub fn identify(&mut self) -> Result<CalibratorLiveState, FlukeError> {
        let t = self.cmd_timeout();
        let idn_str = self.sess_mut()?.query("*IDN?", t)?;
        let (model, serial, firmware) = parse_idn(&idn_str).map_err(FlukeError::Parse)?;

        let state = CalibratorLiveState {
            updated_at: Utc::now(),
            cur_post: "NORMAL".to_string(),
            live_uncert_ppm: None,
            model,
            serial,
            firmware,
            state_certainty: crate::HardwareStateCertainty::Unknown {
                reason: "Identified only".to_string(),
            },
            operate: false,
            high_voltage_active: false,
            function: None,
            output_value: 0.0,
            output_unit: "V".to_string(),
            frequency_hz: 0.0,
            active_range: String::new(),
            range_locked: false,
            ext_sense: false,
            ext_guard: false,
            boost_5725a: false,
            cal_switch_enabled: None,
            cal_temp_c: None,
            last_fault: None,
        };
        self.live_state = Some(state);
        let _ = self.snapshot_metadata();
        Ok(self.live_state.clone().unwrap())
    }

    pub fn query_options(&mut self) -> Result<Vec<String>, FlukeError> {
        let t = self.cmd_timeout();
        let opt_str = self.sess_mut()?.query("*OPT?", t)?;
        let opts = parse_opt(&opt_str);
        if let Some(st) = &mut self.live_state {
            st.boost_5725a = opts.iter().any(|o| o.contains("5725"));
        }
        Ok(opts)
    }

    /// Captures full non-invasive metadata (`ISR?`, `OUT?`, `RANGE?`, `CAL_DATE? CAL|ZERO`,
    /// `CAL_TEMP? CAL`, `CAL_INTV?`, `CAL_CONF?`, `CUR_POST?`).
    /// Never issues bare `CAL_DATE?` (hangs on V1.4) or `CAL_TEMP? ZERO` (fault 2203 on V1.4).
    pub fn snapshot_metadata(&mut self) -> Result<CalibratorMetadata, FlukeError> {
        let t = self.cmd_timeout();
        let isr_raw: u16 = self
            .sess_mut()?
            .query("ISR?", t)?
            .trim()
            .parse()
            .unwrap_or(0);
        let isr = IsrState::parse(isr_raw);
        let out_str = self.sess_mut()?.query("OUT?", t)?;
        let (output_value, output_unit, frequency_hz) =
            parse_out(&out_str).unwrap_or((0.0, "V".to_string(), 0.0));
        let active_range = self.sess_mut()?.query("RANGE?", t)?.trim().to_string();
        let cal_date_cal = self
            .sess_mut()?
            .query("CAL_DATE? CAL", t)?
            .trim()
            .to_string();
        let cal_date_zero = self
            .sess_mut()?
            .query("CAL_DATE? ZERO", t)?
            .trim()
            .to_string();
        let cal_temp_cal_c = self
            .sess_mut()?
            .query("CAL_TEMP? CAL", t)?
            .trim()
            .parse::<f64>()
            .ok();
        let cal_temp_zero_c = None;
        let cal_interval_days = self
            .sess_mut()?
            .query("CAL_INTV?", t)?
            .trim()
            .parse::<u32>()
            .unwrap_or(365);
        let cal_confidence = self.sess_mut()?.query("CAL_CONF?", t)?.trim().to_string();
        let cur_post = self.sess_mut()?.query("CUR_POST?", t)?.trim().to_string();

        let live_uncert_ppm = if output_value.abs() > 0.0 {
            self.query_live_uncert(output_value).ok().map(|u| u.ppm)
        } else {
            None
        };

        if let Some(st) = &mut self.live_state {
            st.state_certainty = crate::HardwareStateCertainty::Verified;
            st.operate = isr.operate;
            st.ext_sense = isr.extsense;
            st.ext_guard = isr.extguard;
            st.output_value = output_value;
            st.output_unit = output_unit.clone();
            st.frequency_hz = frequency_hz;
            st.active_range = active_range.clone();
            st.cur_post = cur_post.clone();
            st.live_uncert_ppm = live_uncert_ppm;
            st.cal_temp_c = cal_temp_cal_c;
            st.high_voltage_active =
                isr.operate && output_unit.eq_ignore_ascii_case("V") && output_value.abs() > 100.0;
            st.updated_at = Utc::now();
        }

        Ok(CalibratorMetadata {
            isr: isr_raw,
            operate: isr.operate,
            ext_sense: isr.extsense,
            ext_guard: isr.extguard,
            active_range,
            output_value,
            output_unit,
            frequency_hz,
            cal_date_cal,
            cal_date_zero,
            cal_temp_cal_c,
            cal_temp_zero_c,
            cal_interval_days,
            cal_confidence,
            cur_post,
        })
    }

    /// Enforces HP 3458A maximum input protection ratings (`5965-4971E` / `03458-90014`) on any
    /// output programmed or read back from the Fluke 5700A/5720A/5730A before `OPER` is permitted.
    pub fn validate_3458a_safe_output(
        unit: &str,
        value: f64,
        freq_hz: f64,
    ) -> Result<(), FlukeError> {
        if !value.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
            return Err(FlukeError::Safety(format!(
                "Non-finite or invalid output parameters: value={value}, freq_hz={freq_hz}"
            )));
        }
        if unit.eq_ignore_ascii_case("V") {
            let v_abs = value.abs();
            if v_abs > cal5700_transport::HP3458A_MAX_DCV_VOLTS {
                return Err(FlukeError::Safety(format!(
                    "Voltage {value} V exceeds HP 3458A ±{} V maximum rated input",
                    cal5700_transport::HP3458A_MAX_DCV_VOLTS
                )));
            }
            if freq_hz > 0.0 {
                let v_pk = v_abs * std::f64::consts::SQRT_2;
                let v_hz = v_abs * freq_hz;
                if v_abs > cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS
                    || v_pk > cal5700_transport::HP3458A_MAX_PEAK_VOLTS
                {
                    return Err(FlukeError::Safety(format!(
                        "AC voltage {v_abs} V RMS ({v_pk:.1} V pk) @ {freq_hz} Hz exceeds HP 3458A {} V RMS / {} V peak rating",
                        cal5700_transport::HP3458A_MAX_ACV_RMS_VOLTS,
                        cal5700_transport::HP3458A_MAX_PEAK_VOLTS
                    )));
                }
                if v_hz > cal5700_transport::HP3458A_MAX_VOLT_HZ {
                    return Err(FlukeError::Safety(format!(
                        "AC output {v_abs} V @ {freq_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {:.1e} V*Hz limit",
                        cal5700_transport::HP3458A_MAX_VOLT_HZ
                    )));
                }
                if v_abs > 120.0 && freq_hz > cal5700_transport::HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(FlukeError::Safety(format!(
                        "AC output {v_abs} V @ {freq_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                    )));
                }
            }
        } else if unit.eq_ignore_ascii_case("A")
            && value.abs() > cal5700_transport::FLUKE_MAINFRAME_MAX_AMPS
        {
            return Err(FlukeError::Safety(format!(
                "Current {value} A exceeds {} A mainframe limit",
                cal5700_transport::FLUKE_MAINFRAME_MAX_AMPS
            )));
        }
        Ok(())
    }

    pub fn validate_output_for_mode(
        &self,
        unit: &str,
        value: f64,
        freq_hz: f64,
    ) -> Result<(), FlukeError> {
        if !self.extended_standards_mode {
            return Self::validate_3458a_safe_output(unit, value, freq_hz);
        }
        if !value.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
            return Err(FlukeError::Safety(format!(
                "Non-finite or invalid output parameters: value={value}, freq_hz={freq_hz}"
            )));
        }
        if unit.eq_ignore_ascii_case("V") && value.abs() > 1100.0 {
            return Err(FlukeError::Safety(format!(
                "Voltage {value} V exceeds 1100 V calibrator / 5790A / 752A limit"
            )));
        }
        if unit.eq_ignore_ascii_case("A") && value.abs() > 11.0 {
            return Err(FlukeError::Safety(format!(
                "Current {value} A exceeds 11 A 5725A limit"
            )));
        }
        Ok(())
    }

    /// Programs output safely in `STBY`, enforcing V1.4/V1.8 ROM invariants:
    /// - Explicitly disables `EXTSENSE` before `>= 50 MOhm` (`100 MOHM`) so fault `835` never leaves a stale output armed.
    /// - Always includes `, 0 HZ` on DC voltage/current so prior AC frequencies do not carry over.
    /// - Appends `; *WAI` and uses `post_switch_timeout()` (>= 15 s) so physical relay & guard-crossing
    ///   transitions on real Fluke 5700A/5720A hardware complete before `FAULT?`, `OUT?`, `RANGE?`, and `ISR?` readbacks.
    pub fn program_and_verify_output(
        &mut self,
        func: CalFunction,
        value: f64,
        freq_hz: f64,
        ext_sense: bool,
        cur_post_aux: bool,
        range_lock: bool,
    ) -> Result<CalibratorLiveState, FlukeError> {
        let post = if cur_post_aux {
            CurrentPostSelection::Aux
        } else {
            CurrentPostSelection::Normal
        };
        self.program_and_verify_output_with_options(
            func, value, freq_hz, ext_sense, None, post, range_lock,
        )
    }

    /// Extended output programmer supporting explicit `EXTGUARD` (`Some(true/false)`) and
    /// [`CurrentPostSelection`] (`NORMAL` / `AUX` / `BOOST`).
    #[allow(clippy::too_many_arguments)]
    pub fn program_and_verify_output_with_options(
        &mut self,
        func: CalFunction,
        value: f64,
        freq_hz: f64,
        ext_sense: bool,
        ext_guard: Option<bool>,
        cur_post: CurrentPostSelection,
        range_lock: bool,
    ) -> Result<CalibratorLiveState, FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();

        let unit = match func {
            CalFunction::DcVolts | CalFunction::AcVolts | CalFunction::WidebandAc => "V",
            CalFunction::DcCurrent | CalFunction::AcCurrent => "A",
            CalFunction::Resistance2W | CalFunction::Resistance4W => "OHM",
        };
        let is_res = matches!(func, CalFunction::Resistance2W | CalFunction::Resistance4W);
        self.validate_output_for_mode(unit, value, freq_hz)?;
        self.standby()?;

        self.sess_mut()?.write("RANGELCK OFF; *WAI", t)?;

        // Always clear `EXTSENSE OFF` BEFORE changing function/range so stepping from a 4W range
        // into `100 MOhm` or `DC220MV` never triggers Fault 835 (`Can't Use Ext Sense On Selected Range`),
        // then assert `EXTSENSE ON` AFTER `OUT` once the target range is active (`#4673`).
        self.sess_mut()?.write("EXTSENSE OFF; *WAI", t)?;

        let out_cmd = format_out(value, unit, freq_hz);
        self.sess_mut()?.write(&format!("{out_cmd}; *WAI"), t_sw)?;

        let read_range = self.sess_mut()?.query("RANGE?", t_sw)?.trim().to_string();
        let r_upper = read_range.to_ascii_uppercase();

        if matches!(func, CalFunction::DcCurrent | CalFunction::AcCurrent) {
            self.sess_mut()?
                .write(&format!("{}; *WAI", cur_post.scpi_cmd()), t)?;
        }

        let is_unsupported_es = r_upper.starts_with("DC220MV")
            || r_upper.starts_with("AC2_2MV")
            || r_upper.starts_with("AC22MV")
            || r_upper.starts_with("WB")
            || (r_upper.starts_with("OHM") && value >= 50e6);
        let effective_ext_sense = if is_unsupported_es { false } else { ext_sense };

        if effective_ext_sense {
            self.sess_mut()?.write("EXTSENSE ON; *WAI", t)?;
        }

        if let Some(eg) = ext_guard {
            let eg_cmd = if eg {
                "EXTGUARD ON; *WAI"
            } else {
                "EXTGUARD OFF; *WAI"
            };
            self.sess_mut()?.write(eg_cmd, t)?;
        }

        if range_lock {
            self.sess_mut()?.write("RANGELCK ON; *WAI", t)?;
        }

        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        if let Some(st) = &mut self.live_state {
            st.last_fault = None;
        }

        let read_out = self.sess_mut()?.query("OUT?", t_sw)?;
        let read_range = self.sess_mut()?.query("RANGE?", t_sw)?.trim().to_string();
        let isr_val: u16 = self
            .sess_mut()?
            .query("ISR?", t_sw)?
            .trim()
            .parse()
            .unwrap_or(0);
        let isr = IsrState::parse(isr_val);

        let (rb_val, rb_unit, rb_freq) =
            parse_out(&read_out).map_err(|e| FlukeError::Parse(e.to_string()))?;
        self.validate_output_for_mode(&rb_unit, rb_val, rb_freq)?;
        if !rb_unit.eq_ignore_ascii_case(unit) {
            return Err(FlukeError::Verification {
                expected: format!("{value} {unit}"),
                actual: read_out.trim().to_string(),
            });
        }
        // On resistance, OUT? returns the characterized standard value (within ~0.2% of nominal);
        // on V/A, OUT? matches programmed setpoint tightly.
        let tol = if is_res { 0.01 } else { 1e-5 };
        if value.abs() == 0.0 {
            let abs_tol = if is_res || unit.eq_ignore_ascii_case("V") {
                1e-4
            } else {
                1e-6
            };
            if rb_val.abs() > abs_tol {
                return Err(FlukeError::Verification {
                    expected: format!("{value} {unit}"),
                    actual: format!("{rb_val} {rb_unit}"),
                });
            }
        } else if ((rb_val - value).abs() / value.abs()) > tol {
            return Err(FlukeError::Verification {
                expected: format!("{value} {unit}"),
                actual: format!("{rb_val} {rb_unit}"),
            });
        }
        if (rb_freq - freq_hz).abs() > 0.05 {
            return Err(FlukeError::Verification {
                expected: format!("{freq_hz} HZ"),
                actual: format!("{rb_freq} HZ"),
            });
        }
        if isr.extsense != effective_ext_sense {
            return Err(FlukeError::Verification {
                expected: format!("EXTSENSE={effective_ext_sense}"),
                actual: format!("EXTSENSE={}", isr.extsense),
            });
        }

        let live_uncert_ppm = if rb_val.abs() > 0.0 {
            self.query_live_uncert(rb_val).ok().map(|u| u.ppm)
        } else {
            None
        };

        let updated = match &mut self.live_state {
            Some(st) => {
                st.updated_at = Utc::now();
                st.state_certainty = crate::HardwareStateCertainty::Verified;
                st.operate = isr.operate;
                st.high_voltage_active = false;
                st.function = Some(func);
                st.output_value = rb_val;
                st.output_unit = rb_unit;
                st.frequency_hz = rb_freq;
                st.active_range = read_range;
                st.range_locked = range_lock;
                st.ext_sense = isr.extsense;
                st.ext_guard = isr.extguard;
                st.cur_post = cur_post.label().to_string();
                st.live_uncert_ppm = live_uncert_ppm;
                st.clone()
            }
            None => {
                let st = CalibratorLiveState {
                    updated_at: Utc::now(),
                    cur_post: cur_post.label().to_string(),
                    live_uncert_ppm,
                    state_certainty: crate::HardwareStateCertainty::Verified,
                    model: CalibratorModel::Fluke5720A,
                    serial: String::new(),
                    firmware: String::new(),
                    operate: isr.operate,
                    high_voltage_active: false,
                    function: Some(func),
                    output_value: rb_val,
                    output_unit: rb_unit,
                    frequency_hz: rb_freq,
                    active_range: read_range,
                    range_locked: range_lock,
                    ext_sense: isr.extsense,
                    ext_guard: isr.extguard,
                    boost_5725a: false,
                    cal_switch_enabled: None,
                    cal_temp_c: None,
                    last_fault: None,
                };
                self.live_state = Some(st.clone());
                st
            }
        };

        Ok(updated)
    }

    /// Non-destructive check of `*STB?` bit 3 (`0x08`) indicating one or more queued faults
    /// without popping `FAULT?`.
    pub fn has_pending_fault(&mut self) -> Result<bool, FlukeError> {
        let t = self.cmd_timeout();
        if let Ok(stb) = self.sess_mut()?.read_stb() {
            if (stb & 0x08) != 0 {
                return Ok(true);
            }
        }
        let stb_str = self.sess_mut()?.query("*STB?", t)?;
        let stb_val = stb_str.trim().parse::<u8>().unwrap_or(0);
        Ok((stb_val & 0x08) != 0)
    }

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
        let max_secs: u64 = if has_5725a { 5400 } else { 3600 };
        let is_sim = self.is_simulated_endpoint();
        let poll_interval = if is_sim {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(1000)
        };

        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        self.sess_mut()?.write("*CLS", t)?;
        self.sess_mut()?.write("*ESE 1", t)?;
        self.sess_mut()?.write("CAL_CHK; *OPC", t)?;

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
                    cal5700_transport::TransportError::Timeout(Duration::from_secs(max_secs)),
                ));
            }
            on_progress(elapsed, max_secs);

            // Out-of-band IEEE-488.1 Serial Poll (`SPOLL`): never interrupts `CAL_CHK`.
            // Wait specifically for `ESB` (`0x20`, latched by `*OPC` -> `ESR` bit 0 via `*ESE 1`)
            // so mid-run range shift faults (`EAV` `0x08`) do not terminate polling prematurely.
            let stb = self.sess_mut()?.read_stb()?;
            if (stb & 0x20) != 0 {
                break;
            }
            std::thread::sleep(poll_interval);
        }

        let _ = self.sess_mut()?.query("*ESR?", t);
        let faults = self.drain_faults()?;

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
            .query("CAL_RPT? CHECK", t_sw.max(Duration::from_secs(20)))
            .unwrap_or_default();
        let cal_shift_extra = self
            .sess_mut()?
            .query("CAL_SHIFT?", t)
            .ok()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let _ = self.drain_faults();

        let mut combined_report = rpt_check.trim().to_string();
        if !cal_shift_extra.is_empty() && !combined_report.contains(&cal_shift_extra) {
            if !combined_report.is_empty() {
                combined_report.push('\n');
            }
            combined_report.push_str(&cal_shift_extra);
        }
        let shifts = parse_calcheck_shifts(&combined_report);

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
            raw_report: combined_report,
            shifts,
            faults,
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
        let mut combined_report = raw_rpt.trim().to_string();
        if check_set {
            let cal_shift_extra = self
                .sess_mut()?
                .query("CAL_SHIFT?", t)
                .ok()
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            if !cal_shift_extra.is_empty() && !combined_report.contains(&cal_shift_extra) {
                if !combined_report.is_empty() {
                    combined_report.push('\n');
                }
                combined_report.push_str(&cal_shift_extra);
            }
        }
        let faults = self.drain_faults().unwrap_or_default();
        let shifts = parse_calcheck_shifts(&combined_report);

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
            raw_report: combined_report,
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
                    cal5700_transport::TransportError::Timeout(Duration::from_secs(max_secs)),
                ));
            }
            on_progress(elapsed, est_secs);

            let stb = self.sess_mut()?.read_stb()?;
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
                let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
                return Err(FlukeError::Cancelled);
            }

            let elapsed = start.elapsed().as_secs();
            if elapsed > max_secs {
                let _ = self.sess_mut()?.clear();
                let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
                return Err(FlukeError::Transport(
                    cal5700_transport::TransportError::Timeout(Duration::from_secs(max_secs)),
                ));
            }
            on_progress(elapsed, max_secs);

            let stb = self.sess_mut()?.read_stb()?;
            if (stb & 0x10) != 0 {
                break;
            }
            std::thread::sleep(poll_interval);
        }

        let reply = self.sess_mut()?.read_to_eoi(t_sw)?;
        let status_code = reply.trim().parse::<i32>().unwrap_or(0);
        let faults = self.drain_faults()?;
        Ok((status_code, faults))
    }

    pub fn drain_faults(&mut self) -> Result<Vec<(u16, String)>, FlukeError> {
        let t = self.post_switch_timeout();
        let mut faults = Vec::new();
        for _pass in 0..32 {
            let code_str = self.sess_mut()?.query("FAULT?", t)?;
            let Ok(code) = code_str.trim().parse::<u16>() else {
                break;
            };
            if code == 0 {
                break;
            }
            let explanation = self
                .sess_mut()?
                .query(&format!("EXPLAIN? {code}"), t)?
                .trim()
                .trim_matches('"')
                .to_string();
            faults.push((code, explanation));
        }
        if let Some(last) = faults.last() {
            if let Some(st) = &mut self.live_state {
                st.last_fault = Some(last.clone());
                if faults
                    .iter()
                    .any(|(c, _)| matches!(*c, 838 | 839 | 845 | 850 | 851 | 855))
                {
                    st.cal_switch_enabled = Some(false);
                }
            }
        }
        Ok(faults)
    }

    pub fn standby(&mut self) -> Result<(), FlukeError> {
        let t_sw = self.post_switch_timeout();
        if self.sess_mut()?.is_desync_suspected() {
            let _ = self.sess_mut()?.clear();
        }
        // `STBY` is an Overlapped command on Fluke 5700A/5720A/5730A while `ISR?` is Sequential.
        // Always append `; *WAI` and poll `ISR?` bit 0 if the physical output relay is still opening.
        self.sess_mut()?.write("STBY; *WAI", t_sw)?;

        let mut isr = IsrState::parse(0);
        for attempt in 0..10 {
            let isr_str = self.sess_mut()?.query("ISR?", t_sw)?;
            let isr_val: u16 = isr_str.trim().parse().unwrap_or(0);
            isr = IsrState::parse(isr_val);
            if !isr.operate {
                break;
            }
            if attempt < 9 && !self.is_simulated_endpoint() {
                std::thread::sleep(Duration::from_millis(120));
            } else if attempt == 4 {
                let _ = self.sess_mut()?.write("STBY; *WAI", t_sw);
            }
        }

        if isr.operate {
            return Err(FlukeError::Safety(
                "Failed to enter STBY: ISR reports operate is still true".to_string(),
            ));
        }

        self.armed_by_session = false;
        self.active_cal_rng_nominal = None;
        if let Some(st) = &mut self.live_state {
            st.operate = false;
            st.high_voltage_active = false;
            st.updated_at = Utc::now();
        }
        Ok(())
    }

    pub fn restore_safe_idle_state(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        self.sess_mut()?.write("RANGELCK OFF; *WAI", t)?;
        self.sess_mut()?.write("EXTSENSE OFF; *WAI", t)?;
        let _ = self.sess_mut()?.write("EXTGUARD OFF; *WAI", t);
        self.sess_mut()?.write("CUR_POST NORMAL; *WAI", t)?;
        self.sess_mut()?.write("OUT 0 V, 0 HZ; *WAI", t_sw)?;
        let _ = self.drain_faults();
        let _ = self.snapshot_metadata();
        Ok(())
    }

    pub fn operate(&mut self) -> Result<(), FlukeError> {
        let t = self.cmd_timeout();
        let t_sw = self.post_switch_timeout();
        // Always read back `OUT?` directly from the calibrator and verify it lies within the
        // active safe input envelope BEFORE closing output relays (`OPER`).
        let out_rb = self.sess_mut()?.query("OUT?", t)?;
        let (rb_val, rb_unit, rb_freq) =
            parse_out(&out_rb).map_err(|e| FlukeError::Parse(e.to_string()))?;
        if let Err(e) = self.validate_output_for_mode(&rb_unit, rb_val, rb_freq) {
            let _ = self.standby();
            return Err(e);
        }

        self.armed_by_session = true;
        self.sess_mut()?.write("OPER; *WAI", t_sw)?;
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
        let isr_val: u16 = self
            .sess_mut()?
            .query("ISR?", t_sw)
            .map_err(|e| {
                let _ = self.standby();
                FlukeError::Transport(e)
            })?
            .trim()
            .parse()
            .unwrap_or(0);
        let isr = IsrState::parse(isr_val);
        if !isr.operate {
            let _ = self.standby();
            return Err(FlukeError::Verification {
                expected: "OPER (ISR bit 0 = 1)".to_string(),
                actual: format!("STBY (ISR={isr_val})"),
            });
        }
        if let Some(st) = &mut self.live_state {
            st.operate = true;
            st.output_value = rb_val;
            st.output_unit = rb_unit.clone();
            st.frequency_hz = rb_freq;
            st.high_voltage_active = rb_unit.eq_ignore_ascii_case("V") && rb_val.abs() > 100.0;
            st.updated_at = Utc::now();
        }
        Ok(())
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
        let formatted_arg = if sanitized.chars().all(|c| c.is_ascii_digit()) {
            sanitized
        } else {
            format!("\"{sanitized}\"")
        };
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

    pub fn run_zero_cal(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        self.unlock_5730a_if_needed()?;
        let t_sw = self.post_switch_timeout();
        self.sess_mut()?.write("CAL_ZERO", t_sw)?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(300))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn run_artifact_ref_step(&mut self, true_value: f64, unit: &str) -> Result<(), FlukeError> {
        self.unlock_5730a_if_needed()?;
        let t_sw = self.post_switch_timeout();
        self.sess_mut()?.write(
            &format!("CAL_REF {true_value:.8} {unit}; *WAI"),
            t_sw.max(Duration::from_secs(60)),
        )?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(120))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn run_cal_adj(&mut self) -> Result<(), FlukeError> {
        let t_sw = self.post_switch_timeout();
        self.sess_mut()?
            .write("CAL_ADJ; *WAI", t_sw.max(Duration::from_secs(60)))?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(600))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn run_cal_check(&mut self) -> Result<(), FlukeError> {
        self.standby()?;
        let chk_timeout = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(240)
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
    /// queries `CAL_DATE? CAL`, `CAL_DATE? ZERO`, `CAL_DAYS? CAL`, `CAL_TEMP? CAL`, and `CAL_RPT? CHECK`
    /// (plus `CAL_SHIFT?` when non-empty), and parses constant/range shift entries.
    pub fn execute_cal_check(&mut self) -> Result<CalCheckExecution, FlukeError> {
        self.standby()?;
        if self.live_state.is_none() {
            let _ = self.identify();
        }
        let is_sim = self.is_simulated_endpoint();
        let chk_timeout = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(240)
        };
        let t_sw = self.post_switch_timeout();
        let t = self.cmd_timeout();

        self.sess_mut()?.write("CAL_CHK; *WAI", chk_timeout)?;
        let _ = self.sess_mut()?.query("*OPC?", chk_timeout);
        let faults = self.drain_faults()?;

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
            .query("CAL_RPT? CHECK", t_sw.max(Duration::from_secs(20)))
            .unwrap_or_default();
        let cal_shift_extra = self
            .sess_mut()?
            .query("CAL_SHIFT?", t)
            .ok()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        // Clear any benign fault if CAL_SHIFT? without parameter was rejected on a specific ROM revision
        let _ = self.drain_faults();

        let mut combined_report = rpt_check.trim().to_string();
        if !cal_shift_extra.is_empty() && !combined_report.contains(&cal_shift_extra) {
            if !combined_report.is_empty() {
                combined_report.push('\n');
            }
            combined_report.push_str(&cal_shift_extra);
        }
        let shifts = parse_calcheck_shifts(&combined_report);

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
            raw_report: combined_report,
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
            Duration::from_secs(180)
        };
        let reply = self.sess_mut()?.query("*TST?", tst_timeout)?;
        let status_code = reply.trim().parse::<i32>().unwrap_or(0);
        let faults = self.drain_faults()?;
        Ok((status_code, faults))
    }

    pub fn read_cal_shifts(&mut self, check_set: bool) -> Result<String, FlukeError> {
        let cmd = if check_set {
            "CAL_RPT? CHECK"
        } else {
            "CAL_RPT? CAL"
        };
        let t_sw = self.post_switch_timeout();
        Ok(self.sess_mut()?.query(cmd, t_sw)?)
    }

    pub fn commit_cal_store(&mut self) -> Result<(), FlukeError> {
        self.unlock_5730a_if_needed()?;
        let t_sw = self.post_switch_timeout();
        self.sess_mut()?.write("CAL_STORE; *WAI", t_sw)?;
        let _ = self.sess_mut()?.query("*OPC?", Duration::from_secs(60))?;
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
        let eff_unit = if unit.is_empty() { "OHM" } else { unit };
        let expected_freq = if range_token.trim().to_ascii_uppercase().starts_with("AC") {
            1000.0
        } else {
            0.0
        };
        self.validate_output_for_mode(eff_unit, cal_value, expected_freq)?;
        self.standby()?;
        self.unlock_5730a_if_needed()?;

        self.sess_mut()?.write("RANGELCK OFF; *WAI", t)?;
        self.sess_mut()?.write("EXTSENSE OFF; *WAI", t)?;

        let cal_cmd = format!("CAL_RNG {range_token}, {cal_value}{unit}; *WAI");
        self.sess_mut()?.write(&cal_cmd, t_sw)?;

        let read_range = self.sess_mut()?.query("RANGE?", t_sw)?.trim().to_string();
        let r_upper = read_range.to_ascii_uppercase();

        if matches!(eff_unit, "A" | "MA" | "UA") {
            let auto_aux = cur_post_aux || cal_value.abs() <= 2.2;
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
            || (r_upper.starts_with("OHM") && cal_value >= 50e6);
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

        if matches!(eff_unit, "A" | "MA" | "UA") {
            let cp_rb = self.sess_mut()?.query("CUR_POST?", t)?;
            let expected_cp = if cur_post_aux || cal_value.abs() <= 2.2 {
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
            st.ext_sense = ext_sense;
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
            || delta.abs() > cal5700_transport::MAX_INCR_DELTA_ABS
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
        self.sess_mut()?
            .write("FORMAT RNG; *WAI", Duration::from_secs(60))?;
        let faults = self.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }

    pub fn query_live_uncert(&mut self, nominal: f64) -> Result<NormalizedUncert, FlukeError> {
        let t = self.cmd_timeout();
        let uncert = self.sess_mut()?.query("UNCERT?", t)?;
        parse_and_normalize_uncert(&uncert, nominal).map_err(FlukeError::Parse)
    }

    pub fn read_constant_list(
        &mut self,
        keyword: &str,
    ) -> Result<BTreeMap<String, f64>, FlukeError> {
        let list_t = self.io_timeout.max(Duration::from_secs(45));
        let out = self
            .sess_mut()?
            .query(&format!("CAL_CLST? {keyword}"), list_t)?;
        let mut map = BTreeMap::new();
        for line in out.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = if line.contains(',') {
                line.splitn(2, ',').collect()
            } else {
                let p: Vec<&str> = line.split_whitespace().collect();
                if p.len() >= 2 {
                    vec![p[0], p[1]]
                } else {
                    vec![]
                }
            };
            if parts.len() == 2 {
                let name = parts[0].trim().trim_matches('"').to_string();
                let val_str = parts[1].trim().trim_matches('"').trim();
                if !name.is_empty() {
                    if let Ok(val) = val_str.parse::<f64>() {
                        map.insert(name, val);
                    }
                }
            }
        }
        Ok(map)
    }

    pub fn read_setup_list(&mut self) -> Result<BTreeMap<String, String>, FlukeError> {
        let t_sw = self.post_switch_timeout();
        let out = self.sess_mut()?.query("CAL_SLST? CAL", t_sw)?;
        let mut map = BTreeMap::new();
        for line in out.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = if line.contains(',') {
                line.splitn(2, ',').collect()
            } else {
                let p: Vec<&str> = line.split_whitespace().collect();
                if p.len() >= 2 {
                    vec![p[0], p[1]]
                } else {
                    vec![]
                }
            };
            if parts.len() == 2 {
                let name = parts[0].trim().trim_matches('"').to_string();
                let val = parts[1].trim().trim_matches('"').to_string();
                map.insert(name, val);
            }
        }
        Ok(map)
    }
    pub fn query_limits(&mut self) -> Result<(f64, f64, f64, f64), FlukeError> {
        let t = self.cmd_timeout();
        let limit_str = self.sess_mut()?.query("LIMIT?", t)?;
        // Format: +1.1000000E+03,-1.1000000E+03,+2.2000000E+00,-2.2000000E+00
        let parts: Vec<&str> = limit_str.split(',').collect();
        if parts.len() >= 4 {
            let v_max = parts[0].trim().parse::<f64>().unwrap_or(1100.0);
            let v_min = parts[1].trim().parse::<f64>().unwrap_or(-1100.0);
            let a_max = parts[2].trim().parse::<f64>().unwrap_or(2.2);
            let a_min = parts[3].trim().parse::<f64>().unwrap_or(-2.2);
            Ok((v_max, v_min, a_max, a_min))
        } else {
            Err(FlukeError::Parse(format!(
                "LIMIT? returned unexpected format: {limit_str}"
            )))
        }
    }

    pub fn set_voltage_current_limits(
        &mut self,
        v_max: f64,
        v_min: f64,
        a_max: f64,
        a_min: f64,
    ) -> Result<(), FlukeError> {
        if !v_max.is_finite() || !v_min.is_finite() || !a_max.is_finite() || !a_min.is_finite() {
            return Err(FlukeError::Safety(
                "LIMIT arguments must be finite".to_string(),
            ));
        }
        let t = self.cmd_timeout();
        // Fluke 5700A/5720A/5730A Operators Manual p. 6-34:
        // `LIMIT?` returns 4 parameters (vmax,vmin,amax,amin), whereas `LIMIT` accepts ONLY 2
        // parameters of the same unit per command (`LIMIT <pos> V, <neg> V` and `LIMIT <pos> A, <neg> A`).
        self.sess_mut()?
            .write(&format!("LIMIT {:.8e} V, {:.8e} V", v_max, v_min), t)?;
        let faults_v = self.drain_faults()?;
        if !faults_v.is_empty() {
            return Err(FlukeError::Faults(faults_v));
        }
        self.sess_mut()?
            .write(&format!("LIMIT {:.8e} A, {:.8e} A", a_max, a_min), t)?;
        let faults_a = self.drain_faults()?;
        if !faults_a.is_empty() {
            return Err(FlukeError::Faults(faults_a));
        }
        if let Some(st) = &mut self.live_state {
            st.last_fault = None;
        }
        Ok(())
    }
}

impl Drop for Fluke5700Driver {
    fn drop(&mut self) {
        if self.armed_by_session || self.live_state.as_ref().is_some_and(|s| s.operate) {
            let _ = self.standby();
        }
    }
}

/// RAII guard for service-level `WIZARD ELBERETH` constant inspection and restore.
/// Guarantees `WIZARD X` relock on drop even if an error or panic occurs mid-restore.
pub struct WizardSession<'a> {
    driver: &'a mut Fluke5700Driver,
}

impl<'a> WizardSession<'a> {
    pub fn enter(driver: &'a mut Fluke5700Driver) -> Result<Self, FlukeError> {
        let t = driver.cmd_timeout();
        driver.sess_mut()?.write("WIZARD ELBERETH", t)?;
        let faults = driver.drain_faults()?;
        if !faults.is_empty() {
            let _ = driver.sess_mut()?.write("WIZARD X", t);
            return Err(FlukeError::Faults(faults));
        }
        Ok(Self { driver })
    }

    /// Queries `GETCCO <name_or_id>`, parsing the 5 V1.4 sets:
    /// `[RAM, EEPROM, DEFAULT, PREVIOUS, CALCHECK]`.
    /// Handles both real V1.4 single-line `"RAM",val,"EEPROM",val,...` format and multi-line format.
    pub fn get_cco_all_sets(&mut self, name_or_id: &str) -> Result<[f64; 5], FlukeError> {
        let t = self.driver.cmd_timeout();
        let out = self
            .driver
            .sess_mut()?
            .query(&format!("GETCCO {name_or_id}"), t)?;
        let mut sets = [f64::NAN; 5];
        let mut positional_idx = 0usize;
        let mut pending_key: Option<String> = None;

        for raw_tok in out.split([',', '\n', '\r']) {
            let tok = raw_tok.trim();
            if tok.is_empty() {
                continue;
            }
            let unquoted = tok.trim_matches('"').trim();
            if unquoted.is_empty() {
                continue;
            }
            if let Ok(num) = unquoted.parse::<f64>() {
                if let Some(key) = pending_key.take() {
                    match key.as_str() {
                        "RAM" => sets[0] = num,
                        "EEPROM" => sets[1] = num,
                        "DEFAULT" => sets[2] = num,
                        "PREVIOUS" => sets[3] = num,
                        "CALCHECK" => sets[4] = num,
                        _ => {
                            if positional_idx < 5 {
                                sets[positional_idx] = num;
                                positional_idx += 1;
                            }
                        }
                    }
                } else if positional_idx < 5 {
                    sets[positional_idx] = num;
                    positional_idx += 1;
                }
            } else {
                pending_key = Some(unquoted.to_ascii_uppercase());
            }
        }

        if sets.iter().all(|v| v.is_finite()) {
            Ok(sets)
        } else {
            Err(FlukeError::Parse(format!(
                "GETCCO {name_or_id} did not return all 5 sets: {out:?}"
            )))
        }
    }

    /// Writes a single constant into `RAM` + active `EEPROM` bank via V1.4 comma-separated
    /// `SETCCO <name>, <val>` and immediately verifies Set 2 (`EEPROM`) readback via `GETCCO`.
    pub fn set_cco_verified(&mut self, name: &str, value: f64) -> Result<f64, FlukeError> {
        let name = name.trim();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(FlukeError::Safety(format!("Invalid CCO name: `{name}`")));
        }
        if !value.is_finite() {
            return Err(FlukeError::Safety("CCO value must be finite".to_string()));
        }
        let t = self.driver.cmd_timeout();
        self.driver
            .sess_mut()?
            .write(&format!("SETCCO {name}, {value:.12e}"), t)?;
        let faults = self.driver.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }

        let sets = self.get_cco_all_sets(name)?;
        let eeprom_rb = sets[1];
        let rel_err = if value.abs() > 0.0 {
            (eeprom_rb - value).abs() / value.abs()
        } else {
            0.0
        };
        let abs_err = (eeprom_rb - value).abs();

        if rel_err > 1e-7 && abs_err > 1e-14 {
            Err(FlukeError::Verification {
                expected: format!("{value:.12e}"),
                actual: format!("{eeprom_rb:.12e}"),
            })
        } else {
            Ok(eeprom_rb)
        }
    }

    pub fn relock_verified(self) -> Result<(), FlukeError> {
        let s = self;
        let t = s.driver.cmd_timeout();
        s.driver.sess_mut()?.write("WIZARD X", t)?;
        let faults = s.driver.drain_faults()?;
        if !faults.is_empty() {
            return Err(FlukeError::Faults(faults));
        }
        Ok(())
    }
}

impl<'a> Drop for WizardSession<'a> {
    fn drop(&mut self) {
        let t = self.driver.cmd_timeout();
        if let Ok(s) = self.driver.sess_mut() {
            let _ = s.write("WIZARD X", t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cal5700_transport::{EndpointConfig, WriteGateMode};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct SharedLog {
        cmds: Arc<Mutex<Vec<String>>>,
        replies: Arc<Mutex<VecDeque<String>>>,
        stb: u8,
    }

    struct MockSession {
        ep: EndpointConfig,
        log: SharedLog,
    }

    impl MockSession {
        fn new(replies: Vec<&str>) -> (Self, Arc<Mutex<Vec<String>>>) {
            let cmds = Arc::new(Mutex::new(Vec::new()));
            let q = Arc::new(Mutex::new(replies.into_iter().map(String::from).collect()));
            (
                Self {
                    ep: EndpointConfig::default_calibrator_visa(),
                    log: SharedLog {
                        cmds: cmds.clone(),
                        replies: q,
                        stb: 0,
                    },
                },
                cmds,
            )
        }
    }

    impl GpibSession for MockSession {
        fn target_name(&self) -> &str {
            "mock5720a"
        }
        fn endpoint(&self) -> &EndpointConfig {
            &self.ep
        }
        fn gate_mode(&self) -> WriteGateMode {
            WriteGateMode::CalibrationUnlocked {
                allow_hv_above_100v: true,
                allow_wizard_cco: true,
            }
        }
        fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
        fn is_desync_suspected(&self) -> bool {
            false
        }
        fn write(&mut self, cmd: &str, _t: Duration) -> Result<(), TransportError> {
            self.log.cmds.lock().unwrap().push(cmd.to_string());
            Ok(())
        }
        fn read_to_eoi(&mut self, _t: Duration) -> Result<String, TransportError> {
            Ok(self
                .log
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_default())
        }
        fn read_stb(&mut self) -> Result<u8, TransportError> {
            Ok(self.log.stb)
        }
        fn clear(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
    }

    #[test]
    fn program_extsense_clears_off_before_100mohm_and_enables_on_after_1ohm_out() {
        // 1. 100 MOhm: `EXTSENSE OFF` MUST precede `OUT 100000000 OHM` so stepping out of `19 MOhm` 4W
        //    never trips V1.4 Fault 835 (`Can't Use Ext Sense On Selected Range`), and stays OFF after!
        let (mock, cmds) = MockSession::new(vec![
            "0",                    // ISR? inside standby()
            "OHM100M",              // RANGE? immediately after OUT
            "0",                    // FAULT?
            "+1.0000120E+08,OHM,0", // OUT?
            "OHM100M",              // RANGE?
            "6144",                 // ISR? (4096 | 2048, extsense = 0, stby)
            "25.0,PPM,99",          // UNCERT?
        ]);
        let mut drv = Fluke5700Driver::new(Box::new(mock));
        let st = drv
            .program_and_verify_output(CalFunction::Resistance4W, 100e6, 0.0, true, false, false)
            .unwrap();
        assert!(!st.ext_sense);
        assert_eq!(st.active_range, "OHM100M");

        let log = cmds.lock().unwrap().clone();
        let es_off_idx = log
            .iter()
            .position(|c| c.starts_with("EXTSENSE OFF"))
            .unwrap();
        let out_idx = log.iter().position(|c| c.starts_with("OUT ")).unwrap();
        assert!(
            es_off_idx < out_idx,
            "EXTSENSE OFF must precede OUT 100M to prevent V1.4 Fault 835: {log:?}"
        );
        assert!(
            !log.iter().any(|c| c.starts_with("EXTSENSE ON")),
            "100 MOhm must never assert EXTSENSE ON: {log:?}"
        );

        // 2. 1 Ohm 4W: `OUT 1 OHM` MUST precede `EXTSENSE ON` (`#4673`) so stepping from `DC220MV` or
        //    `100 MOhm` into 4W Ohms switches function/range BEFORE enabling external sense!
        let (mock_1r, cmds_1r) = MockSession::new(vec![
            "0",                    // ISR? inside standby()
            "OHM1",                 // RANGE? immediately after OUT
            "0",                    // FAULT?
            "+1.0000150E+00,OHM,0", // OUT?
            "OHM1",                 // RANGE?
            "6148",                 // ISR? (4096 | 2048 | 4 = extsense ON, stby)
            "12.0,PPM,99",          // UNCERT?
        ]);
        let mut drv_1r = Fluke5700Driver::new(Box::new(mock_1r));
        let st_1r = drv_1r
            .program_and_verify_output(CalFunction::Resistance4W, 1.0, 0.0, true, false, false)
            .unwrap();
        assert!(st_1r.ext_sense);
        let log_1r = cmds_1r.lock().unwrap().clone();
        let out_1r_idx = log_1r.iter().position(|c| c.starts_with("OUT ")).unwrap();
        let es_on_idx = log_1r
            .iter()
            .position(|c| c.starts_with("EXTSENSE ON"))
            .unwrap();
        assert!(
            out_1r_idx < es_on_idx,
            "OUT 1 OHM must precede EXTSENSE ON (#4673): {log_1r:?}"
        );
    }

    #[test]
    fn wizard_session_parses_multiline_getcco_and_relocks_on_drop() {
        let cco_reply = concat!(
            "\"RAM\",+1.0000150E+00\n",
            "\"EEPROM\",+1.0000150E+00\n",
            "\"DEFAULT\",+1.0000000E+00\n",
            "\"PREVIOUS\",+1.0000000E+00\n",
            "\"CALCHECK\",+1.0000000E+00\n"
        );
        let (mock, cmds) = MockSession::new(vec![
            "0",       // FAULT? on WIZARD ELBERETH
            "0",       // FAULT? on SETCCO
            cco_reply, // GETCCO TW1
        ]);
        let mut drv = Fluke5700Driver::new(Box::new(mock));
        {
            let mut wiz = WizardSession::enter(&mut drv).unwrap();
            let rb = wiz.set_cco_verified("TW1", 1.000015).unwrap();
            assert!((rb - 1.000015).abs() < 1e-12);
        }
        let log = cmds.lock().unwrap().clone();
        assert_eq!(log.first().unwrap(), "WIZARD ELBERETH");
        assert_eq!(log.last().unwrap(), "WIZARD X");
    }

    #[test]
    fn driver_blocks_unsafe_3458a_voltages_and_aborts_oper_on_unsafe_readback() {
        // 1. Direct requests exceeding 3458A DCV (1000 V) or ACV (700 V RMS / 1000 V pk) are refused before bus I/O
        let (mock, cmds) = MockSession::new(vec![]);
        let mut drv = Fluke5700Driver::new(Box::new(mock));
        assert!(drv
            .program_and_verify_output(CalFunction::AcVolts, 750.0, 1000.0, false, false, false)
            .is_err());
        assert!(drv
            .program_and_verify_output(CalFunction::DcVolts, 1050.0, 0.0, false, false, false)
            .is_err());
        assert!(drv.begin_range_cal("AC1100V", 750.0, "V", false).is_err());
        assert!(
            cmds.lock().unwrap().iter().all(|c| c.starts_with("STBY")),
            "Only STBY may be sent when rejecting unsafe setpoints"
        );

        // 2. If hardware OUT? readback before OPER reports an unsafe AC HV output (1000 V @ 1 kHz),
        //    operate() must refuse to send OPER, command STBY, and return an error.
        let (mock_ro, cmds_ro) = MockSession::new(vec![
            "+1.0000000E+03,V,1000", // OUT? readback inside operate() -> unsafe 1414 V pk!
            "0",                     // ISR? inside standby()
        ]);
        let mut drv_ro = Fluke5700Driver::new(Box::new(mock_ro));
        assert!(drv_ro.operate().is_err());
        let sent = cmds_ro.lock().unwrap().clone();
        assert!(
            !sent.iter().any(|c| c.contains("OPER")),
            "OPER must never be sent when OUT? readback exceeds 3458A specs: {sent:?}"
        );
        assert!(
            sent.iter().any(|c| c.starts_with("STBY")),
            "Driver must force STBY on unsafe OUT? readback: {sent:?}"
        );
    }

    #[test]
    fn extguard_curpost_calcheck_csv_and_selftest() {
        let rpt = concat!(
            "DC11V, +0.42\n",
            "DC22V, -0.18\n",
            "OHM10K, +0.31\n",
            "AC2_2V, -1.25\n"
        );
        let (mock, cmds) = MockSession::new(vec![
            "0",                       // FAULT? after EXTGUARD ON
            "0",                       // FAULT? after CUR_POST IB5725
            "IB5725",                  // CUR_POST? readback verification
            "0",                       // ISR? inside standby() for execute_cal_check
            "FLUKE,5720A,0000100,1.4", // *IDN?
            "0",                       // ISR? inside snapshot_metadata()
            "0,V,0",                   // OUT?
            "DC11V",                   // RANGE?
            "\"15 MAY 25\"",           // CAL_DATE? CAL
            "\"01 DEC 26\"",           // CAL_DATE? ZERO
            "23.15",                   // CAL_TEMP? CAL
            "365",                     // CAL_INTV?
            "99",                      // CAL_CONF?
            "NORMAL",                  // CUR_POST?
            "1",                       // *OPC?
            "0",                       // FAULT?
            "\"15 MAY 25\"",           // CAL_DATE? CAL
            "\"01 DEC 26\"",           // CAL_DATE? ZERO
            "198",                     // CAL_DAYS? CAL
            "23.15",                   // CAL_TEMP? CAL
            rpt,                       // CAL_RPT? CHECK
            "",                        // CAL_SHIFT?
            "0",                       // FAULT? cleanup
            "0",                       // ISR? inside standby() for execute_self_test
            "0",                       // *TST?
            "0",                       // FAULT?
        ]);
        let mut drv = Fluke5700Driver::new(Box::new(mock));
        drv.set_ext_guard(true).unwrap();
        drv.set_current_post(CurrentPostSelection::Boost5725A)
            .unwrap();

        let exec = drv.execute_cal_check().unwrap();
        assert_eq!(exec.serial, "0000100");
        assert_eq!(exec.cal_days, 198);
        assert!((exec.cal_temp_c - 23.15).abs() < 1e-6);
        assert_eq!(exec.shifts.len(), 4);
        assert_eq!(exec.shifts[0].constant_or_range, "DC11V");
        assert!((exec.shifts[0].shift_ppm_or_val - 0.42).abs() < 1e-6);

        let tmp = std::env::temp_dir().join("cal5700_calcheck_csv_unit_test");
        let _ = std::fs::remove_dir_all(&tmp);
        let csv_path = append_calcheck_csv(&tmp, &exec).unwrap();
        let loaded = load_calcheck_csv(&csv_path).unwrap();
        assert_eq!(loaded.len(), 4);
        assert_eq!(loaded[2].constant_or_range, "OHM10K");
        let _ = std::fs::remove_dir_all(&tmp);

        let (tst_code, tst_faults) = drv.execute_self_test().unwrap();
        assert_eq!(tst_code, 0);
        assert!(tst_faults.is_empty());

        let sent = cmds.lock().unwrap().clone();
        assert!(sent.contains(&"EXTGUARD ON".to_string()));
        assert!(sent.contains(&"CUR_POST IB5725".to_string()));
        assert!(sent.contains(&"CAL_CHK; *WAI".to_string()));
    }
}
