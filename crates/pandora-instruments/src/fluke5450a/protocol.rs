//! IEEE-488.1 command formatting and `STAT;` / `VALUE;` response parsing for Fluke 5450A.

use super::Fluke5450aError;
use serde::{Deserialize, Serialize};

/// All 17 cardinal resistance values (in ohms) supported by the Fluke 5450A.
/// Note: 190 MΩ is not present on the 5450A; the highest cardinal point is 100 MΩ.
pub const FLUKE_5450A_CARDINAL_OHMS: [f64; 17] = [
    1.0, 1.9, 10.0, 19.0, 100.0, 190.0, 1.0e3, 1.9e3, 10.0e3, 19.0e3, 100.0e3, 190.0e3, 1.0e6,
    1.9e6, 10.0e6, 19.0e6, 100.0e6,
];

/// Operating mode reported in `STAT;` characters 11..=16.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5450aMode {
    Output,
    Entry,
    Error,
}

/// Decade multiplier reported in `STAT;` characters 17..=20.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5450aMultiplier {
    X1,
    X1_9,
}

/// Error display units reported in `STAT;` characters 21..=23.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5450aErrorUnits {
    Ppm,
    Percent,
}

/// Rear-panel calibration switch state reported in `STAT;` characters 24..=28.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5450aCalSwitchState {
    /// Rear-panel CALIBRATION switch is DISABLED (EAROM hardware/firmware protected).
    Disabled,
    /// Rear-panel CALIBRATION switch is ENABLED in standard CAL mode.
    Cal,
    /// Rear-panel switch is in SPCAL and CALIBRATION switch is ENABLED.
    SpCal,
}

impl Fluke5450aCalSwitchState {
    pub const fn is_earom_writable(self) -> bool {
        matches!(self, Self::Cal | Self::SpCal)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Disabled => "DISABLED (Protected)",
            Self::Cal => "CAL ENABLED",
            Self::SpCal => "SPCAL ENABLED",
        }
    }
}

/// Output network selection on the Fluke 5450A.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5450aOutputState {
    /// Resistor network disconnected (`OPEN;`, `VALUE;` returns `1E50`).
    Open,
    /// Low-resistance zero short (`SHORT;`).
    Short,
    /// One of the 17 cardinal resistance outputs (`1 Ω .. 100 MΩ`).
    Cardinal(f64),
}

/// Parsed 50-character `STAT;` response from a Fluke 5450A.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fluke5450aStatus {
    pub raw: String,
    pub display_value: String,
    pub mode: Fluke5450aMode,
    pub multiplier: Fluke5450aMultiplier,
    pub error_units: Fluke5450aErrorUnits,
    pub cal_switch: Fluke5450aCalSwitchState,
    pub ext_guard: bool,
    pub two_wire_comp: bool,
    pub personality: String,
    pub error_flag: bool,
    pub d1_flag: bool,
}

