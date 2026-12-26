//! Siglent SDM3065X SCPI command builders, response parsers, and identity validation.

use super::{
    snap_sdm3065x_nplc, SiglentSdm3065xAutozero, SiglentSdm3065xError, SiglentSdm3065xFunction,
    SiglentSdm3065xTriggerSource, SDM3065X_OVERLOAD_THRESHOLD,
};
use serde::{Deserialize, Serialize};

/// Parsed `*IDN?` response from a Siglent SDM3065X / SDM3065X-SC multimeter.
///
/// Format: `Siglent Technologies,SDM3065X,<serial>,<firmware>`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiglentSdm3065xIdentity {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub raw: String,
}

/// Parses and validates a Siglent SDM3065X `*IDN?` reply.
pub fn parse_idn_reply(raw: &str) -> Result<SiglentSdm3065xIdentity, SiglentSdm3065xError> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    if parts.len() < 4 {
        return Err(SiglentSdm3065xError::UnexpectedIdentity(
            trimmed.to_string(),
        ));
    }
    let mfg = parts[0];
    let model = parts[1];
    let serial = parts[2];
    let fw = parts[3];

    let mfg_up = mfg.to_ascii_uppercase();
    let model_up = model.to_ascii_uppercase();
    if !mfg_up.contains("SIGLENT") || !model_up.contains("SDM3065X") {
        return Err(SiglentSdm3065xError::UnexpectedIdentity(
            trimmed.to_string(),
        ));
    }

    Ok(SiglentSdm3065xIdentity {
        manufacturer: mfg.to_string(),
        model: model.to_string(),
        serial: serial.to_string(),
        firmware: fw.to_string(),
        raw: trimmed.to_string(),
    })
}

/// Parses one `SYST:ERR?` FIFO queue reply (`<code>,"<message>"`).
pub fn parse_error_reply(raw: &str) -> Result<(i32, String), SiglentSdm3065xError> {
    let trimmed = raw.trim();
    let (code_str, msg_str) = match trimmed.split_once(',') {
        Some((c, m)) => (c.trim(), m.trim()),
        None => (trimmed, ""),
    };
    let code = code_str.parse::<i32>().map_err(|e| {
        SiglentSdm3065xError::Parse(format!("Unreadable SYST:ERR? code ({trimmed:?}): {e}"))
    })?;
    let msg = msg_str
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string();
    Ok((code, msg))
}

/// Parses a single ASCII numeric reading returned by `READ?` or `FETC?`.
///
/// Detects the SCPI overload sentinel (`>= 9.0E37`).
pub fn parse_reading_reply(raw: &str) -> Result<f64, SiglentSdm3065xError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SiglentSdm3065xError::Parse(
            "Empty reading reply from Siglent SDM3065X".to_string(),
        ));
    }
    let first_field = trimmed.split(',').next().unwrap_or(trimmed).trim();
    let value = first_field.parse::<f64>().map_err(|e| {
        SiglentSdm3065xError::Parse(format!("Unreadable SDM3065X reading ({trimmed:?}): {e}"))
    })?;
    if !value.is_finite() || value.abs() >= SDM3065X_OVERLOAD_THRESHOLD {
        return Err(SiglentSdm3065xError::Overload);
    }
    Ok(value)
}

/// Formats a numeric range parameter cleanly for `CONF:<func> <range>`.
fn format_scpi_range(range: f64) -> String {
    if range >= 1.0 && (range - range.round()).abs() < 1e-9 {
        format!("{:.0}", range)
    } else {
        format!("{range:.6E}")
    }
}

/// Builds `CONF:<func> <range|AUTO>`.
pub fn build_configure_cmd(func: SiglentSdm3065xFunction, range: Option<f64>) -> String {
    let tok = func.scpi_conf_token();
    if !func.supports_manual_range() {
        return format!("CONF:{tok}");
    }
    match range {
        Some(r) => format!("CONF:{tok} {}", format_scpi_range(r)),
        None => format!("CONF:{tok} AUTO"),
    }
}

/// Builds `<func>:NPLC <nplc>` with NPLC snapped to the SDM3065X discrete set.
pub fn build_nplc_cmd(func: SiglentSdm3065xFunction, requested_nplc: f64) -> Option<String> {
    if !func.supports_nplc() {
        return None;
    }
    let snapped = snap_sdm3065x_nplc(requested_nplc);
    let nplc_str = if snapped >= 1.0 {
        format!("{:.0}", snapped)
    } else {
        format!("{snapped}")
    };
    Some(format!("{}:NPLC {nplc_str}", func.scpi_conf_token()))
}

/// Builds `ZERO:AUTO {ON|OFF|ONCE}`.
pub fn build_autozero_cmd(mode: SiglentSdm3065xAutozero) -> String {
    format!("ZERO:AUTO {}", mode.scpi_token())
}

/// Builds `VOLT:DC:IMP {10G|10M}` (applicable on 200 mV and 2 V DCV ranges).
pub fn build_dcv_impedance_cmd(high_z_10g: bool) -> &'static str {
    if high_z_10g {
        "VOLT:DC:IMP 10G"
    } else {
        "VOLT:DC:IMP 10M"
    }
}

/// Builds `TRIG:SOUR {IMM|BUS|EXT}`.
pub fn build_trigger_source_cmd(source: SiglentSdm3065xTriggerSource) -> String {
    format!("TRIG:SOUR {}", source.scpi_token())
}

/// Builds `DISP {ON|OFF}`.
pub fn build_display_cmd(enabled: bool) -> &'static str {
    if enabled {
        "DISP ON"
    } else {
        "DISP OFF"
    }
}
