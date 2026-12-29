use crate::CalibratorModel;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq)]
pub struct IsrState {
    pub operate: bool,
    pub extguard: bool,
    pub extsense: bool,
    pub raw: u16,
}

impl IsrState {
    pub fn parse(val: u16) -> Self {
        Self {
            operate: (val & 0x0001) != 0,
            extguard: (val & 0x0002) != 0,
            extsense: (val & 0x0004) != 0,
            raw: val,
        }
    }

    /// Returns `true` when ISR bit 4 (`0x0010` = `RCOMP` active 2-wire compensation) is set.
    pub const fn rcomp(&self) -> bool {
        (self.raw & 0x0010) != 0
    }
}

pub fn parse_out(out: &str) -> Result<(f64, String, f64), &'static str> {
    let parts: Vec<&str> = out.split(',').collect();
    if parts.len() < 2 {
        return Err("Invalid OUT? format");
    }
    let val = f64::from_str(parts[0].trim()).map_err(|_| "Bad value")?;
    if !val.is_finite() || val.abs() >= 9.9e36 {
        return Err("Non-finite or overload value");
    }
    let unit = parts[1].trim().to_string();
    let freq = if parts.len() >= 3 {
        let raw_f = parts[2].trim();
        if raw_f.is_empty() {
            return Err("Empty frequency");
        }
        let f_tok = raw_f
            .strip_suffix("HZ")
            .or_else(|| raw_f.strip_suffix("Hz"))
            .or_else(|| raw_f.strip_suffix("hz"))
            .map(str::trim)
            .unwrap_or(raw_f);
        let f = f64::from_str(f_tok).map_err(|_| "Bad frequency")?;
        if !f.is_finite() || f < 0.0 || f.abs() >= 9.9e36 {
            return Err("Non-finite or invalid frequency");
        }
        f
    } else {
        0.0
    };
    Ok((val, unit, freq))
}

#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedUncert {
    pub raw_value: f64,
    pub raw_unit: String,
    pub ppm: f64,
    pub abs_value: f64,
    pub interval_days: u32,
}

pub fn parse_and_normalize_uncert(uncert: &str, nominal: f64) -> Result<NormalizedUncert, String> {
    if !nominal.is_finite() {
        return Err("Non-finite nominal value".to_string());
    }
    let parts: Vec<&str> = uncert.split(',').collect();
    if parts.len() != 3 {
        return Err("Invalid UNCERT? format".to_string());
    }
    let val = f64::from_str(parts[0].trim()).map_err(|_| "Bad value".to_string())?;
    if !val.is_finite() || val.abs() >= 9.9e36 {
        return Err("Non-finite UNCERT? value".to_string());
    }
    if val < 0.0 {
        return Err(format!(
            "No specification available (UNCERT? returned {val})"
        ));
    }
    let unit = parts[1].trim().to_uppercase();
    let days = u32::from_str(parts[2].trim()).map_err(|_| "Bad days".to_string())?;

    let mut ppm = 0.0;
    let abs_value;
    let abs_nom = nominal.abs();

    if unit == "PPM" {
        ppm = val;
        abs_value = abs_nom * ppm * 1e-6;
    } else if unit == "PCT" || unit == "%" {
        ppm = val * 10_000.0;
        abs_value = abs_nom * ppm * 1e-6;
    } else {
        let scale = match unit.as_str() {
            "V" | "A" | "OHM" | "OHMS" => 1.0,
            "KV" => 1e3,
            "MV" | "MA" | "MOHM_MILLI" => 1e-3,
            "UV" | "UA" | "UOHM" => 1e-6,
            "NV" | "NA" => 1e-9,
            "PA" => 1e-12,
            "KOHM" => 1e3,
            "MOHM" => 1e6,
            "GOHM" => 1e9,
            _ => return Err(format!("Unknown UNCERT? unit: `{unit}`")),
        };
        abs_value = val * scale;
        if abs_nom > 0.0 {
            ppm = (abs_value / abs_nom) * 1e6;
        }
    }

    if !ppm.is_finite() || !abs_value.is_finite() {
        return Err(format!(
            "Non-finite normalized UNCERT? result (ppm={ppm}, abs={abs_value})"
        ));
    }

    Ok(NormalizedUncert {
        raw_value: val,
        raw_unit: parts[1].trim().to_string(),
        ppm,
        abs_value,
        interval_days: days,
    })
}

