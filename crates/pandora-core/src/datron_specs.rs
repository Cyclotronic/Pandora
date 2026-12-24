//! Metrological specifications (`24h`, `90d`, `180d`, `1y`), Section 7 verification point
//! table generator (`RS1`/`RS2`/`RS3`), and Section 8 autocalibration step table for
//! Datron / Wavetek 4808 (Opt 10/20/30/40/50/60/70) and 4708 (Opt 10/20/30).

use pandora_instruments::datron4708::{
    DatronAutocalStepRequest, DatronFunction, DatronModel, DatronOption, DatronOutputRequest,
    DatronResistanceRangeBase,
};
use pandora_instruments::CalFunction;
use serde::{Deserialize, Serialize};

const DATRON_OHM_DECADES: [(f64, &str); 8] = [
    (10.0, "10 Ω"),
    (100.0, "100 Ω"),
    (1.0e3, "1 kΩ"),
    (10.0e3, "10 kΩ"),
    (100.0e3, "100 kΩ"),
    (1.0e6, "1 MΩ"),
    (10.0e6, "10 MΩ"),
    (100.0e6, "100 MΩ"),
];

/// Calibration specification interval for Datron 4708 / 4808 uncertainty lookup.
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "snake_case")]
pub enum DatronSpecInterval {
    /// 24-hour transfer stability specification (`P0` / `U0` / `U3`).
    Hours24,
    /// 90-day calibration specification (`P1` / `U1` / `U4`).
    Days90,
    /// 180-day specification ($\sqrt{t}$-interpolated between `90d` and `1y`).
    Days180,
    /// 1-year (365-day) calibration specification (`P2` / `U2` / `U5`).
    #[default]
    Year1,
}

impl DatronSpecInterval {
    pub const ALL: [Self; 4] = [Self::Hours24, Self::Days90, Self::Days180, Self::Year1];

    pub const fn days(self) -> u32 {
        match self {
            Self::Hours24 => 1,
            Self::Days90 => 90,
            Self::Days180 => 180,
            Self::Year1 => 365,
        }
    }

    pub const fn from_days(days: u32) -> Self {
        if days <= 1 {
            Self::Hours24
        } else if days <= 90 {
            Self::Days90
        } else if days <= 180 {
            Self::Days180
        } else {
            Self::Year1
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days90 => "90 Days",
            Self::Days180 => "180 Days",
            Self::Year1 => "1 Year",
        }
    }
}

/// Evaluated specification tolerance `(±ppm of output + ±floor_abs)` at an operating point.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct DatronSpecTolerance {
    pub model: DatronModel,
    pub interval: DatronSpecInterval,
    pub gain_ppm: f64,
    pub floor_si: f64,
    /// Total absolute uncertainty `|value| * gain_ppm * 1e-6 + floor_si` in SI units (`V`, `A`, `Ω`).
    pub total_abs_si: f64,
    /// Combined relative uncertainty `total_abs_si / |value| * 1e6` in ppm (`None` at exact zero).
    pub total_ppm: Option<f64>,
}

/// Lead / terminal wiring configuration groups from Section 7 Verification & Section 8 Autocalibration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatronLeadSetup {
    /// `RS1`: Low-thermal 4-wire Kelvin sense leads (`HI`, `LO`, `HI SENSE`, `LO SENSE`, `GUARD`)
    /// from Datron voltage/ohms posts to HP 3458A `V Ω` / `SENSE` inputs (`<= 100 V` & `10 Ω..100 MΩ`).
    Rs1KelvinSense,
    /// `RS2`: High-voltage rated leads (`1000 V` DCV / `700 V..1000 V` ACV) from `HI`/`LO` to
    /// HP 3458A `HI`/`LO` (or external HV divider / AC transfer standard above 700 V AC).
    Rs2HighVoltage,
    /// `RS3`: Current leads from `I+` / `I-` (`LO`) to HP 3458A `AMPS` (`<= 1 A`) or precision shunt (`10 A` Opt 60).
    Rs3CurrentTerminals,
}

impl DatronLeadSetup {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Rs1KelvinSense => "RS1",
            Self::Rs2HighVoltage => "RS2",
            Self::Rs3CurrentTerminals => "RS3",
        }
    }

    pub const fn operator_prompt(self) -> &'static str {
        match self {
            Self::Rs1KelvinSense => {
                "RS1: Connect low-thermal 4-wire PTFE/copper Kelvin leads: Datron Hi & I+ -> 3458A INPUT HI, Datron Lo & I- -> 3458A INPUT LO (for 4W Ohms, route I+/I- -> 3458A HI/LO SENSE), and Guard -> GUARD."
            }
            Self::Rs2HighVoltage => {
                "RS2: Verify 1000 V rated leads between Datron HI/LO and HP 3458A HI/LO (or Fluke 5790A / 752A above 700 V AC); keep hands clear of binding posts."
            }
            Self::Rs3CurrentTerminals => {
                "RS3: Move leads to Datron I+ / I- current binding posts and HP 3458A Front AMPS / INPUT LO (ascending 100 µA -> 1 A to minimize shunt self-heating)."
            }
        }
    }
}

/// Single verification test point in a Section 7 verification campaign.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronVerificationPoint {
    pub point_id: String,
    pub model: DatronModel,
    pub lead_setup: DatronLeadSetup,
    pub datron_function: DatronFunction,
    pub cal_function: CalFunction,
    pub range_code: u8,
    pub range_label: String,
    pub nominal_value: f64,
    pub unit: &'static str,
    pub frequency_hz: Option<f64>,
    pub remote_sense: bool,
    pub requires_hv_unlock: bool,
    /// True when the point exceeds direct HP 3458A ratings (e.g. `1000 V` AC > `700 V` RMS or `10 A` > `1.05 A`).
    pub requires_external_standard: bool,
    pub output_request: DatronOutputRequest,
    pub spec: DatronSpecTolerance,
    /// Suite function code (`"DCV"`, `"OHM"`, `"OHM2W"`, `"ACV"`, `"DCI"`, `"ACI"`, `"WB"`).
    #[serde(default)]
    pub suite_code: String,
    /// Explicit HP 3458A / 5790A range override (e.g. `0.1` for DCV zeroes, next 3458A range up for `1.9x` overrange points).
    #[serde(default)]
    pub dmm_range_override: Option<f64>,
    /// Full-scale reference denominator in SI units for zero-point grading (`Some(fs)` when `nominal_value == 0.0`).
    #[serde(default)]
    pub zero_ref_scale: Option<f64>,
}

/// Single step in the Section 8 range-by-range autocalibration schedule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronAutocalTableRow {
    pub step_index: usize,
    pub step_id: String,
    pub model: DatronModel,
    pub lead_setup: DatronLeadSetup,
    pub description: String,
    pub external_artifact_prompt: Option<String>,
    pub requires_hv_unlock: bool,
    pub request: DatronAutocalStepRequest,
}

#[derive(Debug, Clone, Copy)]
struct ThreeIntervalSpec {
    ppm_24h: f64,
    floor_24h: f64,
    ppm_90d: f64,
    floor_90d: f64,
    ppm_1y: f64,
    floor_1y: f64,
}

impl ThreeIntervalSpec {
    const fn new(
        ppm_24h: f64,
        floor_24h: f64,
        ppm_90d: f64,
        floor_90d: f64,
        ppm_1y: f64,
        floor_1y: f64,
    ) -> Self {
        Self {
            ppm_24h,
            floor_24h,
            ppm_90d,
            floor_90d,
            ppm_1y,
            floor_1y,
        }
    }

    fn resolve(self, interval: DatronSpecInterval) -> (f64, f64) {
        match interval {
            DatronSpecInterval::Hours24 => (self.ppm_24h, self.floor_24h),
            DatronSpecInterval::Days90 => (self.ppm_90d, self.floor_90d),
            DatronSpecInterval::Year1 => (self.ppm_1y, self.floor_1y),
            DatronSpecInterval::Days180 => {
                // Metrological sqrt(t) random-walk interpolation between 90d and 365d.
                let t90 = 90.0_f64.sqrt();
                let t180 = 180.0_f64.sqrt();
                let t365 = 365.0_f64.sqrt();
                let w = (t180 - t90) / (t365 - t90);
                let ppm = self.ppm_90d + w * (self.ppm_1y - self.ppm_90d);
                let floor = self.floor_90d + w * (self.floor_1y - self.floor_90d);
                (ppm, floor)
            }
        }
    }
}

