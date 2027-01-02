//! Fluke 5700A / 5720A / 5730A identification, queries, fault draining and reply parsing.

use super::{CalCheckShiftEntry, CalibratorMetadata, Fluke5700Driver, FlukeError};
use crate::units::{
    fluke_idn_has_5725a, parse_and_normalize_uncert, parse_idn, parse_opt, parse_out, IsrState,
    NormalizedUncert,
};
use crate::CalibratorLiveState;
use chrono::Utc;
use std::collections::BTreeMap;
use std::time::Duration;

/// Fluke 5700A / 5720A / 5730A diagnostic code for missing optional Wideband A5/A6 assemblies
/// (Operators Manual Appendix A, 3900-Level Self Diagnostics: `3904 — Optional Assemblies A5/A6 Are Missing`).
pub const FLUKE_57XX_FAULT_OPTIONAL_A5_A6_MISSING: u16 = 3904;

/// Returns `true` when a Fluke 5700A/5720A/5730A fault queue entry is purely informational
/// rather than a hardware error (specifically code `3904`: Optional Assemblies A5/A6 Are Missing).
pub fn is_fluke_57xx_info_fault(code: u16, explanation: &str) -> bool {
    if code == FLUKE_57XX_FAULT_OPTIONAL_A5_A6_MISSING {
        return true;
    }
    let up = explanation.to_ascii_uppercase();
    up.contains("A5/A6") && up.contains("MISSING")
}

/// Returns `true` when a raw GPIB bus payload refers to the informational Option A5/A6 missing
/// notice (`3904` / `"Optional Assemblies A5/A6 Are Missing"`).
pub fn is_fluke_57xx_info_bus_payload(payload: &str) -> bool {
    let up = payload.to_ascii_uppercase();
    let trim = up.trim().trim_matches('"');
    trim == "3904" || trim == "EXPLAIN? 3904" || (up.contains("A5/A6") && up.contains("MISSING"))
}

