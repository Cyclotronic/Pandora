//! Pandora Protocol Script / Spells (`.pps`) human-editable metrology sequence format.
//!
//! Supports both crisp line-oriented `.pps` text scripts (`#` comments, `@spell` header
//! directives, `STEP` / `POINT` key-value or tabular step definitions) and JSON objects.

use crate::protocol::{CalibratorFamily, EditableTestPoint, PointDetectorChoice, RunConfiguration};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

/// One row in the `.pps` `[uncertainty]` dataset block below the main datapoints.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PpsUncertaintyRow {
    pub function: String,
    pub range_token: String,
    pub value: f64,
    pub unit: String,
    #[serde(default)]
    pub freq_hz: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_uncert_ppm: Option<f64>,
}

/// Serializable Calibration Parameters snapshot stored inside `.pps` spells so `.pps`
/// replaces the legacy Saved Procedures store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PpsAppSettings {
    pub operation_mode: crate::OperationMode,
    pub capture_stage: crate::protocol::CaptureStageMode,
    pub nplc: f64,
    pub readings_per_point: usize,
    pub discard_first_readings: usize,
    #[serde(default)]
    pub global_soak_delay_secs: Option<f64>,
    #[serde(default)]
    pub post_gate_thermal_settle_secs: f64,
    #[serde(default)]
    pub allow_hv_above_100v: bool,
    #[serde(default)]
    pub enabled_functions: Vec<String>,
    #[serde(default)]
    pub pre_run_acal_3458a: crate::protocol::PreRunAcal3458A,
    #[serde(default)]
    pub cal_spec_interval: crate::manual_specs::CalInterval,
    #[serde(default)]
    pub meter_ref_tier: crate::manual_specs::Meter3458ARefTier,
    #[serde(default)]
    pub disciplined_transfer_mode: crate::DisciplinedTransferMode,
    #[serde(default)]
    pub disciplined_role_assignment: crate::DisciplinedRoleAssignment,
    #[serde(default)]
    pub samples_to_settle: crate::SamplesToSettleConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation_profile: Option<crate::live_eval::EvaluationProfile>,
}

impl PpsAppSettings {
    pub fn from_config(cfg: &RunConfiguration) -> Self {
        Self {
            operation_mode: cfg.operation_mode,
            capture_stage: cfg.capture_stage,
            nplc: cfg.nplc,
            readings_per_point: cfg.readings_per_point,
            discard_first_readings: cfg.discard_first_readings,
            global_soak_delay_secs: cfg.global_soak_delay_secs,
            post_gate_thermal_settle_secs: cfg.post_gate_thermal_settle_secs,
            allow_hv_above_100v: cfg.allow_hv_above_100v,
            enabled_functions: cfg.enabled_functions.clone(),
            pre_run_acal_3458a: cfg.pre_run_acal_3458a,
            cal_spec_interval: cfg.cal_spec_interval,
            meter_ref_tier: cfg.meter_ref_tier,
            disciplined_transfer_mode: cfg.disciplined_transfer_mode,
            disciplined_role_assignment: cfg.disciplined_role_assignment,
            samples_to_settle: cfg.samples_to_settle,
            evaluation_profile: cfg.evaluation_profile.clone(),
        }
    }

    pub fn apply_to_config(&self, cfg: &mut RunConfiguration) {
        cfg.operation_mode = self.operation_mode;
        cfg.capture_stage = self.capture_stage;
        cfg.nplc = self.nplc;
        cfg.readings_per_point = self.readings_per_point;
        cfg.discard_first_readings = self.discard_first_readings;
        cfg.global_soak_delay_secs = self.global_soak_delay_secs;
        cfg.post_gate_thermal_settle_secs = self.post_gate_thermal_settle_secs;
        cfg.allow_hv_above_100v = self.allow_hv_above_100v;
        if !self.enabled_functions.is_empty() {
            cfg.enabled_functions = self.enabled_functions.clone();
        }
        cfg.pre_run_acal_3458a = self.pre_run_acal_3458a;
        cfg.cal_spec_interval = self.cal_spec_interval;
        cfg.meter_ref_tier = self.meter_ref_tier;
        cfg.disciplined_transfer_mode = self.disciplined_transfer_mode;
        cfg.disciplined_role_assignment = self.disciplined_role_assignment;
        cfg.samples_to_settle = self.samples_to_settle;
        if let Some(ref ep) = self.evaluation_profile {
            cfg.evaluation_profile = Some(ep.clone());
        }
    }
}

/// Parsed representation of a `.pps` Pandora Protocol Spell file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedPpsSpell {
    pub name: String,
    pub description: String,
    pub calibrator_family: Option<CalibratorFamily>,
    pub calibrator_pre_commands: Option<String>,
    pub meter_3458a_pre_commands: Option<String>,
    pub meter_5790a_pre_commands: Option<String>,
    pub global_soak_delay_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_settings: Option<PpsAppSettings>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertainty_rows: Vec<PpsUncertaintyRow>,
    pub points: Vec<EditableTestPoint>,
}

fn family_to_pps_code(family: CalibratorFamily) -> &'static str {
    match family {
        CalibratorFamily::Fluke5700A => "fluke_5700a",
        CalibratorFamily::Fluke5700Aep => "fluke_5700aep",
        CalibratorFamily::Fluke5720A => "fluke_5720a",
        CalibratorFamily::Fluke5730A => "fluke_5730a",
        CalibratorFamily::Fluke5440B => "fluke_5440b",
        CalibratorFamily::Fluke5450A => "fluke_5450a",
        CalibratorFamily::Datron4808 => "datron_4808",
        CalibratorFamily::Datron4708 => "datron_4708",
        CalibratorFamily::Datron4200A => "datron_4200a",
    }
}

fn parse_family_code(raw: &str) -> Result<Option<CalibratorFamily>, String> {
    let norm = raw.trim().to_ascii_lowercase();
    match norm.as_str() {
        "" | "none" | "any" | "auto" | "default" => Ok(None),
        "fluke_5700a" | "fluke5700a" | "5700a" => Ok(Some(CalibratorFamily::Fluke5700A)),
        "fluke_5700aep" | "fluke_5700a_ep" | "fluke5700aep" | "5700a/ep" | "5700aep" => {
            Ok(Some(CalibratorFamily::Fluke5700Aep))
        }
        "fluke_5720a" | "fluke5720a" | "fluke57xx" | "5720a" => {
            Ok(Some(CalibratorFamily::Fluke5720A))
        }
        "fluke_5730a" | "fluke5730a" | "5730a" => Ok(Some(CalibratorFamily::Fluke5730A)),
        "fluke_5440b" | "fluke5440b" | "fluke_5440a" | "fluke5440a" | "5440b" | "5440a"
        | "5440" => Ok(Some(CalibratorFamily::Fluke5440B)),
        "fluke_5450a" | "fluke5450a" | "5450a" => Ok(Some(CalibratorFamily::Fluke5450A)),
        "datron_4808" | "datron4808" | "4808" => Ok(Some(CalibratorFamily::Datron4808)),
        "datron_4708" | "datron4708" | "4708" => Ok(Some(CalibratorFamily::Datron4708)),
        "datron_4200a" | "datron4200a" | "datron_4200" | "datron4200" | "4200a" | "4200" => {
            Ok(Some(CalibratorFamily::Datron4200A))
        }
        other => Err(format!("Unknown calibrator family `{other}`")),
    }
}

fn quote_pps_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_pps_atom(s: &str) -> String {
    if s.is_empty()
        || s.chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '#' | '=' | ',' | ';'))
    {
        quote_pps_str(s)
    } else {
        s.to_string()
    }
}

