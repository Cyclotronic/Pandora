//! Keithley Model 182 / 182-M IEEE-488.1 DDC command builders and response parsers.

use super::{
    range_to_ddc_code, Keithley182Error, Keithley182MeasureConfig, KEITHLEY182_MAX_DISPLAY_CHARS,
    KEITHLEY182_MAX_INPUT_V, KEITHLEY182_OVERLOAD_THRESHOLD,
};
use serde::{Deserialize, Serialize};

/// Parsed identity and status metadata from `U0X`, `U2X`, and `U14X`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley182Identity {
    pub manufacturer: String,
    pub model: String,
    pub firmware: String,
    pub status_raw: String,
    pub cal_message: String,
}

/// Parses and validates a Keithley 182 `U0X` machine status word (starts with `182`).
pub fn parse_u0_status_reply(raw: &str) -> Result<Keithley182Identity, Keithley182Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.to_ascii_uppercase().contains("182") {
        return Err(Keithley182Error::UnexpectedIdentity(trimmed.to_string()));
    }
    let model = if trimmed.to_ascii_uppercase().contains("182M")
        || trimmed.to_ascii_uppercase().contains("182-M")
    {
        "182-M".to_string()
    } else {
        "182".to_string()
    };
    Ok(Keithley182Identity {
        manufacturer: "KEITHLEY".to_string(),
        model,
        firmware: String::new(),
        status_raw: trimmed.to_string(),
        cal_message: String::new(),
    })
}

/// Parses a Keithley 182 `U1X` error status word (e.g. `000000000000` = no errors).
/// Returns an empty `Vec` when no error bits are asserted.
pub fn parse_u1_error_reply(raw: &str) -> Result<Vec<String>, Keithley182Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Keithley182Error::Parse(
            "Empty U1X error status reply from Keithley 182".into(),
        ));
    }
    // Strip optional leading prefix such as `ERR` if present.
    let bits: String = trimmed.chars().filter(|c| *c == '0' || *c == '1').collect();
    if bits.is_empty() {
        // Fallback: if non-binary human-readable error text returned, treat non-"NO ERROR" as error.
        let up = trimmed.to_ascii_uppercase();
        if up.contains("NO ERROR") || up == "OK" {
            return Ok(Vec::new());
        }
        return Ok(vec![trimmed.to_string()]);
    }
    const BIT_LABELS: [&str; 12] = [
        "IDDC (Invalid Device-Dependent Command)",
        "IDDCO (Invalid DDC Option)",
        "No Remote",
        "Self-Test Failed",
        "Calibration Locked / Error",
        "Trigger Overrun",
        "Conflict",
        "Buffer Error",
        "RAM / NVRAM Checksum Error",
        "ROM Checksum Error",
        "ADC Communication Error",
        "Line Sync / Frequency Error",
    ];
    let mut errs = Vec::new();
    for (idx, ch) in bits.chars().enumerate() {
        if ch == '1' {
            let desc = BIT_LABELS
                .get(idx)
                .copied()
                .unwrap_or("Unknown Error Status Bit");
            errs.push(format!("U1 bit {idx}: {desc}"));
        }
    }
    Ok(errs)
}

/// Parses a Keithley 182 measurement reading reply (with or without `NDCV`/`ODCV`/`ZDCV`/`RDCV` prefix).
/// Detects both the `ODCV` overload prefix and the `±9.9E37` numeric sentinel.
pub fn parse_reading_reply(raw: &str) -> Result<f64, Keithley182Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Keithley182Error::Parse(
            "Empty reading reply from Keithley 182".into(),
        ));
    }
    let first = trimmed.split(',').next().unwrap_or(trimmed).trim();
    let up = first.to_ascii_uppercase();
    if up.starts_with("ODCV") || up.starts_with("OVLD") || up.starts_with("OVER") {
        return Err(Keithley182Error::Overload);
    }
    // Strip standard 4-character Keithley DDC status/function prefixes (NDCV, ZDCV, RDCV, BDCV).
    let numeric_part =
        if let Some(idx) = first.find(|c: char| c == '+' || c == '-' || c.is_ascii_digit()) {
            &first[idx..]
        } else {
            first
        };
    let val = numeric_part.trim().parse::<f64>().map_err(|e| {
        Keithley182Error::Parse(format!("Invalid Keithley 182 reading ({trimmed:?}): {e}"))
    })?;
    if !val.is_finite() || val.abs() >= KEITHLEY182_OVERLOAD_THRESHOLD {
        return Err(Keithley182Error::Overload);
    }
    Ok(val)
}

/// Builds the ordered IEEE-488.1 DDC configuration command list for a [`Keithley182MeasureConfig`].
pub fn build_configure_commands(
    cfg: &Keithley182MeasureConfig,
) -> Result<Vec<String>, Keithley182Error> {
    let range_code = if cfg.autorange {
        "R0"
    } else {
        range_to_ddc_code(cfg.range_v)?
    };
    let analog = if cfg.analog_filter { "O1" } else { "O0" };
    let rel = if cfg.rel_enabled { "Z1" } else { "Z0" };

    // Group 1: Resolution + Data Format (G0 = value with/without prefix) + Trigger + Range + Speed
    let cmd1 = format!(
        "{}G0{}{}{}X",
        cfg.resolution.ddc_token(),
        cfg.trigger_mode.ddc_token(),
        range_code,
        cfg.integration_rate.ddc_token(),
    );
    // Group 2: Analog Filter + Digital Filter + REL/Zero
    let cmd2 = format!("{}{}{}X", analog, cfg.digital_filter.ddc_token(), rel,);
    Ok(vec![cmd1, cmd2])
}

/// Builds a sanitized front-panel VFD message command (`A1,'<msg>'X`, max 16 ASCII chars).
pub fn build_display_text_command(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control() && *c != '\'' && *c != '"' && *c != ';')
        .take(KEITHLEY182_MAX_DISPLAY_CHARS)
        .collect();
    format!("A1,'{clean}'X")
}

/// Builds the command to restore normal VFD measurement display (`A0X`).
pub fn build_display_normal_command() -> &'static str {
    "A0X"
}

/// Builds the DDC adjustment standard value command (`V<val>X`), enforcing the `±40 V` ceiling.
pub fn build_adjustment_value_command(volts: f64) -> Result<String, Keithley182Error> {
    if !volts.is_finite() {
        return Err(Keithley182Error::InvalidParameter(
            "Adjustment voltage must be finite".into(),
        ));
    }
    if volts.abs() > KEITHLEY182_MAX_INPUT_V {
        return Err(Keithley182Error::InputLimitExceeded(format!(
            "Adjustment voltage {volts:.6} V exceeds Keithley 182 ±{KEITHLEY182_MAX_INPUT_V:.0} V peak ceiling"
        )));
    }
    Ok(format!("V{volts:+.6E}X"))
}

/// Builds the DDC NVRAM adjustment constant store command (`L1X`).
pub fn build_nvram_store_command() -> &'static str {
    "L1X"
}