impl Fluke5700Driver {
    pub fn identify(&mut self) -> Result<CalibratorLiveState, FlukeError> {
        let is_sim = self.is_simulated_endpoint();
        let _ = self.sess_mut()?.clear();
        if !is_sim {
            std::thread::sleep(Duration::from_millis(30));
        }
        let t = self.cmd_timeout();
        let idn_str = self.sess_mut()?.query("*IDN?", t)?;
        let (model, serial, firmware) = parse_idn(&idn_str).map_err(FlukeError::Parse)?;

        let boost_from_idn = fluke_idn_has_5725a(&firmware);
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
            boost_5725a: boost_from_idn,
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
            st.boost_5725a =
                fluke_idn_has_5725a(&st.firmware) || opts.iter().any(|o| o.contains("5725"));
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
        if let Some(last) = faults
            .iter()
            .rev()
            .find(|(c, e)| !is_fluke_57xx_info_fault(*c, e))
        {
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

    pub fn read_cal_shifts(&mut self, check_set: bool) -> Result<String, FlukeError> {
        let cmd = if check_set {
            "CAL_RPT? CHECK"
        } else {
            "CAL_RPT? CAL"
        };
        let rpt_timeout = self.post_switch_timeout().max(Duration::from_secs(60));
        let raw = self.sess_mut()?.query(cmd, rpt_timeout)?;
        let _ = self.drain_faults();
        Ok(clean_cal_rpt_text(&raw))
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

    /// Reads and parses the `CAL_SLST? CAL` (or `CHECK`) calibration shift list per
    /// Fluke 5700A/5720A Series II PN 601622 p. 5-23 & 5730A p. 6-23:
    /// a count line (`N`), followed by `N` range header lines, followed by lines of seven
    /// comma-separated floating-point shift values.
    pub fn read_cal_shift_list(&mut self, check_set: bool) -> Result<CalShiftList, FlukeError> {
        let t_sw = self.post_switch_timeout();
        let cmd = if check_set {
            "CAL_SLST? CHECK"
        } else {
            "CAL_SLST? CAL"
        };
        let out = self.sess_mut()?.query(cmd, t_sw)?;
        parse_cal_slst(&out).map_err(FlukeError::Parse)
    }

    pub fn read_setup_list(&mut self) -> Result<BTreeMap<String, String>, FlukeError> {
        let parsed = self.read_cal_shift_list(false)?;
        let mut map = BTreeMap::new();
        map.insert("range_count".to_string(), parsed.range_count.to_string());
        for (idx, range) in parsed.ranges.iter().enumerate() {
            let val = parsed
                .shift_rows
                .get(idx)
                .map(|row| {
                    row.iter()
                        .map(|v| format!("{v}"))
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();
            map.insert(range.clone(), val);
        }
        Ok(map)
    }

    pub fn query_limits(&mut self) -> Result<(f64, f64, f64, f64), FlukeError> {
        let t = self.cmd_timeout();
        let limit_str = self.sess_mut()?.query("LIMIT?", t)?;
        // Format: +1.1000000E+03,-1.1000000E+03,+2.2000000E+00,-2.2000000E+00
        let parts: Vec<&str> = limit_str.split(',').collect();
        if parts.len() >= 4 {
            let parse_lim = |raw: &str, name: &str| -> Result<f64, FlukeError> {
                let v = raw.trim().parse::<f64>().map_err(|e| {
                    FlukeError::Parse(format!(
                        "LIMIT? {name} parse error (`{raw}` in `{limit_str}`): {e}"
                    ))
                })?;
                if !v.is_finite() {
                    return Err(FlukeError::Parse(format!(
                        "LIMIT? {name} non-finite value (`{raw}` in `{limit_str}`)"
                    )));
                }
                Ok(v)
            };
            let v_max = parse_lim(parts[0], "v_max")?;
            let v_min = parse_lim(parts[1], "v_min")?;
            let a_max = parse_lim(parts[2], "a_max")?;
            let a_min = parse_lim(parts[3], "a_min")?;
            Ok((v_max, v_min, a_max, a_min))
        } else {
            Err(FlukeError::Parse(format!(
                "LIMIT? returned unexpected format: {limit_str}"
            )))
        }
    }
}

fn normalize_rpt_range_tokens(tokens: &[&str]) -> String {
    if tokens.is_empty() {
        return String::new();
    }
    if tokens.len() == 1 {
        let t = tokens[0].trim();
        let bytes = t.as_bytes();
        let mut split_at = bytes.len();
        while split_at > 0 && bytes[split_at - 1].is_ascii_alphabetic() {
            split_at -= 1;
        }
        if split_at > 0 && split_at < bytes.len() && t[..split_at].parse::<f64>().is_ok() {
            return format!("{} {}", &t[..split_at], &t[split_at..]);
        }
        return t.to_string();
    }
    tokens.join(" ")
}

fn parse_rel_shift_to_ppm(val_tok: &str, unit_tok: &str) -> Option<f64> {
    let val = val_tok.parse::<f64>().ok()?;
    if !val.is_finite() {
        return None;
    }
    if unit_tok.eq_ignore_ascii_case("ppm") {
        Some(val)
    } else if unit_tok == "%" || unit_tok.eq_ignore_ascii_case("pct") {
        Some(val * 10_000.0)
    } else if unit_tok.eq_ignore_ascii_case("db") {
        Some((10.0_f64.powf(val / 20.0) - 1.0) * 1.0e6)
    } else {
        None
    }
}

fn map_cardinal_ohm_label(ohms_si: f64, raw_val: &str, raw_unit: &str) -> String {
    if ohms_si.abs() < 0.1 {
        return "OHM 0 Ω".to_string();
    }
    const CARDINALS: &[(f64, &str)] = &[
        (1.0, "OHM 1 Ω"),
        (1.9, "OHM 1.9 Ω"),
        (10.0, "OHM 10 Ω"),
        (19.0, "OHM 19 Ω"),
        (100.0, "OHM 100 Ω"),
        (190.0, "OHM 190 Ω"),
        (1.0e3, "OHM 1 kΩ"),
        (1.9e3, "OHM 1.9 kΩ"),
        (10.0e3, "OHM 10 kΩ"),
        (19.0e3, "OHM 19 kΩ"),
        (100.0e3, "OHM 100 kΩ"),
        (190.0e3, "OHM 190 kΩ"),
        (1.0e6, "OHM 1 MΩ"),
        (1.9e6, "OHM 1.9 MΩ"),
        (10.0e6, "OHM 10 MΩ"),
        (19.0e6, "OHM 19 MΩ"),
        (100.0e6, "OHM 100 MΩ"),
    ];
    for &(nom, lbl) in CARDINALS {
        if ((ohms_si - nom).abs() / nom) < 0.10 {
            return lbl.to_string();
        }
    }
    format!(
        "OHM {} {}",
        raw_val,
        crate::units::display_unit_symbol(raw_unit)
    )
}

/// Parses `STATE?` responses such as `1,"DC Volt Module"` or `0,"Idle"` into `(gross_state, substate)`.
pub fn parse_state_reply(raw: &str) -> (u16, String) {
    let trimmed = raw.trim();
    if let Some((code_part, sub_part)) = trimmed.split_once(',') {
        let code = code_part.trim().parse::<u16>().unwrap_or(u16::MAX);
        let sub = sub_part.trim().trim_matches('"').trim().to_string();
        (code, sub)
    } else {
        let code = trimmed.parse::<u16>().unwrap_or(u16::MAX);
        (code, String::new())
    }
}

/// Kind of Fluke 5700A/5720A/5730A `CAL_RPT?` report (`CHECK` vs `CAL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlukeCalReportKind {
    /// `CAL_RPT? CHECK` — Calibration Check report comparing active constants against internal check standards.
    #[default]
    CalCheck,
    /// `CAL_RPT? CAL` — Output Calibration shifts report comparing Most Recent vs Previous artifact calibration.
    OutputCalibration,
}

impl FlukeCalReportKind {
    pub const fn scpi_arg(self) -> &'static str {
        match self {
            Self::CalCheck => "CHECK",
            Self::OutputCalibration => "CAL",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::CalCheck => "CalCheck Report (CAL_RPT? CHECK)",
            Self::OutputCalibration => "Calibration Shifts Report (CAL_RPT? CAL)",
        }
    }

    pub const fn is_cal_report(self) -> bool {
        matches!(self, Self::OutputCalibration)
    }
}

/// One row from the `STANDARDS USED` table in a `CAL_RPT? CAL` report.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FlukeCalStandardUsed {
    pub standard: String,
    pub value_text: String,
}

/// One row from the `EXTERNALLY CALIBRATED INTERNAL REFERENCES` table in `CAL_RPT? CAL`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlukeCalInternalRef {
    pub key: String,
    pub label: String,
    pub most_recent: f64,
    pub previous: f64,
    pub shift_ppm: f64,
}

/// Structured shift entry parsed from a Fluke 5700A/5720A/5730A `CAL_RPT? CAL` or `CAL_RPT? CHECK` report.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlukeCalShiftRow {
    pub function: String,
    pub constant_or_range: String,
    pub shift_ppm: f64,
    #[serde(default)]
    pub zero_shift_text: String,
    #[serde(default)]
    pub abs_shift_text: String,
    #[serde(default)]
    pub shift_display: String,
    pub pct_of_spec: Option<f64>,
    pub spec_text: String,
    pub raw_line: String,
}

