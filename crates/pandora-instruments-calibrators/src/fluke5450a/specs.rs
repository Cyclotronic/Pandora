//! Published 4-wire and 2-wire accuracy, stability, temperature coefficient,
//! and maximum current/voltage specifications for the Fluke 5450A Resistance Calibrator.

use serde::{Deserialize, Serialize};

/// Specification interval for the Fluke 5450A Resistance Calibrator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5450aCalWindow {
    /// 24 hours, 23 °C ± 1 °C, <= 70% RH.
    Hours24,
    /// 90 days, 23 °C ± 1 °C, <= 70% RH.
    Days90Tight,
    /// 90 days, 23 °C ± 5 °C, <= 70% RH (default).
    #[default]
    Days90,
    /// 1 year, 23 °C ± 5 °C, <= 70% RH.
    Year1,
}

/// Complete specification record for `SHORT` (0 Ω) or one of the 17 cardinal outputs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fluke5450aCardinalSpec {
    /// Nominal resistance in ohms (`0.0` for `SHORT`).
    pub nominal_ohms: f64,
    pub label: &'static str,
    /// Nominal manufacturing tolerance around cardinal value (±ppm).
    pub nominal_tolerance_ppm: f64,
    /// Normal operating current lower limit `I_L` (A) for full 4-wire accuracy.
    pub normal_i_min_a: f64,
    /// Normal operating current upper limit `I_U` (A) for full 4-wire accuracy.
    pub normal_i_max_a: f64,
    /// Maximum non-damaging DC current `I_max` (A).
    pub max_current_a: f64,
    /// Maximum non-damaging DC voltage `V_max` (V).
    pub max_voltage_v: f64,
    /// 4-wire absolute uncertainty (±ppm; `0.0` for SHORT which uses `short_abs_mohm`).
    pub abs_uncert_24h_ppm: f64,
    pub abs_uncert_90d_1c_ppm: f64,
    pub abs_uncert_90d_5c_ppm: f64,
    pub abs_uncert_1y_5c_ppm: f64,
    /// 4-wire stability (±ppm).
    pub stability_24h_ppm: f64,
    pub stability_90d_1c_ppm: f64,
    pub stability_90d_5c_ppm: f64,
    pub stability_1y_5c_ppm: f64,
    /// High-humidity (70%..80% RH) 4-wire absolute uncertainty for > 190 kΩ (±ppm).
    pub abs_uncert_80rh_90d_ppm: Option<f64>,
    pub abs_uncert_80rh_1y_ppm: Option<f64>,
    /// Temperature coefficient outside 18..28 °C (±ppm/°C).
    pub tempco_ppm_per_c: f64,
    /// 2-wire additive error (mΩ) for 90-day 23±5 °C (`0.0` above 190 kΩ).
    pub two_wire_add_90d_mohm: f64,
    /// 2-wire additive error (mΩ) for 24-hour enhanced compensation (`0.0` above 190 kΩ).
    pub two_wire_add_24h_mohm: f64,
    /// Minimum test current for 2-wire specification (A).
    pub two_wire_min_current_a: f64,
    /// Absolute floor uncertainty in mΩ for `SHORT` (`0.1` mΩ).
    pub short_abs_mohm: f64,
}