fn unquote_pps_str(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if let Some(inner) = s.strip_prefix('"') {
        let Some(body) = inner.strip_suffix('"') else {
            return Err(format!("Unterminated quoted string: {s}"));
        };
        let mut out = String::with_capacity(body.len());
        let mut chars = body.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => return Err("Trailing backslash in quoted string".to_string()),
                }
            } else {
                out.push(ch);
            }
        }
        Ok(out)
    } else if let Some(inner) = s.strip_prefix('\'') {
        let Some(body) = inner.strip_suffix('\'') else {
            return Err(format!("Unterminated single-quoted string: {s}"));
        };
        Ok(body.to_string())
    } else {
        Ok(s.to_string())
    }
}

/// Strips `#` comments outside quoted literals.
fn strip_inline_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_double {
            escaped = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if ch == '#' && !in_double && !in_single {
            return &line[..idx];
        }
    }
    line
}

/// Tokenizes a `STEP` or `POINT` body by whitespace/commas while keeping quoted values intact.
fn tokenize_step_fields(rest: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;

    for ch in rest.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_double {
            cur.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            cur.push(ch);
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            cur.push(ch);
            continue;
        }
        if !in_double && !in_single && (ch.is_whitespace() || ch == ',') {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if in_double || in_single {
        return Err("Unterminated quote in STEP/POINT directive".to_string());
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    Ok(tokens)
}

fn infer_unit_for_func(func: &str) -> &'static str {
    match func.trim().to_ascii_uppercase().as_str() {
        "OHM" | "OHMF" | "OHM2W" | "OHM-DCC" | "OHMDCC" | "RES4W" | "RES2W" => "OHM",
        "DCI" | "ACI" => "A",
        _ => "V",
    }
}

fn parse_bool_field(s: &str, line_no: usize, field: &str) -> Result<bool, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        other => Err(format!(
            "Line {line_no}: invalid boolean `{other}` for `{field}`"
        )),
    }
}

fn parse_opt_f64_field(s: &str, line_no: usize, field: &str) -> Result<Option<f64>, String> {
    let raw = unquote_pps_str(s).map_err(|e| format!("Line {line_no}: {e}"))?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("default")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed == "-"
    {
        return Ok(None);
    }
    let val = trimmed
        .parse::<f64>()
        .map_err(|_| format!("Line {line_no}: invalid number `{trimmed}` for `{field}`"))?;
    if !val.is_finite() {
        return Err(format!(
            "Line {line_no}: non-finite number `{trimmed}` for `{field}`"
        ));
    }
    Ok(Some(val))
}

fn parse_opt_usize_field(s: &str, line_no: usize, field: &str) -> Result<Option<usize>, String> {
    let raw = unquote_pps_str(s).map_err(|e| format!("Line {line_no}: {e}"))?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("default")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed == "-"
    {
        return Ok(None);
    }
    trimmed
        .parse::<usize>()
        .map(Some)
        .map_err(|_| format!("Line {line_no}: invalid integer `{trimmed}` for `{field}`"))
}

