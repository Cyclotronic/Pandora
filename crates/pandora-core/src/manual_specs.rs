//! Fluke 5700A / 5720A Series II Service Manual Rev. 2 (PN 601630, 3/05) range-adjustment
//! tables, full verification test-record tables (`OHM_3_16`, `DCV_3_18`, `DCI_3_20`, `ACV_3_23`),
//! and HP/Keysight 3458A reference uncertainty & TUR calculations.

use serde::{Deserialize, Serialize};

/// Calibration specification interval used for UUT grading and HP 3458A reference uncertainty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CalInterval {
    #[serde(alias = "hours24", alias = "hours_24", alias = "24h")]
    Hours24,
    #[default]
    #[serde(alias = "days90", alias = "days_90", alias = "90d")]
    Days90,
    #[serde(alias = "days180", alias = "days_180", alias = "180d")]
    Days180,
    #[serde(alias = "year1", alias = "year_1", alias = "1y")]
    Year1,
    #[serde(alias = "years2", alias = "years_2", alias = "2y")]
    Years2,
}

impl CalInterval {
    /// Maps a calibration interval in days (e.g., from `CAL_INTV?`) to the nearest standard interval.
    pub fn from_days(days: u32) -> Self {
        match days {
            0..=1 => Self::Hours24,
            2..=120 => Self::Days90,
            121..=270 => Self::Days180,
            271..=545 => Self::Year1,
            _ => Self::Years2,
        }
    }

    /// Canonical short label (`"24h"`, `"90d"`, `"180d"`, `"1y"`, `"2y"`).
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Hours24 => "24h",
            Self::Days90 => "90d",
            Self::Days180 => "180d",
            Self::Year1 => "1y",
            Self::Years2 => "2y",
        }
    }
}

/// HP / Agilent / Keysight 3458A A9 reference stability tier used for reference uncertainty & TUR.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Meter3458ARefTier {
    #[default]
    Opt002,
    Standard,
    #[serde(
        alias = "hfl2_ppm",
        alias = "hfl_pn1281487",
        alias = "hfl_custom2_ppm",
        alias = "hfl_custom_2ppm"
    )]
    Hfl,
}

impl Meter3458ARefTier {
    pub const ALL: [Self; 3] = [Self::Opt002, Self::Standard, Self::Hfl];

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Opt002 => "Opt 002 (4 ppm/yr)",
            Self::Standard => "Standard (8 ppm/yr)",
            Self::Hfl => "HFL (2 ppm/yr)",
        }
    }

    pub const fn cert_label(self) -> &'static str {
        match self {
            Self::Opt002 => "3458A Opt 002 (4 ppm/yr)",
            Self::Standard => "3458A Standard (8 ppm/yr)",
            Self::Hfl => "3458A HFL (2 ppm/yr)",
        }
    }

    pub const fn label(self) -> &'static str {
        self.cert_label()
    }
}

/// Verification test-point protocol selection (`Service Manual`, `3458A Aligned`, `5790A ACV`, or `Custom Editable`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationPointProfile {
    /// Exact Fluke 5700A/5720A Service Manual Chapter 3 verification tables (`OHM_3_16`, `DCV_3_18`, `DCI_3_20`, `ACV_3_23`, `ACI_VERIFY`).
    #[default]
    ServiceManual,
    /// HP 3458A `10% / 50% / 100% / 110%` range-aligned verification table (`±0.019 V..±1000 V`, ascending `100 µA..1 A`, etc.).
    Dmm3458AAligned,
    /// Validated 27-frequency × 46-amplitude Fluke 5790A ACV verification matrix (`2.2 mV..1000 V`, `10 Hz..1 MHz`).
    Fluke5790AAcv,
    /// User-editable custom test point table (`RunConfiguration::custom_points`).
    CustomTable,
}

impl VerificationPointProfile {
    pub const ALL: [Self; 4] = [
        Self::ServiceManual,
        Self::Dmm3458AAligned,
        Self::Fluke5790AAcv,
        Self::CustomTable,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ServiceManual => "Fluke Service Manual Tables",
            Self::Dmm3458AAligned => "HP 3458A Aligned (10% / 50% / 100% / 110%)",
            Self::Fluke5790AAcv => "5790A ACV",
            Self::CustomTable => "Custom Editable Test Point Table",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::ServiceManual => "Service Manual",
            Self::Dmm3458AAligned => "3458A 10%/50%/100%",
            Self::Fluke5790AAcv => "5790A ACV",
            Self::CustomTable => "Custom Points",
        }
    }

    pub const fn label_for_family(self, is_datron: bool) -> &'static str {
        if is_datron {
            match self {
                Self::ServiceManual => "Datron Section 7 Cardinal",
                Self::Dmm3458AAligned => "3458A & 1.9x Overrange (10%/50%/100%/190%)",
                Self::Fluke5790AAcv => "5790A ACV",
                Self::CustomTable => "Custom Editable Table",
            }
        } else {
            self.label()
        }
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
    /// Verified `UNCERT?` 90-day value in ppm where a printed manual errata/discrepancy was confirmed.
    pub v14_rom_90d_ppm: Option<f64>,
    /// Non-errata footnote from the manual table (e.g. `"(1) optional"`, `"(3) only for units used with a 5725A"`).
    pub manual_note: Option<&'static str>,
    /// `SUSPECT` / errata note when the printed Service Manual Rev. 2 row contradicts itself.
    pub manual_errata_note: Option<&'static str>,
}

impl ManualVerificationRow {
    /// Returns the verified 90-day spec when an errata overrides a printed typo,
    /// otherwise returns `spec_90d_ppm`.
    pub const fn effective_spec_90d_ppm(&self) -> f64 {
        match self.v14_rom_90d_ppm {
            Some(v) => v,
            None => self.spec_90d_ppm,
        }
    }
}

/// Offline model-specific UUT specification lookup across Fluke `5700A`, `5700A/EP`, `5720A`, and `5730A`
/// using the printed manufacturer specification tables (`95%` confidence default: Relative-to-Standards
/// for `<= 24h`, Absolute for `90d` / `1y` / `2y`).
pub fn fluke_model_uut_spec_ppm(
    family: crate::protocol::CalibratorFamily,
    func: &str,
    nominal: f64,
    freq_hz: f64,
    interval: CalInterval,
) -> Option<f64> {
    fluke_model_uut_spec_ppm_with_confidence(
        family,
        func,
        nominal,
        freq_hz,
        interval,
        crate::fluke57xx_specs::SpecConfidence::Conf95,
    )
}

/// Offline model-specific Fluke 57xx specification lookup at an explicit statistical confidence level.
pub fn fluke_model_uut_spec_ppm_with_confidence(
    family: crate::protocol::CalibratorFamily,
    func: &str,
    nominal: f64,
    freq_hz: f64,
    interval: CalInterval,
    confidence: crate::fluke57xx_specs::SpecConfidence,
) -> Option<f64> {
    crate::fluke57xx_specs::lookup_fluke57xx_spec(
        family, func, nominal, freq_hz, interval, confidence,
    )
    .map(|r| r.total_ppm)
}

/// Offline model-specific Fluke 57xx specification lookup for a verification test point,
/// honoring optional `5725A` booster routing and `range_lock_from` range locking (`95%` confidence default).
pub fn fluke_model_uut_spec_ppm_for_point(
    family: crate::protocol::CalibratorFamily,
    func: &str,
    nominal: f64,
    freq_hz: f64,
    interval: CalInterval,
    use_5725a: bool,
    range_lock_from: Option<f64>,
) -> Option<f64> {
    crate::fluke57xx_specs::lookup_fluke57xx_spec_full(
        family,
        func,
        nominal,
        freq_hz,
        interval,
        crate::fluke57xx_specs::SpecConfidence::Conf95,
        use_5725a,
        range_lock_from,
    )
    .map(|r| r.total_ppm)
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

/// Service Manual Rev. 2 Table 3-18: "DC Voltage Test Record for 5720A" (10 points, page 3-54),
/// grouped by calibrator range (`+` and `-` polarities tested consecutively on the same range
/// before advancing to the next range).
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

/// Service Manual Rev. 2 Table 3-20: "Direct Current Accuracy Test Record (5720A)" (10 points, page 3-56),
/// ordered strictly in **ascending magnitude** (`200 µA -> 2 mA -> 20 mA -> 200 mA -> 2 A`) for bench safety
/// so current verification never energizes `0.2 A` (`DC220MA`) or `2 A` before low-current ranges pass.
pub static DCI_3_20: &[ManualVerificationRow] = &[
    dci_row(200e-6, "DC220UA", 49.0, Some(77.0), Some(DCI_200UA_NOTE)),
    dci_row(-200e-6, "DC220UA", 49.0, Some(77.0), Some(DCI_200UA_NOTE)),
    dci_row(0.002, "DC2_2MA", 39.0, None, None),
    dci_row(-0.002, "DC2_2MA", 39.0, None, None),
    dci_row(0.02, "DC22MA", 38.0, None, None),
    dci_row(-0.02, "DC22MA", 38.0, None, None),
    dci_row(0.2, "DC220MA", 57.0, None, None),
    dci_row(-0.2, "DC220MA", 57.0, None, None),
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
];

/// Alias for ascending-magnitude DC current verification table (`200 µA -> 2 mA -> 20 mA -> 200 mA -> 2 A`).
pub static DCI_VERIFY: &[ManualVerificationRow] = DCI_3_20;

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
    /// Custom selected `2 ppm/yr` LTZ1000 reading ppm overrides `(90d, 1y, 2y)`.
    hfl_rdg: Option<(f64, f64, f64)>,
}

