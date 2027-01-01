//! Verified Keithley Model 2002 OEM accuracy specification tables (`SPEC-2002` Rev. I)
//! and measurement uncertainty lookup helpers.
//!
//! All accuracy terms are expressed in `±(ppm_of_reading, ppm_of_range)` for the Enhanced
//! metrology configurations specified in `SPEC-2002` Rev. I:
//! - DCV Enhanced (4–10 PLC, synchronous autozero, 10-reading repeat filter `DFILT 10`, p. 2)
//! - ACV Normal Mode RMS (`90 days / 1 year / 2 years`, ±(% rdg + % rng) × 10,000, p. 5)
//! - 4W & 2W Resistance Enhanced (10 PLC, `OCOMP` on up to `200 kΩ`, `DFILT 10`, p. 7)
//! - DCI (1 PLC, `AZER` on, `DFILT 10`, p. 8)
//! - ACI (`90 days / 1 year / 2 years`, ±(% rdg + % rng) × 10,000, p. 10)

use super::{
    ranges_for_function, Keithley2002Function, KEITHLEY2002_MAX_ACV_RMS_V,
    KEITHLEY2002_MAX_CURRENT_A, KEITHLEY2002_MAX_DCV_PEAK_V,
};
use serde::{Deserialize, Serialize};

/// Maximum AC voltage × frequency product (`2 × 10^7 V·Hz`) for signals above `20 V` RMS
/// (`SPEC-2002` Rev. I pp. 4–5, 14).
pub const KEITHLEY2002_MAX_ACV_VOLT_HZ: f64 = 2.0e7;

/// AC voltage RMS measurement mode for Keithley Model 2002 accuracy lookup.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002AcvMode {
    /// Normal Mode RMS (`20 Hz..2 MHz`, Calibration Manual p. A-5).
    #[default]
    NormalRms,
    /// Low Frequency Mode RMS (`1 Hz..2 MHz`, Calibration Manual p. A-5).
    LowFrequencyRms,
}

/// Calibration interval window for Keithley Model 2002 accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002CalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
    Year2,
}

impl Keithley2002CalWindow {
    pub const ALL: [Self; 4] = [Self::Hours24, Self::Days90, Self::Year1, Self::Year2];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days90 => "90 Days",
            Self::Year1 => "1 Year",
            Self::Year2 => "2 Years",
        }
    }
}

/// Two-term linear DMM accuracy specification `±(ppm of reading + ppm of range)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Keithley2002AccuracyTerm {
    pub ppm_reading: f64,
    pub ppm_range: f64,
}

impl Keithley2002AccuracyTerm {
    pub const fn new(ppm_reading: f64, ppm_range: f64) -> Self {
        Self {
            ppm_reading,
            ppm_range,
        }
    }

    pub const fn with_range_adder(self, adder_ppm: f64) -> Self {
        Self {
            ppm_reading: self.ppm_reading,
            ppm_range: self.ppm_range + adder_ppm,
        }
    }

    /// Computes absolute measurement uncertainty in base SI units:
    /// `(ppm_reading * |reading| + ppm_range * range) / 1e6`.
    pub fn uncertainty_abs(self, reading: f64, range: f64) -> f64 {
        (self.ppm_reading * reading.abs() + self.ppm_range * range) / 1e6
    }

    /// Computes total relative uncertainty in ppm of `reading`, or `None` for zero/non-finite
    /// readings or invalid ranges.
    pub fn uncertainty_ppm(self, reading: f64, range: f64) -> Option<f64> {
        if !reading.is_finite() || !range.is_finite() || range <= 0.0 || reading == 0.0 {
            return None;
        }
        Some(self.ppm_reading + (self.ppm_range * range) / reading.abs())
    }
}

/// Accuracy terms across all four OEM calibration windows (`24h`, `90d`, `1y`, `2y`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keithley2002WindowSpecs {
    pub hours_24: Keithley2002AccuracyTerm,
    pub days_90: Keithley2002AccuracyTerm,
    pub year_1: Keithley2002AccuracyTerm,
    pub year_2: Keithley2002AccuracyTerm,
}

impl Keithley2002WindowSpecs {
    pub const fn for_window(self, window: Keithley2002CalWindow) -> Keithley2002AccuracyTerm {
        match window {
            Keithley2002CalWindow::Hours24 => self.hours_24,
            Keithley2002CalWindow::Days90 => self.days_90,
            Keithley2002CalWindow::Year1 => self.year_1,
            Keithley2002CalWindow::Year2 => self.year_2,
        }
    }