fn parse_step_tokens(tokens: &[String], line_no: usize) -> Result<EditableTestPoint, String> {
    if tokens.is_empty() {
        return Err(format!("Line {line_no}: empty STEP/POINT directive"));
    }

    let is_kv = tokens.iter().any(|t| t.contains('='));
    if !is_kv {
        if tokens.len() < 5 {
            return Err(format!(
                "Line {line_no}: tabular POINT requires at least `enabled func cal_range value unit [freq_hz ...]` (got {} columns)",
                tokens.len()
            ));
        }
        let enabled = parse_bool_field(&tokens[0], line_no, "enabled")?;
        let function = unquote_pps_str(&tokens[1]).map_err(|e| format!("Line {line_no}: {e}"))?;
        let range_token =
            unquote_pps_str(&tokens[2]).map_err(|e| format!("Line {line_no}: {e}"))?;
        let value = tokens[3]
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("Line {line_no}: invalid nominal value `{}`", tokens[3]))?;
        let unit = unquote_pps_str(&tokens[4]).map_err(|e| format!("Line {line_no}: {e}"))?;
        let freq_hz = if tokens.len() >= 6 {
            tokens[5]
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .ok_or_else(|| format!("Line {line_no}: invalid freq_hz `{}`", tokens[5]))?
        } else {
            0.0
        };
        let detector_override = if tokens.len() >= 7 {
            let dc = unquote_pps_str(&tokens[6]).map_err(|e| format!("Line {line_no}: {e}"))?;
            PointDetectorChoice::from_code(&dc)
        } else {
            PointDetectorChoice::Auto
        };
        let dmm_range_override = if tokens.len() >= 8 {
            parse_opt_f64_field(&tokens[7], line_no, "meter_range")?
        } else {
            None
        };
        let soak_delay_secs = if tokens.len() >= 9 {
            parse_opt_f64_field(&tokens[8], line_no, "soak_s")?
        } else {
            None
        };
        let nplc_override = if tokens.len() >= 10 {
            parse_opt_f64_field(&tokens[9], line_no, "nplc")?
        } else {
            None
        };
        let samples_override = if tokens.len() >= 11 {
            parse_opt_usize_field(&tokens[10], line_no, "samples")?
        } else {
            None
        };
        let reject_override = if tokens.len() >= 12 {
            parse_opt_usize_field(&tokens[11], line_no, "reject")?
        } else {
            None
        };
        let custom_ref_uncert_ppm = if tokens.len() >= 13 {
            parse_opt_f64_field(&tokens[12], line_no, "ref_uncert_ppm")?
        } else {
            None
        };
        let range_lock_from = if tokens.len() >= 14 {
            parse_opt_f64_field(&tokens[13], line_no, "lock_from")?
        } else {
            None
        };
        return Ok(EditableTestPoint {
            enabled,
            function,
            range_token,
            value,
            unit,
            freq_hz,
            range_lock_from,
            custom_ref_uncert_ppm,
            dmm_range_override,
            samples_override,
            reject_override,
            nplc_override,
            aper_override: None,
            soak_delay_secs,
            detector_override,
            max_retries: crate::protocol::default_point_retries(),
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: crate::protocol::SenseModeChoice::Auto,
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        });
    }

    let mut enabled = true;
    let mut function: Option<String> = None;
    let mut range_token: Option<String> = None;
    let mut value: Option<f64> = None;
    let mut unit: Option<String> = None;
    let mut freq_hz = 0.0_f64;
    let mut range_lock_from: Option<f64> = None;
    let mut custom_ref_uncert_ppm: Option<f64> = None;
    let mut dmm_range_override: Option<f64> = None;
    let mut samples_override: Option<usize> = None;
    let mut reject_override: Option<usize> = None;
    let mut nplc_override: Option<f64> = None;
    let mut aper_override: Option<f64> = None;
    let mut soak_delay_secs: Option<f64> = None;
    let mut max_retries: usize = crate::protocol::default_point_retries();
    let mut gate_before: Option<String> = None;
    let mut parallel_triggers: Vec<String> = Vec::new();
    let mut detector_override = PointDetectorChoice::Auto;
    let mut sense_mode = crate::protocol::SenseModeChoice::Auto;
    let mut mil6010b_override: Option<pandora_instruments::Mil6010bConfig> = None;
    let mut source_footprint_id: Option<String> = None;
    let mut zero_null_action = crate::ZeroNullAction::None;

    for tok in tokens {
        let Some((raw_k, raw_v)) = tok.split_once('=') else {
            return Err(format!(
                "Line {line_no}: expected `key=value` token in STEP/POINT, got `{tok}`"
            ));
        };
        let key = raw_k.trim().to_ascii_lowercase();
        match key.as_str() {
            "enabled" => enabled = parse_bool_field(raw_v, line_no, "enabled")?,
            "func" | "function" => {
                function =
                    Some(unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?);
            }
            "cal_range" | "range" | "range_token" | "label" => {
                range_token =
                    Some(unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?);
            }
            "value" | "nominal" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                let v = s
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| format!("Line {line_no}: invalid value `{s}`"))?;
                value = Some(v);
            }
            "unit" => {
                unit = Some(unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?);
            }
            "freq_hz" | "freq" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                let f = s
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .ok_or_else(|| format!("Line {line_no}: invalid freq_hz `{s}`"))?;
                freq_hz = f;
            }
            "detector" | "detector_override" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                detector_override = PointDetectorChoice::from_code(&s);
            }
            "sense" | "sense_mode" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                sense_mode = crate::protocol::SenseModeChoice::from_code(&s);
            }
            "meter_range" | "dmm_range" | "dmm_range_override" => {
                dmm_range_override = parse_opt_f64_field(raw_v, line_no, "meter_range")?;
            }
            "soak_s" | "soak" | "soak_secs" | "soak_delay_secs" => {
                soak_delay_secs = parse_opt_f64_field(raw_v, line_no, "soak_s")?;
            }
            "nplc" | "nplc_override" => {
                nplc_override = parse_opt_f64_field(raw_v, line_no, "nplc")?;
            }
            "aper" | "aper_s" | "aperture" | "aper_override" => {
                aper_override =
                    parse_opt_f64_field(raw_v, line_no, "aper")?.map(|v| v.clamp(5.0e-7, 1.0));
            }
            "samples" | "samples_override" => {
                samples_override = parse_opt_usize_field(raw_v, line_no, "samples")?;
            }
            "reject" | "reject_first" | "reject_override" => {
                reject_override = parse_opt_usize_field(raw_v, line_no, "reject")?;
            }
            "ref_uncert_ppm" | "ref_uncert" | "custom_ref_uncert_ppm" => {
                custom_ref_uncert_ppm = parse_opt_f64_field(raw_v, line_no, "ref_uncert_ppm")?;
            }
            "lock_from" | "range_lock_from" => {
                range_lock_from = parse_opt_f64_field(raw_v, line_no, "lock_from")?;
            }
            "retries" | "max_retries" => {
                if let Some(n) = parse_opt_usize_field(raw_v, line_no, "retries")? {
                    max_retries = n.min(10);
                }
            }
            "gate" | "gate_before" => {
                let g = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                let g = g.trim().to_string();
                gate_before = if g.is_empty() || g.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(g)
                };
            }
            "parallel" | "parallel_triggers" => {
                let p = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                parallel_triggers = p
                    .split([',', ';', '+'])
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
                    .collect();
            }
            "source" | "source_footprint" | "source_footprint_id" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                let s = s.trim().to_string();
                source_footprint_id = if s.is_empty() || s.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(s)
                };
            }
            "zero_null" | "zero_null_action" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                zero_null_action = match s.trim().to_ascii_lowercase().as_str() {
                    "enable" | "capture" | "capture_and_apply" | "null" | "on" => {
                        crate::ZeroNullAction::Enable
                    }
                    "disable" | "clear" | "off" => crate::ZeroNullAction::Disable,
                    _ => crate::ZeroNullAction::None,
                };
            }
            "dcc_rs" | "dcc_rs_ohms" => {
                if let Some(v) = parse_opt_f64_field(raw_v, line_no, "dcc_rs")? {
                    mil6010b_override
                        .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                        .rs_ohms = v;
                }
            }
            "dcc_rs_unc" | "dcc_rs_uncert_ppm" => {
                if let Some(v) = parse_opt_f64_field(raw_v, line_no, "dcc_rs_unc")? {
                    mil6010b_override
                        .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                        .rs_uncert_ppm = v;
                }
            }
            "dcc_rx_unc" | "dcc_rx_uncert_ppm" => {
                if let Some(v) = parse_opt_f64_field(raw_v, line_no, "dcc_rx_unc")? {
                    mil6010b_override
                        .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                        .rx_uncert_ppm = v;
                }
            }
            "dcc_rx_type" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                mil6010b_override
                    .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                    .rx_source_type =
                    pandora_instruments::DccTerminalSourceType::from_pps_token(&s);
            }
            "dcc_rx_source" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                mil6010b_override
                    .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                    .rx_source_token = s.trim().to_string();
            }
            "dcc_rx_footprint" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                let s = s.trim().to_string();
                mil6010b_override
                    .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                    .rx_footprint_id = if s.is_empty() || s.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(s)
                };
            }
            "dcc_rs_type" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                mil6010b_override
                    .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                    .rs_source_type =
                    pandora_instruments::DccTerminalSourceType::from_pps_token(&s);
            }
            "dcc_rs_source" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                mil6010b_override
                    .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                    .rs_source_token = s.trim().to_string();
            }
            "dcc_rs_footprint" => {
                let s = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
                let s = s.trim().to_string();
                mil6010b_override
                    .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                    .rs_footprint_id = if s.is_empty() || s.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(s)
                };
            }
            "dcc_ix" | "dcc_ix_ma" => {
                if let Some(v) = parse_opt_f64_field(raw_v, line_no, "dcc_ix")? {
                    mil6010b_override
                        .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                        .ix_ma = v;
                }
            }
            "dcc_rev_t" | "dcc_reversal_s" => {
                if let Some(v) = parse_opt_usize_field(raw_v, line_no, "dcc_rev_t")? {
                    mil6010b_override
                        .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                        .reversal_time_secs = v as u32;
                }
            }
            "dcc_meas_m" | "dcc_meas_count" => {
                if let Some(v) = parse_opt_usize_field(raw_v, line_no, "dcc_meas_m")? {
                    mil6010b_override
                        .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                        .meas_count = v.max(1) as u32;
                }
            }
            "dcc_stat_j" | "dcc_stat_count" => {
                if let Some(v) = parse_opt_usize_field(raw_v, line_no, "dcc_stat_j")? {
                    mil6010b_override
                        .get_or_insert_with(pandora_instruments::Mil6010bConfig::default)
                        .stat_count = v.max(1) as u32;
                }
            }
            other => {
                return Err(format!(
                    "Line {line_no}: unknown STEP/POINT attribute `{other}`"
                ));
            }
        }
    }

    let func_val =
        function.ok_or_else(|| format!("Line {line_no}: STEP/POINT missing `func=...`"))?;
    let rng_val = range_token.unwrap_or_else(|| "AUTO".to_string());
    let nom_val = value.ok_or_else(|| format!("Line {line_no}: STEP/POINT missing `value=...`"))?;
    let unit_val = unit.unwrap_or_else(|| infer_unit_for_func(&func_val).to_string());

    Ok(EditableTestPoint {
        enabled,
        function: func_val,
        range_token: rng_val,
        value: nom_val,
        unit: unit_val,
        freq_hz,
        range_lock_from,
        custom_ref_uncert_ppm,
        dmm_range_override,
        samples_override,
        reject_override,
        nplc_override,
        aper_override,
        soak_delay_secs,
        detector_override,
        max_retries,
        gate_before,
        wiring_group: None,
        parallel_triggers,
        sense_mode,
        mil6010b_override,
        source_footprint_id,
        zero_null_action,
    })
}

/// Filters `points` to ONLY points that are enabled and supported by the active IAL
/// configuration (`config.calibrator_family`, `config.enabled_functions`, MIL 6010B, 5790A),
/// ensuring exported `.pps` files contain zero disabled, hidden, or unsupported points.
pub fn filter_points_for_ial_config(
    config: &RunConfiguration,
    points: &[EditableTestPoint],
) -> Vec<EditableTestPoint> {
    let fam = config.calibrator_family;
    let is_res_only = fam.is_resistance_only();
    let is_dcv_only = fam.is_dcv_only();
    let is_ac_only = fam.is_ac_only();
    let has_6010b = config.has_dcc_bridge();
    let enabled_fns: Vec<String> = config
        .enabled_functions
        .iter()
        .map(|s| s.trim().to_ascii_uppercase())
        .collect();

    points
        .iter()
        .filter(|p| {
            if !p.enabled {
                return false;
            }
            let fc = p.function.trim().to_ascii_uppercase();
            if fc == "GATE" || fc == "ACAL" {
                return true;
            }
            if is_res_only
                && !matches!(fc.as_str(), "OHM" | "OHM4W" | "OHM2W" | "RES2W" | "OHM-DCC")
            {
                return false;
            }
            if is_dcv_only && fc != "DCV" {
                return false;
            }
            if is_ac_only && !matches!(fc.as_str(), "ACV" | "ACI" | "WBV") {
                return false;
            }
            if fc == "OHM-DCC" && !has_6010b {
                return false;
            }
            if !enabled_fns.is_empty() && !enabled_fns.iter().any(|ef| ef == &fc) {
                return false;
            }
            true
        })
        .cloned()
        .collect()
}

