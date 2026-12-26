//! Pure IEEE-488.2 command builders and response parsers for the Fluke 8508A.

use super::{
    Fluke8508aAcFilterBand, Fluke8508aCoupling, Fluke8508aError, Fluke8508aFunction,
    Fluke8508aGuardMode, Fluke8508aIdentity, Fluke8508aInputTerminal, Fluke8508aResolution,
    FLUKE8508A_OVERLOAD_THRESHOLD,
};

/// Parses a Fluke 8508A `*IDN?` reply.
/// Typical responses:
/// - `FLUKE,8508A,9123456,2.04`
/// - `FLUKE,8508A-01,0,V2.05`
pub fn parse_idn_reply(raw: &str) -> Result<Fluke8508aIdentity, Fluke8508aError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Fluke8508aError::Parse("empty *IDN? reply".into()));
    }
    let upper = trimmed.to_ascii_uppercase();
    if !upper.contains("8508") {
        return Err(Fluke8508aError::UnexpectedIdentity(trimmed.to_string()));
    }
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    let manufacturer = parts.first().copied().unwrap_or("FLUKE").to_string();
    let model = parts.get(1).copied().unwrap_or("8508A").to_string();
    let serial = parts.get(2).copied().unwrap_or("").to_string();
    let firmware = parts.get(3).copied().unwrap_or("").to_string();
    Ok(Fluke8508aIdentity {
        manufacturer,
        model,
        serial,
        firmware,
        raw: trimmed.to_string(),
    })
}

/// Formats a Fluke 8508A `INPUT <terminal>` command (`FRONT`, `REAR`, `F_R`, `OFF`).
pub fn format_input_command(terminal: Fluke8508aInputTerminal) -> String {
    format!("INPUT {}", terminal.command_arg())
}

/// Formats a Fluke 8508A range token (e.g., `0.2`, `2`, `20`, `200`, `1000`, `2E6`, or `AUTO`).
pub fn format_range_token(range: Option<f64>) -> String {
    match range {
        None => "AUTO".to_string(),
        Some(r) if r >= 1e6 => format!("{r:E}"),
        Some(r) if r >= 1.0 && (r - r.round()).abs() < 1e-9 => format!("{}", r.round() as i64),
        Some(r) => format!("{r}"),
    }
}

/// Builds the complete Fluke 8508A measurement setup command string for `func`, `range`,
/// `resolution`, filter/coupling/guard/wiring modifiers, and High-Res ACV controls.
#[allow(clippy::too_many_arguments)]
pub fn build_measure_command(
    func: Fluke8508aFunction,
    range: Option<f64>,
    resolution: Fluke8508aResolution,
    acv_hires: bool,
    acv_coupling: Fluke8508aCoupling,
    acv_filter: Fluke8508aAcFilterBand,
    expected_freq_hz: Option<f64>,
    dc_filter_on: bool,
    fast_mode: bool,
    four_wire: bool,
    guard_mode: Fluke8508aGuardMode,
) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(8);
    let root = func.command_root();
    if func == Fluke8508aFunction::PrtTemperature {
        parts.push(root.to_string());
    } else {
        let rng_tok = format_range_token(range);
        parts.push(format!("{root} {rng_tok}"));
    }

    if func.is_ac() {
        let eff_res = if acv_hires {
            Fluke8508aResolution::Res6_5
        } else {
            resolution.clamp_max(Fluke8508aResolution::Res5_5)
        };
        parts.push(eff_res.command_token().to_string());
        parts.push(if acv_hires || !fast_mode {
            "FAST_OFF".to_string()
        } else {
            "FAST_ON".to_string()
        });
        parts.push(acv_coupling.command_token().to_string());
        parts.push(acv_filter.resolve_token(expected_freq_hz).to_string());
    } else {
        let eff_res = resolution.clamp_max(func.max_resolution());
        parts.push(eff_res.command_token().to_string());
        parts.push(if fast_mode { "FAST_ON" } else { "FAST_OFF" }.to_string());
        parts.push(if dc_filter_on { "FILT_ON" } else { "FILT_OFF" }.to_string());
        if func.is_resistance() || func == Fluke8508aFunction::PrtTemperature {
            let use_4w = match func {
                Fluke8508aFunction::Resistance2W => false,
                Fluke8508aFunction::Resistance4W
                | Fluke8508aFunction::TrueOhms
                | Fluke8508aFunction::PrtTemperature => true,
                _ => four_wire,
            };
            parts.push(if use_4w { "FOUR_WR" } else { "TWO_WR" }.to_string());
            if let Some(ohms_mod) = func.ohms_mode_modifier() {
                parts.push(ohms_mod.to_string());
            }
        }
    }

    parts.push(guard_mode.command_token().to_string());
    parts.join(",")
}

/// Parses an ASCII reading returned by Fluke 8508A (`RDG?` / `X?`).
/// Handles scientific notation, optional leading `+`/`-`, optional unit suffix or comma-delimited
/// status fields, and detects overload tokens (`OVLD`, `OVER`, `>= 9.89E37`).
pub fn parse_reading_reply(raw: &str) -> Result<f64, Fluke8508aError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Fluke8508aError::Parse("empty reading reply".into()));
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper.contains("OVLD") || upper.contains("OVER") {
        return Err(Fluke8508aError::Overload);
    }
    let first_field = trimmed.split(',').next().unwrap_or(trimmed).trim();
    let numeric_prefix: String = first_field
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'))
        .collect();
    let val: f64 = numeric_prefix
        .parse()
        .map_err(|e| Fluke8508aError::Parse(format!("invalid reading `{trimmed}`: {e}")))?;
    if !val.is_finite() || val.abs() >= FLUKE8508A_OVERLOAD_THRESHOLD {
        return Err(Fluke8508aError::Overload);
    }
    Ok(val)
}

/// Parses a Fluke 8508A `ERR?` response (e.g. `0,"No error"`, `0`, or `123,"Syntax error"`).
pub fn parse_error_reply(raw: &str) -> Option<(i32, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((code_str, msg_str)) = trimmed.split_once(',') {
        let code = code_str.trim().parse::<i32>().ok()?;
        let msg = msg_str.trim().trim_matches('"').to_string();
        Some((code, msg))
    } else if let Ok(code) = trimmed.parse::<i32>() {
        let msg = if code == 0 {
            "No error".to_string()
        } else {
            format!("Error {code}")
        };
        Some((code, msg))
    } else {
        Some((-1, trimmed.to_string()))
    }
}