impl Fluke5450aStatus {
    /// Parses the fixed 50-character `STAT;` / `STATUS;` string (ignoring trailing CR/LF).
    ///
    /// Character positions (1-indexed):
    /// - 1..=10: Display value
    /// - 11..=16: Mode (`OUTPUT`, `ENTRY `, `ERROR `)
    /// - 17..=20: Multiplier (`X1  `, `X1.9`)
    /// - 21..=23: Units (`PPM`, `%  `)
    /// - 24..=28: Cal switch (`SPCAL`, `CAL  `, `     `)
    /// - 29..=31: External Guard (`EXT`, `   `)
    /// - 32..=37: 2-Wire Comp (`2 WIRE`, `      `)
    /// - 38..=45: Personality string (default `5450A`)
    /// - 46..=47: Error flag (`00` ok, `01` error)
    /// - 48..=49: `D1` or spaces
    /// - 50: unused
    pub fn parse(reply: &str) -> Result<Self, Fluke5450aError> {
        let stripped = reply.trim_end_matches(['\r', '\n']);
        if stripped.len() < 47 {
            return Err(Fluke5450aError::Protocol(format!(
                "STAT; reply too short ({} chars, expected >= 47): `{stripped}`",
                stripped.len()
            )));
        }
        let bytes = stripped.as_bytes();
        let slice = |start1: usize, end1: usize| -> &str {
            let s = start1.saturating_sub(1).min(bytes.len());
            let e = end1.min(bytes.len());
            std::str::from_utf8(&bytes[s..e]).unwrap_or("")
        };

        let display_value = slice(1, 10).trim().to_string();
        let mode_str = slice(11, 16).trim().to_ascii_uppercase();
        let mode = match mode_str.as_str() {
            "OUTPUT" => Fluke5450aMode::Output,
            "ENTRY" => Fluke5450aMode::Entry,
            "ERROR" => Fluke5450aMode::Error,
            other => {
                return Err(Fluke5450aError::Protocol(format!(
                    "Unrecognized STAT; mode `{other}` in `{stripped}`"
                )));
            }
        };

        let mult_str = slice(17, 20).trim().to_ascii_uppercase();
        let multiplier = if mult_str.contains("1.9") {
            Fluke5450aMultiplier::X1_9
        } else {
            Fluke5450aMultiplier::X1
        };

        let units_str = slice(21, 23).trim().to_ascii_uppercase();
        let error_units = if units_str.contains('%') || units_str == "PCT" {
            Fluke5450aErrorUnits::Percent
        } else {
            Fluke5450aErrorUnits::Ppm
        };

        let cal_str = slice(24, 28).trim().to_ascii_uppercase();
        let cal_switch = match cal_str.as_str() {
            "SPCAL" => Fluke5450aCalSwitchState::SpCal,
            "CAL" => Fluke5450aCalSwitchState::Cal,
            "" => Fluke5450aCalSwitchState::Disabled,
            other => {
                return Err(Fluke5450aError::Protocol(format!(
                    "Unrecognized STAT; cal switch field `{other}` in `{stripped}`"
                )));
            }
        };

        let ext_guard = slice(29, 31).trim().eq_ignore_ascii_case("EXT");
        let two_wire_comp = slice(32, 37).trim().to_ascii_uppercase().contains("2 WIRE");
        let personality = slice(38, 45).trim().to_string();
        let err_str = slice(46, 47).trim();
        let error_flag = err_str == "01" || err_str == "1";
        let d1_flag = slice(48, 49).trim().eq_ignore_ascii_case("D1");

        Ok(Self {
            raw: stripped.to_string(),
            display_value,
            mode,
            multiplier,
            error_units,
            cal_switch,
            ext_guard,
            two_wire_comp,
            personality,
            error_flag,
            d1_flag,
        })
    }

    /// Formats a canonical 50-character `STAT;` string (useful for simulator and tests).
    pub fn format_50(&self) -> String {
        let mode_str = match self.mode {
            Fluke5450aMode::Output => "OUTPUT",
            Fluke5450aMode::Entry => "ENTRY ",
            Fluke5450aMode::Error => "ERROR ",
        };
        let mult_str = match self.multiplier {
            Fluke5450aMultiplier::X1 => "X1  ",
            Fluke5450aMultiplier::X1_9 => "X1.9",
        };
        let units_str = match self.error_units {
            Fluke5450aErrorUnits::Ppm => "PPM",
            Fluke5450aErrorUnits::Percent => "%  ",
        };
        let cal_str = match self.cal_switch {
            Fluke5450aCalSwitchState::Disabled => "     ",
            Fluke5450aCalSwitchState::Cal => "CAL  ",
            Fluke5450aCalSwitchState::SpCal => "SPCAL",
        };
        let guard_str = if self.ext_guard { "EXT" } else { "   " };
        let comp_str = if self.two_wire_comp {
            "2 WIRE"
        } else {
            "      "
        };
        let err_str = if self.error_flag { "01" } else { "00" };
        let d1_str = if self.d1_flag { "D1" } else { "  " };
        let disp: String = self.display_value.chars().take(10).collect();
        let pers: String = self.personality.chars().take(8).collect();
        format!(
            "{disp:>10}{mode_str}{mult_str}{units_str}{cal_str}{guard_str}{comp_str}{pers:<8}{err_str}{d1_str} "
        )
    }
}