/// Official Fluke `HP 3458A/HFL` (PN `1281487`, Sept 1999) DCV & 4W Ohms accuracy tables `(rdg_ppm, rge_ppm)`.
fn hfl_1281487_terms(
    canonical_func: &str,
    range: f64,
    interval: CalInterval,
) -> Option<(f64, f64)> {
    if canonical_func == "DCV" {
        let (h24, d90, y1, y2) = if (range - 0.1).abs() < 1e-9 {
            ((2.5, 3.0), (3.0, 3.0), (4.0, 3.0), (10.0, 3.0))
        } else if (range - 1.0).abs() < 1e-9 {
            ((1.5, 0.3), (2.6, 0.3), (3.0, 0.3), (10.0, 0.3))
        } else if (range - 10.0).abs() < 1e-6 {
            ((0.5, 0.05), (2.1, 0.05), (3.0, 0.05), (10.0, 0.05))
        } else if (range - 100.0).abs() < 1e-6 {
            ((2.5, 0.3), (4.0, 0.3), (5.0, 0.3), (10.0, 0.3))
        } else if (range - 1000.0).abs() < 1e-3 {
            ((2.5, 0.1), (4.0, 0.1), (5.0, 0.1), (10.0, 0.1))
        } else {
            return None;
        };
        Some(match interval {
            CalInterval::Hours24 => h24,
            CalInterval::Days90 => d90,
            CalInterval::Days180 | CalInterval::Year1 => y1,
            CalInterval::Years2 => y2,
        })
    } else if canonical_func == "OHM" {
        let (h24, d90, y1, y2) = if (range - 10.0).abs() < 1e-6 {
            ((5.0, 3.0), (8.0, 5.0), (10.0, 5.0), (20.0, 10.0))
        } else if (range - 100.0).abs() < 1e-6 {
            ((3.0, 3.0), (7.0, 5.0), (8.0, 5.0), (20.0, 10.0))
        } else if (range - 1e3).abs() < 1e-3
            || (range - 1e4).abs() < 1e-2
            || (range - 1e5).abs() < 1e-1
        {
            ((2.0, 0.2), (6.0, 0.5), (7.5, 0.5), (15.0, 1.0))
        } else if (range - 1e6).abs() < 1.0 {
            ((10.0, 1.0), (12.0, 2.0), (15.0, 2.0), (20.0, 4.0))
        } else if (range - 1e7).abs() < 10.0 {
            ((50.0, 5.0), (50.0, 10.0), (50.0, 10.0), (75.0, 10.0))
        } else if (range - 1e8).abs() < 100.0 {
            ((500.0, 10.0), (500.0, 10.0), (500.0, 10.0), (1000.0, 10.0))
        } else if (range - 1e9).abs() < 1000.0 {
            (
                (5000.0, 10.0),
                (5000.0, 10.0),
                (5000.0, 10.0),
                (10_000.0, 10.0),
            )
        } else {
            return None;
        };
        Some(match interval {
            CalInterval::Hours24 => h24,
            CalInterval::Days90 => d90,
            CalInterval::Days180 | CalInterval::Year1 => y1,
            CalInterval::Years2 => y2,
        })
    } else {
        None
    }
}

