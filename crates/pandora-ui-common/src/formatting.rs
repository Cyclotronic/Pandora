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
        let v = if value == 0.0 { 0.0 } else { value };
        return if force_sign {
            format!("{v:+.prec$E} {u}")
        } else {
            format!("{v:.prec$E} {u}")
        };
    }

    let abs_v = value.abs();
    let is_ohm = u == "Ω";
    let (mut scaled, mut prefix) = if abs_v == 0.0 {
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

    let calc_frac_digits = |s: f64| -> usize {
        let int_digits = if s.abs() >= 1000.0 {
            4
        } else if s.abs() >= 100.0 {
            3
        } else if s.abs() >= 10.0 {
            2
        } else {
            1
        };
        sig_digits.saturating_sub(int_digits).clamp(2, 8)
    };
    let mut frac_digits = calc_frac_digits(scaled);
    // If rounding at `frac_digits` carries across a 1000x prefix boundary, promote to the next
    // SI prefix so values like `999.99995 Ω` render as `1.000 000 kΩ` instead of `1000.000 0 Ω`.
    let round_scale = 10.0_f64.powi(frac_digits as i32);
    if (scaled.abs() * round_scale).round() / round_scale >= 1000.0 {
        let next_prefix = match prefix {
            "n" => Some("µ"),
            "µ" => Some("m"),
            "m" => Some(""),
            "" if is_ohm => Some("k"),
            "k" => Some("M"),
            _ => None,
        };
        if let Some(np) = next_prefix {
            scaled *= 1e-3;
            prefix = np;
            frac_digits = calc_frac_digits(scaled);
        }
    }
    let scaled_clean = if scaled.abs() < 0.5 * 10.0_f64.powi(-(frac_digits as i32)) {
        0.0
    } else {
        scaled
    };
    let raw = if force_sign && !is_ohm {
        format!("{scaled_clean:+.frac_digits$}")
    } else {
        format!("{scaled_clean:.frac_digits$}")
    };
    let grouped = group_fractional_digits(&raw);
    if u.is_empty() {
        format!("{grouped} {prefix}").trim().to_string()
    } else {
        format!("{grouped} {prefix}{u}")
    }
}

