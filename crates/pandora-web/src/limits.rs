//! Limits shared by the GUI controls and by the loaders that read the same settings from files.
//!
//! Each range is written once here. The drag controls use the constants as their range, and the
//! loaders (saved settings, snapshots, presets) use the `bound_*` functions so a hand-edited or
//! old file cannot put a value into a run that the controls would never allow. A value that is
//! not a number falls back to the default; an infinite value is held to the nearest bound.

use pandora_core::protocol::{Artifact3458AConfig, ExtendedStandardsConfig};

/// Lowest integration time, in power-line cycles.
pub const NPLC_MIN: f64 = 0.001;
/// Highest integration time, in power-line cycles.
pub const NPLC_MAX: f64 = 1000.0;
/// Integration time used when a file holds a value that is not a number.
pub const NPLC_DEFAULT: f64 = 10.0;

/// Lowest 3458A 10 V reference value, in volts.
pub const ARTIFACT_10V_MIN: f64 = 9.5;
/// Highest 3458A 10 V reference value, in volts.
pub const ARTIFACT_10V_MAX: f64 = 10.5;
/// Lowest 3458A 10 kΩ reference value, in ohms.
pub const ARTIFACT_10K_OHM_MIN: f64 = 9500.0;
/// Highest 3458A 10 kΩ reference value, in ohms.
pub const ARTIFACT_10K_OHM_MAX: f64 = 10500.0;

/// Lowest external shunt resistance, in ohms.
pub const SHUNT_OHMS_MIN: f64 = 0.001;
/// Highest external shunt resistance, in ohms.
pub const SHUNT_OHMS_MAX: f64 = 10.0;
/// External shunt resistance used by default and when a file holds a value that is not a number.
pub const SHUNT_OHMS_DEFAULT: f64 = 0.1;

/// Fewest readings taken at one point.
pub const READINGS_PER_POINT_MIN: usize = 1;
/// Most readings taken at one point.
pub const READINGS_PER_POINT_MAX: usize = 1_000_000;

/// Shortest 3458A ohms OCOMP delay, in seconds.
pub const OCOMP_DELAY_MIN_SECS: f64 = 0.0;
/// Longest 3458A ohms OCOMP delay, in seconds.
pub const OCOMP_DELAY_MAX_SECS: f64 = 5.0;
/// OCOMP delay used when a file holds a value that is not a number (the run default).
pub const OCOMP_DELAY_DEFAULT_SECS: f64 = 0.2;

/// Lowest high-current shunt resistance, in ohms.
pub const HIGH_CURRENT_SHUNT_OHMS_MIN: f64 = 0.0001;
/// Highest high-current shunt resistance, in ohms.
pub const HIGH_CURRENT_SHUNT_OHMS_MAX: f64 = 1000.0;

fn bound(value: f64, min: f64, max: f64, default: f64) -> f64 {
    if value.is_nan() {
        default
    } else {
        value.clamp(min, max)
    }
}

/// Holds a loaded integration time to the control's range.
pub fn bound_nplc(nplc: f64) -> f64 {
    bound(nplc, NPLC_MIN, NPLC_MAX, NPLC_DEFAULT)
}

/// Holds a loaded external shunt resistance to the control's range.
pub fn bound_shunt_ohms(ohms: f64) -> f64 {
    bound(ohms, SHUNT_OHMS_MIN, SHUNT_OHMS_MAX, SHUNT_OHMS_DEFAULT)
}

/// Holds a loaded readings-per-point count to the control's range.
pub fn bound_readings_per_point(readings: usize) -> usize {
    readings.clamp(READINGS_PER_POINT_MIN, READINGS_PER_POINT_MAX)
}

/// Holds a loaded OCOMP delay to the control's range.
pub fn bound_ocomp_delay_secs(secs: f64) -> f64 {
    bound(
        secs,
        OCOMP_DELAY_MIN_SECS,
        OCOMP_DELAY_MAX_SECS,
        OCOMP_DELAY_DEFAULT_SECS,
    )
}

/// Holds the loaded high-current shunt value to the control's range; a value that is not a number
/// becomes the default.
pub fn bound_high_current_shunt(standards: &mut ExtendedStandardsConfig) {
    standards.high_current_shunt_ohms = bound(
        standards.high_current_shunt_ohms,
        HIGH_CURRENT_SHUNT_OHMS_MIN,
        HIGH_CURRENT_SHUNT_OHMS_MAX,
        ExtendedStandardsConfig::default().high_current_shunt_ohms,
    );
}