/// Evaluates the manufacturer specification tolerance for a Datron 4808 or 4708 at `(function, value, freq_hz)`.
pub fn lookup_datron_spec(
    model: DatronModel,
    interval: DatronSpecInterval,
    cal_fn: CalFunction,
    value_si: f64,
    freq_hz: Option<f64>,
) -> Option<DatronSpecTolerance> {
    if !value_si.is_finite() {
        return None;
    }
    let mag = value_si.abs();

    let raw_spec = match cal_fn {
        CalFunction::DcVolts => dcv_spec(model, mag)?,
        CalFunction::Resistance4W => resistance_spec(model, mag, true)?,
        CalFunction::Resistance2W => resistance_spec(model, mag, false)?,
        CalFunction::DcCurrent => dci_spec(model, mag)?,
        CalFunction::AcVolts => acv_spec(model, mag, freq_hz.unwrap_or(1000.0))?,
        CalFunction::AcCurrent => aci_spec(model, mag, freq_hz.unwrap_or(1000.0))?,
        CalFunction::WidebandAc => wideband_opt70_spec(model, mag, freq_hz.unwrap_or(1.0e6))?,
    };

    let (gain_ppm, floor_si) = raw_spec.resolve(interval);
    let total_abs_si = mag * (gain_ppm * 1.0e-6) + floor_si;
    let total_ppm = if mag > 1.0e-15 {
        Some((total_abs_si / mag) * 1.0e6)
    } else {
        None
    };

    Some(DatronSpecTolerance {
        model,
        interval,
        gain_ppm,
        floor_si,
        total_abs_si,
        total_ppm,
    })
}

/// Evaluates the manufacturer zero-offset specification tolerance at `0` on a Datron range
/// whose full-scale value is `range_fs_si` (`V`, `A`, or `Ω`).
pub fn lookup_datron_zero_spec(
    model: DatronModel,
    interval: DatronSpecInterval,
    cal_fn: CalFunction,
    range_fs_si: f64,
) -> Option<DatronSpecTolerance> {
    if matches!(
        cal_fn,
        CalFunction::Resistance4W | CalFunction::Resistance2W
    ) {
        return lookup_datron_spec(model, interval, cal_fn, 0.0, None);
    }
    let fs_spec = lookup_datron_spec(model, interval, cal_fn, range_fs_si.abs().max(1e-9), None)?;
    Some(DatronSpecTolerance {
        model,
        interval,
        gain_ppm: 0.0,
        floor_si: fs_spec.floor_si,
        total_abs_si: fs_spec.floor_si,
        total_ppm: None,
    })
}

fn dcv_spec(model: DatronModel, mag_v: f64) -> Option<ThreeIntervalSpec> {
    if mag_v > 1100.0 {
        return None;
    }
    match model {
        DatronModel::Datron4808 => {
            if mag_v <= 0.200_001 {
                // R1..R4: 100 µV .. 100 mV (up to 200 mV overrange)
                Some(ThreeIntervalSpec::new(
                    0.4, 0.3e-6, 3.0, 0.4e-6, 7.0, 0.5e-6,
                ))
            } else if mag_v <= 2.000_001 {
                // R5: 1 V range
                Some(ThreeIntervalSpec::new(
                    1.0, 0.6e-6, 2.0, 0.8e-6, 4.5, 1.0e-6,
                ))
            } else if mag_v <= 20.000_01 {
                // R6: 10 V primary reference range (`1 ppm + 3 µV` 90d = 1.3 ppm; `3 ppm + 3 µV` 1Y = 3.3 ppm!)
                Some(ThreeIntervalSpec::new(
                    0.5, 2.0e-6, 1.0, 3.0e-6, 3.0, 3.0e-6,
                ))
            } else if mag_v <= 200.000_1 {
                // R7: 100 V range
                Some(ThreeIntervalSpec::new(
                    1.0, 30.0e-6, 2.0, 50.0e-6, 4.5, 60.0e-6,
                ))
            } else {
                // R8: 1000 V range (Opt 30)
                Some(ThreeIntervalSpec::new(
                    1.5, 300.0e-6, 3.0, 500.0e-6, 6.0, 600.0e-6,
                ))
            }
        }
        DatronModel::Datron4708 => {
            if mag_v <= 0.200_001 {
                Some(ThreeIntervalSpec::new(
                    3.0, 0.4e-6, 5.0, 0.5e-6, 9.0, 0.7e-6,
                ))
            } else if mag_v <= 2.000_001 {
                Some(ThreeIntervalSpec::new(
                    2.0, 0.9e-6, 3.5, 1.2e-6, 7.0, 1.5e-6,
                ))
            } else if mag_v <= 20.000_01 {
                Some(ThreeIntervalSpec::new(
                    1.0, 2.5e-6, 2.5, 4.0e-6, 5.0, 5.0e-6,
                ))
            } else if mag_v <= 200.000_1 {
                Some(ThreeIntervalSpec::new(
                    2.0, 40.0e-6, 3.5, 60.0e-6, 7.0, 80.0e-6,
                ))
            } else {
                Some(ThreeIntervalSpec::new(
                    3.0, 400.0e-6, 5.0, 600.0e-6, 9.0, 800.0e-6,
                ))
            }
        }
    }
}

fn resistance_spec(model: DatronModel, mag_ohm: f64, four_wire: bool) -> Option<ThreeIntervalSpec> {
    if mag_ohm > 120.0e6 {
        return None;
    }
    let lead_2w_floor = if four_wire { 0.0 } else { 0.005 };
    if mag_ohm < 1.0 {
        // `A0` 0 Ω cardinal short
        let z_floor = if four_wire { 0.000_2 } else { 0.005 };
        return Some(ThreeIntervalSpec::new(
            0.0, z_floor, 0.0, z_floor, 0.0, z_floor,
        ));
    }

    // Snap to nearest decade `10 Ω..100 MΩ` (`0..=7`).
    let mut best_idx = 0usize;
    let mut best_ratio = f64::INFINITY;
    for (idx, &(nom, _)) in DATRON_OHM_DECADES.iter().enumerate() {
        let ratio = (mag_ohm / nom).ln().abs();
        if ratio < best_ratio {
            best_ratio = ratio;
            best_idx = idx;
        }
    }

    let (p24, p90, p1y) = match model {
        DatronModel::Datron4808 => match best_idx {
            // 4808 Opt 50 4W Resistance:
            // 90d (`10 Ω..100 MΩ`): `10, 3, 3, 3, 3, 10, 25, 30 ppm`
            // 1Y (`100 Ω..10 kΩ`): `9 ppm`!
            0 => (5.0, 10.0, 20.0),   // 10 Ω
            1 => (1.5, 3.0, 9.0),     // 100 Ω
            2 => (1.5, 3.0, 9.0),     // 1 kΩ
            3 => (1.5, 3.0, 9.0),     // 10 kΩ
            4 => (1.5, 3.0, 11.0),    // 100 kΩ
            5 => (4.0, 10.0, 20.0),   // 1 MΩ
            6 => (12.0, 25.0, 50.0),  // 10 MΩ
            _ => (20.0, 30.0, 100.0), // 100 MΩ
        },
        DatronModel::Datron4708 => match best_idx {
            0 => (8.0, 15.0, 28.0),
            1..=4 => (3.0, 6.0, 15.0),
            5 => (8.0, 15.0, 30.0),
            6 => (18.0, 35.0, 70.0),
            _ => (30.0, 60.0, 140.0),
        },
    };

    Some(ThreeIntervalSpec::new(
        p24,
        lead_2w_floor,
        p90,
        lead_2w_floor,
        p1y,
        lead_2w_floor,
    ))
}

fn dci_spec(model: DatronModel, mag_a: f64) -> Option<ThreeIntervalSpec> {
    let max_a = match model {
        DatronModel::Datron4808 => 11.0,
        DatronModel::Datron4708 => 2.0,
    };
    if mag_a > max_a {
        return None;
    }

    match model {
        DatronModel::Datron4808 => {
            // 4808 Opt 40 + Opt 60 DCI 90d (`100 µA..10 A`):
            // `50+2nA`, `20+10nA`, `20+100nA`, `20+1µA`, `50+20µA`, `50+500µA`
            if mag_a <= 200.0e-6 {
                Some(ThreeIntervalSpec::new(
                    30.0, 1.5e-9, 50.0, 2.0e-9, 80.0, 2.5e-9,
                ))
            } else if mag_a <= 2.0e-3 {
                Some(ThreeIntervalSpec::new(
                    12.0, 8.0e-9, 20.0, 10.0e-9, 40.0, 12.0e-9,
                ))
            } else if mag_a <= 20.0e-3 {
                Some(ThreeIntervalSpec::new(
                    12.0, 80.0e-9, 20.0, 100.0e-9, 40.0, 120.0e-9,
                ))
            } else if mag_a <= 200.0e-3 {
                Some(ThreeIntervalSpec::new(
                    12.0, 0.8e-6, 20.0, 1.0e-6, 40.0, 1.2e-6,
                ))
            } else if mag_a <= 2.0 {
                Some(ThreeIntervalSpec::new(
                    30.0, 15.0e-6, 50.0, 20.0e-6, 80.0, 25.0e-6,
                ))
            } else {
                // Opt 60 10 A range (via Model 4600)
                Some(ThreeIntervalSpec::new(
                    35.0, 400.0e-6, 50.0, 500.0e-6, 90.0, 600.0e-6,
                ))
            }
        }
        DatronModel::Datron4708 => {
            if mag_a <= 200.0e-6 {
                Some(ThreeIntervalSpec::new(
                    40.0, 2.0e-9, 65.0, 3.0e-9, 110.0, 4.0e-9,
                ))
            } else if mag_a <= 2.0e-3 {
                Some(ThreeIntervalSpec::new(
                    20.0, 10.0e-9, 35.0, 15.0e-9, 60.0, 20.0e-9,
                ))
            } else if mag_a <= 20.0e-3 {
                Some(ThreeIntervalSpec::new(
                    20.0, 100.0e-9, 35.0, 150.0e-9, 60.0, 200.0e-9,
                ))
            } else if mag_a <= 200.0e-3 {
                Some(ThreeIntervalSpec::new(
                    20.0, 1.0e-6, 35.0, 1.5e-6, 60.0, 2.0e-6,
                ))
            } else {
                Some(ThreeIntervalSpec::new(
                    45.0, 20.0e-6, 75.0, 30.0e-6, 120.0, 40.0e-6,
                ))
            }
        }
    }
}

