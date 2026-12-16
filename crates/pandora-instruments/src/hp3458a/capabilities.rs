//! HP / Agilent / Keysight 3458A calibration timeouts, string limits and range tables.

use crate::CalFunction;

pub const HP3458A_ACAL_ALL_TIMEOUT_SECS: u64 = 1500;
pub const HP3458A_ACAL_OHMS_TIMEOUT_SECS: u64 = 900;
pub const HP3458A_ACAL_PARTIAL_TIMEOUT_SECS: u64 = 360;
pub const HP3458A_CAL_ZERO_TIMEOUT_SECS: u64 = 430;
pub const HP3458A_CAL_10V_TIMEOUT_SECS: u64 = 180;
pub const HP3458A_CAL_10K_TIMEOUT_SECS: u64 = 680;
pub const HP3458A_SCAL_TIMEOUT_SECS: u64 = 180;
pub const HP3458A_CALSTR_MAX_LEN: usize = 75;

/// Validates an HP 3458A `CALSTR` stamp against the Calibration Manual (`03458-90017` p. 74):
/// - Non-empty after trimming
/// - At most 75 characters (enclosing quotes do not count toward the 75-character limit)
/// - Printable ASCII only (`0x20..=0x7E`), excluding single/double quotes and `;` command separators
pub fn validate_3458a_calstr(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("CALSTR stamp cannot be empty.".to_string());
    }
    let char_count = trimmed.chars().count();
    if char_count > HP3458A_CALSTR_MAX_LEN {
        return Err(format!(
            "CALSTR exceeds HP 3458A 75-character manual limit ({char_count}/{HP3458A_CALSTR_MAX_LEN})."
        ));
    }
    for ch in trimmed.chars() {
        if !ch.is_ascii() || ch.is_ascii_control() {
            return Err(format!(
                "CALSTR contains non-ASCII or control character `{ch:?}` (printable ASCII only)."
            ));
        }
        if matches!(ch, '\'' | '"' | ';') {
            return Err(format!(
                "CALSTR cannot contain `{ch}` (reserved by HP 3458A HPL string/command syntax)."
            ));
        }
    }
    Ok(trimmed.to_string())
}

/// Full HP 3458A DC current (`DCI`) full-scale ranges (`100 nA` through `1 A`, `03458-90014`).
pub const HP3458A_DCI_RANGES_A: &[(f64, &str)] = &[
    (1e-7, "100 nA"),
    (1e-6, "1 µA"),
    (1e-5, "10 µA"),
    (1e-4, "100 µA"),
    (1e-3, "1 mA"),
    (1e-2, "10 mA"),
    (1e-1, "100 mA"),
    (1.0, "1 A"),
];

/// Full HP 3458A AC current (`ACI`) full-scale ranges (`100 µA` through `1 A`, `03458-90014`).
pub const HP3458A_ACI_RANGES_A: &[(f64, &str)] = &[
    (1e-4, "100 µA"),
    (1e-3, "1 mA"),
    (1e-2, "10 mA"),
    (1e-1, "100 mA"),
    (1.0, "1 A"),
];

/// Full HP 3458A DC voltage (`DCV`) full-scale ranges (`100 mV` through `1000 V`, `03458-90014`).
pub const HP3458A_DCV_RANGES_V: &[(f64, &str)] = &[
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

/// Full HP 3458A AC voltage (`ACV`) full-scale ranges (`10 mV` through `1000 V`, `03458-90014`).
pub const HP3458A_ACV_RANGES_V: &[(f64, &str)] = &[
    (0.01, "10 mV"),
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

/// Full HP 3458A 2-wire / 4-wire resistance (`OHM` / `OHMF`) ranges (`10 Ω` through `1 GΩ`).
pub const HP3458A_OHM_RANGES: &[(f64, &str)] = &[
    (10.0, "10 Ω"),
    (100.0, "100 Ω"),
    (1e3, "1 kΩ"),
    (10e3, "10 kΩ"),
    (100e3, "100 kΩ"),
    (1e6, "1 MΩ"),
    (10e6, "10 MΩ"),
    (100e6, "100 MΩ"),
    (1e9, "1 GΩ"),
];

/// Snaps a nominal or overridden quantity to the covering canonical HP 3458A range.
pub fn covering_3458a_range(func: CalFunction, val: f64) -> f64 {
    let abs_v = val.abs();
    let table: &[(f64, &str)] = match func {
        CalFunction::DcVolts => HP3458A_DCV_RANGES_V,
        CalFunction::AcVolts | CalFunction::WidebandAc => HP3458A_ACV_RANGES_V,
        CalFunction::DcCurrent => HP3458A_DCI_RANGES_A,
        CalFunction::AcCurrent => HP3458A_ACI_RANGES_A,
        CalFunction::Resistance2W | CalFunction::Resistance4W => HP3458A_OHM_RANGES,
    };
    for &(fs, _) in table {
        if abs_v <= fs * 1.05 {
            return fs;
        }
    }
    table.last().map(|(fs, _)| *fs).unwrap_or(10.0)
}

/// Formats an HP 3458A range value into clean metrology notation (`"100 nA"`, `"10 V"`, `"10 kΩ"`).
pub fn format_3458a_range_label(func: CalFunction, range_val: f64) -> String {
    let abs_r = range_val.abs();
    let table: &[(f64, &str)] = match func {
        CalFunction::DcVolts => HP3458A_DCV_RANGES_V,
        CalFunction::AcVolts | CalFunction::WidebandAc => HP3458A_ACV_RANGES_V,
        CalFunction::DcCurrent => HP3458A_DCI_RANGES_A,
        CalFunction::AcCurrent => HP3458A_ACI_RANGES_A,
        CalFunction::Resistance2W | CalFunction::Resistance4W => HP3458A_OHM_RANGES,
    };
    for &(fs, lbl) in table {
        if (abs_r - fs).abs() <= fs * 0.05 {
            return lbl.to_string();
        }
    }
    format!("{abs_r:E}")
}
