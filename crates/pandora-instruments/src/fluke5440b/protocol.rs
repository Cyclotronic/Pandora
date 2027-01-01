//! IEEE-488.1 message builders and status parsers for the Fluke 5440A/B Direct Voltage Calibrator.

use serde::{Deserialize, Serialize};

/// Parsed Setup Status Byte returned by `GSTS` (Table 4-5, Fluke 5440B Operator Manual).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Fluke5440bSetupStatus {
    pub raw: u8,
    /// Bit 0 (1): Voltage Mode active.
    pub voltage_mode: bool,
    /// Bit 1 (2): Current Boost Mode active (5220A).
    pub current_boost: bool,
    /// Bit 2 (4): Voltage Boost Mode active (5205A).
    pub voltage_boost: bool,
    /// Bit 3 (8): Divider output enabled (`DIVY`).
    pub divider_on: bool,
    /// Bit 4 (16): Internal Sense active (`ISNS`); false = External Sense (`ESNS`).
    pub internal_sense: bool,
    /// Bit 5 (32): Operate active (`OPER`); false = Standby (`STBY`).
    pub operate: bool,
    /// Bit 6 (64): Internal guard shorted to LO (`IGRD`); false = External Guard (`EGRD`).
    pub internal_guard: bool,
    /// Bit 7 (128): Rear Output terminals active.
    pub rear_output: bool,
}

impl Fluke5440bSetupStatus {
    pub fn from_byte(raw: u8) -> Self {
        Self {
            raw,
            voltage_mode: (raw & 1) != 0,
            current_boost: (raw & 2) != 0,
            voltage_boost: (raw & 4) != 0,
            divider_on: (raw & 8) != 0,
            internal_sense: (raw & 16) != 0,
            operate: (raw & 32) != 0,
            internal_guard: (raw & 64) != 0,
            rear_output: (raw & 128) != 0,
        }
    }

    pub fn parse(reply: &str) -> Result<Self, String> {
        let trimmed = reply.trim();
        let val: f64 = trimmed
            .parse()
            .map_err(|_| format!("invalid GSTS response '{trimmed}'"))?;
        if !(0.0..=255.0).contains(&val) {
            return Err(format!("GSTS status byte out of range: {val}"));
        }
        Ok(Self::from_byte(val.round() as u8))
    }
}

/// Parsed Serial Poll Status Byte returned by `GSPB` (Section 4, Fluke 5440B Operator Manual).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Fluke5440bSpsb {
    pub raw: u8,
    /// Bit 2 (4): Long-term operation in progress.
    pub long_term_op: bool,
    /// Bit 3 (8): Requested response message ready to send.
    pub message_ready: bool,
    /// Bit 4 (16): Output settled within ±5%.
    pub output_settled: bool,
    /// Bit 5 (32): Error condition flagged.
    pub error_condition: bool,
    /// Bit 6 (64): RQS / SRQ asserted.
    pub rqs: bool,
}

impl Fluke5440bSpsb {
    pub fn from_byte(raw: u8) -> Self {
        Self {
            raw,
            long_term_op: (raw & 4) != 0,
            message_ready: (raw & 8) != 0,
            output_settled: (raw & 16) != 0,
            error_condition: (raw & 32) != 0,
            rqs: (raw & 64) != 0,
        }
    }

    pub fn parse(reply: &str) -> Result<Self, String> {
        let trimmed = reply.trim();
        let val: f64 = trimmed
            .parse()
            .map_err(|_| format!("invalid GSPB response '{trimmed}'"))?;
        if !(0.0..=255.0).contains(&val) {
            return Err(format!("GSPB status byte out of range: {val}"));
        }
        Ok(Self::from_byte(val.round() as u8))
    }
}

/// Format a DC voltage for the Fluke 5440A/B `SOUT` command.
///
/// The 5440A/B IEEE-488 parser accepts a numeric mantissa of at most 8 significant digits
/// and does not retain full DAC resolution when scientific notation is used.
pub fn format_sout_voltage(volts: f64) -> String {
    if !volts.is_finite() || volts.abs() < 1e-12 {
        return "0".to_string();
    }
    let abs = volts.abs();
    // Choose decimal precision matching each hardware range's native resolution
    // while keeping total significant digits <= 8:
    //   Divider 0..220 mV: 0.01 uV (8 decimals, e.g. 0.22000000 -> 8 sig figs)
    //   Divider 0.22..2.2 V / 0..11 V / 11..22 V: 1 uV (6 decimals; 0.1 uV = 7 decimals <= 2.2 V)
    //   22..275 V: 10 uV (5 decimals, e.g. 275.00000 -> 8 sig figs)
    //   275..1100 V: 100 uV (4 decimals, e.g. 1100.0000 -> 8 sig figs)
    let decimals = if abs <= 0.220_000_05 {
        8
    } else if abs <= 2.200_000_5 {
        7
    } else if abs <= 22.000_005 {
        6
    } else if abs <= 275.000_05 {
        5
    } else {
        4
    };
    let s = format!("{volts:.decimals$}");
    // Trim trailing zeros after decimal point for clean wire traffic, keeping integer form if exact
    if s.contains('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed == "-0" || trimmed.is_empty() {
            "0".to_string()
        } else {
            trimmed.to_string()
        }
    } else {
        s
    }
}

/// Build the `SOUT <volts>` command string.
pub fn cmd_sout(volts: f64) -> String {
    format!("SOUT {}", format_sout_voltage(volts))
}

pub const CMD_OPER: &str = "OPER";
pub const CMD_STBY: &str = "STBY";
pub const CMD_RESET: &str = "RESET";
pub const CMD_ISNS: &str = "ISNS";
pub const CMD_ESNS: &str = "ESNS";
pub const CMD_IGRD: &str = "IGRD";
pub const CMD_EGRD: &str = "EGRD";
pub const CMD_DIVY: &str = "DIVY";
pub const CMD_DIVN: &str = "DIVN";
pub const CMD_BSTO: &str = "BSTO";
pub const CMD_GSTS: &str = "GSTS";
pub const CMD_GERR: &str = "GERR";
pub const CMD_GOUT: &str = "GOUT";
pub const CMD_GVRS: &str = "GVRS";
pub const CMD_GDNG: &str = "GDNG";
pub const CMD_GSPB: &str = "GSPB";

/// Parse an integer response (`GERR`, `GDNG`, etc.).
pub fn parse_u32_reply(reply: &str, label: &str) -> Result<u32, String> {
    let trimmed = reply.trim();
    let val: f64 = trimmed
        .parse()
        .map_err(|_| format!("invalid {label} response '{trimmed}'"))?;
    if val < 0.0 || !val.is_finite() {
        return Err(format!("{label} response out of range: {val}"));
    }
    Ok(val.round() as u32)
}

/// Parse a floating-point response (`GOUT`, etc.).
pub fn parse_f64_reply(reply: &str, label: &str) -> Result<f64, String> {
    let trimmed = reply.trim();
    trimmed
        .parse::<f64>()
        .map_err(|_| format!("invalid {label} response '{trimmed}'"))
}