fn acv_spec(model: DatronModel, mag_v: f64, freq_hz: f64) -> Option<ThreeIntervalSpec> {
    if !(10.0..=1_000_000.0).contains(&freq_hz) || mag_v > 1050.0 {
        return None;
    }
    if mag_v > 200.0 && freq_hz > 100_000.0 {
        return None;
    }

    let model_scale = match model {
        DatronModel::Datron4808 => 1.0,
        DatronModel::Datron4708 => 1.35,
    };

    // Range floor (`1 mV..1000 V` -> `R2..R8`)
    let (range_mult, base_floor_v) = if mag_v <= 2.0e-3 {
        (3.2, 1.2e-6)
    } else if mag_v <= 20.0e-3 {
        (1.8, 3.0e-6)
    } else if mag_v <= 200.0e-3 {
        (1.25, 12.0e-6)
    } else if mag_v <= 2.0 {
        (1.0, 40.0e-6)
    } else if mag_v <= 20.0 {
        (1.0, 300.0e-6)
    } else if mag_v <= 200.0 {
        (1.15, 3.0e-3)
    } else {
        (1.5, 35.0e-3)
    };

    // Frequency band multiplier (`10 Hz..1 MHz`)
    let (p24_mid, p90_mid, p1y_mid, freq_floor_mult) = if freq_hz < 30.0 {
        (140.0, 190.0, 250.0, 2.0)
    } else if freq_hz < 40.0 {
        (85.0, 120.0, 160.0, 1.4)
    } else if freq_hz <= 20_000.0 {
        // Primary midband (`40 Hz..20 kHz`)
        (45.0, 65.0, 85.0, 1.0)
    } else if freq_hz <= 50_000.0 {
        (90.0, 130.0, 175.0, 1.5)
    } else if freq_hz <= 100_000.0 {
        (180.0, 260.0, 350.0, 2.5)
    } else if freq_hz <= 300_000.0 {
        (450.0, 650.0, 850.0, 5.0)
    } else {
        (1400.0, 2000.0, 2600.0, 12.0)
    };

    let scale = model_scale * range_mult;
    let floor = base_floor_v * model_scale * freq_floor_mult;
    Some(ThreeIntervalSpec::new(
        p24_mid * scale,
        floor * 0.8,
        p90_mid * scale,
        floor,
        p1y_mid * scale,
        floor * 1.25,
    ))
}

fn aci_spec(model: DatronModel, mag_a: f64, freq_hz: f64) -> Option<ThreeIntervalSpec> {
    if !(10.0..=10_000.0).contains(&freq_hz) {
        return None;
    }
    let max_a = match model {
        DatronModel::Datron4808 => 11.0,
        DatronModel::Datron4708 => 2.0,
    };
    if mag_a > max_a {
        return None;
    }
    let model_scale = match model {
        DatronModel::Datron4808 => 1.0,
        DatronModel::Datron4708 => 1.3,
    };
    let floor_a = if mag_a <= 200.0e-6 {
        25.0e-9
    } else if mag_a <= 2.0e-3 {
        150.0e-9
    } else if mag_a <= 20.0e-3 {
        1.5e-6
    } else if mag_a <= 200.0e-3 {
        15.0e-6
    } else if mag_a <= 2.0 {
        200.0e-6
    } else {
        3.0e-3
    };
    let freq_mult = if freq_hz < 45.0 {
        1.8
    } else if freq_hz <= 1_000.0 {
        1.0
    } else if freq_hz <= 5_000.0 {
        2.2
    } else {
        4.5
    };
    let base90 = if mag_a > 0.2 { 350.0 } else { 180.0 } * model_scale * freq_mult;
    Some(ThreeIntervalSpec::new(
        base90 * 0.7,
        floor_a * 0.85,
        base90,
        floor_a,
        base90 * 1.4,
        floor_a * 1.2,
    ))
}

fn wideband_opt70_spec(model: DatronModel, mag_v: f64, freq_hz: f64) -> Option<ThreeIntervalSpec> {
    if model != DatronModel::Datron4808 || !(10.0..=30_000_000.0).contains(&freq_hz) || mag_v > 10.0
    {
        return None;
    }
    let (p24, p90, p1y) = if freq_hz <= 100_000.0 {
        (300.0, 450.0, 600.0)
    } else if freq_hz <= 1_000_000.0 {
        (600.0, 850.0, 1100.0)
    } else if freq_hz <= 10_000_000.0 {
        (1500.0, 2200.0, 3000.0)
    } else {
        (3500.0, 5000.0, 7000.0)
    };
    Some(ThreeIntervalSpec::new(
        p24, 50.0e-6, p90, 75.0e-6, p1y, 100.0e-6,
    ))
}

