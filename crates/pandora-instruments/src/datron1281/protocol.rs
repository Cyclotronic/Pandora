//! Pure IEEE-488.2 command builders and response parsers for the Datron / Wavetek 1281.

use super::{
    Datron1281AcFilterBand, Datron1281Coupling, Datron1281Error, Datron1281Function,
    Datron1281GuardMode, Datron1281Identity, Datron1281InputTerminal, Datron1281Resolution,
    DATRON1281_OVERLOAD_THRESHOLD,
};

/// Parses a Datron / Wavetek 1281 `*IDN?` reply.
/// Typical responses:
/// - `DATRON,1281,0,V3.12`
/// - `WAVETEK,1281,12345,3.15`
/// - `DATRON INSTRUMENTS,1281,SN0001,REV 3.12`
pub fn parse_idn_reply(raw: &str) -> Result<Datron1281Identity, Datron1281Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Datron1281Error::Parse("empty *IDN? reply".into()));
    }
    let upper = trimmed.to_ascii_uppercase();
    if !upper.contains("1281") {
        return Err(Datron1281Error::UnexpectedIdentity(trimmed.to_string()));
    }
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    let manufacturer = parts.first().copied().unwrap_or("DATRON").to_string();
    let model = parts.get(1).copied().unwrap_or("1281").to_string();
    let serial = parts.get(2).copied().unwrap_or("").to_string();
    let firmware = parts.get(3).copied().unwrap_or("").to_string();
    Ok(Datron1281Identity {
        manufacturer,
        model,
        serial,
        firmware,
        raw: trimmed.to_string(),
    })
}

/// Formats a Datron 1281 `INPUT <terminal>` command (`FRONT`, `CH_A`, `CH_B`, `DIV_B`, `SUB_B`, `DEVTN`, `OFF`).
pub fn format_input_command(terminal: Datron1281InputTerminal) -> String {
    format!("INPUT {}", terminal.command_arg())
}

/// Formats a Datron 1281 range token (e.g., `0.1`, `1`, `10`, `100`, `1000`, `1E6`, or `AUTO`).
pub fn format_range_token(range: Option<f64>) -> String {
    match range {
        None => "AUTO".to_string(),
        Some(r) if r >= 1e6 => format!("{r:E}"),
        Some(r) if r >= 1.0 && (r - r.round()).abs() < 1e-9 => format!("{}", r.round() as i64),
        Some(r) => format!("{r}"),
    }
}

/// Builds the complete Datron 1281 measurement setup command string for `func`, `range`,
/// `resolution`, filter/coupling/guard/wiring modifiers, and High-Res ACV controls.
#[allow(clippy::too_many_arguments)]
pub fn build_measure_command(
    func: Datron1281Function,
    range: Option<f64>,
    resolution: Datron1281Resolution,
    acv_hires: bool,
    acv_coupling: Datron1281Coupling,
    acv_filter: Datron1281AcFilterBand,
    expected_freq_hz: Option<f64>,
    dc_filter_on: bool,
    fast_mode: bool,
    four_wire: bool,
    guard_mode: Datron1281GuardMode,
) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(8);
    let root = func.command_root();
    let rng_tok = format_range_token(range);
    parts.push(format!("{root} {rng_tok}"));

    if func.is_ac() {
        // High-Res ACV explicitly uses 6.5-digit resolution (`RESL6`) and `FAST_OFF`.
        // Standard ACV uses 5.5-digit (`RESL5`) or clamped requested resolution.
        let eff_res = if acv_hires {
            Datron1281Resolution::Res6_5
        } else {
            resolution.clamp_max(Datron1281Resolution::Res5_5)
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
                Datron1281Function::Resistance2W => false,
                Datron1281Function::Resistance4W | Datron1281Function::TrueOhms => true,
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

/// Parses an ASCII reading returned by Datron 1281 (`X?` / `RDG?`).
/// Handles scientific notation, optional leading `+`/`-`, optional unit suffix or comma-delimited
/// status fields, and detects overload tokens (`OVLD`, `OVER`, `>= 9.89E37`).
pub fn parse_reading_reply(raw: &str) -> Result<f64, Datron1281Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Datron1281Error::Parse("empty reading reply".into()));
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper.contains("OVLD") || upper.contains("OVER") {
        return Err(Datron1281Error::Overload);
    }
    // Datron 1281 may return `val` or `val,units` or `+1.00000000E+01`.
    let first_field = trimmed.split(',').next().unwrap_or(trimmed).trim();
    // Strip any trailing unit characters (e.g. `V`, `A`, `OHM`) if present.
    let numeric_prefix: String = first_field
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E'))
        .collect();
    let val: f64 = numeric_prefix
        .parse()
        .map_err(|e| Datron1281Error::Parse(format!("invalid reading `{trimmed}`: {e}")))?;
    if !val.is_finite() || val.abs() >= DATRON1281_OVERLOAD_THRESHOLD {
        return Err(Datron1281Error::Overload);
    }
    Ok(val)
}

/// Parses a Datron 1281 `ERR?` response (e.g. `0,"No error"`, `0`, or `123,"Syntax error"`).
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
