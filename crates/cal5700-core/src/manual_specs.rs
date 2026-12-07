//! Fluke 5700A / 5720A Series II Service Manual Rev. 2 (PN 601630, 3/05) range-adjustment
//! tables, full verification test-record tables (`OHM_3_16`, `DCV_3_18`, `DCI_3_20`, `ACV_3_23`),
//! and HP/Keysight 3458A reference uncertainty & TUR calculations.

use serde::{Deserialize, Serialize};

/// Calibration specification interval used for UUT grading and HP 3458A reference uncertainty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CalInterval {
    Hours24,
    Days90,
    Year1,
    Years2,
}

impl CalInterval {
    /// Maps a calibration interval in days (e.g., from `CAL_INTV?`) to the nearest standard interval.
    pub fn from_days(days: u32) -> Self {
        match days {
            0..=1 => Self::Hours24,
            2..=180 => Self::Days90,
            181..=545 => Self::Year1,
            _ => Self::Years2,
        }
    }

    /// Canonical short label (`"24h"`, `"90d"`, `"1y"`, `"2y"`).
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Hours24 => "24h",
            Self::Days90 => "90d",
            Self::Year1 => "1y",
            Self::Years2 => "2y",
        }
    }
}

/// HP / Agilent / Keysight 3458A A9 reference stability tier used for reference uncertainty & TUR.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Meter3458ARefTier {
    /// Standard A9 reference (`8 ppm/year` 10 V stability).
    #[default]
    Standard,
    /// Option 002 high-stability A9 reference (`4 ppm/year`, `03458-66519`).
    Opt002,
    /// HFL ultra-selected A9 reference (`2 ppm/year`, `03458-66529`).
    /// Custom user-selected calibration tier, not a factory catalog option.
    Hfl,
}

impl Meter3458ARefTier {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Opt002, Self::Hfl];

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Standard => "Std (8 ppm/yr)",
            Self::Opt002 => "Opt 002 (4 ppm/yr)",
            Self::Hfl => "Custom HFL Selected (2 ppm/yr)",
        }
    }

    pub const fn cert_label(self) -> &'static str {
        match self {
            Self::Standard => "Standard (8 ppm/yr)",
            Self::Opt002 => "Opt 002 (4 ppm/yr)",
            Self::Hfl => "Custom HFL Selected (2 ppm/yr)",
        }
    }

    pub const fn label(self) -> &'static str {
        self.cert_label()
    }
}

/// Closed-loop per-range adjustment point (`CAL_RNG <range_token>, <cal_value><unit>`)
/// from Service Manual Rev. 2 §3-10 with full `1.0x` settling times.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangeAdjustPoint {
    /// Function group code: `"DCV"`, `"ACV"`, `"DCI"`, `"ACI"`, or `"OHM"`.
    pub function: &'static str,
    /// Exact firmware range identifier token (`DC220MV`..`OHM100M`).
    pub range_token: &'static str,
    /// Nominal calibration setpoint in base SI units (`V`, `A`, or `OHM`).
    pub cal_value: f64,
    /// Base SI unit string (`"V"`, `"A"`, or `"OHM"`).
    pub unit: &'static str,
    /// Programmed frequency in Hz (`0.0` for DC/Ohms, `1000.0` for ACV/ACI).
    pub freq_hz: f64,
    /// 24-hour specification relative term in ppm.
    pub spec_24h_ppm: f64,
    /// 24-hour specification floor adder in base SI units (`V`, `A`, or `Ohm`).
    pub spec_24h_abs: f64,
    /// Full `1.0x` Service Manual settling delay in seconds.
    pub settle_secs: f64,
    /// Whether 4-wire external sense (`EXTSENSE ON`) must be enabled (`true` for `< 100 MOhm`).
    pub requires_ext_sense: bool,
    /// Whether operator high-voltage unlock (`> 100 V` range/output) is required.
    pub requires_hv_unlock: bool,
}

impl RangeAdjustPoint {
    /// Combined 24-hour specification expressed in ppm at `cal_value` (`spec_24h_ppm + spec_24h_abs / |cal_value| * 1e6`).
    pub fn total_spec_24h_ppm(&self) -> f64 {
        if self.cal_value.abs() > 0.0 {
            self.spec_24h_ppm + (self.spec_24h_abs / self.cal_value.abs()) * 1e6
        } else {
            self.spec_24h_ppm
        }
    }
}

/// All 40 automated range-adjustment points (`DCV`: 6, `ACV`: 7, `DCI`: 5, `ACI`: 5, `OHM`: 17).
pub static RANGE_ADJUST_POINTS: &[RangeAdjustPoint] = &[
    // --- DCV (6 points @ 0 Hz) ---
    RangeAdjustPoint {
        function: "DCV",
        range_token: "DC220MV",
        cal_value: 0.1,
        unit: "V",
        freq_hz: 0.0,
        spec_24h_ppm: 4.0,
        spec_24h_abs: 0.4e-6,
        settle_secs: 10.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "DCV",
        range_token: "DC2_2V",
        cal_value: 1.0,
        unit: "V",
        freq_hz: 0.0,
        spec_24h_ppm: 3.0,
        spec_24h_abs: 0.7e-6,
        settle_secs: 5.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "DCV",
        range_token: "DC11V",
        cal_value: 10.0,
        unit: "V",
        freq_hz: 0.0,
        spec_24h_ppm: 2.0,
        spec_24h_abs: 2.5e-6,
        settle_secs: 5.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "DCV",
        range_token: "DC22V",
        cal_value: 10.0,
        unit: "V",
        freq_hz: 0.0,
        spec_24h_ppm: 2.0,
        spec_24h_abs: 4.0e-6,
        settle_secs: 5.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "DCV",
        range_token: "DC220V",
        cal_value: 100.0,
        unit: "V",
        freq_hz: 0.0,
        spec_24h_ppm: 3.0,
        spec_24h_abs: 40.0e-6,
        settle_secs: 20.0,
        requires_ext_sense: false,
        requires_hv_unlock: true,
    },
    RangeAdjustPoint {
        function: "DCV",
        range_token: "DC1100V",
        cal_value: 1000.0,
        unit: "V",
        freq_hz: 0.0,
        spec_24h_ppm: 4.0,
        spec_24h_abs: 400.0e-6,
        settle_secs: 20.0,
        requires_ext_sense: false,
        requires_hv_unlock: true,
    },
    // --- ACV (7 points @ 1000 Hz) ---
    RangeAdjustPoint {
        function: "ACV",
        range_token: "AC2_2MV",
        cal_value: 0.002,
        unit: "V",
        freq_hz: 1000.0,
        spec_24h_ppm: 70.0,
        spec_24h_abs: 4.0e-6,
        settle_secs: 10.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACV",
        range_token: "AC22MV",
        cal_value: 0.02,
        unit: "V",
        freq_hz: 1000.0,
        spec_24h_ppm: 70.0,
        spec_24h_abs: 4.0e-6,
        settle_secs: 10.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACV",
        range_token: "AC220MV",
        cal_value: 0.2,
        unit: "V",
        freq_hz: 1000.0,
        spec_24h_ppm: 54.0,
        spec_24h_abs: 7.0e-6,
        settle_secs: 5.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACV",
        range_token: "AC2_2V",
        cal_value: 2.0,
        unit: "V",
        freq_hz: 1000.0,
        spec_24h_ppm: 37.0,
        spec_24h_abs: 8.0e-6,
        settle_secs: 5.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACV",
        range_token: "AC22V",
        cal_value: 20.0,
        unit: "V",
        freq_hz: 1000.0,
        spec_24h_ppm: 39.0,
        spec_24h_abs: 50.0e-6,
        settle_secs: 5.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACV",
        range_token: "AC220V",
        cal_value: 200.0,
        unit: "V",
        freq_hz: 1000.0,
        spec_24h_ppm: 45.0,
        spec_24h_abs: 600.0e-6,
        settle_secs: 20.0,
        requires_ext_sense: false,
        requires_hv_unlock: true,
    },
    RangeAdjustPoint {
        function: "ACV",
        range_token: "AC1100V",
        cal_value: 750.0,
        unit: "V",
        freq_hz: 1000.0,
        spec_24h_ppm: 105.0,
        spec_24h_abs: 6000.0e-6,
        settle_secs: 20.0,
        requires_ext_sense: false,
        requires_hv_unlock: true,
    },
    // --- DCI (5 points @ 0 Hz) ---
    RangeAdjustPoint {
        function: "DCI",
        range_token: "DC220UA",
        cal_value: 0.0001,
        unit: "A",
        freq_hz: 0.0,
        spec_24h_ppm: 32.0,
        spec_24h_abs: 6.0e-9,
        settle_secs: 20.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "DCI",
        range_token: "DC2_2MA",
        cal_value: 0.001,
        unit: "A",
        freq_hz: 0.0,
        spec_24h_ppm: 25.0,
        spec_24h_abs: 7.0e-9,
        settle_secs: 10.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "DCI",
        range_token: "DC22MA",
        cal_value: 0.01,
        unit: "A",
        freq_hz: 0.0,
        spec_24h_ppm: 25.0,
        spec_24h_abs: 40.0e-9,
        settle_secs: 5.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "DCI",
        range_token: "DC220MA",
        cal_value: 0.1,
        unit: "A",
        freq_hz: 0.0,
        spec_24h_ppm: 35.0,
        spec_24h_abs: 700.0e-9,
        settle_secs: 1.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "DCI",
        range_token: "DC2_2A",
        cal_value: 1.0,
        unit: "A",
        freq_hz: 0.0,
        spec_24h_ppm: 50.0,
        spec_24h_abs: 1200.0e-9,
        settle_secs: 1.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    // --- ACI (5 points @ 1000 Hz) ---
    RangeAdjustPoint {
        function: "ACI",
        range_token: "AC220UA",
        cal_value: 0.0001,
        unit: "A",
        freq_hz: 1000.0,
        spec_24h_ppm: 130.0,
        spec_24h_abs: 10.0e-9,
        settle_secs: 20.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACI",
        range_token: "AC2_2MA",
        cal_value: 0.001,
        unit: "A",
        freq_hz: 1000.0,
        spec_24h_ppm: 130.0,
        spec_24h_abs: 35.0e-9,
        settle_secs: 10.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACI",
        range_token: "AC22MA",
        cal_value: 0.01,
        unit: "A",
        freq_hz: 1000.0,
        spec_24h_ppm: 130.0,
        spec_24h_abs: 350.0e-9,
        settle_secs: 5.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACI",
        range_token: "AC220MA",
        cal_value: 0.1,
        unit: "A",
        freq_hz: 1000.0,
        spec_24h_ppm: 130.0,
        spec_24h_abs: 3500.0e-9,
        settle_secs: 1.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "ACI",
        range_token: "AC2_2A",
        cal_value: 1.0,
        unit: "A",
        freq_hz: 1000.0,
        spec_24h_ppm: 214.0,
        spec_24h_abs: 35000.0e-9,
        settle_secs: 1.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
    // --- OHM (17 points: 1 Ohm .. 100 MOhm) ---
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM1",
        cal_value: 1.0,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 70.0,
        spec_24h_abs: 0.0,
        settle_secs: 20.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM1_9",
        cal_value: 1.9,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 70.0,
        spec_24h_abs: 0.0,
        settle_secs: 20.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM10",
        cal_value: 10.0,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 20.0,
        spec_24h_abs: 0.0,
        settle_secs: 20.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM19",
        cal_value: 19.0,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 20.0,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM100",
        cal_value: 100.0,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 8.0,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM190",
        cal_value: 190.0,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 8.0,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM1K",
        cal_value: 1e3,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 5.5,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM1_9K",
        cal_value: 1.9e3,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 5.5,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM10K",
        cal_value: 10e3,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 5.0,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM19K",
        cal_value: 19e3,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 5.0,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM100K",
        cal_value: 100e3,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 5.5,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM190K",
        cal_value: 190e3,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 6.0,
        spec_24h_abs: 0.0,
        settle_secs: 5.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM1M",
        cal_value: 1e6,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 10.0,
        spec_24h_abs: 0.0,
        settle_secs: 10.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM1_9M",
        cal_value: 1.9e6,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 12.0,
        spec_24h_abs: 0.0,
        settle_secs: 10.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM10M",
        cal_value: 10e6,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 27.0,
        spec_24h_abs: 0.0,
        settle_secs: 15.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM19M",
        cal_value: 19e6,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 35.0,
        spec_24h_abs: 0.0,
        settle_secs: 15.0,
        requires_ext_sense: true,
        requires_hv_unlock: false,
    },
    RangeAdjustPoint {
        function: "OHM",
        range_token: "OHM100M",
        cal_value: 100e6,
        unit: "OHM",
        freq_hz: 0.0,
        spec_24h_ppm: 85.0,
        spec_24h_abs: 0.0,
        settle_secs: 20.0,
        requires_ext_sense: false,
        requires_hv_unlock: false,
    },
];

/// Returns all range-adjustment points for a given function (`"DCV"`, `"ACV"`, `"DCI"`, `"ACI"`, `"OHM"`).
pub fn range_adjust_points_for_function(function: &str) -> Vec<&'static RangeAdjustPoint> {
    let f = function.trim();
    RANGE_ADJUST_POINTS
        .iter()
        .filter(|p| p.function.eq_ignore_ascii_case(f))
        .collect()
}