/// Full structured parse of a Fluke 5700A/5720A/5730A `CAL_RPT? CAL` or `CAL_RPT? CHECK` ASCII report.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParsedFlukeCalReport {
    pub kind: FlukeCalReportKind,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub captured_at_utc: String,
    pub printed_at: String,
    pub spec_interval: String,
    pub confidence: String,
    pub main_cal_date: String,
    pub main_cal_temp_c: Option<f64>,
    pub prev_cal_date: String,
    pub prev_cal_temp_c: Option<f64>,
    pub cal_days: Option<u32>,
    pub zero_date: String,
    pub zero_days: Option<u32>,
    pub standards_used: Vec<FlukeCalStandardUsed>,
    pub internal_refs: Vec<FlukeCalInternalRef>,
    pub shifts: Vec<FlukeCalShiftRow>,
    pub max_abs_shift_ppm: Option<f64>,
    pub max_abs_pct_of_spec: Option<f64>,
    pub over_spec_count: usize,
}

/// Normalizes Fluke 5700A/5720A/5730A confidence strings from `CAL_RPT?` headers.
///
/// Fluke 5700/5720/5730 firmware prints 95% confidence using a special backtick suffix (`99%``)
/// while true 99% confidence has no backtick. Convert any backtick-suffixed `99%` back to `95%`.
pub fn normalize_fluke_confidence(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains('`') && trimmed.contains("99%") {
        return "95%".to_string();
    }
    trimmed.trim_matches('`').trim().to_string()
}

/// Splits a glued unit+signed-number token produced by fixed-width Fluke 57xx columns,
/// e.g. `"ppm-1058.93"` -> `Some(("ppm", -1058.93))` or `"%-123.45"` -> `Some(("%", -123.45))`.
fn split_glued_unit_and_pct(tok: &str) -> Option<(&str, f64)> {
    let lower = tok.to_ascii_lowercase();
    for unit_prefix in ["ppm", "pct", "%"] {
        if lower.starts_with(unit_prefix) && tok.len() > unit_prefix.len() {
            let unit_part = &tok[..unit_prefix.len()];
            let num_part = tok[unit_prefix.len()..].trim().trim_end_matches('%');
            if let Ok(v) = num_part.parse::<f64>() {
                if v.is_finite() {
                    return Some((unit_part, v));
                }
            }
        }
    }
    None
}

fn parse_trailing_pct_of_spec(rest: &[&str], min_idx: usize) -> (String, Option<f64>) {
    if rest.len() <= min_idx {
        return (String::new(), None);
    }
    let tail = &rest[min_idx..];
    let spec_is_none = tail.len() >= 2
        && tail[0].eq_ignore_ascii_case("NO")
        && tail[1].eq_ignore_ascii_case("SPEC");
    if spec_is_none {
        return ("NO SPEC".to_string(), None);
    }
    // Handle fixed-width glued tokens such as `7.27 ppm-1058.93` or `0.65 %-123.45`.
    if let Some(last) = tail.last() {
        if let Some((unit_part, glued_pct)) = split_glued_unit_and_pct(last) {
            let mut spec_parts: Vec<&str> = tail[..tail.len() - 1].to_vec();
            spec_parts.push(unit_part);
            return (spec_parts.join(" "), Some(glued_pct));
        }
    }
    let pct = tail
        .last()
        .and_then(|t| t.trim_end_matches('%').parse::<f64>().ok())
        .filter(|v| v.is_finite());
    let spec_text = if pct.is_some() && tail.len() >= 2 {
        tail[..tail.len() - 1].join(" ")
    } else {
        tail.join(" ")
    };
    (spec_text, pct)
}

fn parse_date_and_temp_tail(s: &str) -> (String, Option<f64>) {
    let trimmed = s.trim();
    if let Some((d, rest)) = trimmed.split_once(',') {
        let temp = rest
            .split_whitespace()
            .next()
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|v| v.is_finite());
        (d.trim().to_string(), temp)
    } else {
        (
            trimmed.split_whitespace().next().unwrap_or("").to_string(),
            None,
        )
    }
}