pub fn parse_idn(idn: &str) -> Result<(CalibratorModel, String, String), String> {
    let parts: Vec<&str> = idn.split(',').collect();
    if parts.len() < 4 {
        return Err("Invalid IDN string".to_string());
    }
    let model = match parts[1].trim() {
        "5700A/EP" | "5700A EP" => CalibratorModel::Fluke5700Aep,
        "5700A" => CalibratorModel::Fluke5700A,
        "5720A" => CalibratorModel::Fluke5720A,
        "5730A" => CalibratorModel::Fluke5730A,
        m => {
            if m.contains("5730") {
                CalibratorModel::Fluke5730A
            } else if m.contains("5720") {
                CalibratorModel::Fluke5720A
            } else if m.contains("5700") {
                CalibratorModel::Fluke5700A
            } else {
                return Err(format!("Unknown model: {}", m));
            }
        }
    };
    Ok((
        model,
        parts[2].trim().to_string(),
        parts[3].trim().to_string(),
    ))
}

/// Parses the Fluke 5700A / 5720A / 5730A `*IDN?` firmware field (`<main>+<inguard>+<amp>`,
/// e.g. `1.4+B+*` without a 5725A booster vs `1.4+B+-` or `1.4+B+A` with an attached active
/// 5725A amplifier). Returns `true` when the third `+`-delimited field is present, non-empty,
/// and not `*`.
pub fn fluke_idn_has_5725a(firmware: &str) -> bool {
    let mut parts = firmware.split('+');
    let _main = parts.next();
    let _inguard = parts.next();
    matches!(parts.next().map(str::trim), Some(amp) if !amp.is_empty() && amp != "*")
}

pub fn parse_opt(opt: &str) -> Vec<String> {
    opt.split(',')
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty() && s != "0")
        .collect()
}

/// Formats a finite floating-point quantity in canonical IEEE 488.2 NR3 scientific/exponent
/// notation (e.g. `1.00000000E+01`, `2.20000000E-01`, `0.00000000E+00`).
pub fn format_nr3(value: f64, frac_digits: usize) -> String {
    let v = if value == 0.0 { 0.0 } else { value };
    let raw = format!("{v:.frac_digits$E}");
    if let Some((mant, exp_str)) = raw.split_once('E') {
        if let Ok(exp) = exp_str.parse::<i32>() {
            let sign = if exp < 0 { '-' } else { '+' };
            return format!("{mant}E{sign}{:02}", exp.abs());
        }
    }
    raw
}

/// Converts a value and case-sensitive SI unit token into `(si_value, base_unit)` so
/// programming commands always use base SI units (`V`, `A`, `OHM`) with exponent notation
/// rather than ambiguous engineering prefixes.
fn normalize_to_base_si(value: f64, unit: &str) -> (f64, &str) {
    match unit.trim() {
        "nV" | "nv" => (value * 1e-9, "V"),
        "uV" | "uv" | "µV" | "μV" => (value * 1e-6, "V"),
        "mV" | "mv" => (value * 1e-3, "V"),
        "V" | "v" => (value, "V"),
        "kV" | "kv" | "KV" => (value * 1e3, "V"),
        "MV" | "MAV" => (value * 1e6, "V"),
        "nA" | "na" => (value * 1e-9, "A"),
        "uA" | "ua" | "µA" | "μA" => (value * 1e-6, "A"),
        "mA" | "ma" => (value * 1e-3, "A"),
        "A" | "a" => (value, "A"),
        "kA" | "ka" | "KA" => (value * 1e3, "A"),
        "MA" | "MAA" => (value * 1e6, "A"),
        "uOHM" | "uohm" | "µOHM" | "μOHM" => (value * 1e-6, "OHM"),
        "mOHM" | "mohm" => (value * 1e-3, "OHM"),
        "OHM" | "Ohm" | "ohm" | "OHMS" | "ohms" => (value, "OHM"),
        "kOHM" | "kOhm" | "kohm" | "KOHM" => (value * 1e3, "OHM"),
        "MOHM" | "MOhm" => (value * 1e6, "OHM"),
        "GOHM" | "GOhm" | "gohm" => (value * 1e9, "OHM"),
        other => (value, other),
    }
}

