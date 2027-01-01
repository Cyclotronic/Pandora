//! Verified Keithley Model 2001 (`SPEC-2001`) and Keithley Model 1801 Nanovolt Preamp
//! accuracy specification tables and measurement uncertainty lookup helpers.
//!
//! All accuracy terms are expressed in `±(ppm_of_reading, ppm_of_range)`:
//! - Base Model 2001 DCV, 4W/2W Resistance, DCI (`24 Hours`, `90 Days`, `1 Year`)
//! - Base Model 2001 ACV Normal Mode RMS & ACI (`24 Hours`, `90 Days`, `1 Year`, by frequency band)
//! - Model 1801 Nanovolt Preamp DCV (`20 µV`, `200 µV`, `2 mV`) and 4W Resistance (`2 mΩ..200 Ω`)

use super::{
    preamp_1801_ranges_for_function, ranges_for_function, Keithley2001Function,
    KEITHLEY1801_MAX_DCV_V, KEITHLEY2001_MAX_ACV_RMS_V, KEITHLEY2001_MAX_CURRENT_A,
    KEITHLEY2001_MAX_DCV_PEAK_V,
};
use serde::{Deserialize, Serialize};

/// Maximum AC voltage × frequency product (`2 × 10^7 V·Hz`) for signals above `20 V` RMS.
pub const KEITHLEY2001_MAX_ACV_VOLT_HZ: f64 = 2.0e7;

/// Calibration interval window for Keithley Model 2001 / Model 1801 accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2001CalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
}

impl Keithley2001CalWindow {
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
pub struct Keithley2001AccuracyTerm {
    pub ppm_reading: f64,
    pub ppm_range: f64,
}

impl Keithley2001AccuracyTerm {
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

/// Accuracy terms across all three OEM calibration windows (`24h`, `90d`, `1y`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keithley2001WindowSpecs {
    pub hours_24: Keithley2001AccuracyTerm,
    pub days_90: Keithley2001AccuracyTerm,
    pub year_1: Keithley2001AccuracyTerm,
}

impl Keithley2001WindowSpecs {
    pub const fn for_window(self, window: Keithley2001CalWindow) -> Keithley2001AccuracyTerm {
        match window {
            Keithley2001CalWindow::Hours24 => self.hours_24,
            Keithley2001CalWindow::Days90 => self.days_90,
            Keithley2001CalWindow::Year1 => self.year_1,
        }
    }

    const fn with_range_adder(self, adder_ppm: f64) -> Self {
        Self {
            hours_24: self.hours_24.with_range_adder(adder_ppm),
            days_90: self.days_90.with_range_adder(adder_ppm),
            year_1: self.year_1.with_range_adder(adder_ppm),
        }
    }
}

/// Range specification entry for DC and Resistance functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keithley2001DcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub specs: Keithley2001WindowSpecs,
}

/// Frequency band specification entry for AC functions (`min_hz..=max_hz`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keithley2001FreqBandSpec {
    pub min_hz: f64,
    pub max_hz: f64,
    pub specs: Keithley2001WindowSpecs,
}

/// Range specification entry for AC functions covering one or more frequency bands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keithley2001AcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub bands: &'static [Keithley2001FreqBandSpec],
}

/// Resolved accuracy term and computed absolute/relative uncertainties for a measurement point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keithley2001Uncertainty {
    pub function: Keithley2001Function,
    pub range: f64,
    pub preamp_1801: bool,
    pub window: Keithley2001CalWindow,
    pub term: Keithley2001AccuracyTerm,
    pub abs_uncertainty: f64,
    pub ppm_uncertainty: Option<f64>,
}

const fn term(ppm_reading: f64, ppm_range: f64) -> Keithley2001AccuracyTerm {
    Keithley2001AccuracyTerm::new(ppm_reading, ppm_range)
}

const fn win(h24: (f64, f64), d90: (f64, f64), y1: (f64, f64)) -> Keithley2001WindowSpecs {
    Keithley2001WindowSpecs {
        hours_24: term(h24.0, h24.1),
        days_90: term(d90.0, d90.1),
        year_1: term(y1.0, y1.1),
    }
}