/// Parses a complete Fluke 5700A/5720A/5730A `CAL_RPT? CAL` or `CAL_RPT? CHECK` ASCII report
/// (including Pandora `# ...` export headers, `STANDARDS USED`, `EXTERNALLY CALIBRATED INTERNAL REFERENCES`,
/// `DCV`, `DCI`, `ACV`, `ACI`, `OHM`, `WBV` Wideband, and `5725A` Amplifier sections).
pub fn parse_fluke_cal_report(raw_report: &str) -> ParsedFlukeCalReport {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Header,
        Modules,
        Dates,
        Standards,
        InternalRefs,
        DcVolts,
        DcCurrent,
        AcVolts,
        AcCurrent,
        Resistance,
        Wideband,
        Ignore,
    }

    let mut out = ParsedFlukeCalReport::default();

    let is_fluke_formatted = raw_report.contains("----")
        || raw_report.contains("FLUKE CORPORATION")
        || raw_report.contains("OUTPUT SHIFTS")
        || raw_report.contains("INTERNAL REFERENCES");

    let upper_all = raw_report.to_ascii_uppercase();
    if upper_all.contains("OUTPUT CALIBRATION") || upper_all.contains("STANDARDS USED") {
        out.kind = FlukeCalReportKind::OutputCalibration;
    }

    if is_fluke_formatted {
        let mut section = Section::Header;
        let mut current_range = String::new();
        let mut in_5725a_section = false;
        let mut dates_in_zero = false;

        for raw_line in raw_report.lines() {
            let trimmed = raw_line.trim().trim_matches('"').trim();
            if trimmed.is_empty() || trimmed.starts_with("----") {
                continue;
            }
            if let Some(comment) = trimmed.strip_prefix('#') {
                let c = comment.trim();
                if let Some(ts) = c.strip_prefix("Captured UTC:") {
                    out.captured_at_utc = ts.trim().to_string();
                } else if let Some(inst) = c.strip_prefix("Instrument:") {
                    let inst = inst.trim();
                    if let Some((before_sn, after_sn)) = inst.split_once("SN ") {
                        if out.model.is_empty() {
                            out.model = before_sn.trim().to_string();
                        }
                        let mut parts = after_sn.split_whitespace();
                        if let Some(sn) = parts.next() {
                            if out.serial.is_empty() {
                                out.serial = sn.trim().to_string();
                            }
                        }
                        if let Some(fw_start) = after_sn.find("(FW ") {
                            let fw_rest = &after_sn[fw_start + 4..];
                            if let Some(end) = fw_rest.find(')') {
                                if out.firmware.is_empty() {
                                    out.firmware = fw_rest[..end].trim().to_string();
                                }
                            }
                        }
                    }
                } else if c.starts_with("CAL_DATE? CAL:") {
                    for seg in c.split('|') {
                        let seg = seg.trim();
                        if let Some(v) = seg.strip_prefix("CAL_DATE? CAL:") {
                            if out.main_cal_date.is_empty() {
                                out.main_cal_date = v.trim().to_string();
                            }
                        } else if let Some(v) = seg.strip_prefix("CAL_DATE? ZERO:") {
                            if out.zero_date.is_empty() {
                                out.zero_date = v.trim().to_string();
                            }
                        } else if let Some(v) = seg.strip_prefix("CAL_DAYS? CAL:") {
                            if out.cal_days.is_none() {
                                out.cal_days = v.trim().parse::<u32>().ok();
                            }
                        } else if let Some(v) = seg.strip_prefix("CAL_TEMP? CAL:") {
                            if out.main_cal_temp_c.is_none() {
                                out.main_cal_temp_c = v
                                    .split_whitespace()
                                    .next()
                                    .and_then(|t| t.parse::<f64>().ok())
                                    .filter(|x| x.is_finite());
                            }
                        }
                    }
                }
                continue;
            }

            let up = trimmed.to_ascii_uppercase();

            // Header banner lines
            if up.starts_with("FLUKE CORPORATION") {
                section = Section::Header;
                current_range.clear();
                in_5725a_section = false;
                if up.contains("OUTPUT CALIBRATION") {
                    out.kind = FlukeCalReportKind::OutputCalibration;
                } else if up.contains("CALIBRATION CHECK") {
                    out.kind = FlukeCalReportKind::CalCheck;
                }
                if let Some(sn_idx) = up.find("S/N") {
                    let after = trimmed[sn_idx + 3..].trim();
                    let mut toks = after.split_whitespace();
                    if let Some(sn) = toks.next() {
                        out.serial = sn.trim().to_string();
                    }
                    if let Some(m) = toks.next() {
                        if m.starts_with("57") {
                            out.model = format!("Fluke{m}");
                        }
                    }
                }
                continue;
            } else if up.starts_with("PRINTED ON") {
                out.printed_at = trimmed
                    .strip_prefix("PRINTED ON")
                    .or_else(|| trimmed.strip_prefix("Printed on"))
                    .unwrap_or(trimmed)
                    .trim()
                    .to_string();
                continue;
            }

            // Section banner transitions (check SHIFTS banners BEFORE generic AMPLIFIER/WIDEBAND ignore!)
            if up == "MODULES PRESENT" {
                section = Section::Modules;
                current_range.clear();
                in_5725a_section = false;
                continue;
            } else if up.starts_with("ARTIFACT CALIBRATION") {
                section = Section::Dates;
                current_range.clear();
                in_5725a_section = false;
                dates_in_zero = false;
                continue;
            } else if up == "STANDARDS USED" {
                section = Section::Standards;
                current_range.clear();
                in_5725a_section = false;
                out.kind = FlukeCalReportKind::OutputCalibration;
                continue;
            } else if up == "EXTERNALLY CALIBRATED INTERNAL REFERENCES" {
                section = Section::InternalRefs;
                current_range.clear();
                in_5725a_section = false;
                continue;
            } else if up.contains("WIDEBAND") && up.contains("SHIFTS") {
                section = Section::Wideband;
                current_range.clear();
                in_5725a_section = up.contains("5725");
                continue;
            } else if up.contains("DC VOLTAGE") && up.contains("SHIFTS") {
                section = Section::DcVolts;
                current_range.clear();
                in_5725a_section = up.contains("5725");
                continue;
            } else if up.contains("DC CURRENT") && up.contains("SHIFTS") {
                section = Section::DcCurrent;
                current_range.clear();
                in_5725a_section = up.contains("5725");
                continue;
            } else if up.contains("AC VOLTAGE") && up.contains("SHIFTS") {
                section = Section::AcVolts;
                current_range.clear();
                in_5725a_section = up.contains("5725");
                continue;
            } else if up.contains("AC CURRENT") && up.contains("SHIFTS") {
                section = Section::AcCurrent;
                current_range.clear();
                in_5725a_section = up.contains("5725");
                continue;
            } else if up.contains("RESISTANCE") && up.contains("SHIFTS") {
                section = Section::Resistance;
                current_range.clear();
                in_5725a_section = up.contains("5725");
                continue;
            } else if up == "END" || up.contains("AMPLIFIER") {
                section = Section::Ignore;
                current_range.clear();
                in_5725a_section = false;
                continue;
            }

            match section {
                Section::Header | Section::Ignore => {}
                Section::Modules => {
                    if let Some(rev) = trimmed
                        .strip_prefix("Software Revision")
                        .or_else(|| trimmed.strip_prefix("SOFTWARE REVISION"))
                    {
                        out.firmware = rev.trim().to_string();
                    }
                }
                Section::Dates => {
                    if up.starts_with("SPECIFICATION INTERVAL:") {
                        if let Some(ci) = up.find("CONFIDENCE:") {
                            out.spec_interval = trimmed["Specification Interval:".len()..ci]
                                .trim()
                                .to_string();
                            out.confidence =
                                normalize_fluke_confidence(&trimmed[ci + "Confidence:".len()..]);
                        } else {
                            out.spec_interval = trimmed["Specification Interval:".len()..]
                                .trim()
                                .to_string();
                        }
                    } else if up.starts_with("MAIN OUTPUT:") {
                        dates_in_zero = false;
                        if let Some(idx) = trimmed.find(')') {
                            let (d, t) = parse_date_and_temp_tail(&trimmed[idx + 1..]);
                            if !d.is_empty() {
                                out.main_cal_date = d;
                            }
                            if t.is_some() {
                                out.main_cal_temp_c = t;
                            }
                        }
                    } else if up.starts_with("(PREVIOUS)") {
                        if let Some(idx) = trimmed.find(')') {
                            let (d, t) = parse_date_and_temp_tail(&trimmed[idx + 1..]);
                            if !d.is_empty() {
                                out.prev_cal_date = d;
                            }
                            if t.is_some() {
                                out.prev_cal_temp_c = t;
                            }
                        }
                    } else if up.starts_with("ZERO:") {
                        dates_in_zero = true;
                        if let Some(idx) = trimmed.find(')') {
                            let (d, _) = parse_date_and_temp_tail(&trimmed[idx + 1..]);
                            if !d.is_empty() {
                                out.zero_date = d;
                            }
                        }
                    } else if up.starts_with("(DAYS SINCE LAST CAL)") {
                        if let Some(idx) = trimmed.find(')') {
                            let days = trimmed[idx + 1..]
                                .split_whitespace()
                                .next()
                                .and_then(|t| t.parse::<u32>().ok());
                            if dates_in_zero {
                                out.zero_days = days;
                            } else if days.is_some() {
                                out.cal_days = days;
                            }
                        }
                    }
                }
                Section::Standards => {
                    if up.starts_with("STANDARD ") || up.starts_with("STANDARD\t") {
                        continue;
                    }
                    let toks: Vec<&str> = trimmed.split_whitespace().collect();
                    if toks.len() >= 2 {
                        let std_name = if toks.len() >= 3
                            && toks[0].parse::<f64>().is_ok()
                            && toks[1].to_ascii_uppercase().contains("OHM")
                        {
                            format!("{} {}", toks[0], toks[1])
                        } else {
                            toks[0].to_string()
                        };
                        let val_tokens: Vec<&str> = toks
                            .iter()
                            .copied()
                            .skip(if std_name.contains(' ') { 2 } else { 1 })
                            .filter(|t| !t.chars().all(|c| c == '_'))
                            .collect();
                        if !val_tokens.is_empty() {
                            out.standards_used.push(FlukeCalStandardUsed {
                                standard: std_name,
                                value_text: val_tokens.join(" "),
                            });
                        }
                    }
                }
                Section::InternalRefs => {
                    if up.contains("USED AS CHECK STANDARDS") || up.starts_with("REFERENCE") {
                        continue;
                    }
                    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
                    if tokens.len() < 4 {
                        continue;
                    }
                    let n = tokens.len();
                    let (Ok(recent), Ok(prev), Ok(shift_ppm)) = (
                        tokens[n - 3].parse::<f64>(),
                        tokens[n - 2].parse::<f64>(),
                        tokens[n - 1].parse::<f64>(),
                    ) else {
                        continue;
                    };
                    if !shift_ppm.is_finite() {
                        continue;
                    }
                    let desc = tokens[..n - 3].join(" ");
                    let desc_up = desc.to_ascii_uppercase();
                    let key = if desc_up.contains("6.5") && desc_up.contains('V') {
                        "REF_6.5V".to_string()
                    } else if desc_up.contains("13") && desc_up.contains('V') {
                        "REF_13V".to_string()
                    } else if desc_up.contains("RESISTANCE REFERENCE")
                        || desc_up.contains("10 K")
                        || desc_up.contains("10K")
                    {
                        "REF_10K".to_string()
                    } else if desc_up.contains("1.9") && desc_up.contains("OHM") {
                        "REF_1.9OHM".to_string()
                    } else if (desc_up.contains("1.0") || desc_up.starts_with("1 "))
                        && desc_up.contains("OHM")
                    {
                        "REF_1OHM".to_string()
                    } else if desc_up.contains('7') && desc_up.contains('V') {
                        "REF_7V".to_string()
                    } else {
                        format!("REF_{}", desc_up.replace(' ', "_"))
                    };
                    out.internal_refs.push(FlukeCalInternalRef {
                        key: key.clone(),
                        label: desc,
                        most_recent: recent,
                        previous: prev,
                        shift_ppm,
                    });
                    out.shifts.push(FlukeCalShiftRow {
                        function: "REF".to_string(),
                        constant_or_range: key,
                        shift_ppm,
                        zero_shift_text: format!("Prev {}", tokens[n - 2]),
                        abs_shift_text: format!("New {}", tokens[n - 3]),
                        shift_display: format!("{shift_ppm:+.2} ppm"),
                        pct_of_spec: None,
                        spec_text: String::new(),
                        raw_line: trimmed.to_string(),
                    });
                }
                Section::DcVolts | Section::DcCurrent => {
                    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
                    if tokens.len() < 4 {
                        continue;
                    }
                    let prefix = if section == Section::DcVolts {
                        "DCV"
                    } else {
                        "DCI"
                    };
                    let Some(pt_idx) = tokens.iter().position(|t| *t == "+FS" || *t == "-FS")
                    else {
                        continue;
                    };
                    if pt_idx > 0 {
                        let base = normalize_rpt_range_tokens(&tokens[..pt_idx]);
                        current_range = if in_5725a_section && !base.starts_with("5725A") {
                            format!("5725A {base}")
                        } else {
                            base
                        };
                    }
                    if current_range.is_empty() {
                        continue;
                    }
                    let pt_tok = tokens[pt_idx];
                    let rest = &tokens[pt_idx + 1..];
                    // Expected columns after `+FS`/`-FS`: `<zero_val> <unit> <fs_val> <unit> <ppm_val> <ppm_or_%> [spec ... %spec]`
                    if rest.len() < 6 {
                        continue;
                    }
                    let Some(ppm) = parse_rel_shift_to_ppm(rest[4], rest[5]) else {
                        continue;
                    };
                    let (spec_text, pct_of_spec) = parse_trailing_pct_of_spec(rest, 6);
                    out.shifts.push(FlukeCalShiftRow {
                        function: prefix.to_string(),
                        constant_or_range: format!("{prefix} {current_range} ({pt_tok})"),
                        shift_ppm: ppm,
                        zero_shift_text: format!("{} {}", rest[0], rest[1]),
                        abs_shift_text: format!("{} {}", rest[2], rest[3]),
                        shift_display: format!("{} {}", rest[4], rest[5]),
                        pct_of_spec,
                        spec_text,
                        raw_line: trimmed.to_string(),
                    });
                }
                Section::AcVolts | Section::AcCurrent | Section::Wideband => {
                    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
                    if tokens.len() < 4 {
                        continue;
                    }
                    let prefix = match section {
                        Section::AcVolts => "ACV",
                        Section::AcCurrent => "ACI",
                        Section::Wideband => "WBV",
                        _ => unreachable!(),
                    };
                    let (pt_label, rest): (String, &[&str]) = if let Some(fs_idx) =
                        tokens.iter().position(|t| *t == "FS")
                    {
                        if fs_idx == 0 {
                            continue;
                        }
                        let base = normalize_rpt_range_tokens(&tokens[..fs_idx]);
                        current_range = if in_5725a_section && !base.starts_with("5725A") {
                            format!("5725A {base}")
                        } else {
                            base
                        };
                        ("FS".to_string(), &tokens[fs_idx + 1..])
                    } else if tokens.len() >= 6
                        && tokens[0].parse::<f64>().is_ok()
                        && matches!(
                            tokens[1].to_ascii_uppercase().as_str(),
                            "HZ" | "KHZ" | "MHZ"
                        )
                    {
                        (format!("{} {}", tokens[0], tokens[1]), &tokens[2..])
                    } else if section == Section::Wideband {
                        // Wideband rows may carry `<range> <unit> <freq> <Hz|kHz|MHz> <fs_shift> <unit> <rel> <ppm|%|dB> ...`
                        if let Some(freq_u_idx) = tokens.iter().position(|t| {
                            matches!(t.to_ascii_uppercase().as_str(), "HZ" | "KHZ" | "MHZ")
                        }) {
                            if freq_u_idx >= 2 && tokens[freq_u_idx - 1].parse::<f64>().is_ok() {
                                if freq_u_idx > 1 {
                                    let range_toks = &tokens[..freq_u_idx - 1];
                                    if !range_toks.is_empty() {
                                        current_range = normalize_rpt_range_tokens(range_toks);
                                    }
                                }
                                (
                                    format!("{} {}", tokens[freq_u_idx - 1], tokens[freq_u_idx]),
                                    &tokens[freq_u_idx + 1..],
                                )
                            } else {
                                continue;
                            }
                        } else {
                            continue;
                        }
                    } else {
                        continue;
                    };

                    if current_range.is_empty() || rest.len() < 2 {
                        continue;
                    }
                    // Standard layout: `<fs_val> <unit> <rel_val> <ppm|%|dB> [spec ... %spec]`
                    // Wideband compact layout may omit `<fs_val> <unit>` and start directly with `<rel_val> <ppm|%|dB>`
                    let (ppm, spec_start, abs_shift_text, shift_display) =
                        if rest.len() >= 4 && parse_rel_shift_to_ppm(rest[2], rest[3]).is_some() {
                            (
                                parse_rel_shift_to_ppm(rest[2], rest[3]).unwrap(),
                                4usize,
                                format!("{} {}", rest[0], rest[1]),
                                format!("{} {}", rest[2], rest[3]),
                            )
                        } else if let Some(p) = parse_rel_shift_to_ppm(rest[0], rest[1]) {
                            (p, 2usize, String::new(), format!("{} {}", rest[0], rest[1]))
                        } else {
                            continue;
                        };
                    let (spec_text, pct_of_spec) = parse_trailing_pct_of_spec(rest, spec_start);
                    out.shifts.push(FlukeCalShiftRow {
                        function: prefix.to_string(),
                        constant_or_range: format!("{prefix} {current_range} ({pt_label})"),
                        shift_ppm: ppm,
                        zero_shift_text: String::new(),
                        abs_shift_text,
                        shift_display,
                        pct_of_spec,
                        spec_text,
                        raw_line: trimmed.to_string(),
                    });
                }
                Section::Resistance => {
                    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
                    if tokens.len() < 6 {
                        continue;
                    }
                    let (Ok(pt_val), Ok(fs_shift), Ok(rel_val)) = (
                        tokens[0].parse::<f64>(),
                        tokens[2].parse::<f64>(),
                        tokens[4].parse::<f64>(),
                    ) else {
                        continue;
                    };
                    if !pt_val.is_finite() || !fs_shift.is_finite() || !rel_val.is_finite() {
                        continue;
                    }
                    let pt_unit_up = tokens[1].to_ascii_uppercase();
                    let unit_scale = match pt_unit_up.as_str() {
                        "OHM" => 1.0,
                        "KOHM" => 1.0e3,
                        "MOHM" => 1.0e6,
                        _ => continue,
                    };
                    let ohms_si = pt_val * unit_scale;
                    let rel_unit = tokens[5];
                    let shift_val = if ohms_si.abs() < 0.1 && rel_unit.eq_ignore_ascii_case("ohm") {
                        // Store 0-Ohm short shift in uOhm (0.0 for 0.0000000 Ohm)
                        fs_shift * 1.0e6
                    } else if let Some(ppm) = parse_rel_shift_to_ppm(tokens[4], rel_unit) {
                        ppm
                    } else {
                        continue;
                    };
                    let label = map_cardinal_ohm_label(ohms_si, tokens[0], tokens[1]);
                    let (spec_text, pct_of_spec) = parse_trailing_pct_of_spec(&tokens, 6);
                    out.shifts.push(FlukeCalShiftRow {
                        function: "OHM".to_string(),
                        constant_or_range: label,
                        shift_ppm: shift_val,
                        zero_shift_text: format!("{} {}", tokens[0], tokens[1]),
                        abs_shift_text: format!("{} {}", tokens[2], tokens[3]),
                        shift_display: format!("{} {}", tokens[4], tokens[5]),
                        pct_of_spec,
                        spec_text,
                        raw_line: trimmed.to_string(),
                    });
                }
            }
        }
    } else {
        // Fallback for plain `TOKEN, <float>` lines when no Fluke section banners exist
        for raw_line in raw_report.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || trimmed.starts_with("---")
                || trimmed.starts_with("===")
                || trimmed.eq_ignore_ascii_case("END")
            {
                continue;
            }
            let cleaned = trimmed.trim_matches('"').trim();
            let Some((lhs, rhs)) = cleaned.split_once(',') else {
                continue;
            };
            let label = lhs.trim().trim_matches('"').trim();
            if label.is_empty() || !label.as_bytes()[0].is_ascii_alphabetic() {
                continue;
            }
            let up = label.to_ascii_uppercase();
            if up.contains("DATE")
                || up.contains("SERIAL")
                || up.contains("S/N")
                || up.contains("MODEL")
                || up.contains("VERSION")
                || up.contains("REVISION")
                || up.contains("DAYS")
                || up.contains("TEMP")
                || up.contains("PRINTED")
                || up.contains("FLUKE")
                || up.contains("STANDARD")
            {
                continue;
            }
            let raw_tok = rhs.split(',').next().unwrap_or("").trim();
            let raw_up = raw_tok.to_ascii_uppercase();
            let is_pct = raw_up.ends_with('%') || raw_up.ends_with("PCT");
            let val_tok = raw_tok
                .trim_end_matches("ppm")
                .trim_end_matches("PPM")
                .trim_end_matches("pct")
                .trim_end_matches("PCT")
                .trim_end_matches('%')
                .trim();
            if let Ok(mut val) = val_tok.parse::<f64>() {
                if is_pct {
                    val *= 10_000.0;
                }
                if val.is_finite() {
                    out.shifts.push(FlukeCalShiftRow {
                        function: String::new(),
                        constant_or_range: label.to_string(),
                        shift_ppm: val,
                        zero_shift_text: String::new(),
                        abs_shift_text: String::new(),
                        shift_display: raw_tok.to_string(),
                        pct_of_spec: None,
                        spec_text: String::new(),
                        raw_line: trimmed.to_string(),
                    });
                }
            }
        }
    }

    for row in &out.shifts {
        let abs_ppm = row.shift_ppm.abs();
        out.max_abs_shift_ppm = Some(
            out.max_abs_shift_ppm
                .map_or(abs_ppm, |cur| cur.max(abs_ppm)),
        );
        if let Some(pct) = row.pct_of_spec {
            let abs_pct = pct.abs();
            out.max_abs_pct_of_spec = Some(
                out.max_abs_pct_of_spec
                    .map_or(abs_pct, |cur| cur.max(abs_pct)),
            );
            if abs_pct > 100.0 {
                out.over_spec_count += 1;
            }
        }
    }

    out
}