    const fn with_range_adder(self, adder_ppm: f64) -> Self {
        Self {
            hours_24: self.hours_24.with_range_adder(adder_ppm),
            days_90: self.days_90.with_range_adder(adder_ppm),
            year_1: self.year_1.with_range_adder(adder_ppm),
            year_2: self.year_2.with_range_adder(adder_ppm),
        }
    }
}

/// Range specification entry for DC and Resistance functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keithley2002DcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub specs: Keithley2002WindowSpecs,
}

/// Frequency band specification entry for AC functions (`min_hz..=max_hz`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keithley2002FreqBandSpec {
    pub min_hz: f64,
    pub max_hz: f64,
    pub term: Keithley2002AccuracyTerm,
}

/// Range specification entry for AC functions covering one or more frequency bands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keithley2002AcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub bands: &'static [Keithley2002FreqBandSpec],
}

/// Resolved accuracy term and computed absolute/relative uncertainties for a measurement point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keithley2002Uncertainty {
    pub function: Keithley2002Function,
    pub range: f64,
    pub window: Keithley2002CalWindow,
    pub term: Keithley2002AccuracyTerm,
    pub abs_uncertainty: f64,
    pub ppm_uncertainty: Option<f64>,
}

const fn term(ppm_reading: f64, ppm_range: f64) -> Keithley2002AccuracyTerm {
    Keithley2002AccuracyTerm::new(ppm_reading, ppm_range)
}

const fn win(
    h24: (f64, f64),
    d90: (f64, f64),
    y1: (f64, f64),
    y2: (f64, f64),
) -> Keithley2002WindowSpecs {
    Keithley2002WindowSpecs {
        hours_24: term(h24.0, h24.1),
        days_90: term(d90.0, d90.1),
        year_1: term(y1.0, y1.1),
        year_2: term(y2.0, y2.1),
    }
}

const fn band(
    min_hz: f64,
    max_hz: f64,
    ppm_reading: f64,
    ppm_range: f64,
) -> Keithley2002FreqBandSpec {
    Keithley2002FreqBandSpec {
        min_hz,
        max_hz,
        term: term(ppm_reading, ppm_range),
    }
}

/// Keithley 2002 DCV Enhanced accuracy specifications (4–10 PLC, `DFILT 10`, `SPEC-2002` p. 2).
pub const KEITHLEY2002_DCV_SPECS: &[Keithley2002DcRangeSpec] = &[
    Keithley2002DcRangeSpec {
        range: 0.2,
        label: "200 mV",
        specs: win((3.5, 3.0), (15.0, 8.0), (19.0, 9.0), (23.0, 10.0)),
    },
    Keithley2002DcRangeSpec {
        range: 2.0,
        label: "2 V",
        specs: win((1.2, 0.3), (6.0, 0.8), (10.0, 0.9), (14.0, 1.0)),
    },
    Keithley2002DcRangeSpec {
        range: 20.0,
        label: "20 V",
        specs: win((1.2, 0.1), (6.0, 0.15), (10.0, 0.15), (14.0, 0.15)),
    },
    Keithley2002DcRangeSpec {
        range: 200.0,
        label: "200 V",
        specs: win((5.0, 0.4), (14.0, 2.0), (22.0, 2.0), (30.0, 2.0)),
    },
    Keithley2002DcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        specs: win((5.0, 0.08), (14.0, 0.4), (22.0, 0.4), (30.0, 0.4)),
    },
];

const ACV_BANDS_02_2V: &[Keithley2002FreqBandSpec] = &[
    band(20.0, 50.0, 2500.0, 150.0),
    band(50.0, 100.0, 700.0, 150.0),
    band(100.0, 2_000.0, 200.0, 100.0),
    band(2_000.0, 10_000.0, 200.0, 100.0),
    band(10_000.0, 30_000.0, 250.0, 100.0),
    band(30_000.0, 50_000.0, 500.0, 100.0),
    band(50_000.0, 100_000.0, 3000.0, 100.0),
    band(100_000.0, 200_000.0, 7500.0, 250.0),
    band(200_000.0, 1_000_000.0, 20000.0, 1000.0),
    band(1_000_000.0, 2_000_000.0, 50000.0, 2000.0),
];

