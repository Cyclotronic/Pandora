//! Published Siglent SDM3065X accuracy specification tables and measurement
//! uncertainty lookup helpers.
//!
//! All accuracy terms are converted directly from the official Siglent SDM3065X
//! datasheet (`±(% of reading + % of range)`) into `±(ppm of reading + ppm of range)`
//! (`1% = 10,000 ppm`) across `24 Hours (±1°C)`, `90 Days (±5°C)`, and `1 Year (±5°C)`.

use super::{
    covering_sdm3065x_range, validate_input_limits, SiglentSdm3065xError, SiglentSdm3065xFunction,
};
use serde::{Deserialize, Serialize};

/// Calibration interval window for Siglent SDM3065X accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiglentSdm3065xCalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
}

impl SiglentSdm3065xCalWindow {
    pub const ALL: [Self; 3] = [Self::Hours24, Self::Days90, Self::Year1];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days90 => "90 Days",
            Self::Year1 => "1 Year",
        }
    }
}

/// Two-term linear DMM accuracy specification `±(ppm of reading + ppm of range)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SiglentSdm3065xAccuracyTerm {
    pub ppm_reading: f64,
    pub ppm_range: f64,
}

impl SiglentSdm3065xAccuracyTerm {
    /// Constructs an accuracy term directly from datasheet percentages (`% rdg`, `% rng`).
    pub const fn from_pct(pct_reading: f64, pct_range: f64) -> Self {
        Self {
            ppm_reading: pct_reading * 10_000.0,
            ppm_range: pct_range * 10_000.0,
        }
    }

    pub fn uncertainty_abs(self, reading: f64, range: f64) -> f64 {
        (self.ppm_reading * reading.abs() + self.ppm_range * range) / 1e6
    }

    pub fn uncertainty_ppm(self, reading: f64, range: f64) -> Option<f64> {
        if !reading.is_finite() || !range.is_finite() || range <= 0.0 || reading == 0.0 {
            return None;
        }
        Some(self.ppm_reading + (self.ppm_range * range) / reading.abs())
    }
}

/// Accuracy terms across all three published calibration windows (`24h`, `90d`, `1y`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SiglentSdm3065xWindowSpecs {
    pub hours_24: SiglentSdm3065xAccuracyTerm,
    pub days_90: SiglentSdm3065xAccuracyTerm,
    pub year_1: SiglentSdm3065xAccuracyTerm,
}

impl SiglentSdm3065xWindowSpecs {
    pub const fn for_window(self, window: SiglentSdm3065xCalWindow) -> SiglentSdm3065xAccuracyTerm {
        match window {
            SiglentSdm3065xCalWindow::Hours24 => self.hours_24,
            SiglentSdm3065xCalWindow::Days90 => self.days_90,
            SiglentSdm3065xCalWindow::Year1 => self.year_1,
        }
    }
}

/// Range specification entry for DC and Resistance functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SiglentSdm3065xDcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub specs: SiglentSdm3065xWindowSpecs,
}

/// Frequency band specification entry for AC functions (`min_hz..=max_hz`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SiglentSdm3065xFreqBandSpec {
    pub min_hz: f64,
    pub max_hz: f64,
    pub specs: SiglentSdm3065xWindowSpecs,
}

/// Range + frequency-band specification entry for AC functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SiglentSdm3065xAcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub bands: &'static [SiglentSdm3065xFreqBandSpec],
}

/// Computed uncertainty result for a Siglent SDM3065X measurement point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SiglentSdm3065xUncertainty {
    pub function: SiglentSdm3065xFunction,
    pub range: f64,
    pub range_label: String,
    pub window: SiglentSdm3065xCalWindow,
    pub term: SiglentSdm3065xAccuracyTerm,
    pub uncertainty_abs: f64,
    pub uncertainty_ppm: Option<f64>,
}

/// Published SDM3065X DC Voltage accuracy (`±(% rdg + % rng)`).
pub const SDM3065X_DCV_SPECS: [SiglentSdm3065xDcRangeSpec; 5] = [
    SiglentSdm3065xDcRangeSpec {
        range: 0.2,
        label: "200 mV",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0020, 0.0015),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0030, 0.0020),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0040, 0.0023),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 2.0,
        label: "2 V",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0015, 0.0004),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0020, 0.0004),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0035, 0.0006),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 20.0,
        label: "20 V",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0020, 0.0003),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0030, 0.0004),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0040, 0.0004),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 200.0,
        label: "200 V",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0020, 0.0005),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0040, 0.0004),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0050, 0.0005),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0020, 0.0005),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0040, 0.0008),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0055, 0.0008),
        },
    },
];

