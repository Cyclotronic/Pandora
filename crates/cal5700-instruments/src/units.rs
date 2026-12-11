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
}

pub fn parse_out(out: &str) -> Result<(f64, String, f64), &'static str> {
    let parts: Vec<&str> = out.split(',').collect();
    if parts.len() < 2 {
        return Err("Invalid OUT? format");
    }
    let val = f64::from_str(parts[0].trim()).map_err(|_| "Bad value")?;
    let unit = parts[1].trim().to_string();
    let freq = if parts.len() >= 3 {
        f64::from_str(parts[2].trim()).unwrap_or(0.0)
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
    let parts: Vec<&str> = uncert.split(',').collect();
    if parts.len() != 3 {
        return Err("Invalid UNCERT? format".to_string());
    }
    let val = f64::from_str(parts[0].trim()).map_err(|_| "Bad value".to_string())?;
    let unit = parts[1].trim().to_uppercase();
    let days = u32::from_str(parts[2].trim()).map_err(|_| "Bad days".to_string())?;

    let mut ppm = 0.0;
    let abs_value;
    let abs_nom = nominal.abs();

    if unit == "PPM" {
        ppm = val.abs();
        abs_value = abs_nom * ppm * 1e-6;
    } else if unit == "PCT" {
        ppm = val.abs() * 10_000.0;
        abs_value = abs_nom * ppm * 1e-6;
    } else {
        let scale = match unit.as_str() {
            "MV" | "MA" | "MOHM_MILLI" => 1e-3,
            "UV" | "UA" | "UOHM" => 1e-6,
            "NV" | "NA" => 1e-9,
            "PA" => 1e-12,
            "KOHM" => 1e3,
            "MOHM" => 1e6,
            _ => 1.0, // V, A, OHM, etc.
        };
        abs_value = val.abs() * scale;
        if abs_nom > 0.0 {
            ppm = (abs_value / abs_nom) * 1e6;
        }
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

pub fn parse_opt(opt: &str) -> Vec<String> {
    opt.split(',')
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty() && s != "0")
        .collect()
}

pub fn format_out(value: f64, unit: &str, freq: f64) -> String {
    let u = unit.to_uppercase();
    if freq == 0.0 && (u == "V" || u == "A" || u == "MV" || u == "MA" || u == "UV" || u == "UA") {
        format!("OUT {} {}, 0 HZ", value, unit)
    } else if freq > 0.0 {
        format!("OUT {} {}, {} HZ", value, unit, freq)
    } else {
        format!("OUT {} {}", value, unit)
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
    }

    #[test]
    fn test_parse_opt() {
        assert_eq!(parse_opt("\"WIDEBAND\",\"0\""), vec!["WIDEBAND"]);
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
            "R1" => Some("10 Ω"),
            "R2" => Some("100 Ω"),
            "R3" => Some("1 kΩ"),
            "R4" => Some("10 kΩ"),
            "R5" => Some("100 kΩ"),
            "R6" => Some("1 MΩ"),
            "R7" => Some("10 MΩ"),
            "R8" | "R9" => Some("100 MΩ"),
            _ => None,
        },
        _ => None,
    };
    match mapped {
        Some(lbl) => lbl.to_string(),
        None => human_calibrator_range_label(r_code),
    }
}

pub fn human_calibrator_range_label(token: &str) -> String {
    let up = token.to_uppercase();
    if up.starts_with("R") && up.len() == 2 {
        return up;
    }
    let res = match up.as_str() {
        "DC220MV" | "AC220MV" => "220 mV",
        "DC2_2V" | "AC2_2V" => "2.2 V",
        "DC11V" => "11 V",
        "DC22V" | "AC22V" => "22 V",
        "DC220V" | "AC220V" => "220 V",
        "DC1100V" | "AC1100V" => "1100 V",
        "AC2_2MV" => "2.2 mV",
        "AC22MV" => "22 mV",
        "DC220UA" | "AC220UA" => "220 µA",
        "DC2_2MA" | "AC2_2MA" => "2.2 mA",
        "DC22MA" | "AC22MA" => "22 mA",
        "DC220MA" | "AC220MA" => "220 mA",
        "DC2_2A" | "AC2_2A" => "2.2 A",
        "OHM0" => "0 Ω",
        "OHM1" => "1 Ω",
        "OHM1_9" => "1.9 Ω",
        "OHM10" => "10 Ω",
        "OHM19" => "19 Ω",
        "OHM100" => "100 Ω",
        "OHM190" => "190 Ω",
        "OHM1K" => "1 kΩ",
        "OHM1_9K" => "1.9 kΩ",
        "OHM10K" => "10 kΩ",
        "OHM19K" => "19 kΩ",
        "OHM100K" => "100 kΩ",
        "OHM190K" => "190 kΩ",
        "OHM1M" => "1 MΩ",
        "OHM1_9M" => "1.9 MΩ",
        "OHM10M" => "10 MΩ",
        "OHM19M" => "19 MΩ",
        "OHM100M" => "100 MΩ",
        _ => return up,
    };
    res.to_string()
}

pub fn format_trimmed_value(val: f64, max_decimals: usize) -> String {
    let s = format!("{:.*}", max_decimals, val);
    if s.contains('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed.is_empty() || trimmed == "-" {
            "0".to_string()
        } else {
            trimmed.to_string()
        }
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
            "R1" => 4.5,
            "R2" => 5.5,
            "R3" => 6.5,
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
}