impl MeterRangeSpec {
    fn terms(
        &self,
        canonical_func: &str,
        interval: CalInterval,
        tier: Meter3458ARefTier,
    ) -> (f64, f64) {
        if tier == Meter3458ARefTier::Hfl {
            if let Some(pair) = hfl_1281487_terms(canonical_func, self.range, interval) {
                return pair;
            }
        }
        let (mut rdg, rge) = match interval {
            CalInterval::Hours24 => self.h24,
            CalInterval::Days90 => self.d90,
            CalInterval::Days180 | CalInterval::Year1 => self.y1,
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
                CalInterval::Days180 | CalInterval::Year1 => rdg = y1,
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
        hfl_rdg: Some((3.0, 4.0, 10.0)),
    },
    MeterRangeSpec {
        range: 1.0,
        full_scale_mult: 1.2,
        h24: (1.5, 0.3),
        d90: (4.6, 0.3),
        y1: (8.0, 0.3),
        y2: (14.0, 0.3),
        opt002_rdg: Some((3.1, 4.0, 10.0)),
        hfl_rdg: Some((2.6, 3.0, 10.0)),
    },
    MeterRangeSpec {
        range: 10.0,
        full_scale_mult: 1.2,
        h24: (0.5, 0.05),
        d90: (4.1, 0.05),
        y1: (8.0, 0.05),
        y2: (14.0, 0.05),
        opt002_rdg: Some((2.6, 4.0, 10.0)),
        hfl_rdg: Some((2.1, 3.0, 10.0)),
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (2.5, 0.3),
        d90: (6.0, 0.3),
        y1: (10.0, 0.3),
        y2: (14.0, 0.3),
        opt002_rdg: Some((4.5, 6.0, 10.0)),
        hfl_rdg: Some((4.0, 5.0, 10.0)),
    },
    MeterRangeSpec {
        range: 1000.0,
        full_scale_mult: 1.05,
        h24: (2.5, 0.1),
        d90: (6.0, 0.1),
        y1: (10.0, 0.1),
        y2: (14.0, 0.1),
        opt002_rdg: Some((4.5, 6.0, 10.0)),
        hfl_rdg: Some((4.0, 5.0, 10.0)),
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
        hfl_rdg: Some((8.0, 10.0, 20.0)),
    },
    MeterRangeSpec {
        range: 100.0,
        full_scale_mult: 1.2,
        h24: (3.0, 3.0),
        d90: (10.0, 5.0),
        y1: (12.0, 5.0),
        y2: (20.0, 10.0),
        opt002_rdg: None,
        hfl_rdg: Some((7.0, 8.0, 20.0)),
    },
    MeterRangeSpec {
        range: 1e3,
        full_scale_mult: 1.2,
        h24: (2.0, 0.2),
        d90: (8.0, 0.5),
        y1: (10.0, 0.5),
        y2: (15.0, 1.0),
        opt002_rdg: None,
        hfl_rdg: Some((6.0, 7.5, 15.0)),
    },
    MeterRangeSpec {
        range: 1e4,
        full_scale_mult: 1.2,
        h24: (2.0, 0.2),
        d90: (8.0, 0.5),
        y1: (10.0, 0.5),
        y2: (15.0, 1.0),
        opt002_rdg: None,
        hfl_rdg: Some((6.0, 7.5, 15.0)),
    },
    MeterRangeSpec {
        range: 1e5,
        full_scale_mult: 1.2,
        h24: (2.0, 0.2),
        d90: (8.0, 0.5),
        y1: (10.0, 0.5),
        y2: (15.0, 1.0),
        opt002_rdg: None,
        hfl_rdg: Some((6.0, 7.5, 15.0)),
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
    let is_2w_ohm = func_code.trim().eq_ignore_ascii_case("RES2W")
        || func_code.trim().eq_ignore_ascii_case("OHM2W");
    let eff_tier = if canonical_func == "DCV" || (canonical_func == "OHM" && !is_2w_ohm) {
        tier
    } else {
        Meter3458ARefTier::Standard
    };
    let (rdg_ppm, rge_ppm) = spec.terms(canonical_func, interval, eff_tier);

    let extra_ppm =
        if canonical_func == "DCV" && (spec.range - 1000.0).abs() < 1e-6 && v_abs > 100.0 {
            12.0 * (v_abs / 1000.0).powi(2)
        } else if func_code.trim().eq_ignore_ascii_case("RES2W")
            || func_code.trim().eq_ignore_ascii_case("OHM2W")
        {
            let lead_offset_ohm = match interval {
                CalInterval::Hours24 => 0.050,
                CalInterval::Days90 => 0.150,
                CalInterval::Days180 | CalInterval::Year1 => 0.250,
                CalInterval::Years2 => 0.500,
            };
            (lead_offset_ohm / v_abs) * 1e6
        } else {
            0.0
        };
    Some(rdg_ppm + extra_ppm + (rge_ppm * spec.range) / v_abs)
}

/// Computes the HP 3458A zero-offset uncertainty at `0` on `dmm_range`, expressed in `ppm`
/// referred to `zero_ref_scale` (`abs_floor / zero_ref_scale * 1e6`).
pub fn meter_3458a_zero_uncertainty_ppm_fs(
    func_code: &str,
    dmm_range: f64,
    zero_ref_scale: f64,
    interval: CalInterval,
    tier: Meter3458ARefTier,
) -> Option<f64> {
    if !dmm_range.is_finite()
        || dmm_range <= 0.0
        || !zero_ref_scale.is_finite()
        || zero_ref_scale.abs() <= 1e-15
    {
        return None;
    }
    let (canonical_func, table) = meter_table_for_func(func_code, 0.0)?;
    let spec = table
        .iter()
        .find(|s| ((s.range - dmm_range).abs() / s.range) < 1e-6)?;
    let is_2w_ohm = func_code.trim().eq_ignore_ascii_case("RES2W")
        || func_code.trim().eq_ignore_ascii_case("OHM2W");
    let eff_tier = if canonical_func == "DCV" || (canonical_func == "OHM" && !is_2w_ohm) {
        tier
    } else {
        Meter3458ARefTier::Standard
    };
    let (_rdg_ppm, rge_ppm) = spec.terms(canonical_func, interval, eff_tier);
    let mut abs_floor = (rge_ppm * 1e-6) * spec.range;
    if is_2w_ohm {
        let lead_offset_ohm = match interval {
            CalInterval::Hours24 => 0.050,
            CalInterval::Days90 => 0.150,
            CalInterval::Days180 | CalInterval::Year1 => 0.250,
            CalInterval::Years2 => 0.500,
        };
        abs_floor += lead_offset_ohm;
    }
    Some((abs_floor / zero_ref_scale.abs()) * 1e6)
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

// ============================================================================
// Fluke 5790A Automated AC Measurement Standard Absolute Uncertainty Lookup
// ============================================================================

#[derive(Clone, Copy)]
struct Fluke5790ABandSpec {
    ppm_90d: f64,
    ppm_1y: f64,
    ppm_2y: f64,
    uv_90d: f64,
    uv_1y: f64,
    uv_2y: f64,
}

#[derive(Clone, Copy)]
struct Fluke5790ARangeTable {
    upper_v: f64,
    max_freq_hz: f64,
    /// Ordered bands: `[10..20Hz, 20..40Hz, 40Hz..20kHz, 20..50kHz, 50..100kHz, 100..300kHz, 300..500kHz, 500kHz..1MHz]`.
    bands: [Fluke5790ABandSpec; 8],
}

const fn b5790_mv(
    p90: f64,
    p1y: f64,
    p2y: f64,
    u90: f64,
    u1y: f64,
    u2y: f64,
) -> Fluke5790ABandSpec {
    Fluke5790ABandSpec {
        ppm_90d: p90,
        ppm_1y: p1y,
        ppm_2y: p2y,
        uv_90d: u90,
        uv_1y: u1y,
        uv_2y: u2y,
    }
}

const fn b5790_v(p90: f64, p1y: f64, p2y: f64) -> Fluke5790ABandSpec {
    b5790_mv(p90, p1y, p2y, 0.0, 0.0, 0.0)
}

const NA_5790: Fluke5790ABandSpec = b5790_v(f64::NAN, f64::NAN, f64::NAN);

static FLUKE_5790A_TABLE: &[Fluke5790ARangeTable] = &[
    Fluke5790ARangeTable {
        upper_v: 0.0022,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_mv(1700.0, 1700.0, 1700.0, 1.3, 1.3, 1.3),
            b5790_mv(740.0, 740.0, 740.0, 1.3, 1.3, 1.3),
            b5790_mv(420.0, 420.0, 420.0, 1.3, 1.3, 1.3),
            b5790_mv(810.0, 810.0, 820.0, 2.0, 2.0, 2.0),
            b5790_mv(1200.0, 1200.0, 1200.0, 2.5, 2.5, 2.5),
            b5790_mv(2300.0, 2300.0, 2300.0, 4.0, 4.0, 4.0),
            b5790_mv(2400.0, 2400.0, 2600.0, 6.0, 8.0, 8.0),
            b5790_mv(3200.0, 3500.0, 5000.0, 6.0, 8.0, 8.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 0.007,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_mv(850.0, 850.0, 850.0, 1.3, 1.3, 1.3),
            b5790_mv(370.0, 370.0, 370.0, 1.3, 1.3, 1.3),
            b5790_mv(210.0, 210.0, 210.0, 1.3, 1.3, 1.3),
            b5790_mv(400.0, 400.0, 410.0, 2.0, 2.0, 2.0),
            b5790_mv(600.0, 600.0, 610.0, 2.5, 2.5, 2.5),
            b5790_mv(1200.0, 1200.0, 1200.0, 4.0, 4.0, 4.0),
            b5790_mv(1300.0, 1300.0, 1400.0, 6.0, 8.0, 8.0),
            b5790_mv(2000.0, 2300.0, 3600.0, 6.0, 8.0, 8.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 0.022,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_mv(290.0, 290.0, 290.0, 1.3, 1.3, 1.3),
            b5790_mv(180.0, 190.0, 190.0, 1.3, 1.3, 1.3),
            b5790_mv(110.0, 110.0, 110.0, 1.3, 1.3, 1.3),
            b5790_mv(210.0, 210.0, 210.0, 2.0, 2.0, 2.0),
            b5790_mv(310.0, 310.0, 310.0, 2.5, 2.5, 2.5),
            b5790_mv(810.0, 810.0, 820.0, 4.0, 4.0, 4.0),
            b5790_mv(860.0, 890.0, 1000.0, 6.0, 8.0, 8.0),
            b5790_mv(1400.0, 1700.0, 2600.0, 6.0, 8.0, 8.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 0.070,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_mv(240.0, 240.0, 240.0, 1.5, 1.5, 1.5),
            b5790_mv(120.0, 120.0, 130.0, 1.5, 1.5, 1.5),
            b5790_mv(64.0, 65.0, 69.0, 1.5, 1.5, 1.5),
            b5790_mv(120.0, 130.0, 130.0, 2.0, 2.0, 2.0),
            b5790_mv(260.0, 260.0, 260.0, 2.5, 2.5, 2.5),
            b5790_mv(510.0, 510.0, 530.0, 4.0, 4.0, 4.0),
            b5790_mv(660.0, 670.0, 680.0, 6.0, 8.0, 8.0),
            b5790_mv(1100.0, 1100.0, 1300.0, 6.0, 8.0, 8.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 0.220,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_mv(210.0, 210.0, 210.0, 1.5, 1.5, 1.5),
            b5790_mv(84.0, 85.0, 87.0, 1.5, 1.5, 1.5),
            b5790_mv(37.0, 38.0, 43.0, 1.5, 1.5, 1.5),
            b5790_mv(69.0, 69.0, 73.0, 2.0, 2.0, 2.0),
            b5790_mv(160.0, 160.0, 160.0, 2.5, 2.5, 2.5),
            b5790_mv(240.0, 250.0, 280.0, 4.0, 4.0, 4.0),
            b5790_mv(360.0, 380.0, 400.0, 6.0, 8.0, 8.0),
            b5790_mv(940.0, 1000.0, 1200.0, 6.0, 8.0, 8.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 0.700,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_mv(210.0, 210.0, 210.0, 1.5, 1.5, 1.5),
            b5790_mv(75.0, 76.0, 78.0, 1.5, 1.5, 1.5),
            b5790_mv(31.0, 33.0, 38.0, 1.5, 1.5, 1.5),
            b5790_mv(50.0, 51.0, 56.0, 2.0, 2.0, 2.0),
            b5790_mv(79.0, 79.0, 84.0, 2.5, 2.5, 2.5),
            b5790_mv(160.0, 180.0, 210.0, 4.0, 4.0, 4.0),
            b5790_mv(300.0, 300.0, 340.0, 6.0, 8.0, 8.0),
            b5790_mv(900.0, 960.0, 1200.0, 6.0, 8.0, 8.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 2.2,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_v(200.0, 200.0, 200.0),
            b5790_v(65.0, 66.0, 69.0),
            b5790_v(22.0, 24.0, 29.0),
            b5790_v(45.0, 46.0, 52.0),
            b5790_v(70.0, 71.0, 76.0),
            b5790_v(150.0, 160.0, 200.0),
            b5790_v(250.0, 260.0, 310.0),
            b5790_v(840.0, 900.0, 1200.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 7.0,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_v(200.0, 200.0, 200.0),
            b5790_v(66.0, 67.0, 70.0),
            b5790_v(22.0, 24.0, 29.0),
            b5790_v(46.0, 48.0, 53.0),
            b5790_v(80.0, 81.0, 88.0),
            b5790_v(180.0, 190.0, 220.0),
            b5790_v(380.0, 400.0, 470.0),
            b5790_v(1100.0, 1200.0, 1500.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 22.0,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_v(200.0, 200.0, 200.0),
            b5790_v(66.0, 67.0, 70.0),
            b5790_v(25.0, 27.0, 31.0),
            b5790_v(46.0, 48.0, 53.0),
            b5790_v(80.0, 81.0, 85.0),
            b5790_v(180.0, 190.0, 220.0),
            b5790_v(380.0, 400.0, 470.0),
            b5790_v(1100.0, 1200.0, 1500.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 70.0,
        max_freq_hz: 1_000_000.0,
        bands: [
            b5790_v(200.0, 200.0, 200.0),
            b5790_v(67.0, 68.0, 72.0),
            b5790_v(30.0, 32.0, 39.0),
            b5790_v(56.0, 57.0, 63.0),
            b5790_v(91.0, 94.0, 110.0),
            b5790_v(190.0, 200.0, 220.0),
            b5790_v(400.0, 410.0, 510.0),
            b5790_v(1100.0, 1200.0, 1500.0),
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 220.0,
        max_freq_hz: 500_000.0,
        bands: [
            b5790_v(200.0, 200.0, 200.0),
            b5790_v(67.0, 68.0, 72.0),
            b5790_v(29.0, 31.0, 38.0),
            b5790_v(67.0, 69.0, 77.0),
            b5790_v(96.0, 98.0, 110.0),
            b5790_v(210.0, 210.0, 260.0),
            b5790_v(440.0, 500.0, 700.0),
            NA_5790,
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 700.0,
        max_freq_hz: 100_000.0,
        bands: [
            b5790_v(200.0, 200.0, 200.0),
            b5790_v(96.0, 99.0, 110.0),
            b5790_v(39.0, 41.0, 47.0),
            b5790_v(120.0, 130.0, 150.0),
            b5790_v(400.0, 500.0, 850.0),
            NA_5790,
            NA_5790,
            NA_5790,
        ],
    },
    Fluke5790ARangeTable {
        upper_v: 1050.0,
        max_freq_hz: 100_000.0,
        bands: [
            b5790_v(200.0, 200.0, 200.0),
            b5790_v(96.0, 99.0, 110.0),
            b5790_v(37.0, 38.0, 44.0),
            b5790_v(120.0, 130.0, 150.0),
            b5790_v(400.0, 500.0, 850.0),
            NA_5790,
            NA_5790,
            NA_5790,
        ],
    },
];

/// Checked Fluke 5790A Measurement Mode Absolute Uncertainty (`±5 °C` of calibration temperature)
/// in **ppm of reading** across `2.2 mV..1000 V` (`600 µV..1050 V`) and `9.5 Hz..1 MHz`,
/// honoring an explicit locked 5790A voltage range when `range_override_v` is `Some`.
pub fn fluke_5790a_acv_uncert_ppm_on_range(
    range_override_v: Option<f64>,
    voltage_rms: f64,
    freq_hz: f64,
    interval: CalInterval,
) -> Option<f64> {
    let v = voltage_rms.abs();
    if !v.is_finite() || !freq_hz.is_finite() || v < 600e-6 || v > 1050.0 || freq_hz < 9.5 {
        return None;
    }
    let lookup_v = match range_override_v.filter(|r| r.is_finite() && *r > 0.0) {
        Some(ovr) => ovr.abs().max(v),
        None => v,
    };
    let rng = FLUKE_5790A_TABLE
        .iter()
        .find(|r| lookup_v <= r.upper_v * (1.0 + 1e-9))?;
    if freq_hz > rng.max_freq_hz * (1.0 + 1e-9) {
        return None;
    }
    // Footnotes [1] and [2]: 9.5 Hz to < 10 Hz
    if freq_hz < 10.0 {
        let floor_uv = if rng.upper_v <= 0.700 { 1.5 } else { 0.0 };
        return Some(1000.0 + floor_uv / v);
    }
    let band_idx = if freq_hz < 20.0 {
        0
    } else if freq_hz < 40.0 {
        1
    } else if freq_hz <= 20_000.0 {
        2
    } else if freq_hz <= 50_000.0 {
        3
    } else if freq_hz <= 100_000.0 {
        4
    } else if freq_hz <= 300_000.0 {
        5
    } else if freq_hz <= 500_000.0 {
        6
    } else {
        7
    };
    let b = &rng.bands[band_idx];
    let (ppm, uv) = match interval {
        CalInterval::Hours24 | CalInterval::Days90 => (b.ppm_90d, b.uv_90d),
        CalInterval::Days180 | CalInterval::Year1 => (b.ppm_1y, b.uv_1y),
        CalInterval::Years2 => (b.ppm_2y, b.uv_2y),
    };
    if !ppm.is_finite() {
        return None;
    }
    // Note: uv is in microvolts (1e-6 V), so (uv * 1e-6 / v) * 1e6 == uv / v!
    Some(ppm + uv / v)
}

/// Checked Fluke 5790A Measurement Mode Absolute Uncertainty (`±5 °C` of calibration temperature)
/// in **ppm of reading** across `2.2 mV..1000 V` (`700 µV..1050 V`) and `9.5 Hz..1 MHz`.
pub fn fluke_5790a_acv_uncert_ppm_checked(
    voltage_rms: f64,
    freq_hz: f64,
    interval: CalInterval,
) -> Option<f64> {
    fluke_5790a_acv_uncert_ppm_on_range(None, voltage_rms, freq_hz, interval)
}

/// Computes Fluke 5790A Measurement Mode Absolute Uncertainty in **ppm of reading**
/// across `2.2 mV..1000 V` (`10 Hz..1 MHz`) per official Fluke 5790A specifications.
/// Falls back to `f64::NAN` only if `voltage_rms` or `freq_hz` lies outside the 5790A operating envelope.
pub fn fluke_5790a_acv_uncert_ppm(voltage_rms: f64, freq_hz: f64, interval: CalInterval) -> f64 {
    fluke_5790a_acv_uncert_ppm_checked(voltage_rms, freq_hz, interval).unwrap_or(f64::NAN)
}

/// Returns the specification-validated 46-amplitude × 27-frequency Fluke 5790A ACV test matrix
/// for [`VerificationPointProfile::Fluke5790AAcv`].
pub fn fluke_5790a_acv_matrix_points(
    family: crate::protocol::CalibratorFamily,
    has_5725a: bool,
    use_input1: bool,
) -> Vec<crate::protocol::EditableTestPoint> {
    crate::protocol::fluke_5790a_alternate_acv_points(family, has_5725a, use_input1)
}

// ============================================================================
// HP 3458A 10% / 50% / 100% / 110% Aligned Verification Point Protocol
// ============================================================================

/// Single verification point in the HP 3458A range-aligned (`10% / 50% / 100% / 110%`) protocol.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AlignedVerifyPoint {
    pub function: &'static str,
    pub range_token: &'static str,
    pub nominal: f64,
    pub unit: &'static str,
    pub freq_hz: f64,
    pub range_lock_from: Option<f64>,
    pub meter_fixed_range: Option<f64>,
    pub spec_90d_ppm: f64,
    pub spec_1y_ppm: f64,
    pub settle_secs: f64,
    pub requires_hv_unlock: bool,
    pub note: &'static str,
}

#[allow(clippy::too_many_arguments)]
const fn aligned_pt(
    function: &'static str,
    range_token: &'static str,
    nominal: f64,
    unit: &'static str,
    freq_hz: f64,
    spec_90d_ppm: f64,
    spec_1y_ppm: f64,
    settle_secs: f64,
    note: &'static str,
) -> AlignedVerifyPoint {
    let requires_hv_unlock =
        (unit.len() == 1 && unit.as_bytes()[0] == b'V') && (nominal > 42.0 || nominal < -42.0);
    AlignedVerifyPoint {
        function,
        range_token,
        nominal,
        unit,
        freq_hz,
        range_lock_from: None,
        meter_fixed_range: None,
        spec_90d_ppm,
        spec_1y_ppm,
        settle_secs,
        requires_hv_unlock,
        note,
    }
}

/// Generates the `10% / 50% / 100% / 110%` HP 3458A-range-aligned verification protocol
/// across `DCV`, `OHM`, `ACV`, `DCI`, and `ACI`, with per-range `0` zeroes grouped immediately
/// before each range's `+ / -` polarities and ascending magnitude across ranges.
pub fn dmm_3458a_aligned_verify_points() -> Vec<AlignedVerifyPoint> {
    let mut pts = Vec::with_capacity(175);

    // 1. DCV: Every range groups `0 V (locked)` + `+ / -` test points before advancing to the next range.
    let dcv_zeroes = zero_verify_points_for_function("DCV");
    let mut emitted_dcv_zero_ranges: Vec<&'static str> = Vec::new();
    for &(val, tok, s90, s1y, settle, note) in &[
        (0.019, "DC220MV", 28.5, 30.5, 10.0, "19% 3458A 100mV"),
        (-0.019, "DC220MV", 28.5, 30.5, 10.0, "-19% 3458A 100mV"),
        (0.05, "DC220MV", 15.5, 17.5, 8.0, "50% 3458A 100mV"),
        (-0.05, "DC220MV", 15.5, 17.5, 8.0, "-50% 3458A 100mV"),
        (0.1, "DC220MV", 11.5, 13.5, 6.0, "100% 3458A 100mV"),
        (-0.1, "DC220MV", 11.5, 13.5, 6.0, "-100% 3458A 100mV"),
        (0.11, "DC220MV", 11.1, 13.1, 6.0, "110% 3458A 100mV"),
        (-0.11, "DC220MV", 11.1, 13.1, 6.0, "-110% 3458A 100mV"),
        (0.19, "DC220MV", 9.6, 11.6, 6.0, "86% 5720A 220mV"),
        (-0.19, "DC220MV", 9.6, 11.6, 6.0, "-86% 5720A 220mV"),
        (0.5, "DC2_2V", 6.4, 7.9, 5.0, "50% 3458A 1V"),
        (-0.5, "DC2_2V", 6.4, 7.9, 5.0, "-50% 3458A 1V"),
        (1.0, "DC2_2V", 4.8, 6.2, 5.0, "100% 3458A 1V"),
        (-1.0, "DC2_2V", 4.8, 6.2, 5.0, "-100% 3458A 1V"),
        (1.1, "DC2_2V", 4.6, 6.0, 5.0, "110% 3458A 1V"),
        (-1.1, "DC2_2V", 4.6, 6.0, 5.0, "-110% 3458A 1V"),
        (1.9, "DC2_2V", 4.2, 5.6, 5.0, "86% 5720A 2.2V"),
        (-1.9, "DC2_2V", 4.2, 5.6, 5.0, "-86% 5720A 2.2V"),
        (5.0, "DC11V", 3.5, 4.5, 5.0, "50% 3458A 10V"),
        (-5.0, "DC11V", 3.5, 4.5, 5.0, "-50% 3458A 10V"),
        (10.0, "DC11V", 3.3, 4.3, 5.0, "100% 3458A 10V"),
        (-10.0, "DC11V", 3.3, 4.3, 5.0, "-100% 3458A 10V"),
        (11.0, "DC22V", 3.5, 4.5, 5.0, "110% 3458A 10V (DC22V)"),
        (-11.0, "DC22V", 3.5, 4.5, 5.0, "-110% 3458A 10V (DC22V)"),
        (19.0, "DC22V", 3.3, 4.3, 5.0, "86% 5720A 22V"),
        (-19.0, "DC22V", 3.3, 4.3, 5.0, "-86% 5720A 22V"),
        (50.0, "DC220V", 5.2, 6.7, 15.0, "50% 3458A 100V"),
        (-50.0, "DC220V", 5.2, 6.7, 15.0, "-50% 3458A 100V"),
        (100.0, "DC220V", 4.5, 6.0, 15.0, "100% 3458A 100V"),
        (-100.0, "DC220V", 4.5, 6.0, 15.0, "-100% 3458A 100V"),
        (110.0, "DC220V", 4.4, 5.9, 20.0, "110% 3458A 100V"),
        (-110.0, "DC220V", 4.4, 5.9, 20.0, "-110% 3458A 100V"),
        (190.0, "DC220V", 4.2, 5.7, 20.0, "86% 5720A 220V"),
        (-190.0, "DC220V", 4.2, 5.7, 20.0, "-86% 5720A 220V"),
        (500.0, "DC1100V", 7.3, 8.8, 20.0, "50% 3458A 1000V"),
        (-500.0, "DC1100V", 7.3, 8.8, 20.0, "-50% 3458A 1000V"),
        (1000.0, "DC1100V", 6.5, 8.0, 25.0, "100% 3458A 1000V"),
        (-1000.0, "DC1100V", 6.5, 8.0, 25.0, "-100% 3458A 1000V"),
    ] {
        if !emitted_dcv_zero_ranges.contains(&tok) {
            emitted_dcv_zero_ranges.push(tok);
            if let Some(zp) = dcv_zeroes.iter().find(|z| z.range_token == tok) {
                pts.push(*zp);
            }
        }
        pts.push(aligned_pt(
            "DCV", tok, val, "V", 0.0, s90, s1y, settle, note,
        ));
    }

    // 2. OHM: 0 Ω 4-Wire Short + All 17 57xx synthesized standards (`OHM1..OHM100M`)
    pts.extend(zero_verify_points_for_function("OHM"));
    for r in OHM_3_16 {
        let s90 = r.effective_spec_90d_ppm();
        let settle = lookup_range_adjust_point(r.range_token)
            .map(|p| p.settle_secs)
            .unwrap_or(10.0);
        pts.push(aligned_pt(
            "OHM",
            r.range_token,
            r.nominal,
            "OHM",
            0.0,
            s90,
            s90 * 1.25,
            settle,
            "3458A OHMF/OHM aligned",
        ));
    }

    // 3. ACV: 3458A 10mV..700V range-aligned points + 1000V AC1100V points (for 5790A)
    for &(val, freq, tok, s90, settle, note) in &[
        (0.002, 1_000.0, "AC2_2MV", 2590.0, 10.0, "20% 3458A 10mV"),
        (0.010, 1_000.0, "AC22MV", 540.0, 10.0, "100% 3458A 10mV"),
        (0.019, 1_000.0, "AC22MV", 350.0, 10.0, "86% 5720A 22mV"),
        (0.050, 1_000.0, "AC220MV", 200.0, 6.0, "50% 3458A 100mV"),
        (
            0.100,
            40.0,
            "AC220MV",
            160.0,
            8.0,
            "100% 3458A 100mV @ 40Hz",
        ),
        (
            0.100,
            1_000.0,
            "AC220MV",
            160.0,
            6.0,
            "100% 3458A 100mV @ 1kHz",
        ),
        (
            0.100,
            20_000.0,
            "AC220MV",
            160.0,
            6.0,
            "100% 3458A 100mV @ 20kHz",
        ),
        (
            0.100,
            50_000.0,
            "AC220MV",
            320.0,
            6.0,
            "100% 3458A 100mV @ 50kHz",
        ),
        (0.190, 1_000.0, "AC220MV", 132.0, 6.0, "86% 5720A 220mV"),
        (0.500, 1_000.0, "AC2_2V", 65.0, 5.0, "50% 3458A 1V"),
        (1.000, 40.0, "AC2_2V", 56.0, 8.0, "100% 3458A 1V @ 40Hz"),
        (1.000, 1_000.0, "AC2_2V", 56.0, 5.0, "100% 3458A 1V @ 1kHz"),
        (
            1.000,
            20_000.0,
            "AC2_2V",
            56.0,
            5.0,
            "100% 3458A 1V @ 20kHz",
        ),
        (
            1.000,
            50_000.0,
            "AC2_2V",
            98.0,
            5.0,
            "100% 3458A 1V @ 50kHz",
        ),
        (
            1.000,
            100_000.0,
            "AC2_2V",
            160.0,
            5.0,
            "100% 3458A 1V @ 100kHz",
        ),
        (1.900, 1_000.0, "AC2_2V", 52.0, 5.0, "86% 5720A 2.2V"),
        (5.000, 1_000.0, "AC22V", 62.0, 5.0, "50% 3458A 10V"),
        (10.00, 40.0, "AC22V", 56.0, 8.0, "100% 3458A 10V @ 40Hz"),
        (10.00, 1_000.0, "AC22V", 56.0, 5.0, "100% 3458A 10V @ 1kHz"),
        (
            10.00,
            20_000.0,
            "AC22V",
            56.0,
            5.0,
            "100% 3458A 10V @ 20kHz",
        ),
        (
            10.00,
            50_000.0,
            "AC22V",
            98.0,
            5.0,
            "100% 3458A 10V @ 50kHz",
        ),
        (
            10.00,
            100_000.0,
            "AC22V",
            140.0,
            5.0,
            "100% 3458A 10V @ 100kHz",
        ),
        (19.00, 1_000.0, "AC22V", 52.0, 5.0, "86% 5720A 22V"),
        (50.00, 1_000.0, "AC220V", 76.0, 15.0, "50% 3458A 100V"),
        (100.0, 40.0, "AC220V", 68.0, 15.0, "100% 3458A 100V @ 40Hz"),
        (
            100.0,
            1_000.0,
            "AC220V",
            68.0,
            15.0,
            "100% 3458A 100V @ 1kHz",
        ),
        (
            100.0,
            20_000.0,
            "AC220V",
            68.0,
            15.0,
            "100% 3458A 100V @ 20kHz",
        ),
        (
            100.0,
            50_000.0,
            "AC220V",
            110.0,
            15.0,
            "100% 3458A 100V @ 50kHz",
        ),
        (190.0, 1_000.0, "AC220V", 64.0, 20.0, "86% 5720A 220V"),
        // AC1100V: 500 V, 700 V, and 1000 V (5790A) across 40 Hz..50 kHz
        (500.0, 40.0, "AC1100V", 90.0, 20.0, "500V AC1100V @ 40Hz"),
        (500.0, 100.0, "AC1100V", 88.0, 20.0, "500V AC1100V @ 100Hz"),
        (500.0, 1_000.0, "AC1100V", 88.0, 20.0, "500V AC1100V @ 1kHz"),
        (
            500.0,
            10_000.0,
            "AC1100V",
            120.0,
            20.0,
            "500V AC1100V @ 10kHz",
        ),
        (
            500.0,
            20_000.0,
            "AC1100V",
            145.0,
            20.0,
            "500V AC1100V @ 20kHz",
        ),
        (
            500.0,
            50_000.0,
            "AC1100V",
            420.0,
            20.0,
            "500V AC1100V @ 50kHz (5790A)",
        ),
        (
            700.0,
            40.0,
            "AC1100V",
            85.0,
            20.0,
            "100% 3458A 700V ACV @ 40Hz",
        ),
        (
            700.0,
            100.0,
            "AC1100V",
            82.0,
            20.0,
            "100% 3458A 700V ACV @ 100Hz",
        ),
        (
            700.0,
            1_000.0,
            "AC1100V",
            82.0,
            20.0,
            "100% 3458A 700V ACV @ 1kHz",
        ),
        (
            700.0,
            10_000.0,
            "AC1100V",
            115.0,
            20.0,
            "100% 3458A 700V ACV @ 10kHz",
        ),
        (
            700.0,
            20_000.0,
            "AC1100V",
            140.0,
            20.0,
            "100% 3458A 700V ACV @ 20kHz",
        ),
        (
            700.0,
            50_000.0,
            "AC1100V",
            450.0,
            20.0,
            "700V AC1100V @ 50kHz (5790A)",
        ),
        (
            1000.0,
            40.0,
            "AC1100V",
            84.0,
            20.0,
            "1000V AC1100V @ 40Hz (5790A)",
        ),
        (
            1000.0,
            100.0,
            "AC1100V",
            79.0,
            20.0,
            "1000V AC1100V @ 100Hz (5790A)",
        ),
        (
            1000.0,
            1_000.0,
            "AC1100V",
            79.0,
            20.0,
            "1000V AC1100V @ 1kHz (5790A)",
        ),
        (
            1000.0,
            10_000.0,
            "AC1100V",
            115.0,
            20.0,
            "1000V AC1100V @ 10kHz (5790A)",
        ),
        (
            1000.0,
            20_000.0,
            "AC1100V",
            131.0,
            20.0,
            "1000V AC1100V @ 20kHz (5790A)",
        ),
    ] {
        pts.push(aligned_pt(
            "ACV",
            tok,
            val,
            "V",
            freq,
            s90,
            s90 * 1.15,
            settle,
            note,
        ));
    }

    // 4. DCI: Ascending range order from 220 µA -> 2.2 A, grouping `0 A (locked)` + `+ / -` per range.
    let dci_zeroes = zero_verify_points_for_function("DCI");
    let mut emitted_dci_zero_ranges: Vec<&'static str> = Vec::new();
    for &(val, tok, s90, settle, note) in &[
        (100e-6, "DC220UA", 95.0, 15.0, "100% 3458A 100µA"),
        (-100e-6, "DC220UA", 95.0, 15.0, "-100% 3458A 100µA"),
        (190e-6, "DC220UA", 78.0, 15.0, "86% 5720A 220µA"),
        (-190e-6, "DC220UA", 78.0, 15.0, "-86% 5720A 220µA"),
        (0.5e-3, "DC2_2MA", 49.0, 10.0, "50% 3458A 1mA"),
        (-0.5e-3, "DC2_2MA", 49.0, 10.0, "-50% 3458A 1mA"),
        (1.0e-3, "DC2_2MA", 42.0, 10.0, "100% 3458A 1mA"),
        (-1.0e-3, "DC2_2MA", 42.0, 10.0, "-100% 3458A 1mA"),
        (1.9e-3, "DC2_2MA", 39.0, 10.0, "86% 5720A 2.2mA"),
        (-1.9e-3, "DC2_2MA", 39.0, 10.0, "-86% 5720A 2.2mA"),
        (5.0e-3, "DC22MA", 43.0, 5.0, "50% 3458A 10mA"),
        (-5.0e-3, "DC22MA", 43.0, 5.0, "-50% 3458A 10mA"),
        (10.0e-3, "DC22MA", 39.0, 5.0, "100% 3458A 10mA"),
        (-10.0e-3, "DC22MA", 39.0, 5.0, "-100% 3458A 10mA"),
        (19.0e-3, "DC22MA", 38.0, 5.0, "86% 5720A 22mA"),
        (-19.0e-3, "DC22MA", 38.0, 5.0, "-86% 5720A 22mA"),
        (50.0e-3, "DC220MA", 68.0, 5.0, "50% 3458A 100mA"),
        (-50.0e-3, "DC220MA", 68.0, 5.0, "-50% 3458A 100mA"),
        (100.0e-3, "DC220MA", 61.0, 5.0, "100% 3458A 100mA"),
        (-100.0e-3, "DC220MA", 61.0, 5.0, "-100% 3458A 100mA"),
        (190.0e-3, "DC220MA", 57.0, 5.0, "86% 5720A 220mA"),
        (-190.0e-3, "DC220MA", 57.0, 5.0, "-86% 5720A 220mA"),
        (0.5, "DC2_2A", 125.0, 10.0, "50% 3458A 1A"),
        (-0.5, "DC2_2A", 125.0, 10.0, "-50% 3458A 1A"),
        (1.0, "DC2_2A", 118.0, 15.0, "100% 3458A 1A direct ceiling"),
        (-1.0, "DC2_2A", 118.0, 15.0, "-100% 3458A 1A direct ceiling"),
        (2.0, "DC2_2A", 118.0, 15.0, "2A external shunt"),
        (-2.0, "DC2_2A", 118.0, 15.0, "-2A external shunt"),
    ] {
        if !emitted_dci_zero_ranges.contains(&tok) {
            emitted_dci_zero_ranges.push(tok);
            if let Some(zp) = dci_zeroes.iter().find(|z| z.range_token == tok) {
                pts.push(*zp);
            }
        }
        pts.push(aligned_pt(
            "DCI",
            tok,
            val,
            "A",
            0.0,
            s90,
            s90 * 1.2,
            settle,
            note,
        ));
    }

    // 5. ACI: Strictly ascending |nominal| from 100 µA -> 1.0 A (-> 2.0 A shunt)
    for &(val, freq, tok, s90, settle, note) in &[
        (
            100e-6,
            40.0,
            "AC220UA",
            240.0,
            15.0,
            "100% 3458A 100µA @ 40Hz",
        ),
        (
            100e-6,
            1_000.0,
            "AC220UA",
            240.0,
            15.0,
            "100% 3458A 100µA @ 1kHz",
        ),
        (
            190e-6,
            1_000.0,
            "AC220UA",
            170.0,
            15.0,
            "86% 5720A 220µA @ 1kHz",
        ),
        (
            1.0e-3,
            40.0,
            "AC2_2MA",
            170.0,
            10.0,
            "100% 3458A 1mA @ 40Hz",
        ),
        (
            1.0e-3,
            1_000.0,
            "AC2_2MA",
            170.0,
            10.0,
            "100% 3458A 1mA @ 1kHz",
        ),
        (
            1.0e-3,
            5_000.0,
            "AC2_2MA",
            320.0,
            10.0,
            "100% 3458A 1mA @ 5kHz",
        ),
        (
            1.9e-3,
            1_000.0,
            "AC2_2MA",
            138.0,
            10.0,
            "86% 5720A 2.2mA @ 1kHz",
        ),
        (
            10.0e-3,
            40.0,
            "AC22MA",
            170.0,
            5.0,
            "100% 3458A 10mA @ 40Hz",
        ),
        (
            10.0e-3,
            1_000.0,
            "AC22MA",
            170.0,
            5.0,
            "100% 3458A 10mA @ 1kHz",
        ),
        (
            10.0e-3,
            5_000.0,
            "AC22MA",
            290.0,
            5.0,
            "100% 3458A 10mA @ 5kHz",
        ),
        (
            19.0e-3,
            1_000.0,
            "AC22MA",
            138.0,
            5.0,
            "86% 5720A 22mA @ 1kHz",
        ),
        (
            100.0e-3,
            40.0,
            "AC220MA",
            165.0,
            5.0,
            "100% 3458A 100mA @ 40Hz",
        ),
        (
            100.0e-3,
            1_000.0,
            "AC220MA",
            165.0,
            5.0,
            "100% 3458A 100mA @ 1kHz",
        ),
        (
            100.0e-3,
            5_000.0,
            "AC220MA",
            275.0,
            5.0,
            "100% 3458A 100mA @ 5kHz",
        ),
        (
            190.0e-3,
            1_000.0,
            "AC220MA",
            134.0,
            5.0,
            "86% 5720A 220mA @ 1kHz",
        ),
        (0.5, 1_000.0, "AC2_2A", 355.0, 10.0, "50% 3458A 1A @ 1kHz"),
        (1.0, 40.0, "AC2_2A", 320.0, 12.0, "100% 3458A 1A @ 40Hz"),
        (1.0, 1_000.0, "AC2_2A", 320.0, 12.0, "100% 3458A 1A @ 1kHz"),
        (1.0, 5_000.0, "AC2_2A", 560.0, 12.0, "100% 3458A 1A @ 5kHz"),
        (
            2.0,
            1_000.0,
            "AC2_2A",
            300.0,
            15.0,
            "2A external shunt @ 1kHz",
        ),
    ] {
        pts.push(aligned_pt(
            "ACI",
            tok,
            val,
            "A",
            freq,
            s90,
            s90 * 1.15,
            settle,
            note,
        ));
    }

    pts
}

/// Mandatory per-range Zero verification test points (`OUT <lock_from> -> RANGELCK ON -> OUT 0`)
/// for `DCV`, `OHM` (4-wire `0 Ω` short), `OHM2W` (2-wire `0 Ω` short), and `DCI`.
///
/// Specifications on zero points are expressed in `ppm` relative to the range reference scale
/// (`range_lock_from` for DCV/DCI, `1.0 Ω` for `OHM0`) when offline; online runs query live `UNCERT?`
/// and normalize `u.abs_value / zero_ref_scale * 1e6`.
pub fn zero_verify_points_for_function(function: &str) -> Vec<AlignedVerifyPoint> {
    let fc = function.trim().to_ascii_uppercase();
    match fc.as_str() {
        "DCV" => vec![
            AlignedVerifyPoint {
                function: "DCV",
                range_token: "DC220MV",
                nominal: 0.0,
                unit: "V",
                freq_hz: 0.0,
                range_lock_from: Some(0.1),
                meter_fixed_range: Some(0.1),
                spec_90d_ppm: 4.0, // 0.4 uV / 0.1 V
                spec_1y_ppm: 4.0,
                settle_secs: 6.0,
                requires_hv_unlock: false,
                note: "0 V Zero (RANGELCK on 220 mV, 3458A 100 mV)",
            },
            AlignedVerifyPoint {
                function: "DCV",
                range_token: "DC2_2V",
                nominal: 0.0,
                unit: "V",
                freq_hz: 0.0,
                range_lock_from: Some(1.0),
                meter_fixed_range: Some(0.1),
                spec_90d_ppm: 0.7, // 0.7 uV / 1.0 V
                spec_1y_ppm: 0.7,
                settle_secs: 5.0,
                requires_hv_unlock: false,
                note: "0 V Zero (RANGELCK on 2.2 V, 3458A 100 mV)",
            },
            AlignedVerifyPoint {
                function: "DCV",
                range_token: "DC11V",
                nominal: 0.0,
                unit: "V",
                freq_hz: 0.0,
                range_lock_from: Some(10.0),
                meter_fixed_range: Some(0.1),
                spec_90d_ppm: 0.25, // 2.5 uV / 10.0 V
                spec_1y_ppm: 0.25,
                settle_secs: 5.0,
                requires_hv_unlock: false,
                note: "0 V Zero (RANGELCK on 11 V, 3458A 100 mV)",
            },
            AlignedVerifyPoint {
                function: "DCV",
                range_token: "DC22V",
                nominal: 0.0,
                unit: "V",
                freq_hz: 0.0,
                range_lock_from: Some(20.0),
                meter_fixed_range: Some(0.1),
                spec_90d_ppm: 0.20, // 4.0 uV / 20.0 V
                spec_1y_ppm: 0.20,
                settle_secs: 5.0,
                requires_hv_unlock: false,
                note: "0 V Zero (RANGELCK on 22 V, 3458A 100 mV)",
            },
            AlignedVerifyPoint {
                function: "DCV",
                range_token: "DC220V",
                nominal: 0.0,
                unit: "V",
                freq_hz: 0.0,
                range_lock_from: Some(100.0),
                meter_fixed_range: Some(0.1),
                spec_90d_ppm: 0.60, // 60 uV / 100.0 V
                spec_1y_ppm: 0.60,
                settle_secs: 10.0,
                requires_hv_unlock: false,
                note: "0 V Zero (RANGELCK on 220 V, 3458A 100 mV)",
            },
            // Note: Fluke 57xx DC1100V range minimum output is ±100 V; 0 V cannot be locked on
            // the 1100 V range (Fault 804: "Under Limits Of Locked Range").
        ],
        "OHM" => vec![AlignedVerifyPoint {
            function: "OHM",
            range_token: "OHM0",
            nominal: 0.0,
            unit: "OHM",
            freq_hz: 0.0,
            range_lock_from: None,
            meter_fixed_range: Some(10.0),
            spec_90d_ppm: 50.0, // 50 uOhm relative to 1.0 Ohm
            spec_1y_ppm: 50.0,
            settle_secs: 8.0,
            requires_hv_unlock: false,
            note: "0 Ω 4-Wire Short (3458A 10 Ω OHMF)",
        }],
        "OHM2W" => vec![AlignedVerifyPoint {
            function: "OHM2W",
            range_token: "OHM0",
            nominal: 0.0,
            unit: "OHM",
            freq_hz: 0.0,
            range_lock_from: None,
            meter_fixed_range: Some(10.0),
            spec_90d_ppm: 50_000.0, // 50 mOhm relative to 1.0 Ohm
            spec_1y_ppm: 50_000.0,
            settle_secs: 8.0,
            requires_hv_unlock: false,
            note: "0 Ω 2-Wire Short (EXTSENSE OFF, 3458A 10 Ω OHM)",
        }],
        "DCI" => vec![
            AlignedVerifyPoint {
                function: "DCI",
                range_token: "DC220UA",
                nominal: 0.0,
                unit: "A",
                freq_hz: 0.0,
                range_lock_from: Some(100e-6),
                meter_fixed_range: Some(100e-9),
                spec_90d_ppm: 80.0, // 8 nA / 100 uA
                spec_1y_ppm: 80.0,
                settle_secs: 10.0,
                requires_hv_unlock: false,
                note: "0 A Zero (RANGELCK on 220 µA, 3458A 100 nA)",
            },
            AlignedVerifyPoint {
                function: "DCI",
                range_token: "DC2_2MA",
                nominal: 0.0,
                unit: "A",
                freq_hz: 0.0,
                range_lock_from: Some(1.0e-3),
                meter_fixed_range: Some(100e-9),
                spec_90d_ppm: 7.0, // 7 nA / 1 mA
                spec_1y_ppm: 7.0,
                settle_secs: 8.0,
                requires_hv_unlock: false,
                note: "0 A Zero (RANGELCK on 2.2 mA, 3458A 100 nA)",
            },
            AlignedVerifyPoint {
                function: "DCI",
                range_token: "DC22MA",
                nominal: 0.0,
                unit: "A",
                freq_hz: 0.0,
                range_lock_from: Some(10.0e-3),
                meter_fixed_range: Some(100e-9),
                spec_90d_ppm: 4.0, // 40 nA / 10 mA
                spec_1y_ppm: 4.0,
                settle_secs: 6.0,
                requires_hv_unlock: false,
                note: "0 A Zero (RANGELCK on 22 mA, 3458A 100 nA)",
            },
            AlignedVerifyPoint {
                function: "DCI",
                range_token: "DC220MA",
                nominal: 0.0,
                unit: "A",
                freq_hz: 0.0,
                range_lock_from: Some(100.0e-3),
                meter_fixed_range: Some(10e-6),
                spec_90d_ppm: 7.0, // 700 nA / 100 mA
                spec_1y_ppm: 7.0,
                settle_secs: 6.0,
                requires_hv_unlock: false,
                note: "0 A Zero (RANGELCK on 220 mA, 3458A 10 µA)",
            },
            AlignedVerifyPoint {
                function: "DCI",
                range_token: "DC2_2A",
                nominal: 0.0,
                unit: "A",
                freq_hz: 0.0,
                range_lock_from: Some(1.0),
                meter_fixed_range: Some(100e-6),
                spec_90d_ppm: 15.0, // 15 uA / 1 A
                spec_1y_ppm: 15.0,
                settle_secs: 10.0,
                requires_hv_unlock: false,
                note: "0 A Zero (RANGELCK on 2.2 A, 3458A 100 µA)",
            },
        ],
        _ => Vec::new(),
    }
}

/// Filters `dmm_3458a_aligned_verify_points()` to a specific function (`"DCV"`, `"ACV"`, `"OHM"`, `"OHM2W"`, `"DCI"`, `"ACI"`).
pub fn dmm_3458a_aligned_verify_points_for_function(function: &str) -> Vec<AlignedVerifyPoint> {
    let f = function.trim();
    if f.eq_ignore_ascii_case("OHM2W") {
        let mut out = zero_verify_points_for_function("OHM2W");
        out.extend(
            dmm_3458a_aligned_verify_points()
                .into_iter()
                .filter(|p| p.function.eq_ignore_ascii_case("OHM") && p.nominal.abs() > 1e-12)
                .map(|mut p| {
                    p.function = "OHM2W";
                    let add_ppm = (0.050 / p.nominal.abs()) * 1e6;
                    p.spec_90d_ppm += add_ppm;
                    p.spec_1y_ppm += add_ppm;
                    p.note = "3458A 2-Wire OHM (EXTSENSE OFF)";
                    p
                }),
        );
        return out;
    }
    dmm_3458a_aligned_verify_points()
        .into_iter()
        .filter(|p| p.function.eq_ignore_ascii_case(f))
        .collect()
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

        // DCV 752A divider ratios, range lock, and same-range polarity grouping
        let dcv_1v_locked = DCV_3_18
            .iter()
            .find(|r| r.range_token == "DC11V" && r.range_lock_from == Some(10.0))
            .expect("1V locked on DC11V");
        assert!((dcv_1v_locked.spec_90d_ppm - 6.0).abs() < 1e-9);

        let dcv_100v = DCV_3_18
            .iter()
            .find(|r| r.range_token == "DC220V" && (r.nominal - 100.0).abs() < 1e-9)
            .expect("100V on DC220V");
        assert_eq!(dcv_100v.divider, 10.0);
        assert!((dcv_100v.spec_90d_ppm - 4.5).abs() < 1e-9); // 45 uV * 10 / 100 V

        let dcv_1000v = DCV_3_18
            .iter()
            .find(|r| r.range_token == "DC1100V" && (r.nominal - 1000.0).abs() < 1e-9)
            .expect("1000V on DC1100V");
        assert_eq!(dcv_1000v.divider, 100.0);
        assert!((dcv_1000v.spec_90d_ppm - 6.5).abs() < 1e-9); // 65 uV * 100 / 1000 V

        let dcv_neg10 = DCV_3_18
            .iter()
            .find(|r| (r.nominal + 10.0).abs() < 1e-9)
            .expect("-10V on DC11V");
        assert!(dcv_neg10.manual_errata_note.is_some());
        assert!((dcv_neg10.spec_90d_ppm - 0.6).abs() < 1e-9);
        assert!((dcv_neg10.effective_spec_90d_ppm() - 3.3).abs() < 1e-9);

        // Verify same-range grouping on DCV_3_18: once a range_token finishes, it never reappears later!
        let mut seen_dcv_ranges: Vec<&str> = Vec::new();
        for r in DCV_3_18 {
            if seen_dcv_ranges.last().copied() != Some(r.range_token) {
                assert!(
                    !seen_dcv_ranges.contains(&r.range_token),
                    "DCV_3_18 split range {} across non-contiguous positions",
                    r.range_token
                );
                seen_dcv_ranges.push(r.range_token);
            }
        }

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

    #[test]
    fn current_tables_are_strictly_non_decreasing_in_magnitude() {
        assert!(!DCI_VERIFY.is_empty());
        assert!((DCI_VERIFY[0].nominal.abs() - 200e-6).abs() < 1e-12);
        for pair in DCI_VERIFY.windows(2) {
            assert!(
                pair[0].nominal.abs() <= pair[1].nominal.abs() + 1e-15,
                "DCI_VERIFY violated ascending magnitude: {} -> {}",
                pair[0].nominal,
                pair[1].nominal
            );
        }
        for pair in ACI_VERIFY.windows(2) {
            assert!(
                pair[0].nominal.abs() <= pair[1].nominal.abs() + 1e-15,
                "ACI_VERIFY violated ascending magnitude: {} -> {}",
                pair[0].nominal,
                pair[1].nominal
            );
        }
        for fn_code in ["DCI", "ACI"] {
            let aligned = dmm_3458a_aligned_verify_points_for_function(fn_code);
            assert!(!aligned.is_empty());
            let non_zero: Vec<f64> = aligned
                .iter()
                .filter(|p| p.nominal.abs() > 1e-15)
                .map(|p| p.nominal.abs())
                .collect();
            assert!((non_zero[0] - 100e-6).abs() < 1e-12);
            for pair in non_zero.windows(2) {
                assert!(
                    pair[0] <= pair[1] + 1e-15,
                    "Aligned {fn_code} violated ascending non-zero magnitude: {} -> {}",
                    pair[0],
                    pair[1]
                );
            }
            // Verify contiguous range grouping (including per-range 0 A zero at the start of each DCI range)
            let mut seen_ranges: Vec<&str> = Vec::new();
            for p in &aligned {
                if seen_ranges.last().copied() != Some(p.range_token) {
                    assert!(
                        !seen_ranges.contains(&p.range_token),
                        "Aligned {fn_code} split range {} across non-contiguous positions",
                        p.range_token
                    );
                    if fn_code == "DCI" {
                        assert!(
                            p.nominal.abs() <= 1e-15,
                            "Aligned DCI range {} must start with its 0 A zero point",
                            p.range_token
                        );
                    }
                    seen_ranges.push(p.range_token);
                }
            }
        }
    }

    #[test]
    fn hfl_2ppm_and_fluke_5790a_official_tables_match() {
        // Fluke HP 3458A/HFL (PN 1281487, Sept 1999) DCV 10V:
        // 90d = 2.1 + 0.05 = 2.15 ppm, 1y = 3.0 + 0.05 = 3.05 ppm
        let hfl_10v_90d = meter_3458a_uncertainty_for_tier(
            "DCV",
            10.0,
            0.0,
            CalInterval::Days90,
            Meter3458ARefTier::Hfl,
            None,
        )
        .unwrap();
        assert!((hfl_10v_90d - 2.15).abs() < 1e-9);
        let hfl_10v_1y = meter_3458a_uncertainty_for_tier(
            "DCV",
            10.0,
            0.0,
            CalInterval::Year1,
            Meter3458ARefTier::Hfl,
            None,
        )
        .unwrap();
        assert!((hfl_10v_1y - 3.05).abs() < 1e-9);

        // HFL 4W Ohms 10 kOhm: 90d = 6 + 0.5 = 6.5 ppm, 1y = 7.5 + 0.5 = 8.0 ppm
        let hfl_10k_90d = meter_3458a_uncertainty_for_tier(
            "OHMF",
            10e3,
            0.0,
            CalInterval::Days90,
            Meter3458ARefTier::Hfl,
            None,
        )
        .unwrap();
        assert!((hfl_10k_90d - 6.5).abs() < 1e-9);
        let hfl_10k_1y = meter_3458a_uncertainty_for_tier(
            "OHMF",
            10e3,
            0.0,
            CalInterval::Year1,
            Meter3458ARefTier::Hfl,
            None,
        )
        .unwrap();
        assert!((hfl_10k_1y - 8.0).abs() < 1e-9);

        // Cross-check Fluke 5790A 1-Year lookup against all 67 rows of Fluke 5720A SM Table 3-23!
        for r in ACV_3_23 {
            let calc = fluke_5790a_acv_uncert_ppm(r.nominal, r.freq_hz, CalInterval::Year1);
            assert!(
                calc.is_finite(),
                "5790A returned NaN at {} V @ {} Hz",
                r.nominal,
                r.freq_hz
            );
            if let Some(printed) = r.ref_spec_ppm {
                assert!(
                    (calc - printed).abs() <= 1.0,
                    "5790A mismatch at {} V @ {} Hz: calc={calc} vs printed={printed}",
                    r.nominal,
                    r.freq_hz
                );
            }
        }
    }

    #[test]
    fn meter_3458a_10m_and_100m_ohm_specs_match_printed_tables_without_phantom_offset() {
        for func in ["OHM", "OHMF", "RES4W"] {
            for tier in [
                Meter3458ARefTier::Standard,
                Meter3458ARefTier::Opt002,
                Meter3458ARefTier::Hfl,
            ] {
                let u10m_90d = meter_3458a_uncertainty_for_tier(
                    func,
                    10e6,
                    0.0,
                    CalInterval::Days90,
                    tier,
                    None,
                )
                .unwrap();
                let u10m_1y = meter_3458a_uncertainty_for_tier(
                    func,
                    10e6,
                    0.0,
                    CalInterval::Year1,
                    tier,
                    None,
                )
                .unwrap();
                assert!(
                    (u10m_90d - 60.0).abs() < 1e-12,
                    "{func} {tier:?} 10M 90d expected 60.0, got {u10m_90d}"
                );
                assert!(
                    (u10m_1y - 60.0).abs() < 1e-12,
                    "{func} {tier:?} 10M 1y expected 60.0, got {u10m_1y}"
                );

                let u100m_1y = meter_3458a_uncertainty_for_tier(
                    func,
                    100e6,
                    0.0,
                    CalInterval::Year1,
                    tier,
                    None,
                )
                .unwrap();
                assert!(
                    (u100m_1y - 510.0).abs() < 1e-12,
                    "{func} {tier:?} 100M 1y expected 510.0, got {u100m_1y}"
                );
            }
        }
        // Explicit 2-wire mode still includes the 0.25 Ohm 1-year lead offset adder.
        let u10m_2w = meter_3458a_uncertainty_for_tier(
            "RES2W",
            10e6,
            0.0,
            CalInterval::Year1,
            Meter3458ARefTier::Standard,
            None,
        )
        .unwrap();
        assert!((u10m_2w - 60.025).abs() < 1e-12);
    }
}