/// Looks up a range-adjustment point by its `RANGE?` token (e.g. `"DC11V"` or `"OHM10K"`).
pub fn lookup_range_adjust_point(range_token: &str) -> Option<&'static RangeAdjustPoint> {
    let tok = range_token.trim();
    RANGE_ADJUST_POINTS
        .iter()
        .find(|p| p.range_token.eq_ignore_ascii_case(tok))
}

/// Verification test-record row transcribed from Service Manual PN 601630 Rev. 2 (3/05), Chapter 3
/// (`OHM_3_16`, `DCV_3_18`, `DCI_3_20`, `ACV_3_23`).
///
/// Printed figures are preserved verbatim; rows with internal manual typos carry
/// `manual_errata_note: Some(...)` and `v14_rom_90d_ppm` where V1.4 `UNCERT?` settles the true spec.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ManualVerificationRow {
    /// Nominal output level in base SI units (`Ohm`, `V`, `A`, or `V rms`).
    pub nominal: f64,
    /// Frequency in Hz (`0.0` for DC/Ohms).
    pub freq_hz: f64,
    /// Expected 5720A `RANGE?` token (`"DC11V"`, `"OHM10K"`, `"AC2_2V"`, etc.).
    pub range_token: &'static str,
    /// If `Some(v)`, set `OUT <v>` first, assert `RANGELCK ON`, then step down to `nominal`.
    pub range_lock_from: Option<f64>,
    /// As-printed 90-day UUT specification referred to the calibrator output, in ppm.
    pub spec_90d_ppm: f64,
    /// Optional 1-year UUT specification in ppm (`None` where the manual test record prints 90d only).
    pub spec_1y_ppm: Option<f64>,
    /// Null-detector / Fluke 752A voltage divider ratio (`1.0` normally; `10.0` at 100 V, `100.0` at 1000 V DC).
    pub divider: f64,
    /// Manual reference standard uncertainty column in ppm (e.g., 5790A 1-Year Spec on Table 3-23).
    pub ref_spec_ppm: Option<f64>,
    /// Manual printed TUR column (`spec / ref_spec`), where tabulated.
    pub printed_tur: Option<f64>,
    /// Manual printed guard-band multiplier (`<= 1.0`), where tabulated.
    pub guard_band: Option<f64>,
    /// Manual printed guard-banded test limit in ppm, where tabulated.
    pub test_limit_ppm: Option<f64>,
    /// V1.4 ROM `UNCERT?` 90-day value in ppm where a manual errata/discrepancy was confirmed.
    pub v14_rom_90d_ppm: Option<f64>,
    /// Non-errata footnote from the manual table (e.g. `"(1) optional"`, `"(3) only for units used with a 5725A"`).
    pub manual_note: Option<&'static str>,
    /// `SUSPECT` / errata note when the printed Service Manual Rev. 2 row contradicts itself or V1.4 ROM.
    pub manual_errata_note: Option<&'static str>,
}

impl ManualVerificationRow {
    /// Returns the V1.4 ROM-verified 90-day spec when an errata overrides a printed typo,
    /// otherwise returns `spec_90d_ppm`.
    pub const fn effective_spec_90d_ppm(&self) -> f64 {
        match self.v14_rom_90d_ppm {
            Some(v) => v,
            None => self.spec_90d_ppm,
        }
    }
}

#[allow(clippy::too_many_arguments)]
const fn ohm_row(
    nominal: f64,
    range_token: &'static str,
    spec_90d_ppm: f64,
    ref_spec_ppm: Option<f64>,
    printed_tur: Option<f64>,
    guard_band: Option<f64>,
    test_limit_ppm: Option<f64>,
    manual_note: Option<&'static str>,
) -> ManualVerificationRow {
    ManualVerificationRow {
        nominal,
        freq_hz: 0.0,
        range_token,
        range_lock_from: None,
        spec_90d_ppm,
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm,
        printed_tur,
        guard_band,
        test_limit_ppm,
        v14_rom_90d_ppm: None,
        manual_note,
        manual_errata_note: None,
    }
}

/// Service Manual Rev. 2 Table 3-16: "5720A Resistance Test Record" (17 points, pages 3-50/3-51).
pub static OHM_3_16: &[ManualVerificationRow] = &[
    ohm_row(
        1.0,
        "OHM1",
        95.0,
        Some(5.9),
        Some(16.06),
        Some(1.000),
        Some(95.0),
        Some("manual: current-source method, Table 3-4 (100 mA)"),
    ),
    ohm_row(
        1.9,
        "OHM1_9",
        95.0,
        Some(5.9),
        Some(16.06),
        Some(1.000),
        Some(95.0),
        Some("manual: current-source method, Table 3-4 (100 mA)"),
    ),
    ohm_row(
        10.0,
        "OHM10",
        25.0,
        Some(5.9),
        Some(4.23),
        Some(1.000),
        Some(25.0),
        Some("manual: current-source method, Table 3-4 (10 mA)"),
    ),
    ohm_row(
        19.0,
        "OHM19",
        25.0,
        None,
        None,
        None,
        None,
        Some("(1) optional"),
    ),
    ohm_row(
        100.0,
        "OHM100",
        11.0,
        Some(5.1),
        Some(2.16),
        Some(0.970),
        Some(10.7),
        Some("(1) optional"),
    ),
    ohm_row(
        190.0,
        "OHM190",
        11.0,
        None,
        None,
        None,
        None,
        Some("(1) optional"),
    ),
    ohm_row(
        1e3,
        "OHM1K",
        9.0,
        Some(4.7),
        Some(1.91),
        Some(0.926),
        Some(8.3),
        Some("(1) optional"),
    ),
    ohm_row(
        1.9e3,
        "OHM1_9K",
        9.0,
        None,
        None,
        None,
        None,
        Some("(1) optional"),
    ),
    ohm_row(
        10e3,
        "OHM10K",
        9.0,
        Some(3.1),
        Some(2.92),
        Some(0.978),
        Some(8.8),
        None,
    ),
    ohm_row(
        19e3,
        "OHM19K",
        9.0,
        Some(3.5),
        Some(2.55),
        Some(0.963),
        Some(8.7),
        None,
    ),
    ohm_row(
        100e3,
        "OHM100K",
        11.0,
        Some(5.1),
        Some(2.15),
        Some(0.942),
        Some(10.4),
        Some("(1) optional"),
    ),
    ohm_row(
        190e3,
        "OHM190K",
        11.0,
        None,
        None,
        None,
        None,
        Some("(1) optional"),
    ),
    ohm_row(
        1e6,
        "OHM1M",
        18.0,
        Some(8.1),
        Some(2.23),
        Some(0.948),
        Some(17.1),
        Some("(1) optional"),
    ),
    ohm_row(
        1.9e6,
        "OHM1_9M",
        19.0,
        None,
        None,
        None,
        None,
        Some("(1) optional"),
    ),
    ohm_row(
        10e6,
        "OHM10M",
        37.0,
        Some(12.0),
        Some(3.07),
        Some(0.982),
        Some(36.3),
        None,
    ),
    ohm_row(
        19e6,
        "OHM19M",
        47.0,
        Some(21.9),
        Some(2.15),
        Some(0.942),
        Some(44.3),
        None,
    ),
    ohm_row(
        100e6,
        "OHM100M",
        110.0,
        None,
        None,
        None,
        None,
        Some("(2) ~5 min settling to 0.005%: the manual does not recommend a DMM here"),
    ),
];