/// Formats a Fluke 57xx `OUT` programming command using canonical exponent notation and base
/// SI units (`V`, `A`, `OHM`, `HZ`), never engineering-prefix unit shortcuts.
pub fn format_out(value: f64, unit: &str, freq: f64) -> String {
    let (si_val, base_unit) = normalize_to_base_si(value, unit);
    let val_str = format_nr3(si_val, 8);
    if freq == 0.0 && matches!(base_unit, "V" | "A") {
        format!("OUT {val_str} {base_unit}, 0 HZ")
    } else if freq > 0.0 {
        let freq_str = format_nr3(freq, 6);
        format!("OUT {val_str} {base_unit}, {freq_str} HZ")
    } else {
        format!("OUT {val_str} {base_unit}")
    }
}

use crate::CalFunction;

pub fn display_unit_symbol(unit: &str) -> &str {
    match unit.to_uppercase().as_str() {
        "OHM" | "OHMS" => "Ω",
        "KOHM" | "KOHMS" => "kΩ",
        "MOHM" | "MOHMS" => "MΩ",
        "GOHM" | "GOHMS" => "GΩ",
        "UOHM" | "UOHMS" => "µΩ",
        "UA" => "µA",
        "UV" => "µV",
        _ => unit,
    }
}

pub fn human_datron_range_label(func: CalFunction, r_code: &str) -> String {
    let mapped = match func {
        CalFunction::DcVolts => match r_code {
            "R1" => Some("100 µV"),
            "R2" => Some("1 mV"),
            "R3" => Some("10 mV"),
            "R4" => Some("100 mV"),
            "R5" => Some("1 V"),
            "R6" => Some("10 V"),
            "R7" => Some("100 V"),
            "R8" => Some("1000 V"),
            _ => None,
        },
        CalFunction::AcVolts => match r_code {
            "R2" => Some("1 mV"),
            "R3" => Some("10 mV"),
            "R4" => Some("100 mV"),
            "R5" => Some("1 V"),
            "R6" => Some("10 V"),
            "R7" => Some("100 V"),
            "R8" => Some("1000 V"),
            _ => None,
        },
        CalFunction::DcCurrent | CalFunction::AcCurrent => match r_code {
            "R1" => Some("100 µA"),
            "R2" => Some("1 mA"),
            "R3" => Some("10 mA"),
            "R4" => Some("100 mA"),
            "R5" => Some("1 A"),
            "R6" => Some("10 A"),
            _ => None,
        },
        CalFunction::Resistance2W | CalFunction::Resistance4W => match r_code {
            // Standard Datron 4708 / 4808 R2..R9 resistance range table (matches F4R2..F4R9
            // and DatronResistanceRangeBase::R2ToR9), plus R0 for 0 Ω Short.
            "R0" => Some("0 Ω"),
            "R2" => Some("10 Ω"),
            "R3" => Some("100 Ω"),
            "R4" => Some("1 kΩ"),
            "R5" => Some("10 kΩ"),
            "R6" => Some("100 kΩ"),
            "R7" => Some("1 MΩ"),
            "R8" => Some("10 MΩ"),
            "R9" => Some("100 MΩ"),
            _ => None,
        },
        _ => None,
    };
    match mapped {
        Some(lbl) => lbl.to_string(),
        None => human_calibrator_range_label(r_code),
    }
}

