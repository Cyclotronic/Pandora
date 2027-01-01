//! Pure IEEE-488.2 command builders and response parsers for the Datron / Wavetek 4950.

use super::{
    Datron4950AcFilterBand, Datron4950Coupling, Datron4950Error, Datron4950Function,
    Datron4950GuardMode, Datron4950Identity, Datron4950InputTerminal, Datron4950Resolution,
    DATRON4950_OVERLOAD_THRESHOLD,
};

/// Parses a Datron / Wavetek 4950 `*IDN?` reply.
/// Typical responses:
/// - `WAVETEK,4950,0,V1.06`
/// - `DATRON,4950,12345,1.08`
/// - `FLUKE,4950,SN0001,V2.00`
pub fn parse_idn_reply(raw: &str) -> Result<Datron4950Identity, Datron4950Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Datron4950Error::Parse("empty *IDN? reply".into()));
    }
    let upper = trimmed.to_ascii_uppercase();
    if !upper.contains("4950") {
        return Err(Datron4950Error::UnexpectedIdentity(trimmed.to_string()));
    }
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    let manufacturer = parts.first().copied().unwrap_or("WAVETEK").to_string();
    let model = parts.get(1).copied().unwrap_or("4950").to_string();
    let serial = parts.get(2).copied().unwrap_or("").to_string();
    let firmware = parts.get(3).copied().unwrap_or("").to_string();
    Ok(Datron4950Identity {
        manufacturer,
        model,
        serial,
        firmware,
        raw: trimmed.to_string(),
    })
}

/// Formats a Datron 4950 `INPUT <terminal>` command (`FRONT`, `REAR`, `OFF`).
pub fn format_input_command(terminal: Datron4950InputTerminal) -> String {
    format!("INPUT {}", terminal.command_arg())
}

/// Formats a Datron 4950 range token (e.g., `0.001`, `0.1`, `1`, `10`, `100`, `1000`, `1E6`, or `AUTO`).
pub fn format_range_token(range: Option<f64>) -> String {
    match range {
        None => "AUTO".to_string(),
        Some(r) if r >= 1e6 => format!("{r:E}"),
        Some(r) if r >= 1.0 && (r - r.round()).abs() < 1e-9 => format!("{}", r.round() as i64),
        Some(r) => format!("{r}"),
    }
}

/// Builds the complete Datron 4950 measurement setup command string for `func`, `range`,
/// `resolution`, filter/coupling/guard/wiring modifiers, and High-Res ACV controls.
#[allow(clippy::too_many_arguments)]
pub fn build_measure_command(
    func: Datron4950Function,
    range: Option<f64>,
    resolution: Datron4950Resolution,
    acv_hires: bool,
    acv_coupling: Datron4950Coupling,
    acv_filter: Datron4950AcFilterBand,
    expected_freq_hz: Option<f64>,
    dc_filter_on: bool,
    fast_mode: bool,
    four_wire: bool,
    guard_mode: Datron4950GuardMode,
) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(8);
    let root = func.command_root();
    let rng_tok = format_range_token(range);
    parts.push(format!("{root} {rng_tok}"));

    if func.is_ac() {
        let eff_res = if acv_hires {
            Datron4950Resolution::Res6_5
        } else {
            resolution.clamp_max(Datron4950Resolution::Res5_5)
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
        if func.is_resistance() {
            let use_4w = match func {
                Datron4950Function::Resistance2W => false,
                Datron4950Function::Resistance4W | Datron4950Function::TrueOhms => true,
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

/// Parses an ASCII reading returned by Datron 4950 (`X?` / `RDG?`).
/// Handles scientific notation, optional leading `+`/`-`, optional unit suffix or comma-delimited
/// status fields, and detects overload tokens (`OVLD`, `OVER`, `>= 9.89E37`).
pub fn parse_reading_reply(raw: &str) -> Result<f64, Datron4950Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Datron4950Error::Parse("empty reading reply".into()));
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper.contains("OVLD") || upper.contains("OVER") {
        return Err(Datron4950Error::Overload);
    }
    let first_field = trimmed.split(',').next().unwrap_or(trimmed).trim();
    let numeric_prefix: String = first_field
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'))
        .collect();
    let val: f64 = numeric_prefix
        .parse()
        .map_err(|e| Datron4950Error::Parse(format!("invalid reading `{trimmed}`: {e}")))?;
    if !val.is_finite() || val.abs() >= DATRON4950_OVERLOAD_THRESHOLD {
        return Err(Datron4950Error::Overload);
    }
    Ok(val)
}

/// Parses a Datron 4950 `ERR?` response (e.g. `0,"No error"`, `0`, or `123,"Syntax error"`).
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