const fn band(
    min_hz: f64,
    max_hz: f64,
    h24: (f64, f64),
    d90: (f64, f64),
    y1: (f64, f64),
) -> Keithley2001FreqBandSpec {
    Keithley2001FreqBandSpec {
        min_hz,
        max_hz,
        specs: win(h24, d90, y1),
    }
}

/// Keithley 2001 DCV accuracy specifications (1 PLC, AZER on, 10-reading filter, `SPEC-2001`).
pub const KEITHLEY2001_DCV_SPECS: &[Keithley2001DcRangeSpec] = &[
    Keithley2001DcRangeSpec {
        range: 0.2,
        label: "200 mV",
        specs: win((10.0, 6.0), (25.0, 6.0), (37.0, 6.0)),
    },
    Keithley2001DcRangeSpec {
        range: 2.0,
        label: "2 V",
        specs: win((7.0, 2.0), (18.0, 2.0), (25.0, 2.0)),
    },
    Keithley2001DcRangeSpec {
        range: 20.0,
        label: "20 V",
        specs: win((7.0, 4.0), (18.0, 4.0), (24.0, 4.0)),
    },
    Keithley2001DcRangeSpec {
        range: 200.0,
        label: "200 V",
        specs: win((13.0, 3.0), (27.0, 3.0), (38.0, 3.0)),
    },
    Keithley2001DcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        specs: win((17.0, 6.0), (31.0, 6.0), (41.0, 6.0)),
    },
];

/// Keithley Model 1801 Nanovolt Preamp DCV accuracy specifications (`1801` spec sheet, 15-min warmup).
pub const KEITHLEY1801_DCV_SPECS: &[Keithley2001DcRangeSpec] = &[
    Keithley2001DcRangeSpec {
        range: 20e-6,
        label: "20 µV (1801)",
        specs: win((450.0, 60.0), (450.0, 60.0), (460.0, 60.0)),
    },
    Keithley2001DcRangeSpec {
        range: 200e-6,
        label: "200 µV (1801)",
        specs: win((250.0, 20.0), (250.0, 20.0), (260.0, 20.0)),
    },
    Keithley2001DcRangeSpec {
        range: 2e-3,
        label: "2 mV (1801)",
        specs: win((250.0, 6.0), (250.0, 6.0), (260.0, 6.0)),
    },
];

/// Keithley Model 1801 Nanovolt Preamp 4-Wire Resistance accuracy specifications (`2 mΩ..200 Ω`).
pub const KEITHLEY1801_OHM4W_SPECS: &[Keithley2001DcRangeSpec] = &[
    Keithley2001DcRangeSpec {
        range: 2e-3,
        label: "2 mΩ (1801)",
        specs: win((500.0, 100.0), (500.0, 100.0), (550.0, 100.0)),
    },
    Keithley2001DcRangeSpec {
        range: 20e-3,
        label: "20 mΩ (1801)",
        specs: win((300.0, 30.0), (300.0, 30.0), (350.0, 30.0)),
    },
    Keithley2001DcRangeSpec {
        range: 200e-3,
        label: "200 mΩ (1801)",
        specs: win((300.0, 15.0), (300.0, 15.0), (350.0, 15.0)),
    },
    Keithley2001DcRangeSpec {
        range: 2.0,
        label: "2 Ω (1801)",
        specs: win((300.0, 15.0), (300.0, 15.0), (350.0, 15.0)),
    },
    Keithley2001DcRangeSpec {
        range: 20.0,
        label: "20 Ω (1801)",
        specs: win((300.0, 15.0), (300.0, 15.0), (350.0, 15.0)),
    },
    Keithley2001DcRangeSpec {
        range: 200.0,
        label: "200 Ω (1801)",
        specs: win((300.0, 15.0), (300.0, 15.0), (350.0, 15.0)),
    },
];