/// Parses `CAL_RPT? CHECK` or `CAL_RPT? CAL` multi-section Fluke 5700A/5720A/5730A ASCII reports
/// (or simple `TOKEN, <float>` shift lists when no Fluke section banners exist) into structured
/// [`CalCheckShiftEntry`] records with all shifts normalized to `ppm` (`µΩ`/`0.0` on `OHM 0 Ω`).
pub fn parse_calcheck_shifts(raw_report: &str) -> Vec<CalCheckShiftEntry> {
    parse_fluke_cal_report(raw_report)
        .shifts
        .into_iter()
        .map(|row| CalCheckShiftEntry {
            constant_or_range: row.constant_or_range,
            shift_ppm_or_val: row.shift_ppm,
            zero_shift_text: row.zero_shift_text,
            abs_shift_text: row.abs_shift_text,
            shift_display: row.shift_display,
            spec_text: row.spec_text,
            pct_of_spec: row.pct_of_spec,
            raw_line: row.raw_line,
        })
        .collect()
}

pub(super) fn clean_cal_rpt_text(raw: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    unquoted.trim_matches(['\r', '\n']).to_string()
}

/// Structured representation of a Fluke 5700A/5720A/5730A `CAL_SLST? CAL|CHECK` reply
/// (PN 601622 p. 5-23; 5730A Operators Manual p. 6-23):
/// 1. Count line (`range_count`),
/// 2. `range_count` range descriptor lines,
/// 3. Remaining lines of seven comma-separated floating-point shift values.
#[derive(Debug, Clone, PartialEq)]
pub struct CalShiftList {
    pub range_count: usize,
    pub ranges: Vec<String>,
    pub shift_rows: Vec<[f64; 7]>,
}