const ACV_BANDS_20V: &[Keithley2002FreqBandSpec] = &[
    band(20.0, 50.0, 2500.0, 150.0),
    band(50.0, 100.0, 700.0, 150.0),
    band(100.0, 2_000.0, 300.0, 150.0),
    band(2_000.0, 10_000.0, 400.0, 150.0),
    band(10_000.0, 30_000.0, 500.0, 150.0),
    band(30_000.0, 50_000.0, 700.0, 150.0),
    band(50_000.0, 100_000.0, 3000.0, 150.0),
    band(100_000.0, 200_000.0, 7500.0, 250.0),
    band(200_000.0, 1_000_000.0, 40000.0, 2000.0),
    band(1_000_000.0, 2_000_000.0, 70000.0, 2000.0),
];

const ACV_BANDS_200V: &[Keithley2002FreqBandSpec] = &[
    band(20.0, 50.0, 2500.0, 150.0),
    band(50.0, 100.0, 700.0, 150.0),
    band(100.0, 2_000.0, 300.0, 150.0),
    band(2_000.0, 10_000.0, 400.0, 150.0),
    band(10_000.0, 30_000.0, 500.0, 150.0),
    band(30_000.0, 50_000.0, 700.0, 150.0),
    band(50_000.0, 100_000.0, 3000.0, 150.0),
    band(100_000.0, 200_000.0, 7500.0, 250.0),
    band(200_000.0, 1_000_000.0, 40000.0, 2000.0),
];

const ACV_BANDS_750V: &[Keithley2002FreqBandSpec] = &[
    band(20.0, 50.0, 2500.0, 150.0),
    band(50.0, 100.0, 1000.0, 150.0),
    band(100.0, 2_000.0, 500.0, 150.0),
    band(2_000.0, 10_000.0, 600.0, 150.0),
    band(10_000.0, 30_000.0, 800.0, 150.0),
    band(30_000.0, 50_000.0, 1000.0, 150.0),
    band(50_000.0, 100_000.0, 5000.0, 150.0),
];

/// Keithley 2002 ACV Normal Mode RMS accuracy specifications (`90d/1y/2y`, `SPEC-2002` p. 5).
/// The 90-day OEM specification applies across `Hours24`..=`Year2`.
pub const KEITHLEY2002_ACV_SPECS: &[Keithley2002AcRangeSpec] = &[
    Keithley2002AcRangeSpec {
        range: 0.2,
        label: "200 mV",
        bands: ACV_BANDS_02_2V,
    },
    Keithley2002AcRangeSpec {
        range: 2.0,
        label: "2 V",
        bands: ACV_BANDS_02_2V,
    },
    Keithley2002AcRangeSpec {
        range: 20.0,
        label: "20 V",
        bands: ACV_BANDS_20V,
    },
    Keithley2002AcRangeSpec {
        range: 200.0,
        label: "200 V",
        bands: ACV_BANDS_200V,
    },
    Keithley2002AcRangeSpec {
        range: 750.0,
        label: "750 V",
        bands: ACV_BANDS_750V,
    },
];

const ACV_LFRMS_BANDS_200MV: &[Keithley2002FreqBandSpec] = &[
    band(1.0, 10.0, 900.0, 150.0),
    band(10.0, 50.0, 600.0, 150.0),
    band(50.0, 100.0, 350.0, 150.0),
    band(100.0, 2_000.0, 300.0, 100.0),
    band(2_000.0, 10_000.0, 200.0, 100.0),
    band(10_000.0, 30_000.0, 250.0, 100.0),
    band(30_000.0, 50_000.0, 500.0, 100.0),
    band(50_000.0, 100_000.0, 3000.0, 150.0),
    band(100_000.0, 200_000.0, 7500.0, 250.0),
    band(200_000.0, 1_000_000.0, 20000.0, 1000.0),
    band(1_000_000.0, 2_000_000.0, 50000.0, 2000.0),
];

const ACV_LFRMS_BANDS_2V: &[Keithley2002FreqBandSpec] = &[
    band(1.0, 10.0, 900.0, 150.0),
    band(10.0, 50.0, 400.0, 150.0),
    band(50.0, 100.0, 250.0, 150.0),
    band(100.0, 2_000.0, 200.0, 100.0),
    band(2_000.0, 10_000.0, 200.0, 100.0),
    band(10_000.0, 30_000.0, 250.0, 100.0),
    band(30_000.0, 50_000.0, 500.0, 100.0),
    band(50_000.0, 100_000.0, 3000.0, 150.0),
    band(100_000.0, 200_000.0, 7500.0, 250.0),
    band(200_000.0, 1_000_000.0, 20000.0, 1000.0),
    band(1_000_000.0, 2_000_000.0, 50000.0, 2000.0),
];