const ACV_BANDS_200M_200V: &[Keithley2001FreqBandSpec] = &[
    band(3.0, 10.0, (1000.0, 300.0), (1200.0, 400.0), (1500.0, 400.0)),
    band(
        10.0,
        20_000.0,
        (400.0, 200.0),
        (500.0, 300.0),
        (600.0, 300.0),
    ),
    band(
        20_000.0,
        50_000.0,
        (1000.0, 300.0),
        (1200.0, 400.0),
        (1400.0, 400.0),
    ),
    band(
        50_000.0,
        100_000.0,
        (3000.0, 500.0),
        (3500.0, 600.0),
        (4000.0, 600.0),
    ),
    band(
        100_000.0,
        300_000.0,
        (10000.0, 1500.0),
        (12000.0, 2000.0),
        (15000.0, 2000.0),
    ),
];

const ACV_BANDS_750V: &[Keithley2001FreqBandSpec] = &[
    band(
        10.0,
        20_000.0,
        (400.0, 200.0),
        (500.0, 300.0),
        (600.0, 300.0),
    ),
    band(
        20_000.0,
        50_000.0,
        (1200.0, 400.0),
        (1500.0, 500.0),
        (1800.0, 500.0),
    ),
    band(
        50_000.0,
        100_000.0,
        (4000.0, 600.0),
        (5000.0, 800.0),
        (6000.0, 800.0),
    ),
];

/// Keithley 2001 ACV Normal Mode RMS accuracy specifications (`SPEC-2001`).
pub const KEITHLEY2001_ACV_SPECS: &[Keithley2001AcRangeSpec] = &[
    Keithley2001AcRangeSpec {
        range: 0.2,
        label: "200 mV",
        bands: ACV_BANDS_200M_200V,
    },
    Keithley2001AcRangeSpec {
        range: 2.0,
        label: "2 V",
        bands: ACV_BANDS_200M_200V,
    },
    Keithley2001AcRangeSpec {
        range: 20.0,
        label: "20 V",
        bands: ACV_BANDS_200M_200V,
    },
    Keithley2001AcRangeSpec {
        range: 200.0,
        label: "200 V",
        bands: ACV_BANDS_200M_200V,
    },
    Keithley2001AcRangeSpec {
        range: 750.0,
        label: "750 V",
        bands: ACV_BANDS_750V,
    },
];

const OHM_20_WIN: Keithley2001WindowSpecs = win((29.0, 7.0), (52.0, 7.0), (72.0, 7.0));
const OHM_200_WIN: Keithley2001WindowSpecs = win((24.0, 7.0), (36.0, 7.0), (56.0, 7.0));
const OHM_2K_WIN: Keithley2001WindowSpecs = win((22.0, 4.0), (33.0, 4.0), (50.0, 4.0));
const OHM_20K_WIN: Keithley2001WindowSpecs = win((19.0, 4.0), (32.0, 4.0), (50.0, 4.0));
const OHM_200K_WIN: Keithley2001WindowSpecs = win((20.0, 4.5), (72.0, 4.5), (90.0, 4.5));
const OHM_2M_WIN: Keithley2001WindowSpecs = win((50.0, 4.5), (110.0, 4.5), (160.0, 4.5));

/// Keithley 2001 4-Wire Resistance accuracy specifications (`SPEC-2001`).
pub const KEITHLEY2001_OHM4W_SPECS: &[Keithley2001DcRangeSpec] = &[
    Keithley2001DcRangeSpec {
        range: 20.0,
        label: "20 Ω",
        specs: OHM_20_WIN,
    },
    Keithley2001DcRangeSpec {
        range: 200.0,
        label: "200 Ω",
        specs: OHM_200_WIN,
    },
    Keithley2001DcRangeSpec {
        range: 2e3,
        label: "2 kΩ",
        specs: OHM_2K_WIN,
    },
    Keithley2001DcRangeSpec {
        range: 20e3,
        label: "20 kΩ",
        specs: OHM_20K_WIN,
    },
    Keithley2001DcRangeSpec {
        range: 200e3,
        label: "200 kΩ",
        specs: OHM_200K_WIN,
    },
    Keithley2001DcRangeSpec {
        range: 2e6,
        label: "2 MΩ",
        specs: OHM_2M_WIN,
    },
];