/// Snaps `ohms` to one of the 17 Fluke 5450A cardinal resistances (within 1% tolerance).
/// Returns `None` for non-cardinal values (including 0.0 / SHORT and 190 MΩ).
pub fn snap_to_5450a_cardinal(ohms: f64) -> Option<f64> {
    if !ohms.is_finite() || ohms <= 0.0 {
        return None;
    }
    FLUKE_5450A_CARDINAL_OHMS
        .iter()
        .copied()
        .find(|&c| ((ohms - c).abs() / c) <= 0.01)
}

/// Parses a `VALUE;` / `?;` response from a Fluke 5450A.
/// Returns `Ok(None)` when the instrument reports `OPEN` (`>= 1E49`, typically `1E50`).
pub fn parse_value_reply(reply: &str) -> Result<Option<f64>, Fluke5450aError> {
    let trimmed = reply.trim();
    if trimmed.is_empty() {
        return Err(Fluke5450aError::Protocol("Empty VALUE; reply".into()));
    }
    if trimmed.eq_ignore_ascii_case("OPEN") {
        return Ok(None);
    }
    let val: f64 = trimmed.parse().map_err(|_| {
        Fluke5450aError::Protocol(format!("Cannot parse VALUE; reply as number: `{trimmed}`"))
    })?;
    if !val.is_finite() {
        return Err(Fluke5450aError::Protocol(format!(
            "Non-finite VALUE; reply: `{trimmed}`"
        )));
    }
    if val >= 1.0e49 {
        return Ok(None);
    }
    Ok(Some(val))
}

/// Formats `OUTPUT <number>;` for a validated cardinal resistance.
pub fn build_output_cmd(ohms: f64) -> Result<String, Fluke5450aError> {
    let cardinal =
        snap_to_5450a_cardinal(ohms).ok_or(Fluke5450aError::InvalidCardinalPoint(ohms))?;
    Ok(format!("OUTPUT {cardinal:.6E};"))
}

/// Formats `ENTRY <number>;` for UUT error calculation, 2-Wire Enhancement, or SPCAL EAROM entry.
/// Per Fluke 5450A Instruction Manual Table 2-7, `(number)` is expressed in ohms and consists
/// strictly of `0-9`, `.`, `+`, or `E` (no negative exponents).
pub fn build_entry_cmd(ohms: f64) -> Result<String, Fluke5450aError> {
    if !ohms.is_finite() || ohms < 0.0 || ohms > 1.0e12 {
        return Err(Fluke5450aError::InvalidParameter(format!(
            "ENTRY value out of valid range: {ohms}"
        )));
    }
    if ohms == 0.0 {
        Ok("ENTRY 0;".to_string())
    } else if ohms < 1.0e7 {
        Ok(format!("ENTRY {ohms:.8};"))
    } else {
        Ok(format!("ENTRY {ohms:.7E};"))
    }
}

/// Formats `PERSONALITY <string>;` (up to 8 uppercase ASCII characters; spaces encoded as `%`).
pub fn build_personality_cmd(text: &str) -> Result<String, Fluke5450aError> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 8 {
        return Err(Fluke5450aError::InvalidParameter(format!(
            "PERSONALITY string must be 1..=8 characters, got {} (`{trimmed}`)",
            trimmed.len()
        )));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '/'))
    {
        return Err(Fluke5450aError::InvalidParameter(format!(
            "PERSONALITY string contains unsupported characters: `{trimmed}`"
        )));
    }
    let encoded = trimmed.to_ascii_uppercase().replace(' ', "%");
    Ok(format!("PERSONALITY {encoded};"))
}