const ACV_LFRMS_BANDS_20V: &[Keithley2002FreqBandSpec] = &[
    band(1.0, 10.0, 1000.0, 150.0),
    band(10.0, 50.0, 600.0, 150.0),
    band(50.0, 100.0, 350.0, 150.0),
    band(100.0, 2_000.0, 300.0, 150.0),
    band(2_000.0, 10_000.0, 400.0, 150.0),
    band(10_000.0, 30_000.0, 500.0, 150.0),
    band(30_000.0, 50_000.0, 700.0, 150.0),
    band(50_000.0, 100_000.0, 3000.0, 150.0),
    band(100_000.0, 200_000.0, 7500.0, 250.0),
    band(200_000.0, 1_000_000.0, 40000.0, 2000.0),
    band(1_000_000.0, 2_000_000.0, 70000.0, 2000.0),
];

const ACV_LFRMS_BANDS_200V: &[Keithley2002FreqBandSpec] = &[
    band(1.0, 10.0, 1000.0, 150.0),
    band(10.0, 50.0, 500.0, 150.0),
    band(50.0, 100.0, 300.0, 150.0),
    band(100.0, 2_000.0, 300.0, 150.0),
    band(2_000.0, 10_000.0, 400.0, 150.0),
    band(10_000.0, 30_000.0, 500.0, 150.0),
    band(30_000.0, 50_000.0, 700.0, 150.0),
    band(50_000.0, 100_000.0, 3000.0, 150.0),
    band(100_000.0, 200_000.0, 7500.0, 250.0),
    band(200_000.0, 1_000_000.0, 40000.0, 2000.0),
];

const ACV_LFRMS_BANDS_750V: &[Keithley2002FreqBandSpec] = &[
    band(1.0, 10.0, 1300.0, 150.0),
    band(10.0, 50.0, 900.0, 150.0),
    band(50.0, 100.0, 500.0, 150.0),
    band(100.0, 2_000.0, 500.0, 150.0),
    band(2_000.0, 10_000.0, 600.0, 150.0),
    band(10_000.0, 30_000.0, 800.0, 150.0),
    band(30_000.0, 50_000.0, 1000.0, 150.0),
    band(50_000.0, 100_000.0, 5000.0, 150.0),
];

/// Keithley 2002 ACV Low Frequency Mode RMS accuracy specifications (`1 Hz..2 MHz`, `90d/1y/2y`,
/// Calibration Manual `2002-905-01` Rev. D, p. A-5).
pub const KEITHLEY2002_ACV_LFRMS_SPECS: &[Keithley2002AcRangeSpec] = &[
    Keithley2002AcRangeSpec {
        range: 0.2,
        label: "200 mV",
        bands: ACV_LFRMS_BANDS_200MV,
    },
    Keithley2002AcRangeSpec {
        range: 2.0,
        label: "2 V",
        bands: ACV_LFRMS_BANDS_2V,
    },
    Keithley2002AcRangeSpec {
        range: 20.0,
        label: "20 V",
        bands: ACV_LFRMS_BANDS_20V,
    },
    Keithley2002AcRangeSpec {
        range: 200.0,
        label: "200 V",
        bands: ACV_LFRMS_BANDS_200V,
    },
    Keithley2002AcRangeSpec {
        range: 750.0,
        label: "750 V",
        bands: ACV_LFRMS_BANDS_750V,
    },
];

const OHM_20_WIN: Keithley2002WindowSpecs = win((5.0, 4.5), (15.0, 6.0), (17.0, 6.0), (20.0, 6.0));
const OHM_200_WIN: Keithley2002WindowSpecs = win((5.0, 3.0), (15.0, 4.0), (17.0, 4.0), (20.0, 4.0));
const OHM_2K_WIN: Keithley2002WindowSpecs = win((2.5, 0.3), (7.0, 0.4), (9.0, 0.4), (11.0, 0.4));
const OHM_20K_WIN: Keithley2002WindowSpecs = win((2.5, 0.3), (7.0, 0.4), (9.0, 0.4), (11.0, 0.4));
const OHM_200K_WIN: Keithley2002WindowSpecs =
    win((5.5, 0.5), (29.0, 0.8), (35.0, 0.9), (40.0, 1.0));
const OHM_2M_WIN: Keithley2002WindowSpecs = win((12.0, 0.3), (53.0, 0.5), (65.0, 0.5), (75.0, 0.5));

