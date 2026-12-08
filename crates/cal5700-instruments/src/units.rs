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
            "MV" | "MA" => 1e-3,
            "UV" | "UA" => 1e-6,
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