/// Published SDM3065X DC Current accuracy (`±(% rdg + % rng)`).
pub const SDM3065X_DCI_SPECS: [SiglentSdm3065xDcRangeSpec; 6] = [
    SiglentSdm3065xDcRangeSpec {
        range: 200e-6,
        label: "200 µA",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.009, 0.010),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.040, 0.005),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.050, 0.005),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 2e-3,
        label: "2 mA",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.007, 0.001),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.030, 0.001),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.050, 0.002),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 20e-3,
        label: "20 mA",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.006, 0.008),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.030, 0.005),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.050, 0.005),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 200e-3,
        label: "200 mA",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.009, 0.001),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.030, 0.001),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.050, 0.002),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 2.0,
        label: "2 A",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.045, 0.015),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.080, 0.005),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.100, 0.012),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 10.0,
        label: "10 A",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.090, 0.002),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.120, 0.005),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.150, 0.005),
        },
    },
];

/// Published SDM3065X Resistance accuracy (4W or 2W with REL, `±(% rdg + % rng)`).
pub const SDM3065X_OHM_SPECS: [SiglentSdm3065xDcRangeSpec; 7] = [
    SiglentSdm3065xDcRangeSpec {
        range: 200.0,
        label: "200 Ω",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0030, 0.0031),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0080, 0.0050),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0100, 0.0040),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 2e3,
        label: "2 kΩ",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0020, 0.0005),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0080, 0.0010),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0100, 0.0010),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 20e3,
        label: "20 kΩ",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0020, 0.0005),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0080, 0.0010),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0100, 0.0010),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 200e3,
        label: "200 kΩ",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0020, 0.0005),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0080, 0.0010),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0100, 0.0010),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 2e6,
        label: "2 MΩ",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0030, 0.0010),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0100, 0.0010),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0200, 0.0010),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 10e6,
        label: "10 MΩ",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.0100, 0.0010),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.0200, 0.0010),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.0400, 0.0010),
        },
    },
    SiglentSdm3065xDcRangeSpec {
        range: 100e6,
        label: "100 MΩ",
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.8000, 0.0100),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.8000, 0.0100),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.8000, 0.0100),
        },
    },
];

/// AC Voltage frequency bands (200 mV range).
const ACV_200MV_BANDS: [SiglentSdm3065xFreqBandSpec; 5] = [
    SiglentSdm3065xFreqBandSpec {
        min_hz: 3.0,
        max_hz: 5.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.03),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 5.0,
        max_hz: 10.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.03),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 10.0,
        max_hz: 20_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.04, 0.03),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.05, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.06, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 20_000.0,
        max_hz: 50_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.10, 0.05),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.11, 0.05),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.12, 0.05),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 50_000.0,
        max_hz: 300_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
        },
    },
];

/// AC Voltage frequency bands (2 V range).
const ACV_2V_BANDS: [SiglentSdm3065xFreqBandSpec; 5] = [
    SiglentSdm3065xFreqBandSpec {
        min_hz: 3.0,
        max_hz: 5.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.02),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.03),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.03),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 5.0,
        max_hz: 10.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.02),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.03),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.03),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 10.0,
        max_hz: 20_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.04, 0.02),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.05, 0.03),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.06, 0.03),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 20_000.0,
        max_hz: 50_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.10, 0.05),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.11, 0.05),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.12, 0.05),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 50_000.0,
        max_hz: 300_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
        },
    },
];

/// AC Voltage frequency bands (20 V & 200 V ranges).
const ACV_20V_200V_BANDS: [SiglentSdm3065xFreqBandSpec; 5] = [
    SiglentSdm3065xFreqBandSpec {
        min_hz: 3.0,
        max_hz: 5.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.04),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 5.0,
        max_hz: 10.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.04),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 10.0,
        max_hz: 20_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.04, 0.04),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.07, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.08, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 20_000.0,
        max_hz: 50_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.10, 0.05),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.11, 0.05),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.12, 0.05),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 50_000.0,
        max_hz: 300_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.60, 0.08),
        },
    },
];

/// AC Voltage frequency bands (750 V range).
const ACV_750V_BANDS: [SiglentSdm3065xFreqBandSpec; 4] = [
    SiglentSdm3065xFreqBandSpec {
        min_hz: 3.0,
        max_hz: 5.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.04),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(1.00, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 5.0,
        max_hz: 10.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.04),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.35, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 10.0,
        max_hz: 20_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.06, 0.04),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.07, 0.04),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.08, 0.04),
        },
    },
    SiglentSdm3065xFreqBandSpec {
        min_hz: 20_000.0,
        max_hz: 100_000.0,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: SiglentSdm3065xAccuracyTerm::from_pct(0.15, 0.08),
            days_90: SiglentSdm3065xAccuracyTerm::from_pct(0.15, 0.08),
            year_1: SiglentSdm3065xAccuracyTerm::from_pct(0.15, 0.08),
        },
    },
];

