//! Keithley Model 2182 / 2182A IEEE-488.2 / SCPI command builders and response parsers.

use super::{
    clamp_2182_nplc, validate_2182_range, Keithley2182Channel, Keithley2182Error,
    Keithley2182Function, Keithley2182MeasureConfig, Keithley2182Variant,
    KEITHLEY2182_MAX_DISPLAY_CHARS, KEITHLEY2182_OVERLOAD_THRESHOLD,
};
use serde::{Deserialize, Serialize};

/// Parsed `*IDN?` response from a Keithley Model 2182 or Model 2182A.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2182Identity {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub variant: Keithley2182Variant,
    pub raw: String,
}

/// Parses and validates a Keithley Model 2182 / 2182A `*IDN?` response.
pub fn parse_idn_reply(raw: &str) -> Result<Keithley2182Identity, Keithley2182Error> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    if parts.len() < 4 {
        return Err(Keithley2182Error::UnexpectedIdentity(trimmed.to_string()));
    }
    let mfg = parts[0];
    let model = parts[1];
    let serial = parts[2];
    let fw = parts[3];

    let mfg_up = mfg.to_ascii_uppercase();
    let model_up = model.to_ascii_uppercase();
    if !mfg_up.contains("KEITHLEY") || !model_up.contains("2182") {
        return Err(Keithley2182Error::UnexpectedIdentity(trimmed.to_string()));
    }
    let variant = if model_up.contains("2182A") {
        Keithley2182Variant::Model2182A
    } else {
        Keithley2182Variant::Model2182
    };

    Ok(Keithley2182Identity {
        manufacturer: mfg.to_string(),
        model: model.to_string(),
        serial: serial.to_string(),
        firmware: fw.to_string(),
        variant,
        raw: trimmed.to_string(),
    })
}

/// Parses a single `:SYST:ERR?` response (`<code>,"<message>"`).
pub fn parse_error_reply(raw: &str) -> Result<(i32, String), Keithley2182Error> {
    let trimmed = raw.trim();
    let (code_str, msg_str) = match trimmed.split_once(',') {
        Some((c, m)) => (c.trim(), m.trim()),
        None => (trimmed, ""),
    };
    let code = code_str.parse::<i32>().map_err(|e| {
        Keithley2182Error::Parse(format!("Unreadable :SYST:ERR? code ({trimmed:?}): {e}"))
    })?;
    let msg = msg_str
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string();
    Ok((code, msg))
}

/// Parses a single numeric measurement reading from `:READ?`, `:FETC?`, or `:SENS:DATA:FRES?`.
/// Detects the `±9.9E37` overload sentinel.
pub fn parse_reading_reply(raw: &str) -> Result<f64, Keithley2182Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Keithley2182Error::Parse(
            "Empty reading reply from Keithley 2182/2182A".into(),
        ));
    }
    let first = trimmed.split(',').next().unwrap_or(trimmed).trim();
    let val = first.parse::<f64>().map_err(|e| {
        Keithley2182Error::Parse(format!("Invalid numeric reading ({trimmed:?}): {e}"))
    })?;
    if !val.is_finite() || val.abs() >= KEITHLEY2182_OVERLOAD_THRESHOLD {
        return Err(Keithley2182Error::Overload);
    }
    Ok(val)
}

/// Parses a SCPI boolean reply (`0`/`1`, `OFF`/`ON`).
pub fn parse_bool_reply(raw: &str) -> Result<bool, Keithley2182Error> {
    let up = raw.trim().to_ascii_uppercase();
    match up.as_str() {
        "1" | "+1" | "ON" | "TRUE" => Ok(true),
        "0" | "+0" | "OFF" | "FALSE" => Ok(false),
        _ => Err(Keithley2182Error::Parse(format!(
            "Unrecognized boolean reply ({raw:?})"
        ))),
    }
}

/// Parses `:SENS:CHAN?` (`1` or `2`).
pub fn parse_channel_reply(raw: &str) -> Result<Keithley2182Channel, Keithley2182Error> {
    let up = raw.trim().to_ascii_uppercase();
    match up.as_str() {
        "1" | "CH1" | "CHAN1" => Ok(Keithley2182Channel::Ch1),
        "2" | "CH2" | "CHAN2" => Ok(Keithley2182Channel::Ch2),
        _ => Err(Keithley2182Error::Parse(format!(
            "Unrecognized :SENS:CHAN? reply ({raw:?})"
        ))),
    }
}