/// Exports ONLY points supported and enabled by the active IAL configuration into `.pps`.
pub fn export_pps_spell_for_ial(
    name: &str,
    config: &RunConfiguration,
    points: &[EditableTestPoint],
) -> (String, usize) {
    let filtered = filter_points_for_ial_config(config, points);
    let count = filtered.len();
    (export_pps_spell(name, config, &filtered), count)
}

/// Performs a targeted subset merge of imported `.pps` points into an existing (possibly more
/// capable) setup's `custom_points`: overwrites matching points by `(function, range_token, value, freq_hz)`
/// and appends genuinely new points, preserving unrelated points intact.
pub fn merge_pps_subset_points(
    existing: &mut Vec<EditableTestPoint>,
    imported: Vec<EditableTestPoint>,
) -> (usize, usize) {
    if existing.is_empty() {
        let added = imported.len();
        *existing = imported;
        return (0, added);
    }
    let mut updated = 0usize;
    let mut added = 0usize;
    for pt in imported {
        if let Some(slot) = existing.iter_mut().find(|e| {
            e.function.eq_ignore_ascii_case(&pt.function)
                && e.range_token.eq_ignore_ascii_case(&pt.range_token)
                && (e.value - pt.value).abs() <= pt.value.abs().max(1.0) * 1e-9
                && (e.freq_hz - pt.freq_hz).abs() <= 1e-6
        }) {
            *slot = pt;
            updated += 1;
        } else {
            existing.push(pt);
            added += 1;
        }
    }
    (updated, added)
}

/// Hook for per-instrument default `.pps` files supplied by the operator.
/// Looks for `<dir>/default_spells/<family>_<mode>.pps` or `<dir>/default_spells/<family>.pps`.
pub fn load_default_pps_for_bench(
    app_dir: &std::path::Path,
    config: &RunConfiguration,
) -> Option<ParsedPpsSpell> {
    let fam_code = family_to_pps_code(config.calibrator_family);
    let mode_code = format!("{:?}", config.operation_mode).to_ascii_lowercase();
    let dir = app_dir.join("default_spells");
    let candidates = [
        dir.join(format!("{fam_code}_{mode_code}.pps")),
        dir.join(format!("{fam_code}.pps")),
    ];
    for p in candidates {
        if let Ok(raw) = std::fs::read_to_string(&p) {
            if let Ok(spell) = parse_pps_spell(&raw) {
                return Some(spell);
            }
        }
    }
    None
}

/// Exports `points` and run header settings into a human-editable `.pps` Pandora Protocol Spell script.
pub fn export_pps_spell(
    name: &str,
    config: &RunConfiguration,
    points: &[EditableTestPoint],
) -> String {
    let clean_name = if name.trim().is_empty() {
        "Pandora Custom Spell"
    } else {
        name.trim()
    };
    let description = format!(
        "{} metrology spell ({} steps)",
        config.calibrator_family.label(),
        points.len()
    );

    let mut out = String::with_capacity(512 + points.len() * 110);
    let _ = writeln!(out, "# Pandora Protocol Spell (.pps) v1.0");
    let _ = writeln!(
        out,
        "# Human-editable metrology protocol script for Pandora Calibrator Workstation"
    );
    let _ = writeln!(out, "@spell");
    let _ = writeln!(out, "version = 1.0");
    let _ = writeln!(out, "name = {}", quote_pps_str(clean_name));
    let _ = writeln!(out, "description = {}", quote_pps_str(&description));
    let _ = writeln!(
        out,
        "family = {}",
        family_to_pps_code(config.calibrator_family)
    );
    if !config.pre_run_calibrator_cmds.is_empty() {
        let _ = writeln!(
            out,
            "calibrator_pre = {}",
            quote_pps_str(&config.pre_run_calibrator_cmds)
        );
    }
    if !config.pre_run_meter_cmds.is_empty() {
        let _ = writeln!(
            out,
            "meter_3458a_pre = {}",
            quote_pps_str(&config.pre_run_meter_cmds)
        );
    }
    if !config.pre_run_5790a_cmds.is_empty() {
        let _ = writeln!(
            out,
            "meter_5790a_pre = {}",
            quote_pps_str(&config.pre_run_5790a_cmds)
        );
    }
    if let Some(soak) = config.global_soak_delay_secs.filter(|v| v.is_finite()) {
        let _ = writeln!(out, "global_soak_s = {soak}");
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "# Steps: STEP enabled=<bool> func=<FN> cal_range=<RNG> value=<VAL> unit=<U> freq_hz=<HZ> detector=<DET> [optional overrides...]"
    );

    for p in points {
        let _ = write!(
            out,
            "STEP enabled={} func={} cal_range={} value={} unit={} freq_hz={} detector={}",
            if p.enabled { "true" } else { "false" },
            format_pps_atom(&p.function),
            format_pps_atom(&p.range_token),
            p.value,
            format_pps_atom(&p.unit),
            p.freq_hz,
            p.detector_override.short_code()
        );
        if let Some(lf) = p.range_lock_from {
            let _ = write!(out, " lock_from={lf}");
        }
        if let Some(mr) = p.dmm_range_override {
            let _ = write!(out, " meter_range={mr}");
        }
        if let Some(sk) = p.soak_delay_secs {
            let _ = write!(out, " soak_s={sk}");
        }
        if let Some(np) = p.nplc_override {
            let _ = write!(out, " nplc={np}");
        }
        if let Some(ap) = p.aper_override {
            let _ = write!(out, " aper={ap}");
        }
        if let Some(ns) = p.samples_override {
            let _ = write!(out, " samples={ns}");
        }
        if let Some(rj) = p.reject_override {
            let _ = write!(out, " reject={rj}");
        }
        if let Some(ru) = p.custom_ref_uncert_ppm {
            let _ = write!(out, " ref_uncert_ppm={ru}");
        }
        if p.max_retries != crate::protocol::default_point_retries() {
            let _ = write!(out, " retries={}", p.max_retries);
        }
        if let Some(ref gate_msg) = p.gate_before {
            if !gate_msg.trim().is_empty() {
                let _ = write!(out, " gate={}", quote_pps_str(gate_msg.trim()));
            }
        }
        if !p.parallel_triggers.is_empty() {
            let joined = p.parallel_triggers.join(",");
            let _ = write!(out, " parallel={}", quote_pps_str(&joined));
        }
        if p.sense_mode != crate::protocol::SenseModeChoice::Auto {
            let _ = write!(out, " sense={}", p.sense_mode.short_code());
        }
        if let Some(ref src_fp) = p.source_footprint_id {
            if !src_fp.trim().is_empty() {
                let _ = write!(out, " source={}", format_pps_atom(src_fp.trim()));
            }
        }
        if p.zero_null_action != crate::ZeroNullAction::None {
            let zn = match p.zero_null_action {
                crate::ZeroNullAction::Enable => "enable",
                crate::ZeroNullAction::Disable => "disable",
                crate::ZeroNullAction::None => "none",
            };
            let _ = write!(out, " zero_null={zn}");
        }
        if let Some(ref dcc) = p.mil6010b_override {
            let _ = write!(
                out,
                " dcc_rx_type={} dcc_rs_type={} dcc_rs={} dcc_rx_unc={} dcc_rs_unc={} dcc_ix={} dcc_rev_t={} dcc_meas_m={} dcc_stat_j={}",
                dcc.rx_source_type.pps_token(),
                dcc.rs_source_type.pps_token(),
                dcc.rs_ohms,
                dcc.rx_uncert_ppm,
                dcc.rs_uncert_ppm,
                dcc.ix_ma,
                dcc.reversal_time_secs,
                dcc.meas_count,
                dcc.stat_count
            );
            if !dcc.rx_source_token.trim().is_empty() {
                let _ = write!(
                    out,
                    " dcc_rx_source={}",
                    format_pps_atom(dcc.rx_source_token.trim())
                );
            }
            if let Some(ref fp) = dcc.rx_footprint_id {
                if !fp.trim().is_empty() {
                    let _ = write!(out, " dcc_rx_footprint={}", format_pps_atom(fp.trim()));
                }
            }
            if !dcc.rs_source_token.trim().is_empty() {
                let _ = write!(
                    out,
                    " dcc_rs_source={}",
                    format_pps_atom(dcc.rs_source_token.trim())
                );
            }
            if let Some(ref fp) = dcc.rs_footprint_id {
                if !fp.trim().is_empty() {
                    let _ = write!(out, " dcc_rs_footprint={}", format_pps_atom(fp.trim()));
                }
            }
        }
        let _ = writeln!(out);
    }

    // Export Calibration Parameters / App Settings block so `.pps` replaces legacy Saved Procedures.
    if let Ok(settings_json) = serde_json::to_string(&PpsAppSettings::from_config(config)) {
        let _ = writeln!(out);
        let _ = writeln!(out, "[settings]");
        let _ = writeln!(out, "app_settings_json = {}", quote_pps_str(&settings_json));
    }

    // Export Uncertainty Dataset block below main datapoints (preserving user customizations).
    let unc_rows: Vec<&EditableTestPoint> = points
        .iter()
        .filter(|p| !p.is_gate_row() && !p.is_acal_gate_row())
        .collect();
    if !unc_rows.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "[uncertainty]");
        let _ = writeln!(
            out,
            "# Uncertainty Dataset: UNCERTAINTY func=<FN> cal_range=<RNG> value=<VAL> unit=<U> freq_hz=<HZ> ref_uncert_ppm=<PPM|auto>"
        );
        for p in unc_rows {
            let ru = p
                .custom_ref_uncert_ppm
                .map(|v| format!("{v}"))
                .unwrap_or_else(|| "auto".to_string());
            let _ = writeln!(
                out,
                "UNCERTAINTY func={} cal_range={} value={} unit={} freq_hz={} ref_uncert_ppm={}",
                format_pps_atom(&p.function),
                format_pps_atom(&p.range_token),
                p.value,
                format_pps_atom(&p.unit),
                p.freq_hz,
                ru
            );
        }
    }

    out
}