pub const SDM3065X_ACV_SPECS: [SiglentSdm3065xAcRangeSpec; 5] = [
    SiglentSdm3065xAcRangeSpec {
        range: 0.2,
        label: "200 mV",
        bands: &ACV_200MV_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 2.0,
        label: "2 V",
        bands: &ACV_2V_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 20.0,
        label: "20 V",
        bands: &ACV_20V_200V_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 200.0,
        label: "200 V",
        bands: &ACV_20V_200V_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 750.0,
        label: "750 V",
        bands: &ACV_750V_BANDS,
    },
];

/// Helper to build uniform 3-window AC current bands.
const fn aci_band(
    min_hz: f64,
    max_hz: f64,
    pct_rdg: f64,
    pct_rng: f64,
) -> SiglentSdm3065xFreqBandSpec {
    let t = SiglentSdm3065xAccuracyTerm::from_pct(pct_rdg, pct_rng);
    SiglentSdm3065xFreqBandSpec {
        min_hz,
        max_hz,
        specs: SiglentSdm3065xWindowSpecs {
            hours_24: t,
            days_90: t,
            year_1: t,
        },
    }
}

const ACI_200UA_BANDS: [SiglentSdm3065xFreqBandSpec; 3] = [
    aci_band(3.0, 10.0, 1.00, 0.06),
    aci_band(10.0, 5_000.0, 0.15, 0.06),
    aci_band(5_000.0, 10_000.0, 0.40, 0.08),
];
const ACI_2MA_BANDS: [SiglentSdm3065xFreqBandSpec; 3] = [
    aci_band(3.0, 10.0, 1.00, 0.04),
    aci_band(10.0, 5_000.0, 0.12, 0.04),
    aci_band(5_000.0, 10_000.0, 0.40, 0.06),
];
const ACI_20MA_BANDS: [SiglentSdm3065xFreqBandSpec; 3] = [
    aci_band(3.0, 10.0, 1.00, 0.06),
    aci_band(10.0, 5_000.0, 0.15, 0.06),
    aci_band(5_000.0, 10_000.0, 0.40, 0.08),
];
const ACI_200MA_BANDS: [SiglentSdm3065xFreqBandSpec; 3] = [
    aci_band(3.0, 10.0, 1.00, 0.04),
    aci_band(10.0, 5_000.0, 0.10, 0.04),
    aci_band(5_000.0, 10_000.0, 0.35, 0.06),
];
const ACI_2A_BANDS: [SiglentSdm3065xFreqBandSpec; 3] = [
    aci_band(3.0, 10.0, 1.00, 0.02),
    aci_band(10.0, 5_000.0, 0.25, 0.01),
    aci_band(5_000.0, 10_000.0, 0.50, 0.04),
];
const ACI_10A_BANDS: [SiglentSdm3065xFreqBandSpec; 3] = [
    aci_band(3.0, 10.0, 1.00, 0.04),
    aci_band(10.0, 5_000.0, 0.30, 0.02),
    aci_band(5_000.0, 10_000.0, 0.60, 0.05),
];

pub const SDM3065X_ACI_SPECS: [SiglentSdm3065xAcRangeSpec; 6] = [
    SiglentSdm3065xAcRangeSpec {
        range: 200e-6,
        label: "200 µA",
        bands: &ACI_200UA_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 2e-3,
        label: "2 mA",
        bands: &ACI_2MA_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 20e-3,
        label: "20 mA",
        bands: &ACI_20MA_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 200e-3,
        label: "200 mA",
        bands: &ACI_200MA_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 2.0,
        label: "2 A",
        bands: &ACI_2A_BANDS,
    },
    SiglentSdm3065xAcRangeSpec {
        range: 10.0,
        label: "10 A",
        bands: &ACI_10A_BANDS,
    },
];

fn lookup_dc_range_spec(
    table: &[SiglentSdm3065xDcRangeSpec],
    range: f64,
) -> Option<&SiglentSdm3065xDcRangeSpec> {
    table
        .iter()
        .find(|row| (row.range - range).abs() <= row.range * 1e-3)
        .or_else(|| table.iter().find(|row| range <= row.range * 1.000_001))
}

fn lookup_ac_range_spec(
    table: &[SiglentSdm3065xAcRangeSpec],
    range: f64,
    freq_hz: f64,
) -> Option<(&SiglentSdm3065xAcRangeSpec, &SiglentSdm3065xFreqBandSpec)> {
    let row = table
        .iter()
        .find(|r| (r.range - range).abs() <= r.range * 1e-3)
        .or_else(|| table.iter().find(|r| range <= r.range * 1.000_001))?;
    let band = row
        .bands
        .iter()
        .find(|b| freq_hz >= b.min_hz && freq_hz <= b.max_hz)?;
    Some((row, band))
}