/// Strips meaningless trailing zeros (and any exposed grouping spaces or decimal point)
/// from a formatted metrology readout or numeric value while preserving sign, exponent,
/// and unit suffix.
///
/// Examples:
/// - `"+10.000 000 0 V"` -> `"+10 V"`
/// - `"+10.000 014 0 V"` -> `"+10.000 014 V"`
/// - `"+0.000 000 V"` -> `"0 V"`
/// - `"100.000 00 Ω"` -> `"100 Ω"`
/// - `"+1.000000E+01 V"` -> `"+1E+01 V"`
/// - `"+46.00 ppm"` -> `"+46 ppm"`
pub fn trim_trailing_zeros_in_readout(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let (lead_prefix, rest) = if let Some(r) = trimmed.strip_prefix('±') {
        ("±", r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        ("+", r)
    } else if let Some(r) = trimmed.strip_prefix('-') {
        ("-", r)
    } else {
        ("", trimmed)
    };
    let mut split_at = rest.len();
    let chars: Vec<(usize, char)> = rest.char_indices().collect();
    for (pos, &(byte_idx, ch)) in chars.iter().enumerate() {
        if ch == ' ' {
            let next_non_space = chars[pos + 1..]
                .iter()
                .find(|&&(_, c)| c != ' ')
                .map(|&(_, c)| c);
            if !next_non_space.is_some_and(|c| c.is_ascii_digit()) {
                split_at = byte_idx;
                break;
            }
        } else if !ch.is_ascii_digit()
            && ch != '.'
            && ch != 'e'
            && ch != 'E'
            && ch != '+'
            && ch != '-'
        {
            split_at = byte_idx;
            break;
        }
    }
    let num_part = &rest[..split_at];
    let suffix_part = &rest[split_at..];

    // Handle optional scientific exponent (`E+01` / `e-03`)
    let (mantissa, exp_part) = if let Some(e_idx) = num_part.find(['e', 'E']) {
        (&num_part[..e_idx], &num_part[e_idx..])
    } else {
        (num_part, "")
    };

    let clean_mantissa = if let Some((int_p, frac_p)) = mantissa.split_once('.') {
        let mut frac = frac_p;
        loop {
            let next = frac.trim_end_matches('0').trim_end_matches(' ');
            if next.len() == frac.len() {
                break;
            }
            frac = next;
        }
        if frac.is_empty() {
            int_p.to_string()
        } else {
            format!("{int_p}.{frac}")
        }
    } else {
        mantissa.to_string()
    };

    // Normalize "+0" / "-0" to "0" (keep "±0")
    let out_prefix =
        if clean_mantissa == "0" && exp_part.is_empty() && matches!(lead_prefix, "+" | "-") {
            ""
        } else {
            lead_prefix
        };

    format!("{out_prefix}{clean_mantissa}{exp_part}{suffix_part}")
}

/// Formats a finite value with at most `max_decimals` fractional digits and no meaningless trailing zeros.
pub fn format_compact_decimal(value: f64, max_decimals: usize) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let v = if value == 0.0 { 0.0 } else { value };
    let s = format!("{v:.max_decimals$}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed == "-" || trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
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
    let trimmed = if trimmed == "-0" || trimmed == "-" || trimmed.is_empty() {
        "0"
    } else {
        trimmed
    };
    format!("{trimmed} {prefix}{u}")
}

/// Formats frequency cleanly (`0.0` -> `"DC"`, `1000.0` -> `"1 kHz"`, `50000.0` -> `"50 kHz"`).
pub fn format_frequency(freq_hz: f64) -> String {
    if freq_hz <= 0.0 {
        "DC".to_string()
    } else if freq_hz >= 1e6 || (freq_hz * 1e-3 * 1_000.0).round() / 1_000.0 >= 1_000.0 {
        let m = freq_hz * 1e-6;
        format!(
            "{} MHz",
            format!("{m:.3}")
                .trim_end_matches('0')
                .trim_end_matches('.')
        )
    } else if freq_hz >= 1e3 || (freq_hz * 100.0).round() / 100.0 >= 1_000.0 {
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

/// Formats an integer entry count with compact engineering SI suffixes (`k`, `M`, `G`)
/// for UI label tags and badges (e.g. `999` -> `"999"`, `19538` -> `"19.5k"`,
/// `20000000` -> `"20.0M"`).
pub fn format_count_eng(count: usize) -> String {
    if count < 1_000 {
        return count.to_string();
    }
    let (scaled, suffix) = if count >= 999_500_000 {
        (count as f64 / 1_000_000_000.0, "G")
    } else if count >= 999_500 {
        (count as f64 / 1_000_000.0, "M")
    } else {
        (count as f64 / 1_000.0, "k")
    };
    if (scaled * 10.0).round() >= 1_000.0 {
        format!("{scaled:.0}{suffix}")
    } else if (scaled * 100.0).round() >= 1_000.0 {
        format!("{scaled:.1}{suffix}")
    } else {
        format!("{scaled:.2}{suffix}")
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

    #[test]
    fn engineering_count_formatting_uses_compact_si_letters() {
        assert_eq!(format_count_eng(0), "0");
        assert_eq!(format_count_eng(999), "999");
        assert_eq!(format_count_eng(1_000), "1.00k");
        assert_eq!(format_count_eng(19_538), "19.5k");
        assert_eq!(format_count_eng(123_456), "123k");
        assert_eq!(format_count_eng(1_234_567), "1.23M");
        assert_eq!(format_count_eng(20_000_000), "20.0M");
        assert_eq!(format_count_eng(999_999), "1.00M");
    }

    #[test]
    fn formatters_never_emit_negative_zero() {
        assert!(!format_metrology_reading(-0.0, "V", 7, false, true).starts_with('-'));
        assert!(!format_metrology_reading(-0.0, "V", 7, false, false).starts_with('-'));
        assert!(!format_metrology_reading(-1e-16, "V", 7, false, false).starts_with('-'));
        assert_eq!(format_setpoint(-1e-15, "V"), "0 µV");
    }

    #[test]
    fn trim_trailing_zeros_in_readout_strips_meaningless_zeros() {
        assert_eq!(trim_trailing_zeros_in_readout("+10.000 000 0 V"), "+10 V");
        assert_eq!(
            trim_trailing_zeros_in_readout("+10.000 014 0 V"),
            "+10.000 014 V"
        );
        assert_eq!(
            trim_trailing_zeros_in_readout("+10.000 014 2 V"),
            "+10.000 014 2 V"
        );
        assert_eq!(trim_trailing_zeros_in_readout("+0.000 000 V"), "0 V");
        assert_eq!(trim_trailing_zeros_in_readout("100.000 00 Ω"), "100 Ω");
        assert_eq!(
            trim_trailing_zeros_in_readout("+1.000000E+01 V"),
            "+1E+01 V"
        );
        assert_eq!(trim_trailing_zeros_in_readout("+46.00 ppm"), "+46 ppm");
        assert_eq!(trim_trailing_zeros_in_readout("±6.00 ppm"), "±6 ppm");
        assert_eq!(trim_trailing_zeros_in_readout("±6.25 ppm"), "±6.25 ppm");
    }

    #[test]
    fn formatters_promote_prefix_at_rounding_boundaries() {
        assert_eq!(format_frequency(999.995), "1 kHz");
        assert_eq!(format_frequency(999_999.5), "1 MHz");
        assert_eq!(
            format_metrology_reading(999.999_95, "OHM", 7, false, false),
            "1.000 000 kΩ"
        );
        assert_eq!(
            format_metrology_reading(999_999.95, "OHM", 7, false, false),
            "1.000 000 MΩ"
        );
        // Voltage keeps 1000 V bench convention (no kV prefix)
        assert_eq!(
            format_metrology_reading(1000.0, "V", 8, true, false),
            "+1000.000 0 V"
        );
    }
}