/// Expands `@macro`/`@call` and `@for`/`@endfor` loop blocks in a `.pps` script into plain
/// line-oriented directives (`(original_line_no, expanded_line)`).
fn expand_pps_macros_and_loops(clean: &str) -> Result<Vec<(usize, String)>, String> {
    use std::collections::HashMap;
    let raw_lines: Vec<(usize, String)> = clean
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.to_string()))
        .collect();

    fn subst_vars(line: &str, vars: &HashMap<String, String>) -> String {
        let mut out = line.to_string();
        for (k, v) in vars {
            out = out.replace(&format!("${{{k}}}"), v);
            out = out.replace(&format!("${k}"), v);
        }
        out
    }

    type PpsMacroDef = (Vec<String>, Vec<(usize, String)>);

    fn expand_block(
        lines: &[(usize, String)],
        macros: &mut HashMap<String, PpsMacroDef>,
        vars: &HashMap<String, String>,
        depth: usize,
    ) -> Result<Vec<(usize, String)>, String> {
        if depth > 16 {
            return Err("PPS macro/loop expansion exceeded maximum nesting depth (16)".to_string());
        }
        let mut out = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            let (line_no, ref raw) = lines[i];
            let sub_line = subst_vars(raw, vars);
            let trimmed = strip_inline_comment(&sub_line).trim();
            let lower = trimmed.to_ascii_lowercase();

            if lower.starts_with("@macro ") {
                let header = trimmed[7..].trim();
                let (m_name, params) = if let Some(lp) = header.find('(') {
                    let rp = header
                        .rfind(')')
                        .ok_or_else(|| format!("Line {line_no}: unclosed `(` in `@macro`"))?;
                    let nm = header[..lp].trim().to_ascii_lowercase();
                    let ps: Vec<String> = header[lp + 1..rp]
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    (nm, ps)
                } else {
                    (header.to_ascii_lowercase(), Vec::new())
                };
                if m_name.is_empty() {
                    return Err(format!("Line {line_no}: empty `@macro` name"));
                }
                i += 1;
                let mut body = Vec::new();
                let mut found_end = false;
                while i < lines.len() {
                    let (bln, ref braw) = lines[i];
                    let btrim = strip_inline_comment(braw).trim().to_ascii_lowercase();
                    if btrim == "@endmacro" {
                        found_end = true;
                        i += 1;
                        break;
                    }
                    body.push((bln, braw.clone()));
                    i += 1;
                }
                if !found_end {
                    return Err(format!(
                        "Line {line_no}: `@macro {m_name}` missing matching `@endmacro`"
                    ));
                }
                macros.insert(m_name, (params, body));
                continue;
            }

            if lower.starts_with("@call ") {
                let call_expr = trimmed[6..].trim();
                let (c_name, args) = if let Some(lp) = call_expr.find('(') {
                    let rp = call_expr
                        .rfind(')')
                        .ok_or_else(|| format!("Line {line_no}: unclosed `(` in `@call`"))?;
                    let nm = call_expr[..lp].trim().to_ascii_lowercase();
                    let ags: Vec<String> = call_expr[lp + 1..rp]
                        .split(',')
                        .map(|s| s.trim().trim_matches('"').to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    (nm, ags)
                } else {
                    (call_expr.to_ascii_lowercase(), Vec::new())
                };
                let Some((params, body)) = macros.get(&c_name).cloned() else {
                    return Err(format!("Line {line_no}: unknown PPS macro `{c_name}`"));
                };
                if params.len() != args.len() {
                    return Err(format!(
                        "Line {line_no}: macro `{c_name}` expects {} arg(s), got {}",
                        params.len(),
                        args.len()
                    ));
                }
                let mut child_vars = vars.clone();
                for (p, a) in params.iter().zip(args.iter()) {
                    child_vars.insert(p.clone(), a.clone());
                }
                out.extend(expand_block(&body, macros, &child_vars, depth + 1)?);
                i += 1;
                continue;
            }

            if lower.starts_with("@for ") {
                let spec = trimmed[5..].trim();
                let (var_name, iter_vals): (String, Vec<String>) = if let Some((lhs, rhs)) =
                    spec.split_once(" in ")
                {
                    let vn = lhs.trim().to_string();
                    let vals: Vec<String> = rhs
                        .split([',', ';'])
                        .map(|s| s.trim().trim_matches('"').to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    (vn, vals)
                } else if let Some((lhs, rhs)) = spec.split_once('=') {
                    let vn = lhs.trim().to_string();
                    let rhs_t = rhs.trim();
                    let (range_part, step_part) = if let Some((rp, sp)) = rhs_t.split_once(" step ")
                    {
                        (rp.trim(), ("step", sp.trim()))
                    } else if let Some((rp, sp)) = rhs_t.split_once(" log ") {
                        (rp.trim(), ("log", sp.trim()))
                    } else {
                        return Err(format!(
                            "Line {line_no}: `@for` range requires `step <N>` or `log <COUNT>`"
                        ));
                    };
                    let (s0, s1) = range_part.split_once("..").ok_or_else(|| {
                        format!("Line {line_no}: `@for` range requires `start..stop`")
                    })?;
                    let start: f64 = s0
                        .trim()
                        .parse()
                        .map_err(|_| format!("Line {line_no}: invalid `@for` start `{s0}`"))?;
                    let stop: f64 = s1
                        .trim()
                        .parse()
                        .map_err(|_| format!("Line {line_no}: invalid `@for` stop `{s1}`"))?;
                    let mut vals = Vec::new();
                    if step_part.0 == "log" {
                        let cnt: usize = step_part.1.parse().map_err(|_| {
                            format!("Line {line_no}: invalid `@for` log count `{}`", step_part.1)
                        })?;
                        for v in crate::protocol::generate_logarithmic_axis(
                            start,
                            stop,
                            cnt.clamp(1, 500),
                        ) {
                            vals.push(format!("{v}"));
                        }
                    } else {
                        let step: f64 = step_part.1.parse().map_err(|_| {
                            format!("Line {line_no}: invalid `@for` step `{}`", step_part.1)
                        })?;
                        if !step.is_finite() || step == 0.0 {
                            return Err(format!("Line {line_no}: `@for` step must be non-zero"));
                        }
                        let mut cur = start;
                        for _ in 0..500 {
                            if (step > 0.0 && cur > stop + step.abs() * 1e-9)
                                || (step < 0.0 && cur < stop - step.abs() * 1e-9)
                            {
                                break;
                            }
                            vals.push(format!("{cur}"));
                            cur += step;
                        }
                    }
                    (vn, vals)
                } else {
                    return Err(format!(
                            "Line {line_no}: invalid `@for` syntax `{trimmed}` (use `@for x in 1,2,3` or `@for x = 1..10 step 1`)"
                        ));
                };

                i += 1;
                let mut body = Vec::new();
                let mut nest = 0usize;
                let mut found_end = false;
                while i < lines.len() {
                    let (bln, ref braw) = lines[i];
                    let btrim = strip_inline_comment(braw).trim().to_ascii_lowercase();
                    if btrim.starts_with("@for ") {
                        nest += 1;
                    } else if btrim == "@endfor" {
                        if nest == 0 {
                            found_end = true;
                            i += 1;
                            break;
                        }
                        nest -= 1;
                    }
                    body.push((bln, braw.clone()));
                    i += 1;
                }
                if !found_end {
                    return Err(format!(
                        "Line {line_no}: `@for {var_name}` missing matching `@endfor`"
                    ));
                }
                for val in iter_vals {
                    let mut child_vars = vars.clone();
                    child_vars.insert(var_name.clone(), val);
                    out.extend(expand_block(&body, macros, &child_vars, depth + 1)?);
                }
                continue;
            }

            out.push((line_no, sub_line));
            i += 1;
        }
        Ok(out)
    }

    let mut macros = HashMap::new();
    expand_block(&raw_lines, &mut macros, &HashMap::new(), 0)
}

