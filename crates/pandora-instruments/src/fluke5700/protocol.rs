//! Fluke 5700A / 5720A / 5730A identification, queries, fault draining and reply parsing.

use super::{CalCheckShiftEntry, CalibratorMetadata, Fluke5700Driver, FlukeError};
use crate::units::{
    parse_and_normalize_uncert, parse_idn, parse_opt, parse_out, IsrState, NormalizedUncert,
};
use crate::CalibratorLiveState;
use chrono::Utc;
use std::collections::BTreeMap;
use std::time::Duration;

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

/// Parses `CAL_RPT? CHECK` or `CAL_RPT? CAL` multi-section Fluke 5700A/5720A/5730A ASCII reports
/// (or simple `TOKEN, <float>` shift lists when no Fluke section banners exist) into structured
/// [`CalCheckShiftEntry`] records with all shifts normalized to `ppm` (`µΩ`/`0.0` on `OHM 0 Ω`).
pub fn parse_calcheck_shifts(raw_report: &str) -> Vec<CalCheckShiftEntry> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Ignore,
        InternalRefs,
        DcVolts,
        DcCurrent,
        AcVolts,
        AcCurrent,
        Resistance,
    }

    let is_fluke_formatted = raw_report.contains("----")
        || raw_report.contains("FLUKE CORPORATION")
        || raw_report.contains("OUTPUT SHIFTS")
        || raw_report.contains("INTERNAL REFERENCES");

    let mut entries = Vec::new();

    if is_fluke_formatted {
        let mut section = Section::Ignore;
        let mut current_range = String::new();

        for raw_line in raw_report.lines() {
            let trimmed = raw_line.trim().trim_matches('"').trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("----") {
                continue;
            }
            let up = trimmed.to_ascii_uppercase();

            // Section banner transitions
            if up == "EXTERNALLY CALIBRATED INTERNAL REFERENCES" {
                section = Section::InternalRefs;
                current_range.clear();
                continue;
            } else if up == "DC VOLTAGE OUTPUT SHIFTS" {
                section = Section::DcVolts;
                current_range.clear();
                continue;
            } else if up == "DC CURRENT OUTPUT SHIFTS" {
                section = Section::DcCurrent;
                current_range.clear();
                continue;
            } else if up == "AC VOLTAGE OUTPUT SHIFTS" {
                section = Section::AcVolts;
                current_range.clear();
                continue;
            } else if up == "AC CURRENT OUTPUT SHIFTS" {
                section = Section::AcCurrent;
                current_range.clear();
                continue;
            } else if up == "RESISTANCE OUTPUT SHIFTS" {
                section = Section::Resistance;
                current_range.clear();
                continue;
            } else if up.starts_with("FLUKE CORPORATION")
                || up == "MODULES PRESENT"
                || up.starts_with("ARTIFACT CALIBRATION")
                || up == "STANDARDS USED"
                || up.contains("WIDEBAND")
                || up.contains("AMPLIFIER")
                || up == "END"
            {
                section = Section::Ignore;
                current_range.clear();
                continue;
            }

            if section == Section::Ignore {
                continue;
            }

            let tokens: Vec<&str> = trimmed.split_whitespace().collect();
            if tokens.len() < 4 {
                continue;
            }

            match section {
                Section::Ignore => {}
                Section::InternalRefs => {
                    if up.contains("USED AS CHECK STANDARDS") || up.starts_with("REFERENCE") {
                        continue;
                    }
                    let n = tokens.len();
                    let (Ok(_recent), Ok(_prev), Ok(shift_ppm)) = (
                        tokens[n - 3].parse::<f64>(),
                        tokens[n - 2].parse::<f64>(),
                        tokens[n - 1].parse::<f64>(),
                    ) else {
                        continue;
                    };
                    if !shift_ppm.is_finite() || n < 4 {
                        continue;
                    }
                    let desc_up = tokens[..n - 3].join(" ").to_ascii_uppercase();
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
                    entries.push(CalCheckShiftEntry {
                        constant_or_range: key,
                        shift_ppm_or_val: shift_ppm,
                        raw_line: trimmed.to_string(),
                    });
                }
                Section::DcVolts | Section::DcCurrent => {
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
                        current_range = normalize_rpt_range_tokens(&tokens[..pt_idx]);
                    }
                    if current_range.is_empty() {
                        continue;
                    }
                    let pt_tok = tokens[pt_idx];
                    let rest = &tokens[pt_idx + 1..];
                    // Expected columns after `+FS`/`-FS`: `<zero_val> <unit> <fs_val> <unit> <ppm_val> <ppm_or_%> ...`
                    if rest.len() < 6 {
                        continue;
                    }
                    let Some(ppm) = parse_rel_shift_to_ppm(rest[4], rest[5]) else {
                        continue;
                    };
                    entries.push(CalCheckShiftEntry {
                        constant_or_range: format!("{prefix} {current_range} ({pt_tok})"),
                        shift_ppm_or_val: ppm,
                        raw_line: trimmed.to_string(),
                    });
                }
                Section::AcVolts | Section::AcCurrent => {
                    let prefix = if section == Section::AcVolts {
                        "ACV"
                    } else {
                        "ACI"
                    };
                    let (pt_label, rest): (String, &[&str]) =
                        if let Some(fs_idx) = tokens.iter().position(|t| *t == "FS") {
                            if fs_idx == 0 {
                                continue;
                            }
                            current_range = normalize_rpt_range_tokens(&tokens[..fs_idx]);
                            ("FS".to_string(), &tokens[fs_idx + 1..])
                        } else if tokens.len() >= 6
                            && tokens[0].parse::<f64>().is_ok()
                            && matches!(
                                tokens[1].to_ascii_uppercase().as_str(),
                                "HZ" | "KHZ" | "MHZ"
                            )
                        {
                            (format!("{} {}", tokens[0], tokens[1]), &tokens[2..])
                        } else {
                            continue;
                        };

                    if current_range.is_empty() || rest.len() < 4 {
                        continue;
                    }
                    // Expected columns after `FS` or `<freq> <Hz|kHz|MHz>`: `<fs_val> <unit> <rel_val> <ppm|%> ...`
                    let Some(ppm) = parse_rel_shift_to_ppm(rest[2], rest[3]) else {
                        continue;
                    };
                    entries.push(CalCheckShiftEntry {
                        constant_or_range: format!("{prefix} {current_range} ({pt_label})"),
                        shift_ppm_or_val: ppm,
                        raw_line: trimmed.to_string(),
                    });
                }
                Section::Resistance => {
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
                    entries.push(CalCheckShiftEntry {
                        constant_or_range: label,
                        shift_ppm_or_val: shift_val,
                        raw_line: trimmed.to_string(),
                    });
                }
            }
        }
        return entries;
    }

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
                entries.push(CalCheckShiftEntry {
                    constant_or_range: label.to_string(),
                    shift_ppm_or_val: val,
                    raw_line: trimmed.to_string(),
                });
            }
        }
    }
    entries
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
