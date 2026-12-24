//! HP / Agilent / Keysight 34420A SCPI-1994.0 command builders and response parsers.

use super::{
    snap_34420a_nplc, validate_34420a_range, Hp34420aChannel, Hp34420aDigitalFilterResponse,
    Hp34420aError, Hp34420aFilterType, Hp34420aFunction, Hp34420aMeasureConfig,
    HP34420A_MAX_DISPLAY_CHARS, HP34420A_OVERLOAD_THRESHOLD,
};
use serde::{Deserialize, Serialize};

/// Parsed `*IDN?` response from an HP / Agilent / Keysight 34420A.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hp34420aIdentity {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub raw: String,
}

/// Parses and validates an HP / Agilent / Keysight 34420A `*IDN?` response.
pub fn parse_idn_reply(raw: &str) -> Result<Hp34420aIdentity, Hp34420aError> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    if parts.len() < 4 {
        return Err(Hp34420aError::UnexpectedIdentity(trimmed.to_string()));
    }
    let mfg = parts[0];
    let model = parts[1];
    let serial = parts[2];
    let fw = parts[3];

    let mfg_up = mfg.to_ascii_uppercase();
    let model_up = model.to_ascii_uppercase();
    let valid_mfg = mfg_up.contains("HEWLETT")
        || mfg_up.contains("AGILENT")
        || mfg_up.contains("KEYSIGHT")
        || mfg_up.contains("HP");
    if !valid_mfg || !model_up.contains("34420") {
        return Err(Hp34420aError::UnexpectedIdentity(trimmed.to_string()));
    }

    Ok(Hp34420aIdentity {
        manufacturer: mfg.to_string(),
        model: model.to_string(),
        serial: serial.to_string(),
        firmware: fw.to_string(),
        raw: trimmed.to_string(),
    })
}

/// Parses a single `SYST:ERR?` response (`<code>,"<message>"`).
pub fn parse_error_reply(raw: &str) -> Result<(i32, String), Hp34420aError> {
    let trimmed = raw.trim();
    let (code_str, msg_str) = match trimmed.split_once(',') {
        Some((c, m)) => (c.trim(), m.trim()),
        None => (trimmed, ""),
    };
    let code = code_str.parse::<i32>().map_err(|e| {
        Hp34420aError::Parse(format!("Unreadable SYST:ERR? code ({trimmed:?}): {e}"))
    })?;
    let msg = msg_str
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string();
    Ok((code, msg))
}

/// Parses a single numeric measurement reading from `READ?`, `FETC?`, or `MEAS?...`.
/// Detects the `±9.9E37` overload sentinel.
pub fn parse_reading_reply(raw: &str) -> Result<f64, Hp34420aError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Hp34420aError::Parse(
            "Empty reading reply from HP 34420A".into(),
        ));
    }
    let first = trimmed.split(',').next().unwrap_or(trimmed).trim();
    let val = first
        .parse::<f64>()
        .map_err(|e| Hp34420aError::Parse(format!("Invalid numeric reading ({trimmed:?}): {e}")))?;
    if !val.is_finite() || val.abs() >= HP34420A_OVERLOAD_THRESHOLD {
        return Err(Hp34420aError::Overload);
    }
    Ok(val)
}

/// Parses a SCPI boolean reply (`0`/`1`, `OFF`/`ON`).
pub fn parse_bool_reply(raw: &str) -> Result<bool, Hp34420aError> {
    let up = raw.trim().to_ascii_uppercase();
    match up.as_str() {
        "1" | "+1" | "ON" | "TRUE" => Ok(true),
        "0" | "+0" | "OFF" | "FALSE" => Ok(false),
        _ => Err(Hp34420aError::Parse(format!(
            "Unrecognized boolean reply ({raw:?})"
        ))),
    }
}