/// Keithley 2002 4-Wire Resistance Enhanced accuracy specifications
/// (10 PLC, `OCOMP` on up to `200 kΩ`, `DFILT 10`, `SPEC-2002` p. 7).
pub const KEITHLEY2002_OHM4W_SPECS: &[Keithley2002DcRangeSpec] = &[
    Keithley2002DcRangeSpec {
        range: 20.0,
        label: "20 Ω",
        specs: OHM_20_WIN,
    },
    Keithley2002DcRangeSpec {
        range: 200.0,
        label: "200 Ω",
        specs: OHM_200_WIN,
    },
    Keithley2002DcRangeSpec {
        range: 2e3,
        label: "2 kΩ",
        specs: OHM_2K_WIN,
    },
    Keithley2002DcRangeSpec {
        range: 20e3,
        label: "20 kΩ",
        specs: OHM_20K_WIN,
    },
    Keithley2002DcRangeSpec {
        range: 200e3,
        label: "200 kΩ",
        specs: OHM_200K_WIN,
    },
    Keithley2002DcRangeSpec {
        range: 2e6,
        label: "2 MΩ",
        specs: OHM_2M_WIN,
    },
];

/// Keithley 2002 2-Wire Resistance Enhanced accuracy specifications (`SPEC-2002` p. 7).
/// Adds `300 ppm` on `20 Ω`, `30 ppm` on `200 Ω`, and `3 ppm` on `2 kΩ` of range over 4-wire specs.
pub const KEITHLEY2002_OHM2W_SPECS: &[Keithley2002DcRangeSpec] = &[
    Keithley2002DcRangeSpec {
        range: 20.0,
        label: "20 Ω",
        specs: OHM_20_WIN.with_range_adder(300.0),
    },
    Keithley2002DcRangeSpec {
        range: 200.0,
        label: "200 Ω",
        specs: OHM_200_WIN.with_range_adder(30.0),
    },
    Keithley2002DcRangeSpec {
        range: 2e3,
        label: "2 kΩ",
        specs: OHM_2K_WIN.with_range_adder(3.0),
    },
    Keithley2002DcRangeSpec {
        range: 20e3,
        label: "20 kΩ",
        specs: OHM_20K_WIN,
    },
    Keithley2002DcRangeSpec {
        range: 200e3,
        label: "200 kΩ",
        specs: OHM_200K_WIN,
    },
    Keithley2002DcRangeSpec {
        range: 2e6,
        label: "2 MΩ",
        specs: OHM_2M_WIN,
    },
    Keithley2002DcRangeSpec {
        range: 20e6,
        label: "20 MΩ",
        specs: win((50.0, 0.2), (175.0, 0.6), (250.0, 0.6), (300.0, 0.6)),
    },
    Keithley2002DcRangeSpec {
        range: 200e6,
        label: "200 MΩ",
        specs: win((150.0, 1.0), (500.0, 3.0), (550.0, 3.0), (600.0, 3.0)),
    },
    Keithley2002DcRangeSpec {
        range: 1e9,
        label: "1 GΩ",
        specs: win((750.0, 5.0), (2000.0, 15.0), (2050.0, 15.0), (2100.0, 15.0)),
    },
];

/// Keithley 2002 DCI accuracy specifications (1 PLC, `AZER` on, `DFILT 10`, `SPEC-2002` p. 8).
pub const KEITHLEY2002_DCI_SPECS: &[Keithley2002DcRangeSpec] = &[
    Keithley2002DcRangeSpec {
        range: 2e-4,
        label: "200 µA",
        specs: win((50.0, 6.0), (275.0, 25.0), (350.0, 25.0), (500.0, 25.0)),
    },
    Keithley2002DcRangeSpec {
        range: 2e-3,
        label: "2 mA",
        specs: win((50.0, 5.0), (275.0, 20.0), (350.0, 20.0), (500.0, 20.0)),
    },
    Keithley2002DcRangeSpec {
        range: 2e-2,
        label: "20 mA",
        specs: win((50.0, 5.0), (275.0, 20.0), (350.0, 20.0), (500.0, 20.0)),
    },
    Keithley2002DcRangeSpec {
        range: 2e-1,
        label: "200 mA",
        specs: win((75.0, 5.0), (300.0, 20.0), (375.0, 20.0), (525.0, 20.0)),
    },
    Keithley2002DcRangeSpec {
        range: 2.0,
        label: "2 A",
        specs: win((350.0, 5.0), (600.0, 20.0), (750.0, 20.0), (1000.0, 20.0)),
    },
];

const ACI_BANDS_200U: &[Keithley2002FreqBandSpec] = &[
    band(20.0, 50.0, 3500.0, 150.0),
    band(50.0, 200.0, 2000.0, 150.0),
    band(200.0, 1_000.0, 4000.0, 150.0),
    band(1_000.0, 10_000.0, 5000.0, 150.0),
];