/// Computes the published Siglent SDM3065X measurement uncertainty for a given function,
/// reading magnitude, optional AC frequency, calibration window, and optional explicit range.
pub fn sdm3065x_uncertainty_for_value(
    func: SiglentSdm3065xFunction,
    reading: f64,
    freq_hz: Option<f64>,
    window: SiglentSdm3065xCalWindow,
    explicit_range: Option<f64>,
) -> Result<SiglentSdm3065xUncertainty, SiglentSdm3065xError> {
    validate_input_limits(func, reading)?;
    let chosen_range = match explicit_range {
        Some(r) if r.is_finite() && r > 0.0 => covering_sdm3065x_range(func, r),
        _ => covering_sdm3065x_range(func, reading),
    };

    match func {
        SiglentSdm3065xFunction::DcVolts => {
            let row = lookup_dc_range_spec(&SDM3065X_DCV_SPECS, chosen_range).ok_or_else(|| {
                SiglentSdm3065xError::InvalidParameter(format!(
                    "No SDM3065X DCV spec for range {chosen_range}"
                ))
            })?;
            let term = row.specs.for_window(window);
            Ok(SiglentSdm3065xUncertainty {
                function: func,
                range: row.range,
                range_label: row.label.to_string(),
                window,
                term,
                uncertainty_abs: term.uncertainty_abs(reading, row.range),
                uncertainty_ppm: term.uncertainty_ppm(reading, row.range),
            })
        }
        SiglentSdm3065xFunction::DcCurrent => {
            let row = lookup_dc_range_spec(&SDM3065X_DCI_SPECS, chosen_range).ok_or_else(|| {
                SiglentSdm3065xError::InvalidParameter(format!(
                    "No SDM3065X DCI spec for range {chosen_range}"
                ))
            })?;
            let term = row.specs.for_window(window);
            Ok(SiglentSdm3065xUncertainty {
                function: func,
                range: row.range,
                range_label: row.label.to_string(),
                window,
                term,
                uncertainty_abs: term.uncertainty_abs(reading, row.range),
                uncertainty_ppm: term.uncertainty_ppm(reading, row.range),
            })
        }
        SiglentSdm3065xFunction::Resistance2W | SiglentSdm3065xFunction::Resistance4W => {
            let row = lookup_dc_range_spec(&SDM3065X_OHM_SPECS, chosen_range).ok_or_else(|| {
                SiglentSdm3065xError::InvalidParameter(format!(
                    "No SDM3065X Resistance spec for range {chosen_range}"
                ))
            })?;
            let term = row.specs.for_window(window);
            Ok(SiglentSdm3065xUncertainty {
                function: func,
                range: row.range,
                range_label: row.label.to_string(),
                window,
                term,
                uncertainty_abs: term.uncertainty_abs(reading, row.range),
                uncertainty_ppm: term.uncertainty_ppm(reading, row.range),
            })
        }
        SiglentSdm3065xFunction::AcVolts => {
            let hz = freq_hz.unwrap_or(1000.0);
            let (row, band) = lookup_ac_range_spec(&SDM3065X_ACV_SPECS, chosen_range, hz)
                .ok_or_else(|| {
                    SiglentSdm3065xError::InvalidParameter(format!(
                        "No SDM3065X ACV spec for range {chosen_range} V at {hz} Hz"
                    ))
                })?;
            let term = band.specs.for_window(window);
            Ok(SiglentSdm3065xUncertainty {
                function: func,
                range: row.range,
                range_label: row.label.to_string(),
                window,
                term,
                uncertainty_abs: term.uncertainty_abs(reading, row.range),
                uncertainty_ppm: term.uncertainty_ppm(reading, row.range),
            })
        }
        SiglentSdm3065xFunction::AcCurrent => {
            let hz = freq_hz.unwrap_or(1000.0);
            let (row, band) = lookup_ac_range_spec(&SDM3065X_ACI_SPECS, chosen_range, hz)
                .ok_or_else(|| {
                    SiglentSdm3065xError::InvalidParameter(format!(
                        "No SDM3065X ACI spec for range {chosen_range} A at {hz} Hz"
                    ))
                })?;
            let term = band.specs.for_window(window);
            Ok(SiglentSdm3065xUncertainty {
                function: func,
                range: row.range,
                range_label: row.label.to_string(),
                window,
                term,
                uncertainty_abs: term.uncertainty_abs(reading, row.range),
                uncertainty_ppm: term.uncertainty_ppm(reading, row.range),
            })
        }
        _ => Err(SiglentSdm3065xError::InvalidParameter(format!(
            "Accuracy table lookup not defined for {:?}",
            func
        ))),
    }
}