/// Parses a `CAL_SLST? CAL|CHECK` response into its count line, range lines, and 7-float shift rows.
pub fn parse_cal_slst(raw: &str) -> Result<CalShiftList, String> {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Err("Empty CAL_SLST? response".to_string());
    }
    let range_count = lines[0]
        .trim_matches('"')
        .parse::<usize>()
        .map_err(|_| format!("Invalid CAL_SLST? count line: `{}`", lines[0]))?;
    if lines.len() < 1 + range_count {
        return Err(format!(
            "Truncated CAL_SLST? response: declared {range_count} range lines, got {}",
            lines.len().saturating_sub(1)
        ));
    }
    let ranges: Vec<String> = lines[1..1 + range_count]
        .iter()
        .map(|l| l.trim_matches('"').trim().to_string())
        .collect();
    let mut shift_rows = Vec::new();
    for (idx, line) in lines[1 + range_count..].iter().enumerate() {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        if fields.len() != 7 {
            return Err(format!(
                "Invalid CAL_SLST? float row #{}: expected 7 comma-separated floats, got {} (`{line}`)",
                idx + 1,
                fields.len()
            ));
        }
        let mut row = [0.0_f64; 7];
        for (col, tok) in fields.iter().enumerate() {
            let v = tok.parse::<f64>().map_err(|_| {
                format!(
                    "Invalid float in CAL_SLST? row #{} col #{}: `{tok}`",
                    idx + 1,
                    col + 1
                )
            })?;
            if !v.is_finite() {
                return Err(format!(
                    "Non-finite float in CAL_SLST? row #{} col #{}: `{tok}`",
                    idx + 1,
                    col + 1
                ));
            }
            row[col] = v;
        }
        shift_rows.push(row);
    }
    Ok(CalShiftList {
        range_count,
        ranges,
        shift_rows,
    })
}