/// Service Manual Rev. 2 Table 3-18: "DC Voltage Test Record for 5720A" (10 points, page 3-54).
///
/// Above 10 V, the manual's null-detector method divides the output down to 10 V via a Fluke 752A
/// (`divider = 10.0` at 100 V, `100.0` at 1000 V), so `spec_90d_ppm` refers to `(limit_uv * divider) / |nominal|`.
pub static DCV_3_18: &[ManualVerificationRow] = &[
    ManualVerificationRow {
        nominal: 0.1,
        freq_hz: 0.0,
        range_token: "DC220MV",
        range_lock_from: None,
        spec_90d_ppm: 12.0, // 1.20 uV / 0.1 V
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(12.0),
        v14_rom_90d_ppm: None,
        manual_note: None,
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: 1.0,
        freq_hz: 0.0,
        range_token: "DC2_2V",
        range_lock_from: None,
        spec_90d_ppm: 4.8, // 4.8 uV / 1.0 V
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(4.8),
        v14_rom_90d_ppm: None,
        manual_note: None,
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: 1.0,
        freq_hz: 0.0,
        range_token: "DC11V",
        range_lock_from: Some(10.0),
        spec_90d_ppm: 6.0, // 6.0 uV / 1.0 V (range-locked on 11 V range)
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(6.0),
        v14_rom_90d_ppm: None,
        manual_note: Some("note 3: set by Range Lock from 10 V"),
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: 10.0,
        freq_hz: 0.0,
        range_token: "DC11V",
        range_lock_from: None,
        spec_90d_ppm: 3.3, // 33.0 uV / 10.0 V
        spec_1y_ppm: Some(4.3), // V1.4 UNCERT? at CAL_INTV 365 = 4.30 ppm
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(3.3),
        v14_rom_90d_ppm: None,
        manual_note: None,
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: 10.0,
        freq_hz: 0.0,
        range_token: "DC22V",
        range_lock_from: Some(20.0),
        spec_90d_ppm: 3.5, // 35.0 uV / 10.0 V (range-locked on 22 V range)
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(3.5),
        v14_rom_90d_ppm: None,
        manual_note: Some("note 3: set by Range Lock from 20 V"),
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: 100.0,
        freq_hz: 0.0,
        range_token: "DC220V",
        range_lock_from: None,
        spec_90d_ppm: 4.5, // (45.0 uV * 10.0) / 100.0 V = 450 uV / 100 V
        spec_1y_ppm: None,
        divider: 10.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(4.5),
        v14_rom_90d_ppm: None,
        manual_note: Some("752A 10:1 divider (45 uV at null detector = 450 uV at output)"),
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: 1000.0,
        freq_hz: 0.0,
        range_token: "DC1100V",
        range_lock_from: None,
        spec_90d_ppm: 6.5, // (65.0 uV * 100.0) / 1000.0 V = 6500 uV / 1000 V
        spec_1y_ppm: None,
        divider: 100.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(6.5),
        v14_rom_90d_ppm: None,
        manual_note: Some("752A 100:1 divider (65 uV at null detector = 6500 uV at output)"),
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: -0.1,
        freq_hz: 0.0,
        range_token: "DC220MV",
        range_lock_from: None,
        spec_90d_ppm: 12.0,
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(12.0),
        v14_rom_90d_ppm: None,
        manual_note: None,
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: -1.0,
        freq_hz: 0.0,
        range_token: "DC2_2V",
        range_lock_from: None,
        spec_90d_ppm: 4.8,
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(4.8),
        v14_rom_90d_ppm: None,
        manual_note: None,
        manual_errata_note: None,
    },
    ManualVerificationRow {
        nominal: -10.0,
        freq_hz: 0.0,
        range_token: "DC11V",
        range_lock_from: None,
        spec_90d_ppm: 0.6, // Printed +/-6.0 uV (copy error from 1 V on DC11V)
        spec_1y_ppm: Some(4.3),
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(0.6),
        v14_rom_90d_ppm: Some(3.3),
        manual_note: None,
        manual_errata_note: Some(
            "SUSPECT: printed +/-6.0 uV (0.6 ppm), repeating the 1 V-on-11 V row; +10 V on DC11V is +/-33 uV (3.3 ppm), and V1.4 UNCERT? at -10 V (90d) confirms 3.30 ppm = 33 uV",
        ),
    },
];

const DCI_200UA_NOTE: &str =
    "V1.4 UNCERT? (CAL_INTV 90) is 77 ppm here and 5700A Table 3-21 is 100 ppm; printed 49 ppm is tighter than both, so prefer live UNCERT?";

const fn dci_row(
    nominal: f64,
    range_token: &'static str,
    limit_ppm: f64,
    v14_rom_90d_ppm: Option<f64>,
    manual_note: Option<&'static str>,
) -> ManualVerificationRow {
    ManualVerificationRow {
        nominal,
        freq_hz: 0.0,
        range_token,
        range_lock_from: None,
        spec_90d_ppm: limit_ppm,
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: Some(limit_ppm),
        v14_rom_90d_ppm,
        manual_note,
        manual_errata_note: None,
    }
}

/// Service Manual Rev. 2 Table 3-20: "Direct Current Accuracy Test Record (5720A)" (10 points, page 3-56).
pub static DCI_3_20: &[ManualVerificationRow] = &[
    dci_row(
        2.0,
        "DC2_2A",
        118.0,
        None,
        Some("shunt 0.1 Ohm (0.2 V DMM); exceeds 3458A 1.05 A direct input"),
    ),
    dci_row(
        -2.0,
        "DC2_2A",
        118.0,
        None,
        Some("shunt 0.1 Ohm (0.2 V DMM); exceeds 3458A 1.05 A direct input"),
    ),
    dci_row(0.2, "DC220MA", 57.0, None, None),
    dci_row(-0.2, "DC220MA", 57.0, None, None),
    dci_row(0.02, "DC22MA", 38.0, None, None),
    dci_row(-0.02, "DC22MA", 38.0, None, None),
    dci_row(0.002, "DC2_2MA", 39.0, None, None),
    dci_row(-0.002, "DC2_2MA", 39.0, None, None),
    dci_row(200e-6, "DC220UA", 49.0, Some(77.0), Some(DCI_200UA_NOTE)),
    dci_row(-200e-6, "DC220UA", 49.0, Some(77.0), Some(DCI_200UA_NOTE)),
];

const ACV_N1: &str = "(1) bottom of the 22 V range";
const ACV_N2: &str = "(2) watch the output 10 min: stable within +/-7.5 ppm";
const ACV_N3: &str = "(3) only for units used with a 5725A";

#[allow(clippy::too_many_arguments)]
const fn acv_row(
    nominal: f64,
    freq_hz: f64,
    range_token: &'static str,
    spec_90d_ppm: f64,
    ref_5790a_1y_ppm: f64,
    tur: f64,
    gb: f64,
    limit_ppm: Option<f64>,
    v14_rom_90d_ppm: Option<f64>,
    manual_note: Option<&'static str>,
    manual_errata_note: Option<&'static str>,
) -> ManualVerificationRow {
    ManualVerificationRow {
        nominal,
        freq_hz,
        range_token,
        range_lock_from: None,
        spec_90d_ppm,
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: Some(ref_5790a_1y_ppm),
        printed_tur: Some(tur),
        guard_band: Some(gb),
        test_limit_ppm: limit_ppm,
        v14_rom_90d_ppm,
        manual_note,
        manual_errata_note,
    }
}