/// Generates the full ordered Datron verification point table for `profile` (`ServiceManual` Section 7 Cardinal
/// vs `Dmm3458AAligned` `0 / 10% / 50% / 100% / 190%` overrange protocol), including per-range `0` zeroes on all
/// 8 DCV ranges and all 5 DCI ranges, same-range `+ / -` grouping, `OHM` (4W) + `OHM2W` (2W) across all 8 cardinal
/// resistance ranges, and `1000 V` (`R8`) DCV & ACV.
#[allow(clippy::type_complexity)]
pub fn generate_datron_verification_table_for_profile(
    model: DatronModel,
    interval: DatronSpecInterval,
    profile: crate::manual_specs::VerificationPointProfile,
    options: &[DatronOption],
    res_base: DatronResistanceRangeBase,
    allow_extended_5790a: bool,
) -> Vec<DatronVerificationPoint> {
    use crate::manual_specs::VerificationPointProfile;

    let is_aligned = !matches!(profile, VerificationPointProfile::ServiceManual);
    let has_dcv = options.is_empty() || options.contains(&DatronOption::Opt10Dcv);
    let has_acv = options.is_empty() || options.contains(&DatronOption::Opt20Acv);
    let has_hv = options.is_empty() || options.contains(&DatronOption::Opt30Hv1000V);
    let has_curr = options.is_empty() || options.contains(&DatronOption::Opt40Current);
    let has_res = options.is_empty() || options.contains(&DatronOption::Opt50Resistance);
    let has_10a =
        model == DatronModel::Datron4808 && options.contains(&DatronOption::Opt60Current10A);

    let mut pts = Vec::with_capacity(if is_aligned { 220 } else { 96 });

    // ------------------------------------------------------------------------
    // Group 1 (`RS1` + `RS2`): DC Voltage (`R1=100 µV .. R8=1000 V`)
    // Every range groups `0 V` (DMM 0.1 V) + `+ / -` polarities on that same range!
    // ------------------------------------------------------------------------
    if has_dcv {
        let dcv_ranges: &[(u8, &str, f64, bool, f64, f64)] = &[
            // (range_code, label, fs_v, rem_sense, base_dmm_range, overrange_190_dmm_range)
            (1, "100 µV", 100.0e-6, false, 0.1, 0.1),
            (2, "1 mV", 1.0e-3, false, 0.1, 0.1),
            (3, "10 mV", 10.0e-3, false, 0.1, 0.1),
            (4, "100 mV", 100.0e-3, false, 0.1, 1.0),
            (5, "1 V", 1.0, true, 1.0, 10.0),
            (6, "10 V", 10.0, true, 10.0, 100.0),
            (7, "100 V", 100.0, true, 100.0, 1000.0),
            // RS2 High Voltage (`1000 V` `R8`): 3458A SENSE HI/LO are rated <= 200 V pk and
            // unplugged in Lead Setup RS2, so Datron MUST use `S0=` 2-wire Local Sense.
            (8, "1000 V", 1000.0, false, 1000.0, 1000.0),
        ];
        for &(r, label, fs, base_rem_sense, base_dmm, ov_dmm) in dcv_ranges {
            if r == 8 && !has_hv {
                continue;
            }
            let points_on_range: Vec<(f64, Option<f64>)> = if !is_aligned {
                vec![
                    (0.0, Some(0.1)),
                    (fs, Some(base_dmm)),
                    (-fs, Some(base_dmm)),
                ]
            } else if r == 8 {
                vec![
                    (0.0, Some(0.1)),
                    (100.0, Some(1000.0)),
                    (-100.0, Some(1000.0)),
                    (500.0, Some(1000.0)),
                    (-500.0, Some(1000.0)),
                    (1000.0, Some(1000.0)),
                    (-1000.0, Some(1000.0)),
                ]
            } else {
                vec![
                    (0.0, Some(0.1)),
                    (0.1 * fs, Some(base_dmm)),
                    (-0.1 * fs, Some(base_dmm)),
                    (0.5 * fs, Some(base_dmm)),
                    (-0.5 * fs, Some(base_dmm)),
                    (fs, Some(base_dmm)),
                    (-fs, Some(base_dmm)),
                    (1.9 * fs, Some(ov_dmm)),
                    (-1.9 * fs, Some(ov_dmm)),
                ]
            };

            for (val, dmm_ov) in points_on_range {
                let is_hv_pt = r == 8 || val.abs() > 100.0;
                let lead = if is_hv_pt {
                    DatronLeadSetup::Rs2HighVoltage
                } else {
                    DatronLeadSetup::Rs1KelvinSense
                };
                let rem_sense = base_rem_sense && !is_hv_pt;
                let spec_opt = if val.abs() <= 1e-15 {
                    lookup_datron_zero_spec(model, interval, CalFunction::DcVolts, fs)
                } else {
                    lookup_datron_spec(model, interval, CalFunction::DcVolts, val, None)
                };
                if let Some(spec) = spec_opt {
                    let sign_tag = if val.abs() <= 1e-15 {
                        "ZERO".to_string()
                    } else if val > 0.0 {
                        format!("POS_{val}")
                    } else {
                        format!("NEG_{}", val.abs())
                    };
                    pts.push(DatronVerificationPoint {
                        point_id: format!("DCV_R{r}_{sign_tag}"),
                        model,
                        lead_setup: lead,
                        datron_function: DatronFunction::DcVolts,
                        cal_function: CalFunction::DcVolts,
                        range_code: r,
                        range_label: label.to_string(),
                        nominal_value: val,
                        unit: "V",
                        frequency_hz: None,
                        remote_sense: rem_sense,
                        requires_hv_unlock: is_hv_pt,
                        requires_external_standard: false,
                        output_request: DatronOutputRequest::dcv(r, val, rem_sense, true),
                        spec,
                        suite_code: "DCV".to_string(),
                        dmm_range_override: dmm_ov,
                        zero_ref_scale: (val.abs() <= 1e-15).then_some(fs),
                    });
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Group 2A (`RS1`): 4-Wire Cardinal Resistance (`OHM`: `0 Ω` + `10 Ω .. 100 MΩ`)
    // ------------------------------------------------------------------------
    if has_res {
        let r_10 = res_base.range_code_for_decade_index(0).unwrap_or(2);
        if let Some(spec0) =
            lookup_datron_spec(model, interval, CalFunction::Resistance4W, 0.0, None)
        {
            pts.push(DatronVerificationPoint {
                point_id: "OHM_ZERO_4W".to_string(),
                model,
                lead_setup: DatronLeadSetup::Rs1KelvinSense,
                datron_function: DatronFunction::Resistance,
                cal_function: CalFunction::Resistance4W,
                range_code: r_10,
                range_label: format!("0 Ω Short (R{r_10})"),
                nominal_value: 0.0,
                unit: "OHM",
                frequency_hz: None,
                remote_sense: true,
                requires_hv_unlock: false,
                requires_external_standard: false,
                output_request: DatronOutputRequest::resistance_cardinal(r_10, true, true, true),
                spec: spec0,
                suite_code: "OHM".to_string(),
                dmm_range_override: Some(10.0),
                zero_ref_scale: Some(10.0),
            });
        }

        for (idx, &(nom_ohm, label)) in DATRON_OHM_DECADES.iter().enumerate() {
            let r_code = res_base.range_code_for_decade_index(idx).unwrap();
            let rem_sense = idx < 7;
            let cal_fn = if rem_sense {
                CalFunction::Resistance4W
            } else {
                CalFunction::Resistance2W
            };
            if let Some(spec) = lookup_datron_spec(model, interval, cal_fn, nom_ohm, None) {
                pts.push(DatronVerificationPoint {
                    point_id: format!("OHM_R{r_code}_{}", label.replace(' ', "")),
                    model,
                    lead_setup: DatronLeadSetup::Rs1KelvinSense,
                    datron_function: DatronFunction::Resistance,
                    cal_function: cal_fn,
                    range_code: r_code,
                    range_label: format!("{label} (R{r_code})"),
                    nominal_value: nom_ohm,
                    unit: "OHM",
                    frequency_hz: None,
                    remote_sense: rem_sense,
                    requires_hv_unlock: false,
                    requires_external_standard: false,
                    output_request: DatronOutputRequest::resistance_cardinal(
                        r_code, false, rem_sense, true,
                    ),
                    spec,
                    suite_code: "OHM".to_string(),
                    dmm_range_override: Some(nom_ohm.max(10.0)),
                    zero_ref_scale: None,
                });
            }
        }

        // --------------------------------------------------------------------
        // Group 2B (`RS1`): 2-Wire Cardinal Resistance (`OHM2W`: `0 Ω` + `10 Ω .. 100 MΩ`)
        // --------------------------------------------------------------------
        if let Some(spec0_2w) =
            lookup_datron_spec(model, interval, CalFunction::Resistance2W, 0.0, None)
        {
            pts.push(DatronVerificationPoint {
                point_id: "OHM2W_ZERO_2W".to_string(),
                model,
                lead_setup: DatronLeadSetup::Rs1KelvinSense,
                datron_function: DatronFunction::Resistance,
                cal_function: CalFunction::Resistance2W,
                range_code: r_10,
                range_label: format!("0 Ω 2W Short (R{r_10})"),
                nominal_value: 0.0,
                unit: "OHM",
                frequency_hz: None,
                remote_sense: false,
                requires_hv_unlock: false,
                requires_external_standard: false,
                output_request: DatronOutputRequest::resistance_cardinal(r_10, true, false, true),
                spec: spec0_2w,
                suite_code: "OHM2W".to_string(),
                dmm_range_override: Some(10.0),
                zero_ref_scale: Some(10.0),
            });
        }

        for (idx, &(nom_ohm, label)) in DATRON_OHM_DECADES.iter().enumerate() {
            let r_code = res_base.range_code_for_decade_index(idx).unwrap();
            if let Some(spec_2w) =
                lookup_datron_spec(model, interval, CalFunction::Resistance2W, nom_ohm, None)
            {
                pts.push(DatronVerificationPoint {
                    point_id: format!("OHM2W_R{r_code}_{}", label.replace(' ', "")),
                    model,
                    lead_setup: DatronLeadSetup::Rs1KelvinSense,
                    datron_function: DatronFunction::Resistance,
                    cal_function: CalFunction::Resistance2W,
                    range_code: r_code,
                    range_label: format!("{label} 2W (R{r_code})"),
                    nominal_value: nom_ohm,
                    unit: "OHM",
                    frequency_hz: None,
                    remote_sense: false,
                    requires_hv_unlock: false,
                    requires_external_standard: false,
                    output_request: DatronOutputRequest::resistance_cardinal(
                        r_code, false, false, true,
                    ),
                    spec: spec_2w,
                    suite_code: "OHM2W".to_string(),
                    dmm_range_override: Some(nom_ohm.max(10.0)),
                    zero_ref_scale: None,
                });
            }
        }
    }

    // ------------------------------------------------------------------------
    // Group 3 (`RS1` + `RS2`): AC Voltage (`1 mV / 10 mV .. 1000 V` across frequency spots)
    // Note: ACV uses 2-wire Local Sense (`S0=`, `remote_sense = false`) by default on all ranges.
    // ------------------------------------------------------------------------
    if has_acv {
        if !is_aligned {
            let mut acv_matrix: Vec<(u8, &str, f64, Option<f64>, &[f64])> = Vec::new();
            if allow_extended_5790a {
                acv_matrix.push((2, "1 mV", 1.0e-3, Some(0.01), &[40.0, 1_000.0, 20_000.0]));
            }
            acv_matrix.extend_from_slice(&[
                (3, "10 mV", 10.0e-3, Some(0.01), &[40.0, 1_000.0, 50_000.0]),
                (
                    4,
                    "100 mV",
                    100.0e-3,
                    Some(0.1),
                    &[40.0, 1_000.0, 100_000.0],
                ),
                (
                    5,
                    "1 V",
                    1.0,
                    Some(1.0),
                    &[40.0, 1_000.0, 20_000.0, 100_000.0, 1_000_000.0],
                ),
                (
                    6,
                    "10 V",
                    10.0,
                    Some(10.0),
                    &[
                        40.0,
                        1_000.0,
                        20_000.0,
                        50_000.0,
                        100_000.0,
                        300_000.0,
                        1_000_000.0,
                    ],
                ),
                (
                    7,
                    "100 V",
                    100.0,
                    Some(100.0),
                    &[40.0, 1_000.0, 20_000.0, 100_000.0],
                ),
                (8, "1000 V", 700.0, Some(1000.0), &[40.0, 1_000.0]),
                (8, "1000 V", 1000.0, Some(1000.0), &[1_000.0]),
            ]);
            for &(r, label, volts, dmm_ov, freqs) in &acv_matrix {
                if r == 8 && !has_hv {
                    continue;
                }
                let lead = if r == 8 || volts > 140.0 {
                    DatronLeadSetup::Rs2HighVoltage
                } else {
                    DatronLeadSetup::Rs1KelvinSense
                };
                // ACV defaults to 2-wire Local Sense (`S0=`, `remote_sense = false`) across all ranges.
                let rem_sense = false;
                for &f_hz in freqs {
                    if let Some(spec) =
                        lookup_datron_spec(model, interval, CalFunction::AcVolts, volts, Some(f_hz))
                    {
                        let f_hz_u64 = f_hz as u64;
                        pts.push(DatronVerificationPoint {
                            point_id: format!("ACV_R{r}_{volts}V_{f_hz_u64}HZ"),
                            model,
                            lead_setup: lead,
                            datron_function: DatronFunction::AcVolts,
                            cal_function: CalFunction::AcVolts,
                            range_code: r,
                            range_label: label.to_string(),
                            nominal_value: volts,
                            unit: "V",
                            frequency_hz: Some(f_hz),
                            remote_sense: rem_sense,
                            requires_hv_unlock: r == 8 || volts > 100.0,
                            requires_external_standard: volts > 700.0 || volts < 5.0e-3,
                            output_request: DatronOutputRequest::acv(
                                r, volts, f_hz, rem_sense, true,
                            ),
                            spec,
                            suite_code: "ACV".to_string(),
                            dmm_range_override: dmm_ov,
                            zero_ref_scale: None,
                        });
                    }
                }
            }
        } else {
            let mut aligned_acv: Vec<(u8, &str, f64, Option<f64>, &[f64])> = Vec::new();
            if allow_extended_5790a {
                aligned_acv.push((2, "1 mV", 1.0e-3, Some(0.01), &[40.0, 1_000.0, 20_000.0]));
                aligned_acv.push((2, "1 mV", 1.9e-3, Some(0.01), &[40.0, 1_000.0, 20_000.0]));
                aligned_acv.push((3, "10 mV", 1.0e-3, Some(0.01), &[1_000.0]));
            }
            aligned_acv.extend_from_slice(&[
                (3, "10 mV", 5.0e-3, Some(0.01), &[1_000.0]),
                (
                    3,
                    "10 mV",
                    10.0e-3,
                    Some(0.01),
                    &[40.0, 1_000.0, 20_000.0, 50_000.0],
                ),
                (3, "10 mV", 19.0e-3, Some(0.1), &[40.0, 1_000.0, 20_000.0]),
                (4, "100 mV", 10.0e-3, Some(0.1), &[1_000.0]),
                (4, "100 mV", 50.0e-3, Some(0.1), &[1_000.0]),
                (
                    4,
                    "100 mV",
                    100.0e-3,
                    Some(0.1),
                    &[40.0, 1_000.0, 20_000.0, 100_000.0],
                ),
                (
                    4,
                    "100 mV",
                    190.0e-3,
                    Some(1.0),
                    &[40.0, 1_000.0, 20_000.0, 100_000.0],
                ),
                (5, "1 V", 0.1, Some(1.0), &[1_000.0]),
                (5, "1 V", 0.5, Some(1.0), &[1_000.0]),
                (
                    5,
                    "1 V",
                    1.0,
                    Some(1.0),
                    &[40.0, 1_000.0, 20_000.0, 100_000.0, 1_000_000.0],
                ),
                (
                    5,
                    "1 V",
                    1.9,
                    Some(10.0),
                    &[40.0, 1_000.0, 20_000.0, 100_000.0],
                ),
                (6, "10 V", 1.0, Some(10.0), &[1_000.0]),
                (6, "10 V", 5.0, Some(10.0), &[1_000.0]),
                (
                    6,
                    "10 V",
                    10.0,
                    Some(10.0),
                    &[
                        40.0,
                        1_000.0,
                        20_000.0,
                        50_000.0,
                        100_000.0,
                        300_000.0,
                        1_000_000.0,
                    ],
                ),
                (
                    6,
                    "10 V",
                    19.0,
                    Some(100.0),
                    &[40.0, 1_000.0, 20_000.0, 50_000.0, 100_000.0],
                ),
                (7, "100 V", 10.0, Some(100.0), &[1_000.0]),
                (7, "100 V", 50.0, Some(100.0), &[1_000.0]),
                (
                    7,
                    "100 V",
                    100.0,
                    Some(100.0),
                    &[40.0, 1_000.0, 20_000.0, 50_000.0, 100_000.0],
                ),
                (
                    7,
                    "100 V",
                    190.0,
                    Some(1000.0),
                    &[40.0, 1_000.0, 20_000.0, 50_000.0],
                ),
                (
                    8,
                    "1000 V",
                    500.0,
                    Some(1000.0),
                    &[40.0, 100.0, 1_000.0, 10_000.0, 20_000.0],
                ),
                (
                    8,
                    "1000 V",
                    700.0,
                    Some(1000.0),
                    &[40.0, 100.0, 1_000.0, 10_000.0, 20_000.0],
                ),
                (
                    8,
                    "1000 V",
                    1000.0,
                    Some(1000.0),
                    &[40.0, 100.0, 1_000.0, 10_000.0, 20_000.0],
                ),
            ]);

            for (r, label, volts, dmm_ov, freqs) in aligned_acv {
                if r == 8 && !has_hv {
                    continue;
                }
                let lead = if r == 8 || volts > 140.0 {
                    DatronLeadSetup::Rs2HighVoltage
                } else {
                    DatronLeadSetup::Rs1KelvinSense
                };
                // ACV defaults to 2-wire Local Sense (`S0=`, `remote_sense = false`) across all ranges.
                let rem_sense = false;
                for &f_hz in freqs {
                    if let Some(spec) =
                        lookup_datron_spec(model, interval, CalFunction::AcVolts, volts, Some(f_hz))
                    {
                        let f_hz_u64 = f_hz as u64;
                        pts.push(DatronVerificationPoint {
                            point_id: format!("ACV_R{r}_{volts}V_{f_hz_u64}HZ"),
                            model,
                            lead_setup: lead,
                            datron_function: DatronFunction::AcVolts,
                            cal_function: CalFunction::AcVolts,
                            range_code: r,
                            range_label: label.to_string(),
                            nominal_value: volts,
                            unit: "V",
                            frequency_hz: Some(f_hz),
                            remote_sense: rem_sense,
                            requires_hv_unlock: r == 8 || volts > 100.0,
                            requires_external_standard: volts > 700.0 || volts < 5.0e-3,
                            output_request: DatronOutputRequest::acv(
                                r, volts, f_hz, rem_sense, true,
                            ),
                            spec,
                            suite_code: "ACV".to_string(),
                            dmm_range_override: dmm_ov,
                            zero_ref_scale: None,
                        });
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Group 4 (`RS3`): DC Current & AC Current in STRICT ASCENDING RANGE ORDER
    // (`100 µA -> 1 mA -> 10 mA -> 100 mA -> 1 A` [-> `10 A` Opt 60]),
    // grouping per-range `0 A` zero + `+ / -` polarities on each DCI range!
    // ------------------------------------------------------------------------
    if has_curr {
        let mut curr_ranges: Vec<(u8, &str, f64, f64, f64)> = vec![
            (1, "100 µA", 100.0e-6, 100.0e-6, 1.0e-3),
            (2, "1 mA", 1.0e-3, 1.0e-3, 10.0e-3),
            (3, "10 mA", 10.0e-3, 10.0e-3, 100.0e-3),
            (4, "100 mA", 100.0e-3, 100.0e-3, 1.0),
            (5, "1 A", 1.0, 1.0, 1.0),
        ];
        if has_10a {
            curr_ranges.push((6, "10 A", 10.0, 1.0, 1.0));
        }

        // DCI ascending range order with per-range `0 A` (DMM 100 nA) + `+ / -` grouping
        for &(r, label, fs_a, base_dmm, ov_dmm) in &curr_ranges {
            let dci_pts: Vec<(f64, Option<f64>)> = if !is_aligned {
                vec![
                    (0.0, Some(1.0e-7)),
                    (fs_a, Some(base_dmm)),
                    (-fs_a, Some(base_dmm)),
                ]
            } else if r == 5 {
                vec![
                    (0.0, Some(1.0e-7)),
                    (0.1, Some(1.0)),
                    (-0.1, Some(1.0)),
                    (0.5, Some(1.0)),
                    (-0.5, Some(1.0)),
                    (1.0, Some(1.0)),
                    (-1.0, Some(1.0)),
                    (1.9, None),
                    (-1.9, None),
                ]
            } else if r == 6 {
                vec![
                    (0.0, Some(1.0e-7)),
                    (1.0, Some(1.0)),
                    (-1.0, Some(1.0)),
                    (5.0, None),
                    (-5.0, None),
                    (10.0, None),
                    (-10.0, None),
                ]
            } else {
                vec![
                    (0.0, Some(1.0e-7)),
                    (0.1 * fs_a, Some(base_dmm)),
                    (-0.1 * fs_a, Some(base_dmm)),
                    (0.5 * fs_a, Some(base_dmm)),
                    (-0.5 * fs_a, Some(base_dmm)),
                    (fs_a, Some(base_dmm)),
                    (-fs_a, Some(base_dmm)),
                    (1.9 * fs_a, Some(ov_dmm)),
                    (-1.9 * fs_a, Some(ov_dmm)),
                ]
            };

            for (amps, dmm_ov) in dci_pts {
                let spec_opt = if amps.abs() <= 1e-15 {
                    lookup_datron_zero_spec(model, interval, CalFunction::DcCurrent, fs_a)
                } else {
                    lookup_datron_spec(model, interval, CalFunction::DcCurrent, amps, None)
                };
                if let Some(spec) = spec_opt {
                    let sign_tag = if amps.abs() <= 1e-15 {
                        "ZERO".to_string()
                    } else if amps > 0.0 {
                        format!("POS_{amps}")
                    } else {
                        format!("NEG_{}", amps.abs())
                    };
                    pts.push(DatronVerificationPoint {
                        point_id: format!("DCI_R{r}_{sign_tag}"),
                        model,
                        lead_setup: DatronLeadSetup::Rs3CurrentTerminals,
                        datron_function: DatronFunction::DcCurrent,
                        cal_function: CalFunction::DcCurrent,
                        range_code: r,
                        range_label: label.to_string(),
                        nominal_value: amps,
                        unit: "A",
                        frequency_hz: None,
                        remote_sense: false,
                        requires_hv_unlock: false,
                        requires_external_standard: amps.abs() > 1.05,
                        output_request: DatronOutputRequest::dci(r, amps, true),
                        spec,
                        suite_code: "DCI".to_string(),
                        dmm_range_override: dmm_ov,
                        zero_ref_scale: (amps.abs() <= 1e-15).then_some(fs_a),
                    });
                }
            }
        }

        // ACI ascending range order (`100 µA -> 1 A` [-> `10 A`])
        for &(r, label, fs_a, base_dmm, ov_dmm) in &curr_ranges {
            let aci_spots: Vec<(f64, Option<f64>, &[f64])> = if !is_aligned {
                vec![(fs_a, Some(base_dmm), &[1_000.0])]
            } else if r == 5 {
                vec![
                    (0.1, Some(1.0), &[1_000.0]),
                    (0.5, Some(1.0), &[1_000.0]),
                    (1.0, Some(1.0), &[40.0, 1_000.0, 5_000.0]),
                    (1.9, None, &[40.0, 1_000.0]),
                ]
            } else if r == 6 {
                vec![
                    (1.0, Some(1.0), &[1_000.0]),
                    (5.0, None, &[1_000.0]),
                    (10.0, None, &[40.0, 1_000.0]),
                ]
            } else {
                vec![
                    (0.1 * fs_a, Some(base_dmm), &[1_000.0]),
                    (0.5 * fs_a, Some(base_dmm), &[1_000.0]),
                    (fs_a, Some(base_dmm), &[40.0, 1_000.0, 5_000.0]),
                    (1.9 * fs_a, Some(ov_dmm), &[40.0, 1_000.0, 5_000.0]),
                ]
            };

            for (amps, dmm_ov, freqs) in aci_spots {
                for &f_hz in freqs {
                    if let Some(spec) = lookup_datron_spec(
                        model,
                        interval,
                        CalFunction::AcCurrent,
                        amps,
                        Some(f_hz),
                    ) {
                        let f_hz_u64 = f_hz as u64;
                        pts.push(DatronVerificationPoint {
                            point_id: format!("ACI_R{r}_{amps}A_{f_hz_u64}HZ"),
                            model,
                            lead_setup: DatronLeadSetup::Rs3CurrentTerminals,
                            datron_function: DatronFunction::AcCurrent,
                            cal_function: CalFunction::AcCurrent,
                            range_code: r,
                            range_label: label.to_string(),
                            nominal_value: amps,
                            unit: "A",
                            frequency_hz: Some(f_hz),
                            remote_sense: false,
                            requires_hv_unlock: false,
                            requires_external_standard: amps.abs() > 1.05,
                            output_request: DatronOutputRequest::aci(r, amps, f_hz, true),
                            spec,
                            suite_code: "ACI".to_string(),
                            dmm_range_override: dmm_ov,
                            zero_ref_scale: None,
                        });
                    }
                }
            }
        }
    }

    pts
}

/// Generates the full ordered Section 7 Verification point table (`RS1`, `RS2`, `RS3`),
/// including DCV `100 µV..1000 V`, 4W/2W Cardinal Resistance `10 Ω..100 MΩ`,
/// ACV `10 mV..1000 V` across frequency spots, and ascending current `100 µA -> 1 A` (`-> 10 A`).
pub fn generate_datron_verification_table(
    model: DatronModel,
    interval: DatronSpecInterval,
    options: &[DatronOption],
    res_base: DatronResistanceRangeBase,
    include_hv_above_100v: bool,
) -> Vec<DatronVerificationPoint> {
    let mut pts = generate_datron_verification_table_for_profile(
        model,
        interval,
        crate::manual_specs::VerificationPointProfile::ServiceManual,
        options,
        res_base,
        include_hv_above_100v,
    );
    if !include_hv_above_100v {
        pts.retain(|p| !p.requires_hv_unlock);
    }
    pts
}

/// Generates the full Section 8 range-by-range Autocalibration step schedule (`W1=`, `C2=` `STD`,
/// `C3=` `±0`, `C1=` `SET` + `C0=` `CAL`, `I<16char>=`, `O0W0=`).
pub fn generate_datron_autocal_table(
    model: DatronModel,
    options: &[DatronOption],
    res_base: DatronResistanceRangeBase,
    include_hv_above_100v: bool,
    cal_stamp_16: &str,
) -> Vec<DatronAutocalTableRow> {
    let has_dcv = options.is_empty() || options.contains(&DatronOption::Opt10Dcv);
    let has_acv = options.is_empty() || options.contains(&DatronOption::Opt20Acv);
    let has_hv = (options.is_empty() || options.contains(&DatronOption::Opt30Hv1000V))
        && include_hv_above_100v;
    let has_curr = options.is_empty() || options.contains(&DatronOption::Opt40Current);
    let has_res = options.is_empty() || options.contains(&DatronOption::Opt50Resistance);

    let mut rows = Vec::with_capacity(48);
    let mut push_row = |step_id: String,
                        lead_setup: DatronLeadSetup,
                        description: String,
                        external_artifact_prompt: Option<String>,
                        requires_hv_unlock: bool,
                        request: DatronAutocalStepRequest| {
        let step_index = rows.len() + 1;
        rows.push(DatronAutocalTableRow {
            step_index,
            step_id,
            model,
            lead_setup,
            description,
            external_artifact_prompt,
            requires_hv_unlock,
            request,
        });
    };

    // 1. Enable Calibration Mode (`W1=`) + Master Reference (`C2=`)
    push_row(
        "CAL_ENABLE_W1".into(),
        DatronLeadSetup::Rs1KelvinSense,
        "Verify rear RUN / CALIBRATION ENABLE keyswitch is in ENABLE and engage W1.".into(),
        Some("Set rear-panel Calibration Enable keyswitch to ENABLE.".into()),
        false,
        DatronAutocalStepRequest::EnableCalMode,
    );

    if has_dcv {
        push_row(
            "MASTER_STD_C2".into(),
            DatronLeadSetup::Rs1KelvinSense,
            "Transfer 10 V primary reference factor into STD store (C2=).".into(),
            Some("Connect HP 3458A (post-ACAL DCV) to 4-wire HI/LO + SENSE.".into()),
            false,
            DatronAutocalStepRequest::MasterStandardTransfer {
                true_10v_reference: Some(10.0),
            },
        );

        // 2. DCV Zero (`C3=`) + Full-Scale Gain (`C1=`/`C0=`), anchoring 10 V (`R6`) first!
        let dcv_order: &[(u8, &str, f64, bool)] = &[
            (6, "10 V", 10.0, true),
            (5, "1 V", 1.0, true),
            (4, "100 mV", 0.1, false),
            (3, "10 mV", 0.01, false),
            (2, "1 mV", 0.001, false),
            (1, "100 µV", 0.000_1, false),
            (7, "100 V", 100.0, true),
            (8, "1000 V", 1000.0, false),
        ];
        for &(r, label, fs, rem_sense) in dcv_order {
            if r == 8 && !has_hv {
                continue;
            }
            let lead = if r == 8 {
                DatronLeadSetup::Rs2HighVoltage
            } else {
                DatronLeadSetup::Rs1KelvinSense
            };
            push_row(
                format!("DCV_R{r}_ZERO_C3"),
                lead,
                format!("DCV {label} (R{r}) Zero Precal (A0 -> C3=)"),
                None,
                r == 8,
                DatronAutocalStepRequest::ZeroPrecal {
                    function: DatronFunction::DcVolts,
                    range_code: r,
                    remote_sense: rem_sense,
                },
            );
            push_row(
                format!("DCV_R{r}_POS_C0"),
                lead,
                format!("DCV +{label} (R{r}) Gain Cal (A1 -> M+C1= -> C0=)"),
                None,
                r == 8,
                DatronAutocalStepRequest::GainCalibrate {
                    function: DatronFunction::DcVolts,
                    range_code: r,
                    negative_polarity: false,
                    true_standard_value: Some(fs),
                    frequency_hz: None,
                    remote_sense: rem_sense,
                },
            );
            push_row(
                format!("DCV_R{r}_NEG_C0"),
                lead,
                format!("DCV -{label} (R{r}) Negative Polarity Cal (A2 -> M-C1= -> C0=)"),
                None,
                r == 8,
                DatronAutocalStepRequest::GainCalibrate {
                    function: DatronFunction::DcVolts,
                    range_code: r,
                    negative_polarity: true,
                    true_standard_value: Some(-fs),
                    frequency_hz: None,
                    remote_sense: rem_sense,
                },
            );
        }
    }

    // 3. Cardinal Resistance (`10 Ω .. 100 MΩ`) Zero (`C3=`) + Characterization (`C1=`/`C0=`)
    if has_res {
        for (idx, &(nom_ohm, label)) in DATRON_OHM_DECADES.iter().enumerate() {
            let r_code = res_base.range_code_for_decade_index(idx).unwrap();
            let rem_sense = idx < 7;
            if idx == 0 {
                push_row(
                    format!("OHM_R{r_code}_ZERO_C3"),
                    DatronLeadSetup::Rs1KelvinSense,
                    format!("Resistance {label} (R{r_code}) 4W Short Zero Precal (A0 -> C3=)"),
                    None,
                    false,
                    DatronAutocalStepRequest::ZeroPrecal {
                        function: DatronFunction::Resistance,
                        range_code: r_code,
                        remote_sense: true,
                    },
                );
            }
            push_row(
                format!("OHM_R{r_code}_CAL_C0"),
                DatronLeadSetup::Rs1KelvinSense,
                format!(
                    "Resistance {label} (R{r_code}) Cardinal Characterization (M<3458A>C1= -> C0=)"
                ),
                None,
                false,
                DatronAutocalStepRequest::GainCalibrate {
                    function: DatronFunction::Resistance,
                    range_code: r_code,
                    negative_polarity: false,
                    true_standard_value: Some(nom_ohm),
                    frequency_hz: None,
                    remote_sense: rem_sense,
                },
            );
        }
    }

    // 4. AC Voltage (`1 mV .. 1000 V`) Midband 1 kHz Gain (`C0=`)
    if has_acv {
        let acv_cal: &[(u8, &str, f64)] = &[
            (2, "1 mV", 1.0e-3),
            (3, "10 mV", 10.0e-3),
            (4, "100 mV", 100.0e-3),
            (5, "1 V", 1.0),
            (6, "10 V", 10.0),
            (7, "100 V", 100.0),
            (8, "1000 V", 700.0),
        ];
        for &(r, label, volts) in acv_cal {
            if r == 8 && !has_hv {
                continue;
            }
            let lead = if r == 8 {
                DatronLeadSetup::Rs2HighVoltage
            } else {
                DatronLeadSetup::Rs1KelvinSense
            };
            push_row(
                format!("ACV_R{r}_1KHZ_C0"),
                lead,
                format!("ACV {label} (R{r}) @ 1 kHz Gain Cal (C1= -> C0=)"),
                None,
                r == 8,
                DatronAutocalStepRequest::GainCalibrate {
                    function: DatronFunction::AcVolts,
                    range_code: r,
                    negative_polarity: false,
                    true_standard_value: Some(volts),
                    frequency_hz: Some(1_000.0),
                    remote_sense: false,
                },
            );
        }
    }

    // 5. DCI & ACI in STRICT ASCENDING CURRENT ORDER (`100 µA -> 1 A`)
    if has_curr {
        let curr_cal: &[(u8, &str, f64)] = &[
            (1, "100 µA", 100.0e-6),
            (2, "1 mA", 1.0e-3),
            (3, "10 mA", 10.0e-3),
            (4, "100 mA", 100.0e-3),
            (5, "1 A", 1.0),
        ];
        for &(r, label, amps) in curr_cal {
            push_row(
                format!("DCI_R{r}_ZERO_C3"),
                DatronLeadSetup::Rs3CurrentTerminals,
                format!("DCI {label} (R{r}) Zero Precal (A0 -> C3=)"),
                None,
                false,
                DatronAutocalStepRequest::ZeroPrecal {
                    function: DatronFunction::DcCurrent,
                    range_code: r,
                    remote_sense: false,
                },
            );
            push_row(
                format!("DCI_R{r}_POS_C0"),
                DatronLeadSetup::Rs3CurrentTerminals,
                format!("DCI +{label} (R{r}) Gain Cal (C1= -> C0=)"),
                None,
                false,
                DatronAutocalStepRequest::GainCalibrate {
                    function: DatronFunction::DcCurrent,
                    range_code: r,
                    negative_polarity: false,
                    true_standard_value: Some(amps),
                    frequency_hz: None,
                    remote_sense: false,
                },
            );
        }
        for &(r, label, amps) in curr_cal {
            push_row(
                format!("ACI_R{r}_1KHZ_C0"),
                DatronLeadSetup::Rs3CurrentTerminals,
                format!("ACI {label} (R{r}) @ 1 kHz Gain Cal (C1= -> C0=)"),
                None,
                false,
                DatronAutocalStepRequest::GainCalibrate {
                    function: DatronFunction::AcCurrent,
                    range_code: r,
                    negative_polarity: false,
                    true_standard_value: Some(amps),
                    frequency_hz: Some(1_000.0),
                    remote_sense: false,
                },
            );
        }
    }

    // 6. Stamp 16-char Aide-Memoire (`I<16char>=`) and Disable Calibration Mode (`O0W0=`)
    push_row(
        "STAMP_X8_I".into(),
        DatronLeadSetup::Rs1KelvinSense,
        format!("Write 16-character Aide-Memoire NVM calibration stamp ({cal_stamp_16:?})."),
        None,
        false,
        DatronAutocalStepRequest::StampAideMemoire {
            message_16: cal_stamp_16.to_string(),
        },
    );
    push_row(
        "CAL_DISABLE_W0".into(),
        DatronLeadSetup::Rs1KelvinSense,
        "Return output to O0 standby and lock W0 calibration disable.".into(),
        Some("Return rear-panel Calibration Enable keyswitch to RUN.".into()),
        false,
        DatronAutocalStepRequest::DisableCalMode,
    );

    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datron_4808_cardinal_specs_match_10v_dcv_and_10k_4w_resistance() {
        // 1. 10 V DCV on Datron 4808:
        //    90d = `1.0 ppm + 3.0 µV` -> `1.3 ppm`
        //    1Y  = `3.0 ppm + 3.0 µV` -> `3.3 ppm`
        let s24_10v = lookup_datron_spec(
            DatronModel::Datron4808,
            DatronSpecInterval::Hours24,
            CalFunction::DcVolts,
            10.0,
            None,
        )
        .unwrap();
        let s90_10v = lookup_datron_spec(
            DatronModel::Datron4808,
            DatronSpecInterval::Days90,
            CalFunction::DcVolts,
            10.0,
            None,
        )
        .unwrap();
        let s180_10v = lookup_datron_spec(
            DatronModel::Datron4808,
            DatronSpecInterval::Days180,
            CalFunction::DcVolts,
            10.0,
            None,
        )
        .unwrap();
        let s1y_10v = lookup_datron_spec(
            DatronModel::Datron4808,
            DatronSpecInterval::Year1,
            CalFunction::DcVolts,
            10.0,
            None,
        )
        .unwrap();

        assert!((s90_10v.total_ppm.unwrap() - 1.3).abs() < 1e-9);
        assert!((s90_10v.total_abs_si - 13.0e-6).abs() < 1e-12);
        assert!((s1y_10v.total_ppm.unwrap() - 3.3).abs() < 1e-9);
        assert!((s1y_10v.total_abs_si - 33.0e-6).abs() < 1e-12);
        assert!(s24_10v.total_abs_si < s90_10v.total_abs_si);
        assert!(s90_10v.total_abs_si < s180_10v.total_abs_si);
        assert!(s180_10v.total_abs_si < s1y_10v.total_abs_si);

        // 2. 10 kΩ (and 100 Ω / 1 kΩ) 4W Resistance on Datron 4808:
        //    90d = `3.0 ppm`, 1Y = `9.0 ppm`
        for &card_r in &[100.0, 1_000.0, 10_000.0] {
            let r90 = lookup_datron_spec(
                DatronModel::Datron4808,
                DatronSpecInterval::Days90,
                CalFunction::Resistance4W,
                card_r,
                None,
            )
            .unwrap();
            let r1y = lookup_datron_spec(
                DatronModel::Datron4808,
                DatronSpecInterval::Year1,
                CalFunction::Resistance4W,
                card_r,
                None,
            )
            .unwrap();
            assert!((r90.total_ppm.unwrap() - 3.0).abs() < 1e-9);
            assert!((r1y.total_ppm.unwrap() - 9.0).abs() < 1e-9);
        }

        // 3. Datron 4708 has wider tolerances than selected-grade 4808, plus Opt 70 Wideband is 4808-only
        let s90_4708 = lookup_datron_spec(
            DatronModel::Datron4708,
            DatronSpecInterval::Days90,
            CalFunction::DcVolts,
            10.0,
            None,
        )
        .unwrap();
        assert!(s90_4708.total_ppm.unwrap() > s90_10v.total_ppm.unwrap());
        assert!(lookup_datron_spec(
            DatronModel::Datron4808,
            DatronSpecInterval::Days90,
            CalFunction::WidebandAc,
            1.0,
            Some(10.0e6)
        )
        .is_some());
        assert!(lookup_datron_spec(
            DatronModel::Datron4708,
            DatronSpecInterval::Days90,
            CalFunction::WidebandAc,
            1.0,
            Some(10.0e6)
        )
        .is_none());
    }

    #[test]
    fn section7_verification_and_section8_autocal_tables_enforce_rs_groups_and_ascending_current() {
        let opts = DatronModel::Datron4808.default_options();
        let ver = generate_datron_verification_table(
            DatronModel::Datron4808,
            DatronSpecInterval::Year1,
            &opts,
            DatronResistanceRangeBase::R2ToR9,
            true,
        );

        assert!(ver
            .iter()
            .any(|p| p.lead_setup == DatronLeadSetup::Rs1KelvinSense));
        assert!(ver
            .iter()
            .any(|p| p.lead_setup == DatronLeadSetup::Rs2HighVoltage));
        assert!(ver
            .iter()
            .any(|p| p.lead_setup == DatronLeadSetup::Rs3CurrentTerminals));

        // Verify low-voltage DCV ranges R1 (100 µV), R2 (1 mV), R3 (10 mV), R4 (100 mV) use S0 local sense
        for (rc, expected_v) in [(1u8, 100.0e-6), (2, 1.0e-3), (3, 10.0e-3), (4, 100.0e-3)] {
            let low_pt = ver
                .iter()
                .find(|p| {
                    p.cal_function == CalFunction::DcVolts
                        && p.range_code == rc
                        && (p.nominal_value - expected_v).abs() < 1e-12
                })
                .unwrap_or_else(|| panic!("Missing Datron DCV range R{rc} ({expected_v} V)"));
            assert!(
                !low_pt.remote_sense,
                "Datron DCV R{rc} must enforce S0= local sense"
            );
        }

        // Verify ascending DCI range order (`R1=100 µA .. R5=1 A`) with per-range `0, +FS, -FS` grouping
        let dci_pts: Vec<&DatronVerificationPoint> = ver
            .iter()
            .filter(|p| p.cal_function == CalFunction::DcCurrent)
            .collect();
        assert_eq!(dci_pts.len(), 15);
        for (idx, &(rc, fs)) in [
            (1u8, 100.0e-6),
            (2, 1.0e-3),
            (3, 10.0e-3),
            (4, 100.0e-3),
            (5, 1.0),
        ]
        .iter()
        .enumerate()
        {
            let grp = &dci_pts[idx * 3..idx * 3 + 3];
            assert!(grp.iter().all(|p| p.range_code == rc));
            assert!((grp[0].nominal_value).abs() < 1e-15);
            assert_eq!(grp[0].dmm_range_override, Some(1.0e-7));
            assert!((grp[1].nominal_value - fs).abs() < 1e-12);
            assert!((grp[2].nominal_value + fs).abs() < 1e-12);
        }

        // Verify all 8 DCV ranges (`R1..R8`) include per-range `0 V` zero with `dmm_range_override = Some(0.1)`
        for rc in 1u8..=8 {
            let z = ver
                .iter()
                .find(|p| {
                    p.cal_function == CalFunction::DcVolts
                        && p.range_code == rc
                        && p.nominal_value.abs() < 1e-15
                })
                .unwrap_or_else(|| panic!("Missing 0 V zero on Datron DCV R{rc}"));
            assert_eq!(z.dmm_range_override, Some(0.1));
        }

        // Verify ACV R7 (100 V) and R8 (1000 V) ALWAYS enforce S0= local sense (`remote_sense == false`)
        for pt in ver.iter().filter(|p| {
            p.cal_function == CalFunction::AcVolts && (p.range_code == 7 || p.range_code == 8)
        }) {
            assert!(
                !pt.remote_sense && !pt.output_request.remote_sense,
                "Datron ACV R{} point {} must enforce S0= local sense",
                pt.range_code,
                pt.point_id
            );
        }

        // Verify OHM and OHM2W each have 0 Ω + 8 cardinal decades = 9 points
        assert_eq!(ver.iter().filter(|p| p.suite_code == "OHM").count(), 9);
        assert_eq!(ver.iter().filter(|p| p.suite_code == "OHM2W").count(), 9);

        // Verify Dmm3458AAligned 1.9x overrange DMM range selection
        let aligned = generate_datron_verification_table_for_profile(
            DatronModel::Datron4808,
            DatronSpecInterval::Year1,
            crate::manual_specs::VerificationPointProfile::Dmm3458AAligned,
            &opts,
            DatronResistanceRangeBase::R2ToR9,
            true,
        );
        for &(rc, val, expected_dmm) in &[
            (1u8, 190.0e-6, 0.1),
            (2, 1.9e-3, 0.1),
            (3, 19.0e-3, 0.1),
            (4, 190.0e-3, 1.0),
            (5, 1.9, 10.0),
            (6, 19.0, 100.0),
            (7, 190.0, 1000.0),
        ] {
            let p = aligned
                .iter()
                .find(|p| {
                    p.suite_code == "DCV"
                        && p.range_code == rc
                        && (p.nominal_value - val).abs() < 1e-12
                })
                .unwrap_or_else(|| panic!("Missing Datron aligned 1.9x DCV R{rc} ({val} V)"));
            assert_eq!(p.dmm_range_override, Some(expected_dmm));
        }

        let aci_amps: Vec<f64> = ver
            .iter()
            .filter(|p| p.cal_function == CalFunction::AcCurrent)
            .map(|p| p.nominal_value)
            .collect();
        assert_eq!(aci_amps, vec![100.0e-6, 1.0e-3, 10.0e-3, 100.0e-3, 1.0]);

        // Verify Section 8 Autocalibration schedule structure & ascending current order
        let cal_rows = generate_datron_autocal_table(
            DatronModel::Datron4808,
            &opts,
            DatronResistanceRangeBase::R2ToR9,
            true,
            "2026-12-07 CAL",
        );
        assert!(matches!(
            cal_rows.first().unwrap().request,
            DatronAutocalStepRequest::EnableCalMode
        ));
        assert!(matches!(
            cal_rows.last().unwrap().request,
            DatronAutocalStepRequest::DisableCalMode
        ));
        assert!(cal_rows.iter().any(|r| matches!(
            r.request,
            DatronAutocalStepRequest::MasterStandardTransfer { .. }
        )));
        assert!(cal_rows
            .iter()
            .any(|r| matches!(r.request, DatronAutocalStepRequest::StampAideMemoire { .. })));

        let cal_dci_ranges: Vec<u8> = cal_rows
            .iter()
            .filter_map(|r| match r.request {
                DatronAutocalStepRequest::GainCalibrate {
                    function: DatronFunction::DcCurrent,
                    range_code,
                    ..
                } => Some(range_code),
                _ => None,
            })
            .collect();
        assert_eq!(cal_dci_ranges, vec![1, 2, 3, 4, 5]);

        // Every RS2 High-Voltage step (> 200 V pk, where 3458A SENSE HI/LO are unplugged)
        // must enforce 2-wire Local Sense (`S0=`, `remote_sense == false`).
        for pt in ver
            .iter()
            .filter(|p| p.lead_setup == DatronLeadSetup::Rs2HighVoltage)
        {
            assert!(
                !pt.remote_sense && !pt.output_request.remote_sense,
                "RS2 HV point {} must use S0= local sense",
                pt.point_id
            );
        }
        // Every ACV point across all ranges (R2..R8) defaults to 2-wire Local Sense (`S0=`).
        for pt in ver
            .iter()
            .filter(|p| p.datron_function == DatronFunction::AcVolts)
        {
            assert!(
                !pt.remote_sense && !pt.output_request.remote_sense,
                "Datron ACV point {} must default to 2W local sense (S0=)",
                pt.point_id
            );
        }
        // Standard & aligned verification tables include 1 mV ACV (R2) when 5790A is enabled.
        let ver_5790 = generate_datron_verification_table_for_profile(
            DatronModel::Datron4808,
            DatronSpecInterval::Days90,
            crate::manual_specs::VerificationPointProfile::ServiceManual,
            &opts,
            DatronResistanceRangeBase::R2ToR9,
            true,
        );
        assert!(
            ver_5790
                .iter()
                .any(|p| p.datron_function == DatronFunction::AcVolts && p.range_code == 2),
            "Standard Datron ACV verification table must include 1 mV (R2) range"
        );
        for row in cal_rows
            .iter()
            .filter(|r| r.lead_setup == DatronLeadSetup::Rs2HighVoltage)
        {
            match row.request {
                DatronAutocalStepRequest::ZeroPrecal { remote_sense, .. }
                | DatronAutocalStepRequest::GainCalibrate { remote_sense, .. } => {
                    assert!(
                        !remote_sense,
                        "RS2 HV autocal step {} must use S0= local sense",
                        row.step_id
                    );
                }
                _ => {}
            }
        }
    }
}