/// Maps any Fluke 5700A/5720A/5730A (+ 5725A/5205A/5215A/5220A/Wideband) or Datron 4708/4808
/// range token into clean human-readable metrology notation while preserving already-formatted labels.
pub fn human_calibrator_range_label(range_token: &str) -> String {
    let trimmed = range_token.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let up = trimmed.to_ascii_uppercase();
    let mapped = match up.as_str() {
        // Fluke DCV
        "DC220MV" => "220 mV",
        "DC2_2V" | "DC2.2V" => "2.2 V",
        "DC11V" => "11 V",
        "DC22V" => "22 V",
        "DC220V" => "220 V",
        "DC1100V" => "1100 V",
        "DC5725V" => "1100 V (5725A)",
        "DC5205V" => "1100 V (5205A)",
        "DC5215V" => "1100 V (5215A)",
        // Fluke ACV
        "AC2_2MV" | "AC2.2MV" => "2.2 mV",
        "AC22MV" => "22 mV",
        "AC220MV" => "220 mV",
        "AC2_2V" | "AC2.2V" => "2.2 V",
        "AC22V" => "22 V",
        "AC220V" => "220 V",
        "AC1100V" => "1100 V",
        "AC5725V" => "1100 V (5725A)",
        "AC5205V" => "1100 V (5205A)",
        "AC5215V" => "1100 V (5215A)",
        // Fluke Resistance
        "OHM0" | "OHMSHORT" => "0 Ω",
        "OHM1" => "1 Ω",
        "OHM1_9" | "OHM1.9" => "1.9 Ω",
        "OHM10" => "10 Ω",
        "OHM19" => "19 Ω",
        "OHM100" => "100 Ω",
        "OHM190" => "190 Ω",
        "OHM1K" => "1 kΩ",
        "OHM1_9K" | "OHM1.9K" => "1.9 kΩ",
        "OHM10K" => "10 kΩ",
        "OHM19K" => "19 kΩ",
        "OHM100K" => "100 kΩ",
        "OHM190K" => "190 kΩ",
        "OHM1M" => "1 MΩ",
        "OHM1_9M" | "OHM1.9M" => "1.9 MΩ",
        "OHM10M" => "10 MΩ",
        "OHM19M" => "19 MΩ",
        "OHM100M" => "100 MΩ",
        // Fluke DCI & ACI
        "DC220UA" | "AC220UA" => "220 µA",
        "DC2_2MA" | "DC2.2MA" | "AC2_2MA" | "AC2.2MA" => "2.2 mA",
        "DC22MA" | "AC22MA" => "22 mA",
        "DC220MA" | "AC220MA" => "220 mA",
        "DC2_2A" | "DC2.2A" | "AC2_2A" | "AC2.2A" => "2.2 A",
        "DC5725A" | "AC5725A" | "DC11A" | "AC11A" => "11 A (5725A)",
        "DC5220A" | "AC5220A" => "20 A (5220A)",
        // Fluke Wideband AC
        "WB1_1MV" | "WB1.1MV" => "1.1 mV",
        "WB3_3MV" | "WB3.3MV" => "3.3 mV",
        "WB11MV" => "11 mV",
        "WB33MV" => "33 mV",
        "WB110MV" => "110 mV",
        "WB330MV" => "330 mV",
        "WB1_1V" | "WB1.1V" => "1.1 V",
        "WB3_5V" | "WB3.5V" => "3.5 V",
        "WB7V" => "7 V",
        // Datron decade & function-qualified tokens
        "DC100UV" | "AC100UV" | "F0R1" | "F0_R1" => "100 µV",
        "DC1MV" | "AC1MV" | "F0R2" | "F0_R2" | "F1R2" | "F1_R2" => "1 mV",
        "DC10MV" | "AC10MV" | "F0R3" | "F0_R3" | "F1R3" | "F1_R3" => "10 mV",
        "DC100MV" | "AC100MV" | "F0R4" | "F0_R4" | "F1R4" | "F1_R4" => "100 mV",
        "DC1V" | "AC1V" | "F0R5" | "F0_R5" | "F1R5" | "F1_R5" => "1 V",
        "DC10V" | "AC10V" | "F0R6" | "F0_R6" | "F1R6" | "F1_R6" => "10 V",
        "DC100V" | "AC100V" | "F0R7" | "F0_R7" | "F1R7" | "F1_R7" => "100 V",
        "DC1000V" | "AC1000V" | "F0R8" | "F0_R8" | "F1R8" | "F1_R8" => "1000 V",
        "DC100UA" | "AC100UA" | "F2R1" | "F2_R1" | "F3R1" | "F3_R1" => "100 µA",
        "DC1MA" | "AC1MA" | "F2R2" | "F2_R2" | "F3R2" | "F3_R2" => "1 mA",
        "DC10MA" | "AC10MA" | "F2R3" | "F2_R3" | "F3R3" | "F3_R3" => "10 mA",
        "DC100MA" | "AC100MA" | "F2R4" | "F2_R4" | "F3R4" | "F3_R4" => "100 mA",
        "DC1A" | "AC1A" | "F2R5" | "F2_R5" | "F3R5" | "F3_R5" => "1 A",
        "DC10A" | "AC10A" | "F2R6" | "F2_R6" | "F3R6" | "F3_R6" => "10 A",
        "F4R2" | "F4_R2" => "10 Ω",
        "F4R3" | "F4_R3" => "100 Ω",
        "F4R4" | "F4_R4" => "1 kΩ",
        "F4R5" | "F4_R5" => "10 kΩ",
        "F4R6" | "F4_R6" => "100 kΩ",
        "F4R7" | "F4_R7" => "1 MΩ",
        "F4R8" | "F4_R8" => "10 MΩ",
        "F4R9" | "F4_R9" => "100 MΩ",
        "R0" => "Auto",
        "R1" | "R2" | "R3" | "R4" | "R5" | "R6" | "R7" | "R8" | "R9" => return up,
        _ => return trimmed.to_string(),
    };
    mapped.to_string()
}