/// Service Manual Rev. 2 Table 3-23: "5720A AC Voltage Output Test Record" (67 points, pages 3-58/3-59).
pub static ACV_3_23: &[ManualVerificationRow] = &[
    // 2 mV (AC2_2MV)
    acv_row(0.002, 1e3, "AC2_2MV", 2590.0, 1070.0, 2.42, 0.958, Some(2480.0), None, None, None),
    acv_row(0.002, 20e3, "AC2_2MV", 2590.0, 1070.0, 2.42, 0.958, Some(2480.0), None, Some("GB printed '0958'"), None),
    acv_row(0.002, 50e3, "AC2_2MV", 2730.0, 1810.0, 1.51, 0.882, Some(2408.0), None, None, None),
    acv_row(0.002, 100e3, "AC2_2MV", 3540.0, 2450.0, 1.44, 0.874, Some(3093.0), None, None, None),
    acv_row(0.002, 300e3, "AC2_2MV", 7200.0, 4300.0, 1.67, 0.903, Some(6498.0), None, None, None),
    acv_row(0.002, 500e3, "AC2_2MV", 14000.0, 6400.0, 2.19, 0.945, Some(13223.0), None, None, None),
    acv_row(0.002, 1e6, "AC2_2MV", 15600.0, 7500.0, 2.08, 0.938, Some(14637.0), None, None, None),
    acv_row(
        0.002,
        40.0,
        "AC2_2MV",
        2950.0,
        1070.0,
        2.42,
        0.958,
        Some(2480.0),
        Some(2590.0),
        None,
        Some("SUSPECT: spec printed 2950, but TUR (2.42) and limit (2480) imply 2590; CONFIRMED V1.4 UNCERT? (90d) = 2590 ppm"),
    ),
    acv_row(0.002, 20.0, "AC2_2MV", 2605.0, 1390.0, 1.87, 0.923, Some(2403.0), None, None, None),
    acv_row(0.002, 10.0, "AC2_2MV", 2770.0, 2350.0, 1.18, 0.823, Some(2280.0), None, None, None),
    // 20 mV (AC22MV)
    acv_row(0.02, 1e3, "AC22MV", 340.0, 175.0, 1.94, 0.928, Some(316.0), None, None, None),
    acv_row(0.02, 20e3, "AC22MV", 340.0, 175.0, 1.94, 0.928, Some(316.0), None, None, None),
    acv_row(0.02, 50e3, "AC22MV", 480.0, 310.0, 1.55, 0.887, Some(426.0), None, None, None),
    acv_row(0.02, 100e3, "AC22MV", 840.0, 435.0, 1.93, 0.928, Some(779.0), None, None, None),
    acv_row(0.02, 300e3, "AC22MV", 1800.0, 1010.0, 1.78, 0.914, Some(1646.0), None, None, None),
    acv_row(
        0.02,
        500e3,
        "AC22MV",
        2750.0,
        1290.0,
        2.13,
        0.942,
        Some(2789.0),
        Some(2750.0),
        None,
        Some("SUSPECT: printed limit 2789 exceeds spec 2750 (spec * GB = 2591); V1.4 UNCERT? (90d) = 2750 ppm confirms spec"),
    ),
    acv_row(0.02, 1e6, "AC22MV", 4350.0, 2100.0, 2.07, 0.938, Some(4079.0), None, None, None),
    acv_row(0.02, 40.0, "AC22MV", 340.0, 175.0, 1.94, 0.928, Some(316.0), None, None, None),
    acv_row(
        0.02,
        20.0,
        "AC22MV",
        355.0,
        255.0,
        1.94,
        0.866,
        Some(307.0),
        Some(355.0),
        None,
        Some("SUSPECT: printed TUR 1.94, but 355/255 = 1.39 (matching GB 0.866); V1.4 UNCERT? (90d) = 355 ppm confirms spec"),
    ),
    acv_row(0.02, 10.0, "AC22MV", 520.0, 355.0, 1.46, 0.877, Some(456.0), None, None, None),
    // 200 mV (AC220MV)
    acv_row(0.2, 1e3, "AC220MV", 130.0, 45.0, 2.89, 0.977, Some(127.0), None, None, None),
    acv_row(0.2, 20e3, "AC220MV", 130.0, 45.0, 2.89, 0.977, Some(127.0), None, None, None),
    acv_row(0.2, 50e3, "AC220MV", 270.0, 79.0, 3.42, 0.990, Some(267.0), None, None, None),
    acv_row(0.2, 100e3, "AC220MV", 640.0, 172.0, 3.72, 0.996, Some(638.0), None, None, None),
    acv_row(0.2, 300e3, "AC220MV", 1025.0, 270.0, 3.80, 0.997, Some(1022.0), None, None, None),
    acv_row(0.2, 500e3, "AC220MV", 1650.0, 420.0, 3.93, 0.999, Some(1648.0), None, None, None),
    acv_row(0.2, 1e6, "AC220MV", 3200.0, 1040.0, 3.08, 0.982, Some(3143.0), None, None, None),
    acv_row(0.2, 40.0, "AC220MV", 130.0, 45.0, 2.89, 0.977, Some(127.0), None, None, None),
    acv_row(
        0.2,
        20.0,
        "AC220MV",
        245.0,
        92.0,
        1.58,
        0.891,
        Some(129.0),
        Some(145.0),
        None,
        Some("SUSPECT: spec printed 245, but TUR (1.58 = 145/92) and limit (129 = 145 * 0.891) imply 145; CONFIRMED V1.4 UNCERT? (90d) = 145 ppm"),
    ),
    acv_row(0.2, 10.0, "AC220MV", 345.0, 217.0, 1.59, 0.892, Some(308.0), None, None, None),
    // 2 V (AC2_2V)
    acv_row(2.0, 1e3, "AC2_2V", 52.0, 24.0, 2.17, 0.943, Some(49.0), None, None, None),
    acv_row(2.0, 20e3, "AC2_2V", 52.0, 24.0, 2.17, 0.943, Some(49.0), None, None, None),
    acv_row(2.0, 50e3, "AC2_2V", 91.0, 46.0, 1.98, 0.931, Some(85.0), None, None, None),
    acv_row(2.0, 100e3, "AC2_2V", 145.0, 71.0, 2.04, 0.936, Some(136.0), None, None, None),
    acv_row(2.0, 300e3, "AC2_2V", 470.0, 160.0, 2.94, 0.978, Some(460.0), None, None, None),
    acv_row(2.0, 500e3, "AC2_2V", 1225.0, 260.0, 4.70, 1.000, None, None, Some("limit printed as a dash; GB 1.000, so limit equals spec"), None),
    acv_row(
        2.0,
        1e6,
        "AC2_2V",
        2100.0,
        900.0,
        2.23,
        0.953,
        Some(2001.0),
        Some(2000.0),
        None,
        Some("SUSPECT: printed TUR 2.23 vs 2100/900 = 2.33; V1.4 UNCERT? (90d) = 2000 ppm (2000/900 = 2.22), confirming spec column error"),
    ),
    acv_row(2.0, 40.0, "AC2_2V", 52.0, 24.0, 2.17, 0.943, Some(49.0), None, None, None),
    acv_row(2.0, 20.0, "AC2_2V", 110.0, 66.0, 1.67, 0.901, Some(99.0), None, None, None),
    acv_row(2.0, 10.0, "AC2_2V", 295.0, 200.0, 1.48, 0.878, Some(259.0), None, None, None),
    // 2.3 V & 20 V (AC22V)
    acv_row(2.3, 1e3, "AC22V", 81.0, 24.0, 3.37, 0.989, Some(80.0), None, Some(ACV_N1), None),
    acv_row(20.0, 1e3, "AC22V", 52.0, 27.0, 1.87, 0.923, Some(47.0), None, None, None),
    acv_row(20.0, 20e3, "AC22V", 52.0, 27.0, 1.87, 0.923, Some(47.0), None, None, None),
    acv_row(20.0, 50e3, "AC22V", 91.0, 48.0, 1.90, 0.924, Some(84.0), None, None, None),
    acv_row(20.0, 100e3, "AC22V", 128.0, 81.0, 1.57, 0.891, Some(114.0), None, None, None),
    acv_row(20.0, 300e3, "AC22V", 350.0, 190.0, 1.84, 0.920, Some(322.0), None, None, None),
    acv_row(20.0, 500e3, "AC22V", 1225.0, 400.0, 3.06, 0.982, Some(1203.0), None, None, None),
    acv_row(20.0, 1e6, "AC22V", 1800.0, 1200.0, 1.50, 0.881, Some(1585.0), None, None, None),
    acv_row(20.0, 40.0, "AC22V", 52.0, 27.0, 1.87, 0.923, Some(47.0), None, Some(ACV_N2), None),
    acv_row(20.0, 20.0, "AC22V", 110.0, 67.0, 1.64, 0.899, Some(99.0), None, None, None),
    acv_row(20.0, 10.0, "AC22V", 295.0, 200.0, 1.48, 0.878, Some(259.0), None, None, None),
    // 200 V (AC220V)
    acv_row(200.0, 1e3, "AC220V", 64.0, 31.0, 2.05, 0.936, Some(59.0), None, None, None),
    acv_row(200.0, 20e3, "AC220V", 64.0, 31.0, 2.05, 0.936, Some(59.0), None, None, None),
    acv_row(200.0, 50e3, "AC220V", 101.0, 69.0, 1.46, 0.875, Some(88.0), None, None, None),
    acv_row(200.0, 100e3, "AC220V", 185.0, 98.0, 1.89, 0.923, Some(171.0), None, None, None),
    acv_row(200.0, 40.0, "AC220V", 64.0, 31.0, 2.05, 0.936, Some(59.0), None, Some(ACV_N2), None),
    acv_row(200.0, 20.0, "AC220V", 110.0, 68.0, 1.62, 0.896, Some(99.0), None, None, None),
    acv_row(200.0, 10.0, "AC220V", 295.0, 200.0, 1.48, 0.878, Some(259.0), None, None, None),
    // 300 V / 600 V / 1000 V (AC1100V / 5725A)
    acv_row(300.0, 20e3, "AC1100V", 145.0, 41.0, 3.54, 0.993, Some(144.0), None, Some(ACV_N3), None),
    acv_row(600.0, 50e3, "AC1100V", 378.0, 130.0, 2.91, 0.977, Some(369.0), None, Some(ACV_N3), None),
    acv_row(
        600.0,
        100e3,
        "AC1100V",
        1375.0,
        500.0,
        2.21,
        0.945,
        Some(1299.0),
        None,
        Some(ACV_N3),
        Some("SUSPECT: TUR printed 2.21, but 1375/500 = 2.75 (spec * GB = 1299 agrees with printed limit)"),
    ),
    acv_row(1000.0, 1e3, "AC1100V", 79.0, 38.0, 2.08, 0.938, Some(74.0), None, None, None),
    acv_row(1000.0, 50.0, "AC1100V", 79.0, 38.0, 2.08, 0.938, Some(74.0), None, None, None),
    acv_row(1000.0, 300.0, "AC1100V", 79.0, 38.0, 2.08, 0.938, Some(74.0), None, None, None),
    acv_row(1000.0, 20e3, "AC1100V", 131.0, 38.0, 3.45, 0.991, Some(130.0), None, Some(ACV_N3), None),
    acv_row(1000.0, 30e3, "AC1100V", 371.0, 130.0, 2.85, 0.975, Some(362.0), None, Some(ACV_N3), None),
    acv_row(1000.0, 40.0, "AC1100V", 84.0, 38.0, 2.21, 0.945, Some(79.0), None, Some(ACV_N3), None),
];