/// Keithley 2001 2-Wire Resistance accuracy specifications (`SPEC-2001`).
pub const KEITHLEY2001_OHM2W_SPECS: &[Keithley2001DcRangeSpec] = &[
    Keithley2001DcRangeSpec {
        range: 20.0,
        label: "20 Ω",
        specs: OHM_20_WIN.with_range_adder(300.0),
    },
    Keithley2001DcRangeSpec {
        range: 200.0,
        label: "200 Ω",
        specs: OHM_200_WIN.with_range_adder(30.0),
    },
    Keithley2001DcRangeSpec {
        range: 2e3,
        label: "2 kΩ",
        specs: OHM_2K_WIN.with_range_adder(3.0),
    },
    Keithley2001DcRangeSpec {
        range: 20e3,
        label: "20 kΩ",
        specs: OHM_20K_WIN,
    },
    Keithley2001DcRangeSpec {
        range: 200e3,
        label: "200 kΩ",
        specs: OHM_200K_WIN,
    },
    Keithley2001DcRangeSpec {
        range: 2e6,
        label: "2 MΩ",
        specs: OHM_2M_WIN,
    },
    Keithley2001DcRangeSpec {
        range: 20e6,
        label: "20 MΩ",
        specs: win((160.0, 4.5), (560.0, 4.5), (900.0, 4.5)),
    },
    Keithley2001DcRangeSpec {
        range: 200e6,
        label: "200 MΩ",
        specs: win((3000.0, 100.0), (10000.0, 100.0), (20000.0, 100.0)),
    },
];

/// Keithley 2001 DCI accuracy specifications (`SPEC-2001`).
pub const KEITHLEY2001_DCI_SPECS: &[Keithley2001DcRangeSpec] = &[
    Keithley2001DcRangeSpec {
        range: 2e-4,
        label: "200 µA",
        specs: win((63.0, 25.0), (300.0, 25.0), (500.0, 25.0)),
    },
    Keithley2001DcRangeSpec {
        range: 2e-3,
        label: "2 mA",
        specs: win((64.0, 20.0), (300.0, 20.0), (400.0, 20.0)),
    },
    Keithley2001DcRangeSpec {
        range: 2e-2,
        label: "20 mA",
        specs: win((65.0, 20.0), (300.0, 20.0), (400.0, 20.0)),
    },
    Keithley2001DcRangeSpec {
        range: 2e-1,
        label: "200 mA",
        specs: win((96.0, 20.0), (500.0, 20.0), (500.0, 20.0)),
    },
    Keithley2001DcRangeSpec {
        range: 2.0,
        label: "2 A",
        specs: win((500.0, 20.0), (800.0, 20.0), (900.0, 20.0)),
    },
];

const ACI_BANDS_MID: &[Keithley2001FreqBandSpec] = &[
    band(
        10.0,
        5_000.0,
        (900.0, 400.0),
        (1000.0, 400.0),
        (1200.0, 400.0),
    ),
    band(
        5_000.0,
        20_000.0,
        (2000.0, 600.0),
        (2500.0, 600.0),
        (3000.0, 600.0),
    ),
];

const ACI_BANDS_2A: &[Keithley2001FreqBandSpec] = &[
    band(
        10.0,
        5_000.0,
        (1200.0, 500.0),
        (1500.0, 600.0),
        (1800.0, 600.0),
    ),
    band(
        5_000.0,
        20_000.0,
        (3000.0, 800.0),
        (3500.0, 800.0),
        (4000.0, 800.0),
    ),
];