/// Builds the ordered SCPI configuration commands for a [`Keithley2182MeasureConfig`].
pub fn build_configure_commands(
    cfg: &Keithley2182MeasureConfig,
    variant: Keithley2182Variant,
) -> Result<Vec<String>, Keithley2182Error> {
    if cfg.function == Keithley2182Function::DcVoltsDelta && !variant.supports_delta_mode() {
        return Err(Keithley2182Error::Requires2182A("Delta Mode".into()));
    }
    let resolved_range = if cfg.autorange {
        *cfg.function
            .ranges()
            .last()
            .ok_or_else(|| Keithley2182Error::InvalidParameter("Empty range table".into()))?
    } else {
        validate_2182_range(cfg.function, cfg.range)?
    };
    let ch = cfg.function.channel().index();
    let nplc = clamp_2182_nplc(cfg.nplc);
    let dig = cfg.resolution_digits.clamp(4, 8);
    let dfil_cnt = cfg.digital_filter_count.clamp(1, 100);

    let mut cmds = vec![
        ":INIT:CONT OFF".to_string(),
        ":ABOR".to_string(),
        ":SENS:FUNC 'VOLT:DC'".to_string(),
        format!(":SENS:CHAN {ch}"),
        format!(":SENS:VOLT:DIG {dig}"),
        format!(":SENS:VOLT:NPLC {nplc:.4}"),
    ];

    if cfg.autorange {
        cmds.push(format!(":SENS:VOLT:CHAN{ch}:RANG:AUTO ON"));
    } else {
        cmds.push(format!(":SENS:VOLT:CHAN{ch}:RANG:AUTO OFF"));
        cmds.push(format!(":SENS:VOLT:CHAN{ch}:RANG {resolved_range:.6E}"));
    }

    match cfg.function {
        Keithley2182Function::DcVoltsRatio => {
            cmds.push(":SENS:VOLT:CHAN1:MEAS:RAT ON".to_string());
        }
        Keithley2182Function::DcVoltsDelta => {
            cmds.push(":SENS:VOLT:CHAN1:MEAS:DELT ON".to_string());
        }
        Keithley2182Function::DcVoltsCh1 => {
            cmds.push(":SENS:VOLT:CHAN1:MEAS:RAT OFF".to_string());
            if variant.supports_delta_mode() {
                cmds.push(":SENS:VOLT:CHAN1:MEAS:DELT OFF".to_string());
            }
        }
        Keithley2182Function::DcVoltsCh2 => {}
    }

    cmds.push(format!(
        ":SYST:AZER:STAT {}",
        if cfg.autozero { "ON" } else { "OFF" }
    ));
    cmds.push(format!(
        ":SYST:FAZ:STAT {}",
        if cfg.front_autozero { "ON" } else { "OFF" }
    ));
    cmds.push(format!(
        ":SYST:LSYN:STAT {}",
        if cfg.line_sync { "ON" } else { "OFF" }
    ));
    cmds.push(format!(
        ":SENS:VOLT:CHAN{ch}:LPAS {}",
        if cfg.analog_filter { "ON" } else { "OFF" }
    ));
    cmds.push(format!(
        ":SENS:VOLT:CHAN{ch}:DFIL:TCON {}",
        cfg.digital_filter_mode.scpi_token()
    ));
    cmds.push(format!(":SENS:VOLT:CHAN{ch}:DFIL:COUN {dfil_cnt}"));
    cmds.push(format!(
        ":SENS:VOLT:CHAN{ch}:DFIL:STAT {}",
        if cfg.digital_filter { "ON" } else { "OFF" }
    ));

    if let Some(ref_val) = cfg.rel_offset_si {
        if ref_val.is_finite() {
            cmds.push(format!(":SENS:VOLT:CHAN{ch}:REF {ref_val:.9E}"));
        }
    }
    cmds.push(format!(
        ":SENS:VOLT:CHAN{ch}:REF:STAT {}",
        if cfg.rel_enabled { "ON" } else { "OFF" }
    ));
    cmds.push(":FORM:ELEM READ".to_string());

    Ok(cmds)
}

/// Builds a sanitized front-panel VFD text command (`:DISP:WIND1:TEXT:DATA '<msg>'`).
pub fn build_display_text_commands(text: &str) -> Vec<String> {
    let clean: String = text
        .chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control() && *c != '\'' && *c != '"' && *c != ';')
        .take(KEITHLEY2182_MAX_DISPLAY_CHARS)
        .collect();
    if clean.is_empty() {
        return vec![":DISP:WIND1:TEXT:STAT OFF".to_string()];
    }
    vec![
        format!(":DISP:WIND1:TEXT:DATA '{clean}'"),
        ":DISP:WIND1:TEXT:STAT ON".to_string(),
    ]
}

/// Builds `:CAL:PROT:CODE '<code_str>'` with strict sanitization (alphanumeric ASCII only).
pub fn build_adjustment_code_command(code: &str) -> Result<String, Keithley2182Error> {
    let trimmed = code.trim();
    if trimmed.is_empty()
        || trimmed.len() > 16
        || !trimmed.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(Keithley2182Error::InvalidParameter(
            "Adjustment security code must be 1..=16 ASCII alphanumeric characters".into(),
        ));
    }
    Ok(format!(":CAL:PROT:CODE '{trimmed}'"))
}

/// Builds `:CAL:PROT:DATE YYYY,MM,DD` or `:CAL:PROT:NDUE YYYY,MM,DD`.
pub fn build_adjustment_date_command(
    due: bool,
    year: u16,
    month: u8,
    day: u8,
) -> Result<String, Keithley2182Error> {
    if !(1990..=2199).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(Keithley2182Error::InvalidParameter(format!(
            "Invalid adjustment date {year:04}-{month:02}-{day:02}"
        )));
    }
    let key = if due { "NDUE" } else { "DATE" };
    Ok(format!(":CAL:PROT:{key} {year:04},{month:02},{day:02}"))
}

/// Safe parking commands: Channel 1, 100 V DCV range, digital filter off, continuous init on.
pub fn build_safe_park_commands() -> Vec<String> {
    vec![
        ":INIT:CONT OFF".to_string(),
        ":ABOR".to_string(),
        ":SENS:FUNC 'VOLT:DC'".to_string(),
        ":SENS:CHAN 1".to_string(),
        ":SENS:VOLT:CHAN1:RANG:AUTO OFF".to_string(),
        ":SENS:VOLT:CHAN1:RANG 100".to_string(),
        ":SENS:VOLT:CHAN1:DFIL:STAT OFF".to_string(),
        ":SENS:VOLT:CHAN1:REF:STAT OFF".to_string(),
        ":INIT:CONT ON".to_string(),
    ]
}