const fn aci_row(
    nominal: f64,
    freq_hz: f64,
    range_token: &'static str,
    spec_90d_ppm: f64,
    manual_note: Option<&'static str>,
) -> ManualVerificationRow {
    ManualVerificationRow {
        nominal,
        freq_hz,
        range_token,
        range_lock_from: None,
        spec_90d_ppm,
        spec_1y_ppm: None,
        divider: 1.0,
        ref_spec_ppm: None,
        printed_tur: None,
        guard_band: None,
        test_limit_ppm: None,
        v14_rom_90d_ppm: None,
        manual_note,
        manual_errata_note: None,
    }
}

/// Fluke 5700A/5720A/5730A Mainframe AC Current Verification Test Points
/// (Fluke 5730A Service Manual Tables 17 & 18, pp. 85-87; 90-day 99% confidence specifications
/// evaluated at test point `ppm_reading + floor_A / nominal * 1e6`).
/// Points up to `1.0 A` (`<= 1.05 A`) are within the HP 3458A direct `ACI` terminal ceiling;
/// `2.0 A` points require an external AC current shunt (`Extended Calibration`).
pub static ACI_VERIFY: &[ManualVerificationRow] = &[
    // 220 uA range (200 uA test point)
    aci_row(200e-6, 10.0, "AC220UA", 380.0, None),
    aci_row(200e-6, 20.0, "AC220UA", 240.0, None),
    aci_row(200e-6, 40.0, "AC220UA", 167.0, None),
    aci_row(200e-6, 1_000.0, "AC220UA", 167.0, None),
    aci_row(200e-6, 5_000.0, "AC220UA", 395.0, None),
    aci_row(200e-6, 10_000.0, "AC220UA", 1_500.0, None),
    // 2.2 mA range (2 mA test point)
    aci_row(2e-3, 10.0, "AC2_2MA", 305.0, None),
    aci_row(2e-3, 20.0, "AC2_2MA", 200.0, None),
    aci_row(2e-3, 40.0, "AC2_2MA", 137.0, None),
    aci_row(2e-3, 1_000.0, "AC2_2MA", 137.0, None),
    aci_row(2e-3, 5_000.0, "AC2_2MA", 285.0, None),
    aci_row(2e-3, 10_000.0, "AC2_2MA", 1_500.0, None),
    // 22 mA range (20 mA test point)
    aci_row(20e-3, 10.0, "AC22MA", 305.0, None),
    aci_row(20e-3, 20.0, "AC22MA", 200.0, None),
    aci_row(20e-3, 40.0, "AC22MA", 137.0, None),
    aci_row(20e-3, 1_000.0, "AC22MA", 137.0, None),
    aci_row(20e-3, 5_000.0, "AC22MA", 255.0, None),
    aci_row(20e-3, 10_000.0, "AC22MA", 1_400.0, None),
    // 220 mA range (200 mA test point)
    aci_row(200e-3, 10.0, "AC220MA", 305.0, None),
    aci_row(200e-3, 20.0, "AC220MA", 200.0, None),
    aci_row(200e-3, 40.0, "AC220MA", 132.0, None),
    aci_row(200e-3, 1_000.0, "AC220MA", 132.0, None),
    aci_row(200e-3, 5_000.0, "AC220MA", 240.0, None),
    aci_row(200e-3, 10_000.0, "AC220MA", 1_160.0, None),
    // 2.2 A range — 1.0 A direct HP 3458A ACI ceiling + 2.0 A external shunt points
    aci_row(
        1.0,
        40.0,
        "AC2_2A",
        320.0,
        Some("Direct 3458A ACI ceiling (<= 1.05 A)"),
    ),
    aci_row(
        1.0,
        1_000.0,
        "AC2_2A",
        320.0,
        Some("Direct 3458A ACI ceiling (<= 1.05 A)"),
    ),
    aci_row(
        1.0,
        5_000.0,
        "AC2_2A",
        560.0,
        Some("Direct 3458A ACI ceiling (<= 1.05 A)"),
    ),
    aci_row(
        1.0,
        10_000.0,
        "AC2_2A",
        7_100.0,
        Some("Direct 3458A ACI ceiling (<= 1.05 A)"),
    ),
    aci_row(
        2.0,
        20.0,
        "AC2_2A",
        300.0,
        Some("Requires external AC current shunt (> 1.05 A)"),
    ),
    aci_row(
        2.0,
        1_000.0,
        "AC2_2A",
        300.0,
        Some("Requires external AC current shunt (> 1.05 A)"),
    ),
    aci_row(
        2.0,
        5_000.0,
        "AC2_2A",
        510.0,
        Some("Requires external AC current shunt (> 1.05 A)"),
    ),
    aci_row(
        2.0,
        10_000.0,
        "AC2_2A",
        7_100.0,
        Some("Requires external AC current shunt (> 1.05 A)"),
    ),
];

// ============================================================================
// HP / Keysight 3458A Reference Specifications (Datasheet 5965-4971E, Oct 2021)
// ============================================================================

#[derive(Clone, Copy)]
struct MeterRangeSpec {
    range: f64,
    full_scale_mult: f64,
    h24: (f64, f64),
    d90: (f64, f64),
    y1: (f64, f64),
    y2: (f64, f64),
    opt002_rdg: Option<(f64, f64, f64)>, // (90d, 1y, 2y) reading ppm overrides
    hfl_rdg: Option<(f64, f64, f64)>,    // (90d, 1y, 2y) HFL (2 ppm/yr) reading ppm overrides
}

impl MeterRangeSpec {
    fn terms(&self, interval: CalInterval, tier: Meter3458ARefTier) -> (f64, f64) {
        let (mut rdg, rge) = match interval {
            CalInterval::Hours24 => self.h24,
            CalInterval::Days90 => self.d90,
            CalInterval::Year1 => self.y1,
            CalInterval::Years2 => self.y2,
        };
        let tier_override = match tier {
            Meter3458ARefTier::Standard => None,
            Meter3458ARefTier::Opt002 => self.opt002_rdg,
            Meter3458ARefTier::Hfl => self.hfl_rdg.or(self.opt002_rdg),
        };
        if let Some((d90, y1, y2)) = tier_override {
            match interval {
                CalInterval::Hours24 => {}
                CalInterval::Days90 => rdg = d90,
                CalInterval::Year1 => rdg = y1,
                CalInterval::Years2 => rdg = y2,
            }
        }
        (rdg, rge)
    }
}

static METER_3458A_DCV: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (2.5, 3.0),
        d90: (5.0, 3.0),
        y1: (9.0, 3.0),
        y2: (14.0, 3.0),
        opt002_rdg: Some((3.5, 5.0, 10.0)),
        hfl_rdg: Some((2.8, 3.0, 6.0)),
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (1.5, 0.3),
        d90: (4.6, 0.3),
        y1: (8.0, 0.3),
        y2: (14.0, 0.3),
        opt002_rdg: Some((3.1, 4.0, 10.0)),
        hfl_rdg: Some((2.1, 2.0, 6.0)),
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (0.5, 0.05),
        d90: (4.1, 0.05),
        y1: (8.0, 0.05),
        y2: (14.0, 0.05),
        opt002_rdg: Some((2.6, 4.0, 10.0)),
        hfl_rdg: Some((1.6, 2.0, 4.0)),
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (2.5, 0.3),
        d90: (6.0, 0.3),
        y1: (10.0, 0.3),
        y2: (14.0, 0.3),
        opt002_rdg: Some((4.5, 6.0, 10.0)),
        hfl_rdg: Some((3.5, 4.0, 6.0)),
    },
    MeterRangeSpec {
        range: 1000.0,
        full_scale_mult: 1.05,
        h24: (2.5, 0.1),
        d90: (6.0, 0.1),
        y1: (10.0, 0.1),
        y2: (14.0, 0.1),
        opt002_rdg: Some((4.5, 6.0, 10.0)),
        hfl_rdg: Some((3.5, 4.0, 6.0)),
    },
];