const ACI_BANDS_2M_20M: &[Keithley2002FreqBandSpec] = &[
    band(20.0, 50.0, 3000.0, 150.0),
    band(50.0, 200.0, 1500.0, 150.0),
    band(200.0, 1_000.0, 1200.0, 150.0),
    band(1_000.0, 10_000.0, 1200.0, 150.0),
    band(10_000.0, 30_000.0, 2500.0, 150.0),
    band(30_000.0, 50_000.0, 3000.0, 150.0),
    band(50_000.0, 100_000.0, 5000.0, 150.0),
];

const ACI_BANDS_200M: &[Keithley2002FreqBandSpec] = &[
    band(20.0, 50.0, 3000.0, 150.0),
    band(50.0, 200.0, 1500.0, 150.0),
    band(200.0, 1_000.0, 1200.0, 150.0),
    band(1_000.0, 10_000.0, 1500.0, 150.0),
    band(10_000.0, 30_000.0, 5000.0, 150.0),
    band(30_000.0, 50_000.0, 10000.0, 150.0),
    band(50_000.0, 100_000.0, 30000.0, 150.0),
];

const ACI_BANDS_2A: &[Keithley2002FreqBandSpec] = &[
    band(20.0, 50.0, 3500.0, 150.0),
    band(50.0, 200.0, 2000.0, 150.0),
    band(200.0, 1_000.0, 3000.0, 150.0),
    band(1_000.0, 10_000.0, 4500.0, 150.0),
    band(10_000.0, 30_000.0, 15000.0, 150.0),
    band(30_000.0, 50_000.0, 40000.0, 150.0),
];

/// Keithley 2002 ACI accuracy specifications (`90d/1y/2y`, `SPEC-2002` p. 10).
/// The 90-day OEM specification applies across `Hours24`..=`Year2`.
pub const KEITHLEY2002_ACI_SPECS: &[Keithley2002AcRangeSpec] = &[
    Keithley2002AcRangeSpec {
        range: 2e-4,
        label: "200 µA",
        bands: ACI_BANDS_200U,
    },
    Keithley2002AcRangeSpec {
        range: 2e-3,
        label: "2 mA",
        bands: ACI_BANDS_2M_20M,
    },
    Keithley2002AcRangeSpec {
        range: 2e-2,
        label: "20 mA",
        bands: ACI_BANDS_2M_20M,
    },
    Keithley2002AcRangeSpec {
        range: 2e-1,
        label: "200 mA",
        bands: ACI_BANDS_200M,
    },
    Keithley2002AcRangeSpec {
        range: 2.0,
        label: "2 A",
        bands: ACI_BANDS_2A,
    },
];

fn matches_range(spec_range: f64, requested_range: f64) -> bool {
    requested_range.is_finite()
        && requested_range > 0.0
        && ((spec_range - requested_range).abs() / spec_range) <= 1e-9
}

fn find_dc_spec(
    table: &'static [Keithley2002DcRangeSpec],
    range: f64,
) -> Option<&'static Keithley2002DcRangeSpec> {
    table.iter().find(|s| matches_range(s.range, range))
}

fn find_ac_spec(
    table: &'static [Keithley2002AcRangeSpec],
    range: f64,
) -> Option<&'static Keithley2002AcRangeSpec> {
    table.iter().find(|s| matches_range(s.range, range))
}

fn find_freq_band(
    bands: &'static [Keithley2002FreqBandSpec],
    freq_hz: f64,
) -> Option<&'static Keithley2002FreqBandSpec> {
    if !freq_hz.is_finite() {
        return None;
    }
    bands
        .iter()
        .find(|b| freq_hz >= b.min_hz && freq_hz <= b.max_hz)
}

fn max_reading_for_range(function: Keithley2002Function, canonical_range: f64) -> f64 {
    let overrange = canonical_range * 1.05;
    match function {
        Keithley2002Function::DcVolts => {
            if canonical_range >= 1000.0 {
                KEITHLEY2002_MAX_DCV_PEAK_V
            } else {
                overrange.min(KEITHLEY2002_MAX_DCV_PEAK_V)
            }
        }
        Keithley2002Function::AcVolts => overrange.min(KEITHLEY2002_MAX_ACV_RMS_V),
        Keithley2002Function::DcCurrent | Keithley2002Function::AcCurrent => {
            overrange.min(KEITHLEY2002_MAX_CURRENT_A)
        }
        Keithley2002Function::Resistance2W | Keithley2002Function::Resistance4W => overrange,
        Keithley2002Function::Frequency | Keithley2002Function::Temperature => 0.0,
    }
}