/// Complete Fluke 5450A specification table (`SHORT` + all 17 cardinal resistances).
pub const FLUKE_5450A_SPECS: [Fluke5450aCardinalSpec; 18] = [
    Fluke5450aCardinalSpec {
        nominal_ohms: 0.0,
        label: "SHORT",
        nominal_tolerance_ppm: 0.0,
        normal_i_min_a: 10.0e-3,
        normal_i_max_a: 500.0e-3,
        max_current_a: 500.0e-3,
        max_voltage_v: 0.25,
        abs_uncert_24h_ppm: 0.0,
        abs_uncert_90d_1c_ppm: 0.0,
        abs_uncert_90d_5c_ppm: 0.0,
        abs_uncert_1y_5c_ppm: 0.0,
        stability_24h_ppm: 0.0,
        stability_90d_1c_ppm: 0.0,
        stability_90d_5c_ppm: 0.0,
        stability_1y_5c_ppm: 0.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 0.0,
        two_wire_add_90d_mohm: 0.0,
        two_wire_add_24h_mohm: 0.0,
        two_wire_min_current_a: 1.0e-3,
        short_abs_mohm: 0.1,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 1.0,
        label: "1 Ω",
        nominal_tolerance_ppm: 1000.0,
        normal_i_min_a: 10.0e-3,
        normal_i_max_a: 100.0e-3,
        max_current_a: 400.0e-3,
        max_voltage_v: 0.4,
        abs_uncert_24h_ppm: 50.0,
        abs_uncert_90d_1c_ppm: 62.0,
        abs_uncert_90d_5c_ppm: 75.0,
        abs_uncert_1y_5c_ppm: 110.0,
        stability_24h_ppm: 30.0,
        stability_90d_1c_ppm: 42.0,
        stability_90d_5c_ppm: 55.0,
        stability_1y_5c_ppm: 90.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 6.0,
        two_wire_add_90d_mohm: 25.0,
        two_wire_add_24h_mohm: 12.0,
        two_wire_min_current_a: 1.0e-3,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 1.9,
        label: "1.9 Ω",
        nominal_tolerance_ppm: 1000.0,
        normal_i_min_a: 10.0e-3,
        normal_i_max_a: 75.0e-3,
        max_current_a: 300.0e-3,
        max_voltage_v: 0.57,
        abs_uncert_24h_ppm: 40.0,
        abs_uncert_90d_1c_ppm: 52.0,
        abs_uncert_90d_5c_ppm: 65.0,
        abs_uncert_1y_5c_ppm: 100.0,
        stability_24h_ppm: 20.0,
        stability_90d_1c_ppm: 32.0,
        stability_90d_5c_ppm: 45.0,
        stability_1y_5c_ppm: 80.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 6.0,
        two_wire_add_90d_mohm: 25.0,
        two_wire_add_24h_mohm: 12.0,
        two_wire_min_current_a: 1.0e-3,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 10.0,
        label: "10 Ω",
        nominal_tolerance_ppm: 500.0,
        normal_i_min_a: 10.0e-3,
        normal_i_max_a: 25.0e-3,
        max_current_a: 100.0e-3,
        max_voltage_v: 1.0,
        abs_uncert_24h_ppm: 18.0,
        abs_uncert_90d_1c_ppm: 20.5,
        abs_uncert_90d_5c_ppm: 25.0,
        abs_uncert_1y_5c_ppm: 33.0,
        stability_24h_ppm: 7.0,
        stability_90d_1c_ppm: 9.5,
        stability_90d_5c_ppm: 14.0,
        stability_1y_5c_ppm: 22.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 2.5,
        two_wire_add_90d_mohm: 20.0,
        two_wire_add_24h_mohm: 10.0,
        two_wire_min_current_a: 1.0e-3,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 19.0,
        label: "19 Ω",
        nominal_tolerance_ppm: 500.0,
        normal_i_min_a: 10.0e-3,
        normal_i_max_a: 25.0e-3,
        max_current_a: 100.0e-3,
        max_voltage_v: 1.9,
        abs_uncert_24h_ppm: 16.0,
        abs_uncert_90d_1c_ppm: 18.5,
        abs_uncert_90d_5c_ppm: 23.0,
        abs_uncert_1y_5c_ppm: 31.0,
        stability_24h_ppm: 5.0,
        stability_90d_1c_ppm: 7.5,
        stability_90d_5c_ppm: 12.0,
        stability_1y_5c_ppm: 20.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 2.5,
        two_wire_add_90d_mohm: 20.0,
        two_wire_add_24h_mohm: 10.0,
        two_wire_min_current_a: 1.0e-3,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 100.0,
        label: "100 Ω",
        nominal_tolerance_ppm: 175.0,
        normal_i_min_a: 10.0e-3,
        normal_i_max_a: 15.0e-3,
        max_current_a: 25.0e-3,
        max_voltage_v: 2.5,
        abs_uncert_24h_ppm: 7.5,
        abs_uncert_90d_1c_ppm: 9.0,
        abs_uncert_90d_5c_ppm: 11.0,
        abs_uncert_1y_5c_ppm: 16.0,
        stability_24h_ppm: 2.0,
        stability_90d_1c_ppm: 3.5,
        stability_90d_5c_ppm: 5.5,
        stability_1y_5c_ppm: 10.5,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 25.0,
        two_wire_add_24h_mohm: 12.0,
        two_wire_min_current_a: 1.0e-3,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 190.0,
        label: "190 Ω",
        nominal_tolerance_ppm: 150.0,
        normal_i_min_a: 10.0e-3,
        normal_i_max_a: 15.0e-3,
        max_current_a: 25.0e-3,
        max_voltage_v: 4.75,
        abs_uncert_24h_ppm: 7.0,
        abs_uncert_90d_1c_ppm: 8.5,
        abs_uncert_90d_5c_ppm: 10.5,
        abs_uncert_1y_5c_ppm: 15.5,
        stability_24h_ppm: 1.5,
        stability_90d_1c_ppm: 3.0,
        stability_90d_5c_ppm: 5.0,
        stability_1y_5c_ppm: 10.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 25.0,
        two_wire_add_24h_mohm: 12.0,
        two_wire_min_current_a: 1.0e-3,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 1.0e3,
        label: "1 kΩ",
        nominal_tolerance_ppm: 100.0,
        normal_i_min_a: 700.0e-6,
        normal_i_max_a: 2.5e-3,
        max_current_a: 10.0e-3,
        max_voltage_v: 10.0,
        abs_uncert_24h_ppm: 5.5,
        abs_uncert_90d_1c_ppm: 7.0,
        abs_uncert_90d_5c_ppm: 8.5,
        abs_uncert_1y_5c_ppm: 13.5,
        stability_24h_ppm: 2.0,
        stability_90d_1c_ppm: 3.5,
        stability_90d_5c_ppm: 5.0,
        stability_1y_5c_ppm: 10.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 100.0,
        two_wire_add_24h_mohm: 35.0,
        two_wire_min_current_a: 100.0e-6,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 1.9e3,
        label: "1.9 kΩ",
        nominal_tolerance_ppm: 100.0,
        normal_i_min_a: 500.0e-6,
        normal_i_max_a: 2.5e-3,
        max_current_a: 10.0e-3,
        max_voltage_v: 19.0,
        abs_uncert_24h_ppm: 5.0,
        abs_uncert_90d_1c_ppm: 6.5,
        abs_uncert_90d_5c_ppm: 8.0,
        abs_uncert_1y_5c_ppm: 13.0,
        stability_24h_ppm: 1.5,
        stability_90d_1c_ppm: 3.0,
        stability_90d_5c_ppm: 4.5,
        stability_1y_5c_ppm: 9.5,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 100.0,
        two_wire_add_24h_mohm: 35.0,
        two_wire_min_current_a: 100.0e-6,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 10.0e3,
        label: "10 kΩ",
        nominal_tolerance_ppm: 60.0,
        normal_i_min_a: 50.0e-6,
        normal_i_max_a: 1.0e-3,
        max_current_a: 2.5e-3,
        max_voltage_v: 25.0,
        abs_uncert_24h_ppm: 5.0,
        abs_uncert_90d_1c_ppm: 6.5,
        abs_uncert_90d_5c_ppm: 8.0,
        abs_uncert_1y_5c_ppm: 13.0,
        stability_24h_ppm: 2.0,
        stability_90d_1c_ppm: 3.5,
        stability_90d_5c_ppm: 5.0,
        stability_1y_5c_ppm: 10.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 200.0,
        two_wire_add_24h_mohm: 125.0,
        two_wire_min_current_a: 10.0e-6,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 19.0e3,
        label: "19 kΩ",
        nominal_tolerance_ppm: 50.0,
        normal_i_min_a: 50.0e-6,
        normal_i_max_a: 1.0e-3,
        max_current_a: 2.5e-3,
        max_voltage_v: 47.5,
        abs_uncert_24h_ppm: 4.5,
        abs_uncert_90d_1c_ppm: 6.0,
        abs_uncert_90d_5c_ppm: 7.5,
        abs_uncert_1y_5c_ppm: 12.5,
        stability_24h_ppm: 1.5,
        stability_90d_1c_ppm: 3.0,
        stability_90d_5c_ppm: 4.5,
        stability_1y_5c_ppm: 9.5,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 200.0,
        two_wire_add_24h_mohm: 125.0,
        two_wire_min_current_a: 10.0e-6,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 100.0e3,
        label: "100 kΩ",
        nominal_tolerance_ppm: 50.0,
        normal_i_min_a: 5.0e-6,
        normal_i_max_a: 250.0e-6,
        max_current_a: 500.0e-6,
        max_voltage_v: 50.0,
        abs_uncert_24h_ppm: 6.0,
        abs_uncert_90d_1c_ppm: 7.5,
        abs_uncert_90d_5c_ppm: 9.0,
        abs_uncert_1y_5c_ppm: 14.0,
        stability_24h_ppm: 2.0,
        stability_90d_1c_ppm: 3.5,
        stability_90d_5c_ppm: 5.0,
        stability_1y_5c_ppm: 10.0,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 1000.0,
        two_wire_add_24h_mohm: 1000.0,
        two_wire_min_current_a: 1.0e-6,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 190.0e3,
        label: "190 kΩ",
        nominal_tolerance_ppm: 50.0,
        normal_i_min_a: 5.0e-6,
        normal_i_max_a: 250.0e-6,
        max_current_a: 250.0e-6,
        max_voltage_v: 50.0,
        abs_uncert_24h_ppm: 5.5,
        abs_uncert_90d_1c_ppm: 7.0,
        abs_uncert_90d_5c_ppm: 8.5,
        abs_uncert_1y_5c_ppm: 13.5,
        stability_24h_ppm: 1.5,
        stability_90d_1c_ppm: 3.0,
        stability_90d_5c_ppm: 4.5,
        stability_1y_5c_ppm: 9.5,
        abs_uncert_80rh_90d_ppm: None,
        abs_uncert_80rh_1y_ppm: None,
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 1000.0,
        two_wire_add_24h_mohm: 1000.0,
        two_wire_min_current_a: 1.0e-6,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 1.0e6,
        label: "1 MΩ",
        nominal_tolerance_ppm: 50.0,
        normal_i_min_a: 5.0e-6,
        normal_i_max_a: 50.0e-6,
        max_current_a: 50.0e-6,
        max_voltage_v: 50.0,
        abs_uncert_24h_ppm: 7.5,
        abs_uncert_90d_1c_ppm: 10.0,
        abs_uncert_90d_5c_ppm: 11.5,
        abs_uncert_1y_5c_ppm: 19.0,
        stability_24h_ppm: 2.5,
        stability_90d_1c_ppm: 5.0,
        stability_90d_5c_ppm: 6.5,
        stability_1y_5c_ppm: 14.0,
        abs_uncert_80rh_90d_ppm: Some(12.5),
        abs_uncert_80rh_1y_ppm: Some(20.0),
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 0.0,
        two_wire_add_24h_mohm: 0.0,
        two_wire_min_current_a: 0.0,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 1.9e6,
        label: "1.9 MΩ",
        nominal_tolerance_ppm: 50.0,
        normal_i_min_a: 5.0e-6,
        normal_i_max_a: 25.0e-6,
        max_current_a: 25.0e-6,
        max_voltage_v: 50.0,
        abs_uncert_24h_ppm: 7.5,
        abs_uncert_90d_1c_ppm: 10.0,
        abs_uncert_90d_5c_ppm: 11.5,
        abs_uncert_1y_5c_ppm: 19.0,
        stability_24h_ppm: 2.5,
        stability_90d_1c_ppm: 5.0,
        stability_90d_5c_ppm: 6.5,
        stability_1y_5c_ppm: 14.0,
        abs_uncert_80rh_90d_ppm: Some(13.5),
        abs_uncert_80rh_1y_ppm: Some(21.0),
        tempco_ppm_per_c: 1.5,
        two_wire_add_90d_mohm: 0.0,
        two_wire_add_24h_mohm: 0.0,
        two_wire_min_current_a: 0.0,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 10.0e6,
        label: "10 MΩ",
        nominal_tolerance_ppm: 100.0,
        normal_i_min_a: 0.5e-6,
        normal_i_max_a: 5.0e-6,
        max_current_a: 5.0e-6,
        max_voltage_v: 50.0,
        abs_uncert_24h_ppm: 16.0,
        abs_uncert_90d_1c_ppm: 24.0,
        abs_uncert_90d_5c_ppm: 26.0,
        abs_uncert_1y_5c_ppm: 50.0,
        stability_24h_ppm: 10.0,
        stability_90d_1c_ppm: 18.0,
        stability_90d_5c_ppm: 20.0,
        stability_1y_5c_ppm: 44.0,
        abs_uncert_80rh_90d_ppm: Some(36.0),
        abs_uncert_80rh_1y_ppm: Some(60.0),
        tempco_ppm_per_c: 3.0,
        two_wire_add_90d_mohm: 0.0,
        two_wire_add_24h_mohm: 0.0,
        two_wire_min_current_a: 0.0,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 19.0e6,
        label: "19 MΩ",
        nominal_tolerance_ppm: 100.0,
        normal_i_min_a: 0.25e-6,
        normal_i_max_a: 2.5e-6,
        max_current_a: 2.5e-6,
        max_voltage_v: 50.0,
        abs_uncert_24h_ppm: 20.0,
        abs_uncert_90d_1c_ppm: 28.0,
        abs_uncert_90d_5c_ppm: 30.0,
        abs_uncert_1y_5c_ppm: 56.0,
        stability_24h_ppm: 14.0,
        stability_90d_1c_ppm: 22.0,
        stability_90d_5c_ppm: 24.0,
        stability_1y_5c_ppm: 50.0,
        abs_uncert_80rh_90d_ppm: Some(50.0),
        abs_uncert_80rh_1y_ppm: Some(76.0),
        tempco_ppm_per_c: 4.0,
        two_wire_add_90d_mohm: 0.0,
        two_wire_add_24h_mohm: 0.0,
        two_wire_min_current_a: 0.0,
        short_abs_mohm: 0.0,
    },
    Fluke5450aCardinalSpec {
        nominal_ohms: 100.0e6,
        label: "100 MΩ",
        nominal_tolerance_ppm: 500.0,
        normal_i_min_a: 0.05e-6,
        normal_i_max_a: 0.5e-6,
        max_current_a: 0.5e-6,
        max_voltage_v: 50.0,
        abs_uncert_24h_ppm: 65.0,
        abs_uncert_90d_1c_ppm: 90.0,
        abs_uncert_90d_5c_ppm: 120.0,
        abs_uncert_1y_5c_ppm: 200.0,
        stability_24h_ppm: 40.0,
        stability_90d_1c_ppm: 65.0,
        stability_90d_5c_ppm: 95.0,
        stability_1y_5c_ppm: 175.0,
        abs_uncert_80rh_90d_ppm: Some(140.0),
        abs_uncert_80rh_1y_ppm: Some(220.0),
        tempco_ppm_per_c: 10.0,
        two_wire_add_90d_mohm: 0.0,
        two_wire_add_24h_mohm: 0.0,
        two_wire_min_current_a: 0.0,
        short_abs_mohm: 0.0,
    },
];