/// Keithley 2001 ACI accuracy specifications (`SPEC-2001`).
pub const KEITHLEY2001_ACI_SPECS: &[Keithley2001AcRangeSpec] = &[
    Keithley2001AcRangeSpec {
        range: 2e-4,
        label: "200 µA",
        bands: ACI_BANDS_MID,
    },
    Keithley2001AcRangeSpec {
        range: 2e-3,
        label: "2 mA",
        bands: ACI_BANDS_MID,
    },
    Keithley2001AcRangeSpec {
        range: 2e-2,
        label: "20 mA",
        bands: ACI_BANDS_MID,
    },
    Keithley2001AcRangeSpec {
        range: 2e-1,
        label: "200 mA",
        bands: ACI_BANDS_MID,
    },
    Keithley2001AcRangeSpec {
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
    table: &'static [Keithley2001DcRangeSpec],
    range: f64,
) -> Option<&'static Keithley2001DcRangeSpec> {
    table.iter().find(|s| matches_range(s.range, range))
}

fn find_ac_spec(
    table: &'static [Keithley2001AcRangeSpec],
    range: f64,
) -> Option<&'static Keithley2001AcRangeSpec> {
    table.iter().find(|s| matches_range(s.range, range))
}

fn find_freq_band(
    bands: &'static [Keithley2001FreqBandSpec],
    freq_hz: f64,
) -> Option<&'static Keithley2001FreqBandSpec> {
    if !freq_hz.is_finite() {
        return None;
    }
    bands
        .iter()
        .find(|b| freq_hz >= b.min_hz && freq_hz <= b.max_hz)
}

fn max_reading_for_range(
    function: Keithley2001Function,
    canonical_range: f64,
    preamp_1801: bool,
) -> f64 {
    let overrange = canonical_range * 1.05;
    if preamp_1801 && function == Keithley2001Function::DcVolts {
        return overrange.min(KEITHLEY1801_MAX_DCV_V);
    }
    match function {
        Keithley2001Function::DcVolts => {
            if canonical_range >= 1000.0 {
                KEITHLEY2001_MAX_DCV_PEAK_V
            } else {
                overrange.min(KEITHLEY2001_MAX_DCV_PEAK_V)
            }
        }
        Keithley2001Function::AcVolts => overrange.min(KEITHLEY2001_MAX_ACV_RMS_V),
        Keithley2001Function::DcCurrent | Keithley2001Function::AcCurrent => {
            overrange.min(KEITHLEY2001_MAX_CURRENT_A)
        }
        Keithley2001Function::Resistance2W | Keithley2001Function::Resistance4W => overrange,
        Keithley2001Function::Frequency | Keithley2001Function::Temperature => 0.0,
    }
}

fn is_valid_dc_freq(freq_hz: Option<f64>) -> bool {
    match freq_hz {
        None => true,
        Some(f) => f.is_finite() && f == 0.0,
    }
}

fn lookup_range_and_term(
    function: Keithley2001Function,
    range: f64,
    freq_hz: Option<f64>,
    window: Keithley2001CalWindow,
    preamp_1801: bool,
) -> Option<(f64, Keithley2001AccuracyTerm)> {
    match function {
        Keithley2001Function::DcVolts => {
            if !is_valid_dc_freq(freq_hz) {
                return None;
            }
            let table = if preamp_1801 {
                KEITHLEY1801_DCV_SPECS
            } else {
                KEITHLEY2001_DCV_SPECS
            };
            let s = find_dc_spec(table, range)?;
            Some((s.range, s.specs.for_window(window)))
        }
        Keithley2001Function::DcCurrent => {
            if preamp_1801 || !is_valid_dc_freq(freq_hz) {
                return None;
            }
            let s = find_dc_spec(KEITHLEY2001_DCI_SPECS, range)?;
            Some((s.range, s.specs.for_window(window)))
        }
        Keithley2001Function::Resistance2W => {
            if preamp_1801 || !is_valid_dc_freq(freq_hz) {
                return None;
            }
            let s = find_dc_spec(KEITHLEY2001_OHM2W_SPECS, range)?;
            Some((s.range, s.specs.for_window(window)))
        }
        Keithley2001Function::Resistance4W => {
            if !is_valid_dc_freq(freq_hz) {
                return None;
            }
            let table = if preamp_1801 {
                KEITHLEY1801_OHM4W_SPECS
            } else {
                KEITHLEY2001_OHM4W_SPECS
            };
            let s = find_dc_spec(table, range)?;
            Some((s.range, s.specs.for_window(window)))
        }
        Keithley2001Function::AcVolts => {
            if preamp_1801 {
                return None;
            }
            let f = freq_hz?;
            let spec = find_ac_spec(KEITHLEY2001_ACV_SPECS, range)?;
            let band = find_freq_band(spec.bands, f)?;
            Some((spec.range, band.specs.for_window(window)))
        }
        Keithley2001Function::AcCurrent => {
            if preamp_1801 {
                return None;
            }
            let f = freq_hz?;
            let spec = find_ac_spec(KEITHLEY2001_ACI_SPECS, range)?;
            let band = find_freq_band(spec.bands, f)?;
            Some((spec.range, band.specs.for_window(window)))
        }
        Keithley2001Function::Frequency | Keithley2001Function::Temperature => None,
    }
}