static METER_3458A_OHM: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (5.0, 3.0),
        d90: (15.0, 5.0),
        y1: (15.0, 5.0),
        y2: (20.0, 10.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (3.0, 3.0),
        d90: (10.0, 5.0),
        y1: (12.0, 5.0),
        y2: (20.0, 10.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e3,
        full_scale_mult: 1.2,
        h24: (2.0, 0.2),
        d90: (8.0, 0.5),
        y1: (10.0, 0.5),
        y2: (15.0, 1.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e4,
        full_scale_mult: 1.2,
        h24: (2.0, 0.2),
        d90: (8.0, 0.5),
        y1: (10.0, 0.5),
        y2: (15.0, 1.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e5,
        full_scale_mult: 1.2,
        h24: (2.0, 0.2),
        d90: (8.0, 0.5),
        y1: (10.0, 0.5),
        y2: (15.0, 1.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e6,
        full_scale_mult: 1.2,
        h24: (10.0, 1.0),
        d90: (12.0, 2.0),
        y1: (15.0, 2.0),
        y2: (20.0, 4.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e7,
        full_scale_mult: 1.2,
        h24: (50.0, 5.0),
        d90: (50.0, 10.0),
        y1: (50.0, 10.0),
        y2: (75.0, 10.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e8,
        full_scale_mult: 1.2,
        h24: (500.0, 10.0),
        d90: (500.0, 10.0),
        y1: (500.0, 10.0),
        y2: (1000.0, 10.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];

static METER_3458A_DCI: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 100e-9,
        full_scale_mult: 1.2,
        h24: (10.0, 400.0),
        d90: (30.0, 400.0),
        y1: (30.0, 400.0),
        y2: (35.0, 400.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e-6,
        full_scale_mult: 1.2,
        h24: (10.0, 40.0),
        d90: (15.0, 40.0),
        y1: (20.0, 40.0),
        y2: (25.0, 40.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-6,
        full_scale_mult: 1.2,
        h24: (10.0, 7.0),
        d90: (15.0, 10.0),
        y1: (20.0, 10.0),
        y2: (25.0, 10.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-6,
        full_scale_mult: 1.2,
        h24: (10.0, 6.0),
        d90: (15.0, 8.0),
        y1: (20.0, 8.0),
        y2: (25.0, 8.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (10.0, 4.0),
        d90: (15.0, 5.0),
        y1: (20.0, 5.0),
        y2: (25.0, 5.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (10.0, 4.0),
        d90: (15.0, 5.0),
        y1: (20.0, 5.0),
        y2: (25.0, 5.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (25.0, 4.0),
        d90: (30.0, 5.0),
        y1: (35.0, 5.0),
        y2: (40.0, 5.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.05,
        h24: (100.0, 10.0),
        d90: (100.0, 10.0),
        y1: (110.0, 10.0),
        y2: (115.0, 10.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];

/// HP 3458A Synchronous Sub-sampled ACV (`SETACV SYNC`) midband (`40 Hz - 20 kHz`) specs in ppm.
static METER_3458A_ACV_1_40: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.01,
        full_scale_mult: 1.2,
        h24: (300.0, 300.0),
        d90: (300.0, 300.0),
        y1: (300.0, 300.0),
        y2: (300.0, 300.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (70.0, 40.0),
        d90: (70.0, 40.0),
        y1: (70.0, 40.0),
        y2: (70.0, 40.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (70.0, 40.0),
        d90: (70.0, 40.0),
        y1: (70.0, 40.0),
        y2: (70.0, 40.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (70.0, 40.0),
        d90: (70.0, 40.0),
        y1: (70.0, 40.0),
        y2: (70.0, 40.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (200.0, 40.0),
        d90: (200.0, 40.0),
        y1: (200.0, 40.0),
        y2: (200.0, 40.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1000.0,
        full_scale_mult: 0.7,
        h24: (400.0, 40.0),
        d90: (400.0, 40.0),
        y1: (400.0, 40.0),
        y2: (400.0, 40.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACV_40_1K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.01,
        full_scale_mult: 1.2,
        h24: (200.0, 110.0),
        d90: (200.0, 110.0),
        y1: (200.0, 110.0),
        y2: (200.0, 110.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (70.0, 20.0),
        d90: (70.0, 20.0),
        y1: (70.0, 20.0),
        y2: (70.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (70.0, 20.0),
        d90: (70.0, 20.0),
        y1: (70.0, 20.0),
        y2: (70.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (70.0, 20.0),
        d90: (70.0, 20.0),
        y1: (70.0, 20.0),
        y2: (70.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (200.0, 20.0),
        d90: (200.0, 20.0),
        y1: (200.0, 20.0),
        y2: (200.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1000.0,
        full_scale_mult: 0.7,
        h24: (400.0, 20.0),
        d90: (400.0, 20.0),
        y1: (400.0, 20.0),
        y2: (400.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACV_1K_20K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.01,
        full_scale_mult: 1.2,
        h24: (300.0, 110.0),
        d90: (300.0, 110.0),
        y1: (300.0, 110.0),
        y2: (300.0, 110.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (140.0, 20.0),
        d90: (140.0, 20.0),
        y1: (140.0, 20.0),
        y2: (140.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (140.0, 20.0),
        d90: (140.0, 20.0),
        y1: (140.0, 20.0),
        y2: (140.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (140.0, 20.0),
        d90: (140.0, 20.0),
        y1: (140.0, 20.0),
        y2: (140.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (200.0, 20.0),
        d90: (200.0, 20.0),
        y1: (200.0, 20.0),
        y2: (200.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1000.0,
        full_scale_mult: 0.7,
        h24: (600.0, 20.0),
        d90: (600.0, 20.0),
        y1: (600.0, 20.0),
        y2: (600.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACV_20K_50K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.01,
        full_scale_mult: 1.2,
        h24: (1000.0, 110.0),
        d90: (1000.0, 110.0),
        y1: (1000.0, 110.0),
        y2: (1000.0, 110.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (300.0, 20.0),
        d90: (300.0, 20.0),
        y1: (300.0, 20.0),
        y2: (300.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (300.0, 20.0),
        d90: (300.0, 20.0),
        y1: (300.0, 20.0),
        y2: (300.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (300.0, 20.0),
        d90: (300.0, 20.0),
        y1: (300.0, 20.0),
        y2: (300.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (350.0, 20.0),
        d90: (350.0, 20.0),
        y1: (350.0, 20.0),
        y2: (350.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1000.0,
        full_scale_mult: 0.7,
        h24: (1200.0, 20.0),
        d90: (1200.0, 20.0),
        y1: (1200.0, 20.0),
        y2: (1200.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACV_50K_100K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.01,
        full_scale_mult: 1.2,
        h24: (5000.0, 110.0),
        d90: (5000.0, 110.0),
        y1: (5000.0, 110.0),
        y2: (5000.0, 110.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (800.0, 20.0),
        d90: (800.0, 20.0),
        y1: (800.0, 20.0),
        y2: (800.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (800.0, 20.0),
        d90: (800.0, 20.0),
        y1: (800.0, 20.0),
        y2: (800.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (800.0, 20.0),
        d90: (800.0, 20.0),
        y1: (800.0, 20.0),
        y2: (800.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (1200.0, 20.0),
        d90: (1200.0, 20.0),
        y1: (1200.0, 20.0),
        y2: (1200.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1000.0,
        full_scale_mult: 0.7,
        h24: (3000.0, 20.0),
        d90: (3000.0, 20.0),
        y1: (3000.0, 20.0),
        y2: (3000.0, 20.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACV_100K_300K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.01,
        full_scale_mult: 1.2,
        h24: (40000.0, 200.0),
        d90: (40000.0, 200.0),
        y1: (40000.0, 200.0),
        y2: (40000.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (3000.0, 100.0),
        d90: (3000.0, 100.0),
        y1: (3000.0, 100.0),
        y2: (3000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (3000.0, 100.0),
        d90: (3000.0, 100.0),
        y1: (3000.0, 100.0),
        y2: (3000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (3000.0, 100.0),
        d90: (3000.0, 100.0),
        y1: (3000.0, 100.0),
        y2: (3000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (4000.0, 100.0),
        d90: (4000.0, 100.0),
        y1: (4000.0, 100.0),
        y2: (4000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACV_300K_1M: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (10000.0, 100.0),
        d90: (10000.0, 100.0),
        y1: (10000.0, 100.0),
        y2: (10000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (10000.0, 100.0),
        d90: (10000.0, 100.0),
        y1: (10000.0, 100.0),
        y2: (10000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (10000.0, 100.0),
        d90: (10000.0, 100.0),
        y1: (10000.0, 100.0),
        y2: (10000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (15000.0, 100.0),
        d90: (15000.0, 100.0),
        y1: (15000.0, 100.0),
        y2: (15000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACV_1M_2M: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 0.1,
        full_scale_mult: 1.2,
        h24: (15000.0, 100.0),
        d90: (15000.0, 100.0),
        y1: (15000.0, 100.0),
        y2: (15000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (15000.0, 100.0),
        d90: (15000.0, 100.0),
        y1: (15000.0, 100.0),
        y2: (15000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (15000.0, 100.0),
        d90: (15000.0, 100.0),
        y1: (15000.0, 100.0),
        y2: (15000.0, 100.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];

/// HP 3458A ACI specifications (`03458-90014` Appendix A p. 293, 24h-2yr `% Reading + % Range` converted to ppm).
static METER_3458A_ACI_10_20: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 100e-6,
        full_scale_mult: 1.2,
        h24: (4000.0, 300.0),
        d90: (4000.0, 300.0),
        y1: (4000.0, 300.0),
        y2: (4000.0, 300.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (4000.0, 200.0),
        d90: (4000.0, 200.0),
        y1: (4000.0, 200.0),
        y2: (4000.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (4000.0, 200.0),
        d90: (4000.0, 200.0),
        y1: (4000.0, 200.0),
        y2: (4000.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (4000.0, 200.0),
        d90: (4000.0, 200.0),
        y1: (4000.0, 200.0),
        y2: (4000.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.05,
        h24: (4000.0, 200.0),
        d90: (4000.0, 200.0),
        y1: (4000.0, 200.0),
        y2: (4000.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACI_20_45: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 100e-6,
        full_scale_mult: 1.2,
        h24: (1500.0, 300.0),
        d90: (1500.0, 300.0),
        y1: (1500.0, 300.0),
        y2: (1500.0, 300.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (1500.0, 200.0),
        d90: (1500.0, 200.0),
        y1: (1500.0, 200.0),
        y2: (1500.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (1500.0, 200.0),
        d90: (1500.0, 200.0),
        y1: (1500.0, 200.0),
        y2: (1500.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (1500.0, 200.0),
        d90: (1500.0, 200.0),
        y1: (1500.0, 200.0),
        y2: (1500.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.05,
        h24: (1600.0, 200.0),
        d90: (1600.0, 200.0),
        y1: (1600.0, 200.0),
        y2: (1600.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACI_45_100: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 100e-6,
        full_scale_mult: 1.2,
        h24: (600.0, 300.0),
        d90: (600.0, 300.0),
        y1: (600.0, 300.0),
        y2: (600.0, 300.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (600.0, 200.0),
        d90: (600.0, 200.0),
        y1: (600.0, 200.0),
        y2: (600.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (600.0, 200.0),
        d90: (600.0, 200.0),
        y1: (600.0, 200.0),
        y2: (600.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (600.0, 200.0),
        d90: (600.0, 200.0),
        y1: (600.0, 200.0),
        y2: (600.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.05,
        h24: (800.0, 200.0),
        d90: (800.0, 200.0),
        y1: (800.0, 200.0),
        y2: (800.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACI_100_1K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 100e-6,
        full_scale_mult: 1.2,
        h24: (600.0, 300.0),
        d90: (600.0, 300.0),
        y1: (600.0, 300.0),
        y2: (600.0, 300.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (300.0, 200.0),
        d90: (300.0, 200.0),
        y1: (300.0, 200.0),
        y2: (300.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (300.0, 200.0),
        d90: (300.0, 200.0),
        y1: (300.0, 200.0),
        y2: (300.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (300.0, 200.0),
        d90: (300.0, 200.0),
        y1: (300.0, 200.0),
        y2: (300.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.05,
        h24: (1000.0, 200.0),
        d90: (1000.0, 200.0),
        y1: (1000.0, 200.0),
        y2: (1000.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACI_1K_5K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (300.0, 200.0),
        d90: (300.0, 200.0),
        y1: (300.0, 200.0),
        y2: (300.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (300.0, 200.0),
        d90: (300.0, 200.0),
        y1: (300.0, 200.0),
        y2: (300.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (300.0, 200.0),
        d90: (300.0, 200.0),
        y1: (300.0, 200.0),
        y2: (300.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.05,
        h24: (1000.0, 200.0),
        d90: (1000.0, 200.0),
        y1: (1000.0, 200.0),
        y2: (1000.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACI_5K_20K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (600.0, 200.0),
        d90: (600.0, 200.0),
        y1: (600.0, 200.0),
        y2: (600.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (600.0, 200.0),
        d90: (600.0, 200.0),
        y1: (600.0, 200.0),
        y2: (600.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (600.0, 200.0),
        d90: (600.0, 200.0),
        y1: (600.0, 200.0),
        y2: (600.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.05,
        h24: (3000.0, 200.0),
        d90: (3000.0, 200.0),
        y1: (3000.0, 200.0),
        y2: (3000.0, 200.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACI_20K_50K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (4000.0, 400.0),
        d90: (4000.0, 400.0),
        y1: (4000.0, 400.0),
        y2: (4000.0, 400.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (4000.0, 400.0),
        d90: (4000.0, 400.0),
        y1: (4000.0, 400.0),
        y2: (4000.0, 400.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (4000.0, 400.0),
        d90: (4000.0, 400.0),
        y1: (4000.0, 400.0),
        y2: (4000.0, 400.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.05,
        h24: (10000.0, 400.0),
        d90: (10000.0, 400.0),
        y1: (10000.0, 400.0),
        y2: (10000.0, 400.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];
static METER_3458A_ACI_50K_100K: &[MeterRangeSpec] = &[
    MeterRangeSpec {
        range: 1e-3,
        full_scale_mult: 1.2,
        h24: (5500.0, 1500.0),
        d90: (5500.0, 1500.0),
        y1: (5500.0, 1500.0),
        y2: (5500.0, 1500.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 10e-3,
        full_scale_mult: 1.2,
        h24: (5500.0, 1500.0),
        d90: (5500.0, 1500.0),
        y1: (5500.0, 1500.0),
        y2: (5500.0, 1500.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
    MeterRangeSpec {
        range: 100e-3,
        full_scale_mult: 1.2,
        h24: (5500.0, 1500.0),
        d90: (5500.0, 1500.0),
        y1: (5500.0, 1500.0),
        y2: (5500.0, 1500.0),
        opt002_rdg: None,
        hfl_rdg: None,
    },
];

fn meter_table_for_func(
    func_code: &str,
    freq_hz: f64,
) -> Option<(&'static str, &'static [MeterRangeSpec])> {
    if !freq_hz.is_finite() {
        return None;
    }
    match func_code.trim().to_ascii_uppercase().as_str() {
        "DCV" => Some(("DCV", METER_3458A_DCV)),
        "OHM" | "OHMF" | "RES4W" | "RES2W" | "OHM2W" => Some(("OHM", METER_3458A_OHM)),
        "DCI" => Some(("DCI", METER_3458A_DCI)),
        "ACV" => {
            let f = if freq_hz == 0.0 { 1_000.0 } else { freq_hz };
            if !(1.0..=2_000_000.0).contains(&f) {
                None
            } else if f <= 40.0 {
                Some(("ACV", METER_3458A_ACV_1_40))
            } else if f <= 1_000.0 {
                Some(("ACV", METER_3458A_ACV_40_1K))
            } else if f <= 20_000.0 {
                Some(("ACV", METER_3458A_ACV_1K_20K))
            } else if f <= 50_000.0 {
                Some(("ACV", METER_3458A_ACV_20K_50K))
            } else if f <= 100_000.0 {
                Some(("ACV", METER_3458A_ACV_50K_100K))
            } else if f <= 300_000.0 {
                Some(("ACV", METER_3458A_ACV_100K_300K))
            } else if f <= 1_000_000.0 {
                Some(("ACV", METER_3458A_ACV_300K_1M))
            } else {
                Some(("ACV", METER_3458A_ACV_1M_2M))
            }
        }
        "ACI" => {
            let f = if freq_hz == 0.0 { 1_000.0 } else { freq_hz };
            if !(10.0..=100_000.0).contains(&f) {
                None
            } else if f <= 20.0 {
                Some(("ACI", METER_3458A_ACI_10_20))
            } else if f <= 45.0 {
                Some(("ACI", METER_3458A_ACI_20_45))
            } else if f <= 100.0 {
                Some(("ACI", METER_3458A_ACI_45_100))
            } else if f <= 1_000.0 {
                Some(("ACI", METER_3458A_ACI_100_1K))
            } else if f <= 5_000.0 {
                Some(("ACI", METER_3458A_ACI_1K_5K))
            } else if f <= 20_000.0 {
                Some(("ACI", METER_3458A_ACI_5K_20K))
            } else if f <= 50_000.0 {
                Some(("ACI", METER_3458A_ACI_20K_50K))
            } else {
                Some(("ACI", METER_3458A_ACI_50K_100K))
            }
        }
        _ => None,
    }
}

/// Returns the smallest HP 3458A hardware range capable of measuring `|value|` at `freq_hz`.
pub fn meter_3458a_range_for_freq(func_code: &str, value: f64, freq_hz: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let (_, table) = meter_table_for_func(func_code, freq_hz)?;
    let v = value.abs();
    for entry in table {
        let fs = entry.range * entry.full_scale_mult;
        if v <= fs * (1.0 + 1e-12) {
            return Some(entry.range);
        }
    }
    None
}

/// Returns the smallest HP 3458A hardware range capable of measuring `|value|`
/// (`1.2x` full scale on standard ranges; `1050 V` max on `DCV 1000`, `700 V` on `ACV 1000`,
/// and `1.05 A` max on `DCI/ACI 1`).
pub fn meter_3458a_range_for(func_code: &str, value: f64) -> Option<f64> {
    meter_3458a_range_for_freq(func_code, value, 0.0)
}

/// Computes the HP 3458A measurement uncertainty at `value`, expressed in **ppm of reading**,
/// per Keysight 3458A Datasheet `5965-4971E` (assuming `ACAL` within 24 h / ±1 °C, `NPLC 100`,
/// fixed range, zero/MATH NULL, excluding factory traceability adders).
///
/// Includes the datasheet's `12 * (|V| / 1000)^2` ppm high-voltage self-heating adder above 100 V
/// on the 1000 V DC range, and Option 002 tighter DCV stability figures when `opt002 == true`.
pub fn meter_3458a_uncertainty_ppm(
    func_code: &str,
    value: f64,
    interval: CalInterval,
    opt002: bool,
    fixed_range: Option<f64>,
) -> Option<f64> {
    let tier = if opt002 {
        Meter3458ARefTier::Opt002
    } else {
        Meter3458ARefTier::Standard
    };
    meter_3458a_uncertainty_for_tier(func_code, value, 0.0, interval, tier, fixed_range)
}

/// Computes the HP 3458A expanded ($k=2$, 95%) measurement uncertainty in **ppm of reading**
/// for `tier` (`Standard` 8 ppm/yr, `Opt002` 4 ppm/yr, or `Hfl` 2 ppm/yr), including frequency
/// multipliers for off-midband ACV and 2-wire ohms fixed offset adders.
pub fn meter_3458a_uncertainty_for_tier(
    func_code: &str,
    value: f64,
    freq_hz: f64,
    interval: CalInterval,
    tier: Meter3458ARefTier,
    fixed_range: Option<f64>,
) -> Option<f64> {
    if !value.is_finite() || value == 0.0 {
        return None;
    }
    let (canonical_func, table) = meter_table_for_func(func_code, freq_hz)?;
    if (canonical_func == "ACV" || canonical_func == "ACI") && freq_hz <= 0.0 {
        return None;
    }
    let target_range = match fixed_range {
        Some(r) if r.is_finite() && r > 0.0 => r,
        Some(_) => return None,
        None => meter_3458a_range_for_freq(canonical_func, value, freq_hz)?,
    };
    let spec = table
        .iter()
        .find(|s| ((s.range - target_range).abs() / s.range) < 1e-6)?;
    let v_abs = value.abs();
    if v_abs > spec.range * spec.full_scale_mult * (1.0 + 1e-12) {
        return None;
    }
    let eff_tier = if canonical_func == "DCV" {
        tier
    } else {
        Meter3458ARefTier::Standard
    };
    let (rdg_ppm, rge_ppm) = spec.terms(interval, eff_tier);

    let extra_ppm =
        if canonical_func == "DCV" && (spec.range - 1000.0).abs() < 1e-6 && v_abs > 100.0 {
            12.0 * (v_abs / 1000.0).powi(2)
        } else if func_code.trim().eq_ignore_ascii_case("RES2W")
            || func_code.trim().eq_ignore_ascii_case("OHM2W")
            || (canonical_func == "OHM" && v_abs >= 1e7)
        {
            let lead_offset_ohm = match interval {
                CalInterval::Hours24 => 0.050,
                CalInterval::Days90 => 0.150,
                CalInterval::Year1 => 0.250,
                CalInterval::Years2 => 0.500,
            };
            (lead_offset_ohm / v_abs) * 1e6
        } else {
            0.0
        };
    Some(rdg_ppm + extra_ppm + (rge_ppm * spec.range) / v_abs)
}

/// Computes the Test Uncertainty Ratio (`TUR = uut_spec_ppm / ref_uncert_ppm`).
/// Returns `None` if either input is non-finite or `<= 0.0`.
pub fn compute_tur(uut_spec_ppm: f64, ref_uncert_ppm: f64) -> Option<f64> {
    if !uut_spec_ppm.is_finite()
        || !ref_uncert_ppm.is_finite()
        || uut_spec_ppm <= 0.0
        || ref_uncert_ppm <= 0.0
    {
        return None;
    }
    Some(uut_spec_ppm / ref_uncert_ppm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_adjust_points_cover_all_40_ranges_with_1x_settling() {
        assert_eq!(RANGE_ADJUST_POINTS.len(), 40);
        assert_eq!(range_adjust_points_for_function("DCV").len(), 6);
        assert_eq!(range_adjust_points_for_function("ACV").len(), 7);
        assert_eq!(range_adjust_points_for_function("DCI").len(), 5);
        assert_eq!(range_adjust_points_for_function("ACI").len(), 5);
        assert_eq!(range_adjust_points_for_function("OHM").len(), 17);

        // Full 1.0x SM settling times (not 0.1x!)
        let dc10 = lookup_range_adjust_point("DC11V").unwrap();
        assert_eq!(dc10.cal_value, 10.0);
        assert_eq!(dc10.settle_secs, 5.0);
        assert!(!dc10.requires_hv_unlock);

        let dc220 = lookup_range_adjust_point("DC220V").unwrap();
        assert_eq!(dc220.settle_secs, 20.0);
        assert!(dc220.requires_hv_unlock);

        let ac1100 = lookup_range_adjust_point("AC1100V").unwrap();
        assert_eq!(ac1100.cal_value, 750.0);
        assert_eq!(ac1100.freq_hz, 1000.0);
        assert_eq!(ac1100.settle_secs, 20.0);
        assert!(ac1100.requires_hv_unlock);

        // External sense boundary: true up through OHM19M, false at OHM100M
        let ohm19m = lookup_range_adjust_point("OHM19M").unwrap();
        assert!(ohm19m.requires_ext_sense);
        let ohm100m = lookup_range_adjust_point("OHM100M").unwrap();
        assert!(!ohm100m.requires_ext_sense);
        assert_eq!(ohm100m.settle_secs, 20.0);
    }

    #[test]
    fn manual_verification_tables_counts_dividers_and_errata_self_check() {
        assert_eq!(OHM_3_16.len(), 17);
        assert_eq!(DCV_3_18.len(), 10);
        assert_eq!(DCI_3_20.len(), 10);
        assert_eq!(ACV_3_23.len(), 67);

        // DCV 752A divider ratios and range lock
        let dcv_1v_locked = &DCV_3_18[2];
        assert_eq!(dcv_1v_locked.range_token, "DC11V");
        assert_eq!(dcv_1v_locked.range_lock_from, Some(10.0));
        assert!((dcv_1v_locked.spec_90d_ppm - 6.0).abs() < 1e-9);

        let dcv_100v = &DCV_3_18[5];
        assert_eq!(dcv_100v.divider, 10.0);
        assert!((dcv_100v.spec_90d_ppm - 4.5).abs() < 1e-9); // 45 uV * 10 / 100 V

        let dcv_1000v = &DCV_3_18[6];
        assert_eq!(dcv_1000v.divider, 100.0);
        assert!((dcv_1000v.spec_90d_ppm - 6.5).abs() < 1e-9); // 65 uV * 100 / 1000 V

        let dcv_neg10 = &DCV_3_18[9];
        assert!(dcv_neg10.manual_errata_note.is_some());
        assert!((dcv_neg10.spec_90d_ppm - 0.6).abs() < 1e-9);
        assert!((dcv_neg10.effective_spec_90d_ppm() - 3.3).abs() < 1e-9);

        // Replicate manual_tables.self_check(): every row in OHM_3_16 and ACV_3_23 whose
        // printed TUR or GB*spec arithmetic disagrees MUST match manual_errata_note.is_some()!
        let check_row = |r: &ManualVerificationRow| -> bool {
            let mut mismatch = false;
            if let (Some(ref_ppm), Some(tur)) = (r.ref_spec_ppm, r.printed_tur) {
                let calc = r.spec_90d_ppm / ref_ppm;
                if (calc - tur).abs() > 0.04 * tur {
                    mismatch = true;
                }
            }
            if let (Some(gb), Some(limit)) = (r.guard_band, r.test_limit_ppm) {
                let calc = r.spec_90d_ppm * gb;
                let tol = (0.025 * limit).max(1.0);
                if (calc - limit).abs() > tol || limit > r.spec_90d_ppm + 1.0 {
                    mismatch = true;
                }
            }
            mismatch
        };

        for r in OHM_3_16 {
            assert_eq!(
                check_row(r),
                r.manual_errata_note.is_some(),
                "OHM_3_16 row {:?} failed arithmetic check parity",
                r.nominal
            );
        }
        let mut acv_errata_count = 0;
        for r in ACV_3_23 {
            if r.manual_errata_note.is_some() {
                acv_errata_count += 1;
            }
            assert_eq!(
                check_row(r),
                r.manual_errata_note.is_some(),
                "ACV_3_23 row ({} V @ {} Hz) failed arithmetic check parity",
                r.nominal,
                r.freq_hz
            );
        }
        assert_eq!(acv_errata_count, 6);
    }

    #[test]
    fn meter_3458a_uncertainty_and_tur_calculations() {
        // Range selection & ceilings
        assert_eq!(meter_3458a_range_for("DCV", 0.1), Some(0.1));
        assert_eq!(meter_3458a_range_for("DCV", -10.0), Some(10.0));
        assert_eq!(meter_3458a_range_for("DCV", 1050.0), Some(1000.0));
        assert_eq!(meter_3458a_range_for("DCV", 1060.0), None);
        assert_eq!(meter_3458a_range_for("DCI", 1.0), Some(1.0));
        assert_eq!(meter_3458a_range_for("DCI", 2.0), None); // 2 A exceeds 1.05 A ceiling
        assert_eq!(meter_3458a_range_for("OHMF", 19e3), Some(1e5));

        // 10 V DCV, 90d: standard = 4.1 + 0.05 * (10 / 10) = 4.15 ppm; Opt 002 = 2.6 + 0.05 = 2.65 ppm
        let u_std =
            meter_3458a_uncertainty_ppm("DCV", 10.0, CalInterval::Days90, false, None).unwrap();
        assert!((u_std - 4.15).abs() < 1e-9);
        let u_opt002 =
            meter_3458a_uncertainty_ppm("DCV", 10.0, CalInterval::Days90, true, None).unwrap();
        assert!((u_opt002 - 2.65).abs() < 1e-9);

        // 1000 V DCV, 90d, Opt 002: 4.5 + 12*(1000/1000)^2 + 0.1*(1000/1000) = 16.6 ppm
        let u_1kv =
            meter_3458a_uncertainty_ppm("DCV", 1000.0, CalInterval::Days90, true, None).unwrap();
        assert!((u_1kv - 16.6).abs() < 1e-9);

        // Range-locked 1 V measured on fixed 10 V 3458A range (24h): 0.5 + 0.05 * (10 / 1) = 1.0 ppm
        let u_fixed =
            meter_3458a_uncertainty_ppm("DCV", 1.0, CalInterval::Hours24, false, Some(10.0))
                .unwrap();
        assert!((u_fixed - 1.0).abs() < 1e-9);

        // TUR calculation
        let tur = compute_tur(3.3, u_opt002).unwrap();
        assert!((tur - (3.3 / 2.65)).abs() < 1e-9);
        assert_eq!(compute_tur(0.0, 2.65), None);
        assert_eq!(compute_tur(3.3, 0.0), None);
    }

    #[test]
    fn test_datasheet_figures() {
        assert_eq!(
            meter_3458a_range_for_freq("ACV", 10.0, 80_000.0),
            Some(10.0)
        );
        let u = meter_3458a_uncertainty_for_tier(
            "ACV",
            10.0,
            80_000.0,
            CalInterval::Year1,
            Meter3458ARefTier::Standard,
            None,
        )
        .unwrap();
        // 10V @ 80kHz (`SETACV SYNC` p. 288): 0.08% + 0.002% = 800 + 20 = 820 ppm
        assert!((u - 820.0).abs() < 1e-6);

        // 10V @ 1kHz (`SETACV SYNC` p. 288, upper-inclusive 40Hz-1kHz band): 0.007% + 0.002% = 90 ppm
        let u_1k = meter_3458a_uncertainty_for_tier(
            "ACV",
            10.0,
            1_000.0,
            CalInterval::Year1,
            Meter3458ARefTier::Standard,
            None,
        )
        .unwrap();
        assert!((u_1k - 90.0).abs() < 1e-6);

        let u_dci =
            meter_3458a_uncertainty_ppm("DCI", 1e-6, CalInterval::Year1, false, None).unwrap();
        // 1uA DCI (p. 287): 20 + 40 = 60 ppm (year1)
        assert!((u_dci - 60.0).abs() < 1e-6);

        // 1.0 A ACI @ 1 kHz (p. 293): 0.10% + 0.02% = 1000 + 200 = 1200 ppm
        let u_aci = meter_3458a_uncertainty_for_tier(
            "ACI",
            1.0,
            1_000.0,
            CalInterval::Days90,
            Meter3458ARefTier::Standard,
            None,
        )
        .unwrap();
        assert!((u_aci - 1200.0).abs() < 1e-6);

        // 2-wire Ohms offset (p. 286): 0.25 Ohm at 1 yr -> 25,000 ppm at 10 Ohm + reading/range
        let u_ohm2 =
            meter_3458a_uncertainty_ppm("OHM2W", 10.0, CalInterval::Year1, false, None).unwrap();
        assert!(u_ohm2 > 25_000.0);
        assert_eq!(ACI_VERIFY.len(), 32);
    }
}
