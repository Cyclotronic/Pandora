//! Human-readable metrology & engineering number formatting with grouped fractional digits
//! (e.g. `+10.000 014 2 V`, `+19.000 12 kΩ`, `+100.000 4 µA`) and scientific toggle.

/// Inserts thin spaces every 3 digits to the right of the decimal point so 7.5–8.5 digit
/// metrology readings are effortless to scan at a glance (`+10.0000142` -> `+10.000 014 2`).
pub fn group_fractional_digits(num_str: &str) -> String {
    let Some((int_part, frac_part)) = num_str.split_once('.') else {
        return num_str.to_string();
    };
    let mut out = String::with_capacity(num_str.len() + 4);
    out.push_str(int_part);
    out.push('.');
    for (i, ch) in frac_part.chars().enumerate() {
        if i > 0 && i % 3 == 0 && ch.is_ascii_digit() {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// Canonical display symbol for electrical units (`"OHM"` -> `"Ω"`).
pub fn pretty_unit(unit: &str) -> &str {
    match unit.trim().to_ascii_uppercase().as_str() {
        "OHM" | "OHMS" | "OHMF" => "Ω",
        "V" | "DCV" | "ACV" => "V",
        "A" | "DCI" | "ACI" => "A",
        "HZ" => "Hz",
        _ => unit.trim(),
    }
}

/// Formats a physical quantity in either bench-grouped engineering notation
/// (`+10.000 014 2 V`, `+19.000 120 kΩ`, `+100.000 4 µA`) or raw scientific notation.
pub fn format_metrology_reading(
    value: f64,
    base_unit: &str,
    sig_digits: usize,
    force_sign: bool,
    raw_scientific: bool,
) -> String {
    let u = pretty_unit(base_unit);
    if !value.is_finite() {
        return format!("OVERLOAD {u}");
    }
    if raw_scientific {
        let prec = sig_digits.saturating_sub(1).clamp(3, 9);
        return if force_sign {
            format!("{value:+.prec$E} {u}")
        } else {
            format!("{value:.prec$E} {u}")
        };
    }

    let abs_v = value.abs();
    let is_ohm = u == "Ω";
    let (scaled, prefix) = if abs_v == 0.0 {
        (0.0, "")
    } else if abs_v >= 1e6 {
        (value * 1e-6, "M")
    } else if abs_v >= 1e3 && is_ohm {
        // Keep 1000 V as `1000.000 0 V` (standard bench convention), scale >=1 kΩ to `kΩ`
        (value * 1e-3, "k")
    } else if abs_v >= 0.95 {
        (value, "")
    } else if abs_v >= 0.95e-3 {
        (value * 1e3, "m")
    } else if abs_v >= 0.95e-6 {
        (value * 1e6, "µ")
    } else {
        (value * 1e9, "n")
    };

    let int_digits = if scaled.abs() >= 1000.0 {
        4
    } else if scaled.abs() >= 100.0 {
        3
    } else if scaled.abs() >= 10.0 {
        2
    } else {
        1
    };
    let frac_digits = sig_digits.saturating_sub(int_digits).clamp(2, 8);
    let raw = if force_sign && !is_ohm {
        format!("{scaled:+.frac_digits$}")
    } else {
        format!("{scaled:.frac_digits$}")
    };
    let grouped = group_fractional_digits(&raw);
    if u.is_empty() {
        format!("{grouped} {prefix}").trim().to_string()
    } else {
        format!("{grouped} {prefix}{u}")
    }
}

/// Formats a nominal setpoint concisely (`10 V`, `19 kΩ`, `100 µA`, `20 mV`).
pub fn format_setpoint(value: f64, base_unit: &str) -> String {
    let u = pretty_unit(base_unit);
    let abs_v = value.abs();
    let is_ohm = u == "Ω";
    let (scaled, prefix) = if abs_v == 0.0 {
        (0.0, "")
    } else if abs_v >= 1e6 {
        (value * 1e-6, "M")
    } else if abs_v >= 1e3 && is_ohm {
        (value * 1e-3, "k")
    } else if abs_v >= 0.999 {
        (value, "")
    } else if abs_v >= 0.999e-3 {
        (value * 1e3, "m")
    } else {
        (value * 1e6, "µ")
    };

    // Trim unnecessary trailing zeros while preserving exact non-zero digits (e.g. `10 V` vs `10.000001 V`)
    let s = format!("{scaled:.8}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed} {prefix}{u}")
}

/// Formats frequency cleanly (`0.0` -> `"DC"`, `1000.0` -> `"1 kHz"`, `50000.0` -> `"50 kHz"`).
pub fn format_frequency(freq_hz: f64) -> String {
    if freq_hz <= 0.0 {
        "DC".to_string()
    } else if freq_hz >= 1e6 {
        let m = freq_hz * 1e-6;
        format!(
            "{} MHz",
            format!("{m:.3}")
                .trim_end_matches('0')
                .trim_end_matches('.')
        )
    } else if freq_hz >= 1e3 {
        let k = freq_hz * 1e-3;
        format!(
            "{} kHz",
            format!("{k:.3}")
                .trim_end_matches('0')
                .trim_end_matches('.')
        )
    } else {
        format!(
            "{} Hz",
            format!("{freq_hz:.2}")
                .trim_end_matches('0')
                .trim_end_matches('.')
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_engineering_readouts_are_human_friendly() {
        assert_eq!(
            format_metrology_reading(10.0000142, "V", 9, true, false),
            "+10.000 014 2 V"
        );
        assert_eq!(
            format_metrology_reading(19000.12, "OHM", 7, false, false),
            "19.000 12 kΩ"
        );
        assert_eq!(
            format_metrology_reading(0.000_100_000_4, "A", 7, true, false),
            "+100.000 4 µA"
        );
        assert_eq!(format_frequency(0.0), "DC");
        assert_eq!(format_frequency(1000.0), "1 kHz");
    }
}