pub fn format_trimmed_value(val: f64, max_decimals: usize) -> String {
    let clean = if val == 0.0 { 0.0 } else { val };
    let s = format!("{:.*}", max_decimals, clean);
    if s.contains('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed.is_empty() || trimmed == "-" || trimmed == "-0" {
            "0".to_string()
        } else {
            trimmed.to_string()
        }
    } else if s == "-0" {
        "0".to_string()
    } else {
        s
    }
}

pub fn default_source_digits(is_datron: bool, func: CalFunction, range_token: &str) -> f32 {
    if !is_datron {
        return 6.5;
    }
    match func {
        CalFunction::DcVolts => match range_token {
            "R1" => 4.5,
            "R2" => 5.5,
            "R3" => 6.5,
            _ => 7.5,
        },
        CalFunction::AcVolts => match range_token {
            "R2" => 4.5,
            "R3" => 5.5,
            _ => 6.5,
        },
        CalFunction::Resistance2W | CalFunction::Resistance4W => match range_token {
            "R2" => 4.5,
            "R3" => 5.5,
            "R4" => 6.5,
            _ => 7.5,
        },
        _ => 6.5,
    }
}

pub fn truncate_to_source_digits(val: f64, range_nominal: f64, digits: f32) -> f64 {
    if !val.is_finite()
        || !range_nominal.is_finite()
        || !digits.is_finite()
        || range_nominal == 0.0
        || digits <= 0.0
    {
        return val;
    }
    if val == 0.0 {
        return 0.0;
    }
    let decade = 10f64.powi(range_nominal.abs().log10().floor() as i32);
    let lsb = decade * 10f64.powi(-(digits.floor() as i32));
    if !lsb.is_finite() || lsb <= 0.0 {
        return val;
    }
    let sign = val.signum();
    let steps = (val / lsb + sign * 1e-9).trunc();
    let raw = steps * lsb;
    format!("{raw:.12e}").parse::<f64>().unwrap_or(raw)
}

#[cfg(test)]
mod truncate_tests {
    use super::*;

    #[test]
    fn test_truncate() {
        assert_eq!(truncate_to_source_digits(19.999999, 10.0, 7.5), 19.999999);
        assert_eq!(truncate_to_source_digits(10.99999, 10.0, 6.5), 10.99999);
        assert_eq!(truncate_to_source_digits(199.99e-6, 100e-6, 4.5), 199.99e-6);
        assert_eq!(truncate_to_source_digits(1.99999e-3, 1e-3, 5.5), 1.99999e-3);
        assert_eq!(
            truncate_to_source_digits(19.99999e-3, 10e-3, 6.5),
            19.99999e-3
        );
        // 8.5 digits on 100 uV range (1 pV = 1e-12 V LSB must NOT be coarsened to 1e-11)
        assert_eq!(
            truncate_to_source_digits(199.999_999e-6, 100e-6, 8.5),
            199.999_999e-6
        );
        // 7.5 digits on 100 MOhm range (must NOT overflow f64 2^53 integer mantissa)
        assert_eq!(
            truncate_to_source_digits(199_999_990.0, 100.0e6, 7.5),
            199_999_990.0
        );
        assert!(truncate_to_source_digits(f64::NAN, 10.0, 6.5).is_nan());
    }