/// Holds the loaded 3458A 10 V and 10 kΩ reference values to the controls' ranges.
pub fn bound_artifact_3458a(artifact: &mut Artifact3458AConfig) {
    let default = Artifact3458AConfig::default();
    artifact.exact_10v = bound(
        artifact.exact_10v,
        ARTIFACT_10V_MIN,
        ARTIFACT_10V_MAX,
        default.exact_10v,
    );
    artifact.exact_10k_ohm = bound(
        artifact.exact_10k_ohm,
        ARTIFACT_10K_OHM_MIN,
        ARTIFACT_10K_OHM_MAX,
        default.exact_10k_ohm,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nplc_is_held_to_the_control_range() {
        assert_eq!(bound_nplc(1e9), NPLC_MAX);
        assert_eq!(bound_nplc(0.0), NPLC_MIN);
        assert_eq!(bound_nplc(f64::INFINITY), NPLC_MAX);
        assert_eq!(bound_nplc(f64::NEG_INFINITY), NPLC_MIN);
        assert_eq!(bound_nplc(f64::NAN), NPLC_DEFAULT);
        assert_eq!(bound_nplc(25.0), 25.0);
    }

    #[test]
    fn shunt_ohms_is_held_to_the_control_range() {
        assert_eq!(bound_shunt_ohms(500.0), SHUNT_OHMS_MAX);
        assert_eq!(bound_shunt_ohms(-1.0), SHUNT_OHMS_MIN);
        assert_eq!(bound_shunt_ohms(f64::INFINITY), SHUNT_OHMS_MAX);
        assert_eq!(bound_shunt_ohms(f64::NAN), SHUNT_OHMS_DEFAULT);
        assert_eq!(bound_shunt_ohms(0.25), 0.25);
    }

    #[test]
    fn readings_per_point_is_held_to_the_control_range() {
        assert_eq!(bound_readings_per_point(0), READINGS_PER_POINT_MIN);
        assert_eq!(bound_readings_per_point(5_000_000), READINGS_PER_POINT_MAX);
        assert_eq!(bound_readings_per_point(50_000), 50_000);
    }

    #[test]
    fn ocomp_delay_is_held_to_the_control_range() {
        assert_eq!(bound_ocomp_delay_secs(7.5), OCOMP_DELAY_MAX_SECS);
        assert_eq!(bound_ocomp_delay_secs(-1.0), OCOMP_DELAY_MIN_SECS);
        assert_eq!(bound_ocomp_delay_secs(f64::INFINITY), OCOMP_DELAY_MAX_SECS);
        assert_eq!(bound_ocomp_delay_secs(f64::NAN), OCOMP_DELAY_DEFAULT_SECS);
        assert_eq!(bound_ocomp_delay_secs(2.5), 2.5);
    }

    #[test]
    fn high_current_shunt_is_held_to_the_control_range() {
        let mut s = ExtendedStandardsConfig {
            high_current_shunt_ohms: 5000.0,
            ..ExtendedStandardsConfig::default()
        };
        bound_high_current_shunt(&mut s);
        assert_eq!(s.high_current_shunt_ohms, HIGH_CURRENT_SHUNT_OHMS_MAX);
        s.high_current_shunt_ohms = 0.0;
        bound_high_current_shunt(&mut s);
        assert_eq!(s.high_current_shunt_ohms, HIGH_CURRENT_SHUNT_OHMS_MIN);
        s.high_current_shunt_ohms = f64::NAN;
        bound_high_current_shunt(&mut s);
        assert_eq!(s.high_current_shunt_ohms, 0.1);
        s.high_current_shunt_ohms = 0.25;
        bound_high_current_shunt(&mut s);
        assert_eq!(s.high_current_shunt_ohms, 0.25);
    }

    #[test]
    fn artifact_values_are_held_to_the_control_ranges() {
        let mut a = Artifact3458AConfig {
            exact_10v: 99.0,
            exact_10k_ohm: 1.0,
            ..Artifact3458AConfig::default()
        };
        bound_artifact_3458a(&mut a);
        assert_eq!(a.exact_10v, ARTIFACT_10V_MAX);
        assert_eq!(a.exact_10k_ohm, ARTIFACT_10K_OHM_MIN);

        a.exact_10v = f64::NAN;
        a.exact_10k_ohm = f64::NAN;
        bound_artifact_3458a(&mut a);
        assert_eq!(a.exact_10v, 10.0);
        assert_eq!(a.exact_10k_ohm, 10_000.0);

        a.exact_10v = 10.000_123;
        a.exact_10k_ohm = 10_000.015;
        bound_artifact_3458a(&mut a);
        assert_eq!(a.exact_10v, 10.000_123);
        assert_eq!(a.exact_10k_ohm, 10_000.015);
    }
}