fn is_valid_dc_freq(freq_hz: Option<f64>) -> bool {
    match freq_hz {
        None => true,
        Some(f) => f.is_finite() && f == 0.0,
    }
}

fn lookup_range_and_term(
    function: Keithley2002Function,
    range: f64,
    freq_hz: Option<f64>,
    window: Keithley2002CalWindow,
) -> Option<(f64, Keithley2002AccuracyTerm)> {
    match function {
        Keithley2002Function::DcVolts => {
            if !is_valid_dc_freq(freq_hz) {
                return None;
            }
            let s = find_dc_spec(KEITHLEY2002_DCV_SPECS, range)?;
            Some((s.range, s.specs.for_window(window)))
        }
        Keithley2002Function::DcCurrent => {
            if !is_valid_dc_freq(freq_hz) {
                return None;
            }
            let s = find_dc_spec(KEITHLEY2002_DCI_SPECS, range)?;
            Some((s.range, s.specs.for_window(window)))
        }
        Keithley2002Function::Resistance2W => {
            if !is_valid_dc_freq(freq_hz) {
                return None;
            }
            let s = find_dc_spec(KEITHLEY2002_OHM2W_SPECS, range)?;
            Some((s.range, s.specs.for_window(window)))
        }
        Keithley2002Function::Resistance4W => {
            if !is_valid_dc_freq(freq_hz) {
                return None;
            }
            let s = find_dc_spec(KEITHLEY2002_OHM4W_SPECS, range)?;
            Some((s.range, s.specs.for_window(window)))
        }
        Keithley2002Function::AcVolts => {
            let f = freq_hz?;
            let spec = find_ac_spec(KEITHLEY2002_ACV_SPECS, range)?;
            let band = find_freq_band(spec.bands, f)?;
            Some((spec.range, band.term))
        }
        Keithley2002Function::AcCurrent => {
            let f = freq_hz?;
            let spec = find_ac_spec(KEITHLEY2002_ACI_SPECS, range)?;
            let band = find_freq_band(spec.bands, f)?;
            Some((spec.range, band.term))
        }
        Keithley2002Function::Frequency | Keithley2002Function::Temperature => None,
    }
}

/// Looks up the OEM `±(ppm_reading, ppm_range)` accuracy term for an explicit canonical `range`,
/// optional `freq_hz`, and calibration `window`.
///
/// Returns `None` for unsupported functions (`Frequency`, `Temperature`), non-canonical ranges,
/// missing or out-of-band AC frequencies, or non-zero frequencies on DC/Resistance functions.
pub fn keithley2002_accuracy_term(
    function: Keithley2002Function,
    range: f64,
    freq_hz: Option<f64>,
    window: Keithley2002CalWindow,
) -> Option<Keithley2002AccuracyTerm> {
    lookup_range_and_term(function, range, freq_hz, window).map(|(_, t)| t)
}

/// Resolves the canonical Keithley 2002 range for `(function, reading)` without clamping
/// out-of-range magnitudes.
fn covering_spec_range(function: Keithley2002Function, reading: f64) -> Option<f64> {
    if !reading.is_finite() {
        return None;
    }
    let abs_v = reading.abs();
    for &(r, _) in ranges_for_function(function) {
        let max_v = max_reading_for_range(function, r);
        if abs_v <= max_v * (1.0 + 1e-12) {
            return Some(r);
        }
    }
    None
}