/// Looks up the specification entry for `SHORT` (`0.0`) or one of the 17 cardinal outputs (within 1%).
pub fn fluke5450a_spec_for_nominal(nominal_ohms: f64) -> Option<&'static Fluke5450aCardinalSpec> {
    if !nominal_ohms.is_finite() || nominal_ohms < 0.0 {
        return None;
    }
    if nominal_ohms < 1e-6 {
        return Some(&FLUKE_5450A_SPECS[0]);
    }
    FLUKE_5450A_SPECS
        .iter()
        .skip(1)
        .find(|s| ((nominal_ohms - s.nominal_ohms).abs() / s.nominal_ohms) <= 0.01)
}

/// Computes the total absolute uncertainty (±ppm) for a Fluke 5450A cardinal output.
///
/// For `two_wire == true` on outputs `<= 190 kΩ`, adds the 2-wire compensation additive
/// resistance converted to ppm (`(add_mohm * 1e-3 / nominal_ohms) * 1e6`).
/// Above `190 kΩ`, 2-wire uncertainty equals 4-wire uncertainty.
/// Returns `None` for `SHORT` (`0 Ω`, whose floor spec is `0.1 mΩ` absolute) or unsupported points.
pub fn fluke5450a_uncertainty_ppm(
    nominal_ohms: f64,
    window: Fluke5450aCalWindow,
    two_wire: bool,
    enhanced_24h: bool,
) -> Option<f64> {
    let spec = fluke5450a_spec_for_nominal(nominal_ohms)?;
    if spec.nominal_ohms <= 0.0 {
        return None;
    }
    let base_ppm = match window {
        Fluke5450aCalWindow::Hours24 => spec.abs_uncert_24h_ppm,
        Fluke5450aCalWindow::Days90Tight => spec.abs_uncert_90d_1c_ppm,
        Fluke5450aCalWindow::Days90 => spec.abs_uncert_90d_5c_ppm,
        Fluke5450aCalWindow::Year1 => spec.abs_uncert_1y_5c_ppm,
    };
    let add_ppm = if two_wire && spec.nominal_ohms <= 190.0e3 {
        let add_mohm = if enhanced_24h {
            spec.two_wire_add_24h_mohm
        } else {
            spec.two_wire_add_90d_mohm
        };
        (add_mohm * 1.0e-3 / spec.nominal_ohms) * 1.0e6
    } else {
        0.0
    };
    Some(base_ppm + add_ppm)
}