fn covering_spec_range(
    function: Keithley2001Function,
    reading: f64,
    preamp_1801: bool,
) -> Option<f64> {
    if !reading.is_finite() {
        return None;
    }
    let abs_v = reading.abs();
    let table = if preamp_1801 {
        preamp_1801_ranges_for_function(function)
    } else {
        ranges_for_function(function)
    };
    for &(r, _) in table {
        let max_v = max_reading_for_range(function, r, preamp_1801);
        if abs_v <= max_v * (1.0 + 1e-12) {
            return Some(r);
        }
    }
    None
}

/// Computes Keithley 2001 (or Model 1801 Preamp) uncertainty for an explicit canonical `range`.
pub fn keithley2001_uncertainty(
    function: Keithley2001Function,
    range: f64,
    reading: f64,
    freq_hz: Option<f64>,
    window: Keithley2001CalWindow,
    preamp_1801: bool,
) -> Option<Keithley2001Uncertainty> {
    if !reading.is_finite() || !range.is_finite() || range <= 0.0 {
        return None;
    }
    if matches!(
        function,
        Keithley2001Function::AcVolts
            | Keithley2001Function::AcCurrent
            | Keithley2001Function::Resistance2W
            | Keithley2001Function::Resistance4W
    ) && reading < 0.0
    {
        return None;
    }

    let (canonical_range, term) =
        lookup_range_and_term(function, range, freq_hz, window, preamp_1801)?;

    let max_reading = max_reading_for_range(function, canonical_range, preamp_1801);
    if reading.abs() > max_reading * (1.0 + 1e-12) {
        return None;
    }

    if function == Keithley2001Function::AcVolts {
        let f = freq_hz?;
        if canonical_range > 20.0
            && reading.abs() > 20.0
            && reading.abs() * f > KEITHLEY2001_MAX_ACV_VOLT_HZ * (1.0 + 1e-12)
        {
            return None;
        }
    }

    let abs_uncertainty = term.uncertainty_abs(reading, canonical_range);
    let ppm_uncertainty = term.uncertainty_ppm(reading, canonical_range);
    Some(Keithley2001Uncertainty {
        function,
        range: canonical_range,
        preamp_1801,
        window,
        term,
        abs_uncertainty,
        ppm_uncertainty,
    })
}

/// Computes Keithley 2001 (or Model 1801 Preamp) uncertainty using either an explicit
/// `fixed_range` or the smallest covering canonical range for `reading`.
pub fn keithley2001_uncertainty_for_value(
    function: Keithley2001Function,
    reading: f64,
    freq_hz: Option<f64>,
    window: Keithley2001CalWindow,
    fixed_range: Option<f64>,
    preamp_1801: bool,
) -> Option<Keithley2001Uncertainty> {
    let range = match fixed_range {
        Some(r) => r,
        None => covering_spec_range(function, reading, preamp_1801)?,
    };
    keithley2001_uncertainty(function, range, reading, freq_hz, window, preamp_1801)
}