    #[test]
    fn test_human_calibrator_range_label_fluke_wb_5725a_and_datron() {
        assert_eq!(human_calibrator_range_label("DC220MV"), "220 mV");
        assert_eq!(human_calibrator_range_label("DC2_2V"), "2.2 V");
        assert_eq!(human_calibrator_range_label("DC2.2V"), "2.2 V");
        assert_eq!(human_calibrator_range_label("DC11V"), "11 V");
        assert_eq!(human_calibrator_range_label("AC2.2MV"), "2.2 mV");
        assert_eq!(human_calibrator_range_label("OHMSHORT"), "0 Ω");
        assert_eq!(human_calibrator_range_label("OHM1.9K"), "1.9 kΩ");
        assert_eq!(human_calibrator_range_label("OHM100M"), "100 MΩ");
        assert_eq!(human_calibrator_range_label("DC220UA"), "220 µA");
        assert_eq!(human_calibrator_range_label("AC2.2MA"), "2.2 mA");
        assert_eq!(human_calibrator_range_label("DC5725A"), "11 A (5725A)");
        assert_eq!(human_calibrator_range_label("AC11A"), "11 A (5725A)");
        assert_eq!(human_calibrator_range_label("WB1_1MV"), "1.1 mV");
        assert_eq!(human_calibrator_range_label("WB3_5V"), "3.5 V");
        assert_eq!(human_calibrator_range_label("F0R6"), "10 V");
        assert_eq!(human_calibrator_range_label("F4R5"), "10 kΩ");
        // Already-formatted labels must preserve mixed case & symbols (`mV`, `kΩ`, `µA`)
        assert_eq!(
            human_calibrator_range_label("DCV 220 mV (+FS)"),
            "DCV 220 mV (+FS)"
        );
    }

    #[test]
    fn datron_resistance_labels_and_uncert_unknown_unit_rejection() {
        assert_eq!(
            human_datron_range_label(CalFunction::Resistance4W, "R2"),
            "10 Ω"
        );
        assert_eq!(
            human_datron_range_label(CalFunction::Resistance4W, "R5"),
            "10 kΩ"
        );
        assert_eq!(
            human_datron_range_label(CalFunction::Resistance4W, "R8"),
            "10 MΩ"
        );
        assert_eq!(
            human_datron_range_label(CalFunction::Resistance4W, "R9"),
            "100 MΩ"
        );

        let pct = parse_and_normalize_uncert("0.01, %, 90", 10.0).unwrap();
        assert!((pct.ppm - 100.0).abs() < 1e-9);
        let base_v = parse_and_normalize_uncert("0.001, V, 90", 10.0).unwrap();
        assert!((base_v.abs_value - 0.001).abs() < 1e-12);
        assert!(parse_and_normalize_uncert("1.0, BOGUSUNIT, 90", 10.0).is_err());
    }

    #[test]
    fn parse_out_rejects_bad_frequency_and_non_finite_values() {
        assert_eq!(parse_out("10.0,V,0").unwrap(), (10.0, "V".to_string(), 0.0));
        assert_eq!(
            parse_out("10.0,V,1000 HZ").unwrap(),
            (10.0, "V".to_string(), 1000.0)
        );
        assert_eq!(parse_out("10.0,V").unwrap(), (10.0, "V".to_string(), 0.0));
        assert!(parse_out("10.0,V,BADFREQ").is_err());
        assert!(parse_out("10.0,V,NaN").is_err());
        assert!(parse_out("10.0,V,1e999").is_err());
        assert!(parse_out("10.0,V,-50").is_err());
        assert!(parse_out("9.9E37,V,0").is_err());
        assert!(parse_out("NaN,V,0").is_err());
    }