/// Validates that an applied measurement current and/or voltage does not exceed
/// the Fluke 5450A non-damaging `I_max` / `V_max` limits.
pub fn fluke5450a_check_current_voltage_limits(
    nominal_ohms: f64,
    test_current_a: Option<f64>,
    test_voltage_v: Option<f64>,
) -> Result<(), String> {
    let spec = fluke5450a_spec_for_nominal(nominal_ohms)
        .ok_or_else(|| format!("Unsupported Fluke 5450A resistance point: {nominal_ohms} Ω"))?;
    if let Some(i_a) = test_current_a {
        if i_a.abs() > spec.max_current_a * (1.0 + 1e-9) {
            return Err(format!(
                "Test current {:.3e} A exceeds Fluke 5450A Imax ({:.3e} A) for {} — risk of permanent resistance shift",
                i_a.abs(),
                spec.max_current_a,
                spec.label
            ));
        }
    }
    if let Some(v_v) = test_voltage_v {
        if v_v.abs() > spec.max_voltage_v * (1.0 + 1e-9) {
            return Err(format!(
                "Test voltage {:.3} V exceeds Fluke 5450A Vmax ({:.3} V) for {} — risk of permanent resistance shift",
                v_v.abs(),
                spec.max_voltage_v,
                spec.label
            ));
        }
    }
    Ok(())
}