/// Parses `ROUT:TERM?` (`FRON1` or `FRON2`).
pub fn parse_channel_reply(raw: &str) -> Result<Hp34420aChannel, Hp34420aError> {
    let up = raw.trim().to_ascii_uppercase();
    if up.contains("FRON2") || up == "2" {
        Ok(Hp34420aChannel::Ch2)
    } else if up.contains("FRON1") || up == "1" {
        Ok(Hp34420aChannel::Ch1)
    } else {
        Err(Hp34420aError::Parse(format!(
            "Unrecognized ROUT:TERM? reply ({raw:?})"
        )))
    }
}

/// Builds the ordered SCPI configuration command list for an [`Hp34420aMeasureConfig`].
pub fn build_configure_commands(cfg: &Hp34420aMeasureConfig) -> Result<Vec<String>, Hp34420aError> {
    let resolved_range = if cfg.autorange {
        *cfg.function
            .ranges()
            .last()
            .ok_or_else(|| Hp34420aError::InvalidParameter("Empty range table".into()))?
    } else {
        validate_34420a_range(cfg.function, cfg.range)?
    };
    let nplc = snap_34420a_nplc(cfg.nplc);
    let mut cmds = Vec::new();

    match cfg.function {
        Hp34420aFunction::DcVoltsCh1 => {
            if cfg.autorange {
                cmds.push("CONF:VOLT:DC AUTO,MIN,(@FRON1)".to_string());
            } else {
                cmds.push(format!("CONF:VOLT:DC {resolved_range:.6E},MIN,(@FRON1)"));
            }
            cmds.push("ROUT:TERM FRON1".to_string());
            cmds.push(format!("SENS:VOLT:DC:NPLC {nplc}"));
        }
        Hp34420aFunction::DcVoltsCh2 => {
            if cfg.autorange {
                cmds.push("CONF:VOLT:DC AUTO,MIN,(@FRON2)".to_string());
            } else {
                cmds.push(format!("CONF:VOLT:DC {resolved_range:.6E},MIN,(@FRON2)"));
            }
            cmds.push("ROUT:TERM FRON2".to_string());
            cmds.push(format!("SENS:VOLT:DC:NPLC {nplc}"));
        }
        Hp34420aFunction::DcVoltsRatio => {
            if cfg.autorange {
                cmds.push("CONF:VOLT:DC:RAT AUTO,MIN".to_string());
            } else {
                cmds.push(format!("CONF:VOLT:DC:RAT {resolved_range:.6E},MIN"));
            }
            cmds.push(format!("SENS:VOLT:DC:NPLC {nplc}"));
        }
        Hp34420aFunction::DcVoltsDiff => {
            if cfg.autorange {
                cmds.push("CONF:VOLT:DC:DIFF AUTO,MIN".to_string());
            } else {
                cmds.push(format!("CONF:VOLT:DC:DIFF {resolved_range:.6E},MIN"));
            }
            cmds.push(format!("SENS:VOLT:DC:NPLC {nplc}"));
        }
        Hp34420aFunction::Ohms2W => {
            if cfg.autorange {
                cmds.push("CONF:RES AUTO,MIN".to_string());
            } else {
                cmds.push(format!("CONF:RES {resolved_range:.6E},MIN"));
            }
            cmds.push(format!("SENS:RES:NPLC {nplc}"));
        }
        Hp34420aFunction::Ohms4W => {
            if cfg.autorange {
                cmds.push("CONF:FRES AUTO,MIN".to_string());
            } else {
                cmds.push(format!("CONF:FRES {resolved_range:.6E},MIN"));
            }
            cmds.push("SENS:FRES:POW:LIM:STAT OFF".to_string());
            cmds.push("SENS:FRES:VLIM:STAT OFF".to_string());
            cmds.push(format!(
                "SENS:FRES:OCOMP {}",
                if cfg.ocomp { "ON" } else { "OFF" }
            ));
            cmds.push(format!("SENS:FRES:NPLC {nplc}"));
        }
        Hp34420aFunction::LowPowerOhms4W => {
            if cfg.autorange {
                cmds.push("CONF:FRES AUTO,MIN".to_string());
            } else {
                cmds.push(format!("CONF:FRES {resolved_range:.6E},MIN"));
            }
            cmds.push("SENS:FRES:VLIM:STAT OFF".to_string());
            cmds.push("SENS:FRES:POW:LIM:STAT ON".to_string());
            cmds.push(format!(
                "SENS:FRES:OCOMP {}",
                if cfg.ocomp { "ON" } else { "OFF" }
            ));
            cmds.push(format!("SENS:FRES:NPLC {nplc}"));
        }
        Hp34420aFunction::DryCircuitOhms4W => {
            if cfg.autorange {
                cmds.push("CONF:FRES AUTO,MIN".to_string());
            } else {
                cmds.push(format!("CONF:FRES {resolved_range:.6E},MIN"));
            }
            cmds.push("SENS:FRES:POW:LIM:STAT OFF".to_string());
            cmds.push("SENS:FRES:VLIM:STAT ON".to_string());
            cmds.push(format!(
                "SENS:FRES:VLIM:VAL {:.3}",
                cfg.voltage_limit.volts()
            ));
            cmds.push(format!(
                "SENS:FRES:OCOMP {}",
                if cfg.ocomp { "ON" } else { "OFF" }
            ));
            cmds.push(format!("SENS:FRES:NPLC {nplc}"));
        }
    }

    cmds.push(format!(
        "SENS:ZERO:AUTO {}",
        if cfg.autozero { "ON" } else { "OFF" }
    ));
    cmds.push(format!(
        "INP:FILT:STAT {}",
        if cfg.filter_enabled { "ON" } else { "OFF" }
    ));
    if cfg.filter_enabled {
        cmds.push(format!("INP:FILT:TYPE {}", cfg.filter_type.scpi_token()));
        if matches!(
            cfg.filter_type,
            Hp34420aFilterType::Digital | Hp34420aFilterType::Both
        ) {
            cmds.push(format!(
                "INP:FILT:DIG:RESP {}",
                cfg.digital_filter_response.scpi_token()
            ));
        }
    }

    if cfg.null_enabled {
        cmds.push("CALC:FUNC NULL".to_string());
        if let Some(offs) = cfg.null_offset_si {
            cmds.push(format!("CALC:NULL:OFFS {offs:.9E}"));
        }
        cmds.push("CALC:STAT ON".to_string());
    } else {
        cmds.push("CALC:STAT OFF".to_string());
    }

    Ok(cmds)
}