    #[test]
    fn parse_and_normalize_uncert_rejects_negative_no_spec_and_non_finite() {
        assert!(parse_and_normalize_uncert("-1.0,PPM,90", 10.0).is_err());
        assert!(parse_and_normalize_uncert("-1.0000E+00,V,365", 10.0).is_err());
        assert!(parse_and_normalize_uncert("-1.0,PCT,90", 1.0).is_err());
        assert!(parse_and_normalize_uncert("NaN,PPM,90", 10.0).is_err());
        assert!(parse_and_normalize_uncert("inf,V,90", 10.0).is_err());
        assert!(parse_and_normalize_uncert("1e308,GOHM,90", 10.0).is_err());
        assert!(parse_and_normalize_uncert("1e305,PCT,90", 10.0).is_err());
        assert!(parse_and_normalize_uncert("1.0,PPM,90", f64::NAN).is_err());
        assert!(parse_and_normalize_uncert("1.0e,PPM,90", 10.0).is_err());
        assert!(parse_and_normalize_uncert("1.0E+,V,90", 10.0).is_err());
        assert!(parse_and_normalize_uncert("9.91E+37,V,90", 10.0).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_uncert_shapes() {
        // PPM
        let u1 = parse_and_normalize_uncert("+4.3000E+00,PPM,365", 10.0).unwrap();
        assert_eq!(u1.ppm, 4.3);
        assert!((u1.abs_value - 0.000043).abs() < 1e-12);
        assert_eq!(u1.interval_days, 365);

        // PCT
        let u2 = parse_and_normalize_uncert("+2.5900E-01,PCT,90", 1.0).unwrap();
        assert_eq!(u2.ppm, 2590.0);
        assert!((u2.abs_value - 0.00259).abs() < 1e-12);

        // V
        let u3 = parse_and_normalize_uncert("+6.0000E-06,V,365", 1.0).unwrap();
        assert_eq!(u3.abs_value, 6.0e-6);
        assert_eq!(u3.ppm, 6.0);
    }

    #[test]
    fn test_parse_idn() {
        assert_eq!(
            parse_idn("FLUKE,5720A,0000100,1.4+B+*").unwrap(),
            (
                CalibratorModel::Fluke5720A,
                "0000100".to_string(),
                "1.4+B+*".to_string()
            )
        );
        assert!(!fluke_idn_has_5725a("1.4+A+*"));
        assert!(!fluke_idn_has_5725a("1.4+B+*"));
        assert!(!fluke_idn_has_5725a("1.4+B"));
        assert!(!fluke_idn_has_5725a("1.4"));
        assert!(fluke_idn_has_5725a("1.4+B+-"));
        assert!(fluke_idn_has_5725a("1.4+B+A"));
        assert!(fluke_idn_has_5725a("2.10+B+C"));
    }

    #[test]
    fn test_parse_opt() {
        assert_eq!(parse_opt("\"WIDEBAND\",\"0\""), vec!["WIDEBAND"]);
    }

    #[test]
    fn test_format_out_uses_exponent_notation_and_case_sensitive_si_base_units() {
        assert_eq!(format_out(10.0, "V", 0.0), "OUT 1.00000000E+01 V, 0 HZ");
        assert_eq!(format_out(0.0, "V", 0.0), "OUT 0.00000000E+00 V, 0 HZ");
        assert_eq!(format_out(-0.0, "V", 0.0), "OUT 0.00000000E+00 V, 0 HZ");
        assert_eq!(
            format_out(220.0, "mV", 1000.0),
            "OUT 2.20000000E-01 V, 1.000000E+03 HZ"
        );
        assert_eq!(format_out(1.0, "mA", 0.0), "OUT 1.00000000E-03 A, 0 HZ");
        assert_eq!(format_out(10.0, "kOHM", 0.0), "OUT 1.00000000E+04 OHM");
        // Uppercase `MV` is Megavolts (1e6 V), never millivolts.
        assert_eq!(format_out(1.0, "MV", 0.0), "OUT 1.00000000E+06 V, 0 HZ");
    }

    #[test]
    fn test_format_trimmed_value_never_emits_negative_zero() {
        assert_eq!(format_trimmed_value(-0.0, 3), "0");
        assert_eq!(format_trimmed_value(-0.0, 0), "0");
        assert_eq!(format_trimmed_value(-1e-9, 3), "0");
        assert_eq!(format_trimmed_value(-0.125, 4), "-0.125");
    }
}