/// Parses either a `.pps` text script or a JSON spell object (`{ ... }`) into a [`ParsedPpsSpell`].
pub fn parse_pps_spell(text: &str) -> Result<ParsedPpsSpell, String> {
    let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
    let trimmed_start = clean.trim_start();
    if trimmed_start.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<ParsedPpsSpell>(trimmed_start) {
            return Ok(parsed);
        }
        #[derive(Deserialize)]
        struct JsonSpellCompat {
            #[serde(default)]
            name: Option<String>,
            #[serde(default)]
            description: Option<String>,
            #[serde(default, alias = "family")]
            calibrator_family: Option<CalibratorFamily>,
            #[serde(default, alias = "calibrator_pre", alias = "pre_run_calibrator_cmds")]
            calibrator_pre_commands: Option<String>,
            #[serde(default, alias = "meter_3458a_pre", alias = "pre_run_meter_cmds")]
            meter_3458a_pre_commands: Option<String>,
            #[serde(
                default,
                alias = "meter_5790a_pre",
                alias = "pre_run_5790a_cmds",
                alias = "fluke_5790a_pre_run_commands"
            )]
            meter_5790a_pre_commands: Option<String>,
            #[serde(default, alias = "global_soak_s")]
            global_soak_delay_secs: Option<f64>,
            #[serde(default, alias = "custom_points", alias = "steps")]
            points: Vec<EditableTestPoint>,
        }
        let compat: JsonSpellCompat = serde_json::from_str(trimmed_start)
            .map_err(|e| format!("Invalid JSON `.pps` spell: {e}"))?;
        return Ok(ParsedPpsSpell {
            name: compat
                .name
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Imported JSON Spell".to_string()),
            description: compat.description.unwrap_or_default(),
            calibrator_family: compat.calibrator_family,
            calibrator_pre_commands: compat.calibrator_pre_commands,
            meter_3458a_pre_commands: compat.meter_3458a_pre_commands,
            meter_5790a_pre_commands: compat.meter_5790a_pre_commands,
            global_soak_delay_secs: compat.global_soak_delay_secs,
            app_settings: None,
            uncertainty_rows: Vec::new(),
            points: compat.points,
        });
    }

    let mut name = String::new();
    let mut description = String::new();
    let mut calibrator_family: Option<CalibratorFamily> = None;
    let mut calibrator_pre_commands: Option<String> = None;
    let mut meter_3458a_pre_commands: Option<String> = None;
    let mut meter_5790a_pre_commands: Option<String> = None;
    let mut global_soak_delay_secs: Option<f64> = None;
    let mut app_settings: Option<PpsAppSettings> = None;
    let mut uncertainty_rows: Vec<PpsUncertaintyRow> = Vec::new();
    let mut points: Vec<EditableTestPoint> = Vec::new();
    let mut saw_directive = false;
    let mut pending_gate: Option<String> = None;
    let mut active_parallel: Vec<String> = Vec::new();

    let expanded_lines = expand_pps_macros_and_loops(clean)?;
    for (line_no, raw_line) in expanded_lines {
        let without_comment = strip_inline_comment(&raw_line).trim();
        if without_comment.is_empty() || without_comment.starts_with("//") {
            continue;
        }
        saw_directive = true;

        let lower = without_comment.to_ascii_lowercase();
        if lower == "@spell"
            || lower == "[spell]"
            || lower == "[header]"
            || lower == "[steps]"
            || lower == "[points]"
            || lower == "[settings]"
            || lower == "[uncertainty]"
        {
            continue;
        }
        if let Some(rest_name) = without_comment.strip_prefix("@spell ") {
            let parsed_n =
                unquote_pps_str(rest_name).map_err(|e| format!("Line {line_no}: {e}"))?;
            if !parsed_n.trim().is_empty() {
                name = parsed_n;
            }
            continue;
        }

        // Check for GATE / PARALLEL / STEP / POINT directives before header `key = value`
        let first_word_end = without_comment
            .find(|c: char| c.is_whitespace() || c == ',')
            .unwrap_or(without_comment.len());
        let first_word = &without_comment[..first_word_end];
        if first_word.eq_ignore_ascii_case("GATE") {
            let rest = without_comment[first_word_end..].trim();
            let msg = if rest.is_empty() {
                "Operator confirmation gate".to_string()
            } else {
                unquote_pps_str(rest).map_err(|e| format!("Line {line_no}: {e}"))?
            };
            pending_gate = Some(msg);
            continue;
        }
        if first_word.eq_ignore_ascii_case("PARALLEL") {
            let rest = without_comment[first_word_end..].trim();
            if rest.is_empty()
                || rest.eq_ignore_ascii_case("OFF")
                || rest.eq_ignore_ascii_case("NONE")
            {
                active_parallel.clear();
            } else {
                active_parallel = rest
                    .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                    .map(|s| s.trim().trim_matches('"').to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            continue;
        }
        if first_word.eq_ignore_ascii_case("UNCERTAINTY") {
            let rest = without_comment[first_word_end..].trim();
            if let Ok(tokens) = tokenize_step_fields(rest) {
                let mut u_fn = String::new();
                let mut u_rng = String::new();
                let mut u_val = 0.0_f64;
                let mut u_unit = String::new();
                let mut u_freq = 0.0_f64;
                let mut u_ppm: Option<f64> = None;
                for tok in &tokens {
                    if let Some((k, v)) = tok.split_once('=') {
                        match k.trim().to_ascii_lowercase().as_str() {
                            "func" => u_fn = unquote_pps_str(v).unwrap_or_default(),
                            "cal_range" => u_rng = unquote_pps_str(v).unwrap_or_default(),
                            "value" => u_val = v.trim().parse().unwrap_or(0.0),
                            "unit" => u_unit = unquote_pps_str(v).unwrap_or_default(),
                            "freq_hz" => u_freq = v.trim().parse().unwrap_or(0.0),
                            "ref_uncert_ppm" => {
                                u_ppm = parse_opt_f64_field(v, line_no, "ref_uncert_ppm")
                                    .unwrap_or(None);
                            }
                            _ => {}
                        }
                    }
                }
                if !u_fn.is_empty() {
                    if let Some(ppm) = u_ppm {
                        if let Some(pt) = points.iter_mut().find(|p| {
                            p.function.eq_ignore_ascii_case(&u_fn)
                                && p.range_token.eq_ignore_ascii_case(&u_rng)
                                && (p.value - u_val).abs() <= u_val.abs().max(1.0) * 1e-9
                                && (p.freq_hz - u_freq).abs() <= 1e-6
                        }) {
                            if pt.custom_ref_uncert_ppm.is_none() {
                                pt.custom_ref_uncert_ppm = Some(ppm);
                            }
                        }
                    }
                    uncertainty_rows.push(PpsUncertaintyRow {
                        function: u_fn,
                        range_token: u_rng,
                        value: u_val,
                        unit: u_unit,
                        freq_hz: u_freq,
                        ref_uncert_ppm: u_ppm,
                    });
                }
            }
            continue;
        }
        if first_word.eq_ignore_ascii_case("STEP") || first_word.eq_ignore_ascii_case("POINT") {
            let rest = without_comment[first_word_end..].trim();
            let tokens = tokenize_step_fields(rest).map_err(|e| format!("Line {line_no}: {e}"))?;
            let mut pt = parse_step_tokens(&tokens, line_no)?;
            if pt.gate_before.is_none() {
                pt.gate_before = pending_gate.take();
            } else {
                pending_gate = None;
            }
            if pt.parallel_triggers.is_empty() && !active_parallel.is_empty() {
                pt.parallel_triggers = active_parallel.clone();
            }
            points.push(pt);
            continue;
        }

        let Some((raw_k, raw_v)) = without_comment.split_once('=') else {
            return Err(format!(
                "Line {line_no}: expected `key = value` or `STEP ...` directive, got `{without_comment}`"
            ));
        };
        let key = raw_k.trim().trim_start_matches('@').to_ascii_lowercase();
        let val_str = unquote_pps_str(raw_v).map_err(|e| format!("Line {line_no}: {e}"))?;
        match key.as_str() {
            "version" | "pps_version" | "schema_version" => {
                let v = val_str.trim();
                if v.is_empty() {
                    return Err(format!("Line {line_no}: empty `version` directive"));
                }
            }
            "name" | "title" => name = val_str,
            "description" | "desc" | "summary" => description = val_str,
            "family" | "calibrator_family" => {
                calibrator_family =
                    parse_family_code(&val_str).map_err(|e| format!("Line {line_no}: {e}"))?;
            }
            "calibrator_pre" | "calibrator_pre_commands" | "pre_run_calibrator_cmds" => {
                calibrator_pre_commands = Some(val_str);
            }
            "meter_3458a_pre" | "meter_3458a_pre_commands" | "pre_run_meter_cmds" => {
                meter_3458a_pre_commands = Some(val_str);
            }
            "meter_5790a_pre"
            | "meter_5790a_pre_commands"
            | "pre_run_5790a_cmds"
            | "fluke_5790a_pre_run_commands" => {
                meter_5790a_pre_commands = Some(val_str);
            }
            "global_soak_s" | "global_soak_delay_secs" => {
                global_soak_delay_secs = parse_opt_f64_field(raw_v, line_no, "global_soak_s")?;
            }
            "app_settings_json" => {
                if let Ok(parsed_settings) = serde_json::from_str::<PpsAppSettings>(&val_str) {
                    app_settings = Some(parsed_settings);
                }
            }
            other => {
                return Err(format!(
                    "Line {line_no}: unrecognized `.pps` header key `{other}`"
                ));
            }
        }
    }

    if !saw_directive {
        return Err("Empty `.pps` spell script".to_string());
    }
    if name.trim().is_empty() {
        name = "Untitled Pandora Spell".to_string();
    }

    Ok(ParsedPpsSpell {
        name,
        description,
        calibrator_family,
        calibrator_pre_commands,
        meter_3458a_pre_commands,
        meter_5790a_pre_commands,
        global_soak_delay_secs,
        app_settings,
        uncertainty_rows,
        points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pps_roundtrip_preserves_all_header_and_point_fields() {
        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5730A,
            pre_run_calibrator_cmds: "*CLS\nEXTGUARD ON # keep hash inside string".to_string(),
            pre_run_meter_cmds: "LFILTER ON; APER 0.1".to_string(),
            pre_run_5790a_cmds: "DFILT MEDIUM\nHIRES ON".to_string(),
            global_soak_delay_secs: Some(12.5),
            ..Default::default()
        };

        let points = vec![
            EditableTestPoint {
                enabled: true,
                function: "DCV".to_string(),
                range_token: "DC11V".to_string(),
                value: 0.0,
                unit: "V".to_string(),
                freq_hz: 0.0,
                range_lock_from: Some(10.0),
                custom_ref_uncert_ppm: Some(0.35),
                dmm_range_override: Some(0.1),
                samples_override: Some(25),
                reject_override: Some(5),
                nplc_override: Some(100.0),
                aper_override: None,
                soak_delay_secs: Some(8.25),
                detector_override: PointDetectorChoice::Hp3458ADcv,
                max_retries: crate::protocol::default_point_retries(),
                gate_before: Some("Verify 4-wire leads before zero".to_string()),
                wiring_group: None,
                parallel_triggers: vec!["3458A".to_string(), "5790A".to_string()],
                sense_mode: crate::protocol::SenseModeChoice::Auto,
                mil6010b_override: None,
                source_footprint_id: None,
                zero_null_action: Default::default(),
            },
            EditableTestPoint {
                enabled: false,
                function: "ACV".to_string(),
                range_token: "AC220V".to_string(),
                value: 190.0,
                unit: "V".to_string(),
                freq_hz: 50_000.0,
                range_lock_from: None,
                custom_ref_uncert_ppm: Some(69.0),
                dmm_range_override: Some(220.0),
                samples_override: Some(12),
                reject_override: Some(2),
                nplc_override: None,
                aper_override: Some(0.02),
                soak_delay_secs: Some(15.0),
                detector_override: PointDetectorChoice::Fluke5790A,
                max_retries: crate::protocol::default_point_retries(),
                gate_before: None,
                wiring_group: None,
                parallel_triggers: Vec::new(),
                sense_mode: crate::protocol::SenseModeChoice::Auto,
                mil6010b_override: None,
                source_footprint_id: None,
                zero_null_action: Default::default(),
            },
        ];

        let text = export_pps_spell("Golden 5730A + 5790A Transfer", &cfg, &points);
        let parsed = parse_pps_spell(&text).expect("roundtrip parse should succeed");

        assert_eq!(parsed.name, "Golden 5730A + 5790A Transfer");
        assert!(!parsed.description.is_empty());
        assert_eq!(parsed.calibrator_family, Some(CalibratorFamily::Fluke5730A));
        assert_eq!(
            parsed.calibrator_pre_commands.as_deref(),
            Some("*CLS\nEXTGUARD ON # keep hash inside string")
        );
        assert_eq!(
            parsed.meter_3458a_pre_commands.as_deref(),
            Some("LFILTER ON; APER 0.1")
        );
        assert_eq!(
            parsed.meter_5790a_pre_commands.as_deref(),
            Some("DFILT MEDIUM\nHIRES ON")
        );
        assert_eq!(parsed.global_soak_delay_secs, Some(12.5));
        assert_eq!(parsed.points, points);
    }

    #[test]
    fn pps_supports_tabular_point_directives_and_json_input() {
        let tabular = r#"
            # Hand-edited tabular spell
            @spell
            version = 1.0
            name = Datron AC Check
            family = datron_4808
            global_soak_s = 4.0
            POINT true ACV R6 10.0 V 1000 5790a 22.0 6.0 default 10 2 27.0
            POINT false OHM R5 10000 OHM 0 3458a_ohmf
        "#;
        let p = parse_pps_spell(tabular).expect("tabular POINT syntax should parse");
        assert_eq!(p.name, "Datron AC Check");
        assert_eq!(p.calibrator_family, Some(CalibratorFamily::Datron4808));
        assert_eq!(p.global_soak_delay_secs, Some(4.0));
        assert_eq!(p.points.len(), 2);
        assert_eq!(
            p.points[0].detector_override,
            PointDetectorChoice::Fluke5790A
        );
        assert_eq!(p.points[0].dmm_range_override, Some(22.0));
        assert_eq!(p.points[0].soak_delay_secs, Some(6.0));
        assert_eq!(p.points[0].samples_override, Some(10));
        assert_eq!(p.points[0].reject_override, Some(2));
        assert_eq!(p.points[0].custom_ref_uncert_ppm, Some(27.0));
        assert!(!p.points[1].enabled);
        assert_eq!(
            p.points[1].detector_override,
            PointDetectorChoice::Hp3458AOhmf4W
        );

        let json_str = serde_json::to_string_pretty(&p).unwrap();
        let from_json = parse_pps_spell(&json_str).expect("JSON spell should parse");
        assert_eq!(from_json.name, p.name);
        assert_eq!(from_json.calibrator_family, p.calibrator_family);
        assert_eq!(from_json.points, p.points);
    }

    #[test]
    fn pps_supports_macros_loops_parallel_and_gate_directives() {
        let script = r#"
@spell "Macro Loop Parallel Gate Test"
family = fluke_5720a

@macro ac_pt(amp, freq)
STEP enabled=true func=ACV cal_range=AC2_2V value=${amp} unit=V freq_hz=${freq} detector=5790A
@endmacro

GATE "Connect 5790A INPUT 1 and 3458A in parallel"
PARALLEL 3458A 5790A
@for f in 1000, 10000, 100000
@call ac_pt(1.0, ${f})
@endfor
PARALLEL OFF

@for v = 2..6 step 2
STEP enabled=true func=DCV cal_range=DC11V value=${v} unit=V freq_hz=0 detector=3458A_DCV
@endfor
"#;
        let parsed =
            parse_pps_spell(script).expect("PPS with macros/loops/parallel/gate must parse");
        assert_eq!(parsed.points.len(), 6);
        assert_eq!(
            parsed.points[0].gate_before.as_deref(),
            Some("Connect 5790A INPUT 1 and 3458A in parallel")
        );
        assert!(parsed.points[1].gate_before.is_none());
        assert_eq!(
            parsed.points[0].parallel_triggers,
            vec!["3458A".to_string(), "5790A".to_string()]
        );
        assert_eq!(parsed.points[2].freq_hz, 100_000.0);
        assert!(parsed.points[3].parallel_triggers.is_empty());
        assert_eq!(parsed.points[3].value, 2.0);
        assert_eq!(parsed.points[4].value, 4.0);
        assert_eq!(parsed.points[5].value, 6.0);
    }

    #[test]
    fn ohm_dcc_ratiometric_config_and_pps_round_trip() {
        let mut cfg = pandora_instruments::Mil6010bConfig {
            ix_ma: 1.0,
            rs_ohms: 100.0,
            rx_nominal_ohms: 1_000.0,
            rx_uncert_ppm: 8.5,
            rs_uncert_ppm: 2.0,
            rx_source_type: pandora_instruments::DccTerminalSourceType::DutCalibrator,
            rx_source_token: "OHM1K".to_string(),
            rx_footprint_id: None,
            rs_source_type: pandora_instruments::DccTerminalSourceType::ReferenceCalibrator,
            rs_source_token: "OHM100".to_string(),
            rs_footprint_id: None,
            ..Default::default()
        };
        // Test Is (mA) = Ix * (Rx / Rs) = 1.0 * (1000 / 100) = 10.0 mA
        assert!((cfg.expected_is_ma() - 10.0).abs() < 1e-9);
        cfg.rs_ohms = 0.0;
        assert_eq!(cfg.expected_is_ma(), 0.0);
        cfg.rs_ohms = 100.0;

        // Verify IAL resistance uncertainty lookup for supported calibrator drivers
        let u_5720 = crate::live_eval::lookup_ial_resistance_uncertainty_ppm(
            "fluke_5720a",
            1_000.0,
            crate::manual_specs::CalInterval::Days90,
        );
        assert!(u_5720.is_some_and(|u| u > 0.0 && u < 100.0));
        let u_5450 = crate::live_eval::lookup_ial_resistance_uncertainty_ppm(
            "fluke_5450a",
            100.0,
            crate::manual_specs::CalInterval::Year1,
        );
        assert!(u_5450.is_some_and(|u| u > 0.0 && u < 100.0));
        let u_4808 = crate::live_eval::lookup_ial_resistance_uncertainty_ppm(
            "datron_4808",
            1_000.0,
            crate::manual_specs::CalInterval::Days90,
        );
        assert!(u_4808.is_some_and(|u| u > 0.0 && u < 100.0));

        // Verify PPS round-trip of multi-calibrator OHM-DCC point fields
        let mut pt = crate::protocol::default_editable_points_for_ohm_dcc(false)
            .into_iter()
            .find(|p| (p.value - 1_000.0).abs() < 1e-6)
            .expect("1 kOhm OHM-DCC default point");
        pt.mil6010b_override = Some(cfg.clone());
        let run_cfg = crate::protocol::RunConfiguration::default();
        let text = export_pps_spell("OHM-DCC Dual Calibrator", &run_cfg, &[pt]);
        let reparsed = parse_pps_spell(&text).expect("OHM-DCC PPS must reparse");
        assert_eq!(reparsed.points.len(), 1);
        let dcc = reparsed.points[0]
            .mil6010b_override
            .as_ref()
            .expect("mil6010b_override preserved");
        assert_eq!(
            dcc.rx_source_type,
            pandora_instruments::DccTerminalSourceType::DutCalibrator
        );
        assert_eq!(dcc.rx_source_token, "OHM1K");
        assert!((dcc.rx_uncert_ppm - 8.5).abs() < 1e-6);
        assert_eq!(
            dcc.rs_source_type,
            pandora_instruments::DccTerminalSourceType::ReferenceCalibrator
        );
        assert_eq!(dcc.rs_source_token, "OHM100");
        assert!((dcc.rs_uncert_ppm - 2.0).abs() < 1e-6);
        assert!((dcc.rs_ohms - 100.0).abs() < 1e-6);
    }
}
