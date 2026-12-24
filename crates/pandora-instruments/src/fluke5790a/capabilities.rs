//! Fluke 5790A voltage range table, range selection and shunt defaults.

use super::Fluke5790AInput;

/// Minimum measurable input floor on the Fluke 5790A lowest `2.2 mV` thermal RMS range (`600 µV`).
/// Inputs `< 600 µV` (such as `0 V` zero checks) return `status == 5` (`LLLLLLLL` Value Underrange).
pub const FLUKE_5790A_MIN_MEASURABLE_V: f64 = 600e-6;

/// Software input ceiling (`1200.0 V rms`) for Fluke 5790A/5790B `INPUT1` and `INPUT2`,
/// matching the transport gate (`WriteGateMode::ExtendedStandardOutput`).
///
/// Per the Fluke 5790A/5790B OEM manuals, the top nominal range is `1000 V` (`1050 V rms`
/// upper range limit) and the **Maximum Non-destructive Input** rating on `INPUT 1` / `INPUT 2`
/// is `1200 V rms` (`1 × 10⁸ V·Hz` volt-hertz product).
pub const FLUKE_5790A_MAX_INPUT_RMS_V: f64 = 1200.0;

pub const FLUKE_5790A_RANGES_V: [f64; 13] = [
    0.0022, 0.007, 0.022, 0.07, 0.22, 0.7, 2.2, 7.0, 22.0, 70.0, 220.0, 700.0, 1000.0,
];

/// All 13 physical Fluke 5790A full-scale voltage ranges (`2.2 mV` through `1000 V`).
pub const FLUKE_5790A_VOLTAGE_RANGES_V: &[(f64, &str)] = &[
    (0.0022, "2.2 mV"),
    (0.007, "7 mV"),
    (0.022, "22 mV"),
    (0.07, "70 mV"),
    (0.22, "220 mV"),
    (0.7, "700 mV"),
    (2.2, "2.2 V"),
    (7.0, "7 V"),
    (22.0, "22 V"),
    (70.0, "70 V"),
    (220.0, "220 V"),
    (700.0, "700 V"),
    (1000.0, "1000 V"),
];

pub const FLUKE_5790A_RANGE_LABELS: &[(f64, &str)] = FLUKE_5790A_VOLTAGE_RANGES_V;

/// Snaps `|volts|` upward to the smallest covering physical Fluke 5790A range in
/// [`FLUKE_5790A_VOLTAGE_RANGES_V`] (`2.2 mV` .. `700 V`, or `1000.0` if `> 700.0`).
pub fn covering_5790a_range(volts: f64) -> f64 {
    let abs_v = volts.abs();
    for &(r, _) in FLUKE_5790A_VOLTAGE_RANGES_V {
        if abs_v <= r * (1.0 + 1e-9) {
            return r;
        }
    }
    1000.0
}

/// Formats a Fluke 5790A full-scale range voltage into clean metrology notation (`"2.2 mV"` .. `"1000 V"`).
pub fn format_5790a_range_label(range_v: f64) -> String {
    let abs_r = range_v.abs();
    for &(nom, lbl) in FLUKE_5790A_RANGE_LABELS {
        if (abs_r - nom).abs() <= nom * 0.02 {
            return lbl.to_string();
        }
    }
    if abs_r < 1.0 {
        format!(
            "{} mV",
            crate::units::format_trimmed_value(abs_r * 1000.0, 3)
        )
    } else {
        format!("{} V", crate::units::format_trimmed_value(abs_r, 3))
    }
}

/// Selects the covering Fluke 5790A range (`2.2 mV` through `1000 V`) for a nominal voltage.
pub fn covering_5790a_range_v(nominal_volts: f64, input: Fluke5790AInput) -> f64 {
    let abs_v = nominal_volts.abs();
    let max_allowed = match input {
        Fluke5790AInput::Shunt => 0.7,
        Fluke5790AInput::Wbnd => 7.0,
        Fluke5790AInput::Input1 | Fluke5790AInput::Input2 => 1000.0,
    };
    for &r in &FLUKE_5790A_RANGES_V {
        if r <= max_allowed + 1e-9 && abs_v <= r * 1.01 {
            return r;
        }
    }
    max_allowed
}

/// Canonical Fluke A40B Precision Current Shunt nominal resistances (Ohms) by full-scale current,
/// producing ~0.4 V..0.8 V nominal shunt voltage (`V = I * R`) for the 5790A `INPUT1`/`SHUNT` input.
pub fn default_a40b_shunt_ohms_for_current(amps: f64) -> f64 {
    let a = amps.abs();
    if a <= 250e-6 {
        1000.0
    } else if a <= 2.5e-3 {
        100.0
    } else if a <= 25e-3 {
        10.0
    } else if a <= 250e-3 {
        1.0
    } else if a <= 1.2 {
        0.5
    } else if a <= 2.5 {
        0.2
    } else if a <= 5.5 {
        0.1
    } else {
        0.04
    }
}