/// Computes the Keithley 2002 accuracy term and absolute/relative uncertainty for an explicit
/// `range`, `reading`, optional `freq_hz`, and calibration `window`.
///
/// Returns `None` if:
/// - `reading` or `range` is non-finite, or `range` is not a canonical range for `function`
/// - `reading` is negative for resistance or AC RMS functions
/// - `|reading|` exceeds the range overrange (`105%` of nominal) or hardware input ceiling
///   (`±1100 V` DCV, `750 V` ACV, `2 A` DCI/ACI)
/// - `freq_hz` is missing, unsupported, or out-of-band
/// - ACV `> 20 V` violates the `2 × 10^7 V·Hz` product limit
pub fn keithley2002_uncertainty(
    function: Keithley2002Function,
    range: f64,
    reading: f64,
    freq_hz: Option<f64>,
    window: Keithley2002CalWindow,
) -> Option<Keithley2002Uncertainty> {
    if !reading.is_finite() || !range.is_finite() || range <= 0.0 {
        return None;
    }
    if matches!(
        function,
        Keithley2002Function::AcVolts
            | Keithley2002Function::AcCurrent
            | Keithley2002Function::Resistance2W
            | Keithley2002Function::Resistance4W
    ) && reading < 0.0
    {
        return None;
    }

    let (canonical_range, term) = lookup_range_and_term(function, range, freq_hz, window)?;

    let max_reading = max_reading_for_range(function, canonical_range);
    if reading.abs() > max_reading * (1.0 + 1e-12) {
        return None;
    }

    if function == Keithley2002Function::AcVolts {
        let f = freq_hz?;
        if canonical_range > 20.0
            && reading.abs() > 20.0
            && reading.abs() * f > KEITHLEY2002_MAX_ACV_VOLT_HZ * (1.0 + 1e-12)
        {
            return None;
        }
    }

    let abs_uncertainty = term.uncertainty_abs(reading, canonical_range);
    let ppm_uncertainty = term.uncertainty_ppm(reading, canonical_range);
    Some(Keithley2002Uncertainty {
        function,
        range: canonical_range,
        window,
        term,
        abs_uncertainty,
        ppm_uncertainty,
    })
}

/// Looks up the OEM `±(ppm_reading, ppm_range)` AC voltage accuracy term for an explicit
/// `mode` (`NormalRms` or `LowFrequencyRms`), canonical `range`, `freq_hz`, and `window`.
pub fn keithley2002_acv_accuracy_term_for_mode(
    mode: Keithley2002AcvMode,
    range: f64,
    freq_hz: f64,
    _window: Keithley2002CalWindow,
) -> Option<Keithley2002AccuracyTerm> {
    let table = match mode {
        Keithley2002AcvMode::NormalRms => KEITHLEY2002_ACV_SPECS,
        Keithley2002AcvMode::LowFrequencyRms => KEITHLEY2002_ACV_LFRMS_SPECS,
    };
    let spec = find_ac_spec(table, range)?;
    let band = find_freq_band(spec.bands, freq_hz)?;
    Some(band.term)
}

/// Computes Keithley 2002 AC voltage uncertainty for an explicit RMS `mode`
/// (`NormalRms` `20 Hz..2 MHz` or `LowFrequencyRms` `1 Hz..2 MHz`), canonical `range`,
/// `reading`, `freq_hz`, and `window`.
pub fn keithley2002_acv_uncertainty_for_mode(
    mode: Keithley2002AcvMode,
    range: f64,
    reading: f64,
    freq_hz: f64,
    window: Keithley2002CalWindow,
) -> Option<Keithley2002Uncertainty> {
    if !reading.is_finite() || !range.is_finite() || range <= 0.0 || reading < 0.0 {
        return None;
    }
    let table = match mode {
        Keithley2002AcvMode::NormalRms => KEITHLEY2002_ACV_SPECS,
        Keithley2002AcvMode::LowFrequencyRms => KEITHLEY2002_ACV_LFRMS_SPECS,
    };
    let spec = find_ac_spec(table, range)?;
    let band = find_freq_band(spec.bands, freq_hz)?;
    let canonical_range = spec.range;
    let max_reading = max_reading_for_range(Keithley2002Function::AcVolts, canonical_range);
    if reading.abs() > max_reading * (1.0 + 1e-12) {
        return None;
    }
    if canonical_range > 20.0
        && reading.abs() > 20.0
        && reading.abs() * freq_hz > KEITHLEY2002_MAX_ACV_VOLT_HZ * (1.0 + 1e-12)
    {
        return None;
    }
    let abs_uncertainty = band.term.uncertainty_abs(reading, canonical_range);
    let ppm_uncertainty = band.term.uncertainty_ppm(reading, canonical_range);
    Some(Keithley2002Uncertainty {
        function: Keithley2002Function::AcVolts,
        range: canonical_range,
        window,
        term: band.term,
        abs_uncertainty,
        ppm_uncertainty,
    })
}

/// Computes Keithley 2002 uncertainty using either an explicit `fixed_range` or the smallest
/// covering canonical range for `reading`.
pub fn keithley2002_uncertainty_for_value(
    function: Keithley2002Function,
    reading: f64,
    freq_hz: Option<f64>,
    window: Keithley2002CalWindow,
    fixed_range: Option<f64>,
) -> Option<Keithley2002Uncertainty> {
    let range = match fixed_range {
        Some(r) => r,
        None => covering_spec_range(function, reading)?,
    };
    keithley2002_uncertainty(function, range, reading, freq_hz, window)
}