/// Builds a sanitized `DISP:TEXT` command (max 12 uppercase ASCII characters).
pub fn build_display_text_command(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control() && *c != '"')
        .take(HP34420A_MAX_DISPLAY_CHARS)
        .collect();
    format!("DISP:TEXT \"{clean}\"")
}

/// Builds the SCPI command to unlock or re-lock adjustment security (`CAL:SEC:STAT`).
pub fn build_adjustment_security_command(
    lock: bool,
    security_code: &str,
) -> Result<String, Hp34420aError> {
    let code = security_code.trim();
    if code.is_empty() || !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(Hp34420aError::InvalidParameter(
            "Adjustment security code must be non-empty ASCII alphanumeric".into(),
        ));
    }
    let state = if lock { "ON" } else { "OFF" };
    Ok(format!("CAL:SEC:STAT {state},{code}"))
}

/// Builds the SCPI command to set the adjustment string (`CAL:STR "<msg>"`).
pub fn build_adjustment_string_command(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control() && *c != '"')
        .take(40)
        .collect();
    format!("CAL:STR \"{clean}\"")
}

/// Helper to build a filter configuration command list independently.
pub fn build_filter_commands(
    enabled: bool,
    filter_type: Hp34420aFilterType,
    dig_resp: Hp34420aDigitalFilterResponse,
) -> Vec<String> {
    if !enabled {
        return vec!["INP:FILT:STAT OFF".to_string()];
    }
    let mut out = vec![
        "INP:FILT:STAT ON".to_string(),
        format!("INP:FILT:TYPE {}", filter_type.scpi_token()),
    ];
    if matches!(
        filter_type,
        Hp34420aFilterType::Digital | Hp34420aFilterType::Both
    ) {
        out.push(format!("INP:FILT:DIG:RESP {}", dig_resp.scpi_token()));
    }
    out
}
