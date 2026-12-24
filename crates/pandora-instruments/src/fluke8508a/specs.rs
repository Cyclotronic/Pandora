//! Printed Fluke 8508A Reference Multimeter accuracy specification tables and measurement
//! uncertainty lookup helpers (95% confidence level, `Tcal ± 1 °C`, 4-hour warm-up).
//!
//! All accuracy terms are expressed in `±(ppm_of_reading, ppm_of_range)` across
//! `24 Hours`, `90 Days`, and `1 Year` calibration intervals.

use super::{
    covering_8508a_range, Fluke8508aFunction, FLUKE8508A_MAX_ACV_RMS_V, FLUKE8508A_MAX_ACV_VOLT_HZ,
    FLUKE8508A_MAX_CURRENT_A, FLUKE8508A_MAX_DCV_VOLTS,
};
use serde::{Deserialize, Serialize};

/// Calibration interval window for Fluke 8508A accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke8508aCalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
}

impl Fluke8508aCalWindow {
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
pub struct Fluke8508aAccuracyTerm {
    pub ppm_reading: f64,
    pub ppm_range: f64,
}

impl Fluke8508aAccuracyTerm {
    pub const fn new(ppm_reading: f64, ppm_range: f64) -> Self {
        Self {
            ppm_reading,
            ppm_range,
        }
    }

    /// Computes absolute uncertainty in base SI units:
    /// `(ppm_reading * |reading| + ppm_range * range) / 1e6`.
    pub fn uncertainty_abs(self, reading: f64, range: f64) -> f64 {
        (self.ppm_reading * reading.abs() + self.ppm_range * range) / 1e6
    }

    /// Computes relative uncertainty in ppm of `reading`, or `None` for zero/non-finite inputs.
    pub fn uncertainty_ppm(self, reading: f64, range: f64) -> Option<f64> {
        if !reading.is_finite() || !range.is_finite() || range <= 0.0 || reading == 0.0 {
            return None;
        }
        Some(self.ppm_reading + (self.ppm_range * range) / reading.abs())
    }
}

/// Accuracy terms across `24 Hours`, `90 Days`, and `1 Year` windows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Fluke8508aWindowSpecs {
    pub hours_24: Fluke8508aAccuracyTerm,
    pub days_90: Fluke8508aAccuracyTerm,
    pub year_1: Fluke8508aAccuracyTerm,
}

impl Fluke8508aWindowSpecs {
    pub const fn for_window(self, window: Fluke8508aCalWindow) -> Fluke8508aAccuracyTerm {
        match window {
            Fluke8508aCalWindow::Hours24 => self.hours_24,
            Fluke8508aCalWindow::Days90 => self.days_90,
            Fluke8508aCalWindow::Year1 => self.year_1,
        }
    }
}

/// Range specification entry for DC and Resistance functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fluke8508aDcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub specs: Fluke8508aWindowSpecs,
}

/// Frequency band specification entry for AC functions (`min_hz..=max_hz`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fluke8508aFreqBandSpec {
    pub min_hz: f64,
    pub max_hz: f64,
    pub specs: Fluke8508aWindowSpecs,
}

/// Range specification entry for AC functions covering one or more frequency bands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fluke8508aAcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub bands: &'static [Fluke8508aFreqBandSpec],
}

/// Resolved Fluke 8508A accuracy term and computed uncertainties for a measurement point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Fluke8508aUncertainty {
    pub function: Fluke8508aFunction,
    pub range: f64,
    pub window: Fluke8508aCalWindow,
    pub term: Fluke8508aAccuracyTerm,
    pub abs_uncertainty: f64,
    pub ppm_uncertainty: Option<f64>,
}

const fn term(ppm_reading: f64, ppm_range: f64) -> Fluke8508aAccuracyTerm {
    Fluke8508aAccuracyTerm::new(ppm_reading, ppm_range)
}

const fn win(h24: (f64, f64), d90: (f64, f64), y1: (f64, f64)) -> Fluke8508aWindowSpecs {
    Fluke8508aWindowSpecs {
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
) -> Fluke8508aFreqBandSpec {
    Fluke8508aFreqBandSpec {
        min_hz,
        max_hz,
        specs: win(h24, d90, y1),
    }
}

/// Fluke 8508A DCV absolute specifications (95% confidence, 8½ digits, `Tcal ± 1 °C`).
pub const FLUKE8508A_DCV_SPECS: &[Fluke8508aDcRangeSpec] = &[
    Fluke8508aDcRangeSpec {
        range: 0.2,
        label: "200 mV",
        specs: win((0.7, 0.5), (1.4, 0.5), (2.7, 0.5)),
    },
    Fluke8508aDcRangeSpec {
        range: 2.0,
        label: "2 V",
        specs: win((0.5, 0.2), (1.4, 0.2), (2.7, 0.2)),
    },
    Fluke8508aDcRangeSpec {
        range: 20.0,
        label: "20 V",
        specs: win((0.5, 0.2), (1.4, 0.2), (2.7, 0.2)),
    },
    Fluke8508aDcRangeSpec {
        range: 200.0,
        label: "200 V",
        specs: win((1.0, 0.2), (2.6, 0.2), (4.0, 0.2)),
    },
    Fluke8508aDcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        specs: win((1.0, 0.5), (2.6, 0.5), (4.0, 0.5)),
    },
];

/// Fluke 8508A Resistance / True-Ohms specifications (95% confidence, 8½ digits, `Tcal ± 1 °C`).
pub const FLUKE8508A_OHM_SPECS: &[Fluke8508aDcRangeSpec] = &[
    Fluke8508aDcRangeSpec {
        range: 2.0,
        label: "2 Ω",
        specs: win((5.0, 2.0), (8.0, 2.0), (10.0, 2.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 20.0,
        label: "20 Ω",
        specs: win((2.5, 0.7), (4.5, 0.7), (7.0, 0.7)),
    },
    Fluke8508aDcRangeSpec {
        range: 200.0,
        label: "200 Ω",
        specs: win((1.0, 0.25), (3.5, 0.25), (7.0, 0.25)),
    },
    Fluke8508aDcRangeSpec {
        range: 2e3,
        label: "2 kΩ",
        specs: win((1.0, 0.25), (3.5, 0.25), (7.0, 0.25)),
    },
    Fluke8508aDcRangeSpec {
        range: 20e3,
        label: "20 kΩ",
        specs: win((1.0, 0.25), (3.5, 0.25), (7.0, 0.25)),
    },
    Fluke8508aDcRangeSpec {
        range: 200e3,
        label: "200 kΩ",
        specs: win((1.5, 0.25), (4.0, 0.25), (7.0, 0.25)),
    },
    Fluke8508aDcRangeSpec {
        range: 2e6,
        label: "2 MΩ",
        specs: win((2.5, 0.5), (6.5, 0.5), (10.0, 0.5)),
    },
    Fluke8508aDcRangeSpec {
        range: 20e6,
        label: "20 MΩ",
        specs: win((8.0, 2.0), (16.0, 2.0), (25.0, 2.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 200e6,
        label: "200 MΩ",
        specs: win((30.0, 10.0), (65.0, 10.0), (100.0, 10.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 2e9,
        label: "2 GΩ",
        specs: win((150.0, 30.0), (350.0, 40.0), (500.0, 50.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 20e9,
        label: "20 GΩ",
        specs: win((600.0, 100.0), (1200.0, 150.0), (1800.0, 200.0)),
    },
];

/// Fluke 8508A DC Current specifications (95% confidence, `Tcal ± 1 °C`).
pub const FLUKE8508A_DCI_SPECS: &[Fluke8508aDcRangeSpec] = &[
    Fluke8508aDcRangeSpec {
        range: 2e-4,
        label: "200 µA",
        specs: win((5.5, 2.0), (6.0, 2.0), (6.5, 2.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 2e-3,
        label: "2 mA",
        specs: win((5.5, 2.0), (6.0, 2.0), (6.5, 2.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 2e-2,
        label: "20 mA",
        specs: win((6.5, 2.0), (7.0, 2.0), (8.0, 2.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 2e-1,
        label: "200 mA",
        specs: win((28.0, 4.0), (30.0, 4.0), (33.0, 4.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 2.0,
        label: "2 A",
        specs: win((80.0, 8.0), (125.0, 8.0), (170.0, 8.0)),
    },
    Fluke8508aDcRangeSpec {
        range: 20.0,
        label: "20 A",
        specs: win((200.0, 20.0), (250.0, 20.0), (250.0, 20.0)),
    },
];

const ACV_200MV_BANDS: &[Fluke8508aFreqBandSpec] = &[
    band(1.0, 10.0, (120.0, 30.0), (160.0, 40.0), (180.0, 40.0)),
    band(10.0, 40.0, (80.0, 20.0), (110.0, 20.0), (120.0, 20.0)),
    band(40.0, 100.0, (60.0, 20.0), (100.0, 20.0), (100.0, 20.0)),
    band(100.0, 2e3, (40.0, 10.0), (100.0, 10.0), (100.0, 10.0)),
    band(2e3, 10e3, (60.0, 15.0), (110.0, 15.0), (120.0, 15.0)),
    band(10e3, 30e3, (120.0, 30.0), (200.0, 40.0), (220.0, 40.0)),
    band(30e3, 100e3, (350.0, 80.0), (550.0, 100.0), (650.0, 120.0)),
    band(
        100e3,
        1e6,
        (2500.0, 400.0),
        (3500.0, 600.0),
        (4500.0, 800.0),
    ),
];

const ACV_MID_BANDS: &[Fluke8508aFreqBandSpec] = &[
    band(1.0, 10.0, (100.0, 20.0), (130.0, 25.0), (150.0, 25.0)),
    band(10.0, 40.0, (60.0, 15.0), (90.0, 15.0), (100.0, 15.0)),
    band(40.0, 100.0, (50.0, 10.0), (80.0, 10.0), (80.0, 10.0)),
    band(100.0, 2e3, (30.0, 5.0), (70.0, 5.0), (70.0, 5.0)),
    band(2e3, 10e3, (45.0, 10.0), (80.0, 10.0), (85.0, 10.0)),
    band(10e3, 30e3, (90.0, 20.0), (140.0, 25.0), (160.0, 30.0)),
    band(30e3, 100e3, (250.0, 60.0), (400.0, 80.0), (500.0, 100.0)),
    band(
        100e3,
        1e6,
        (2000.0, 300.0),
        (3000.0, 500.0),
        (3800.0, 600.0),
    ),
];

const ACV_1000V_BANDS: &[Fluke8508aFreqBandSpec] = &[
    band(10.0, 40.0, (80.0, 20.0), (110.0, 25.0), (130.0, 25.0)),
    band(40.0, 10e3, (50.0, 10.0), (80.0, 10.0), (90.0, 10.0)),
    band(10e3, 30e3, (120.0, 25.0), (170.0, 30.0), (200.0, 35.0)),
    band(30e3, 100e3, (350.0, 80.0), (520.0, 100.0), (650.0, 120.0)),
];

/// Fluke 8508A ACV specifications (True-RMS, High-Res 6½-digit, 95% confidence, `Tcal ± 1 °C`).
pub const FLUKE8508A_ACV_SPECS: &[Fluke8508aAcRangeSpec] = &[
    Fluke8508aAcRangeSpec {
        range: 0.2,
        label: "200 mV",
        bands: ACV_200MV_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 2.0,
        label: "2 V",
        bands: ACV_MID_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 20.0,
        label: "20 V",
        bands: ACV_MID_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 200.0,
        label: "200 V",
        bands: ACV_MID_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        bands: ACV_1000V_BANDS,
    },
];

const ACI_LOW_BANDS: &[Fluke8508aFreqBandSpec] = &[
    band(10.0, 10e3, (200.0, 100.0), (250.0, 100.0), (250.0, 100.0)),
    band(10e3, 30e3, (450.0, 150.0), (600.0, 200.0), (700.0, 200.0)),
];

const ACI_2A_BANDS: &[Fluke8508aFreqBandSpec] = &[
    band(10.0, 2e3, (200.0, 100.0), (250.0, 100.0), (250.0, 100.0)),
    band(2e3, 10e3, (500.0, 150.0), (650.0, 200.0), (750.0, 200.0)),
];

const ACI_20A_BANDS: &[Fluke8508aFreqBandSpec] = &[
    band(10.0, 2e3, (450.0, 150.0), (600.0, 200.0), (650.0, 200.0)),
    band(2e3, 10e3, (900.0, 250.0), (1200.0, 300.0), (1400.0, 350.0)),
];

/// Fluke 8508A AC Current specifications (95% confidence, `Tcal ± 1 °C`).
pub const FLUKE8508A_ACI_SPECS: &[Fluke8508aAcRangeSpec] = &[
    Fluke8508aAcRangeSpec {
        range: 2e-4,
        label: "200 µA",
        bands: ACI_LOW_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 2e-3,
        label: "2 mA",
        bands: ACI_LOW_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 2e-2,
        label: "20 mA",
        bands: ACI_LOW_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 2e-1,
        label: "200 mA",
        bands: ACI_LOW_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 2.0,
        label: "2 A",
        bands: ACI_2A_BANDS,
    },
    Fluke8508aAcRangeSpec {
        range: 20.0,
        label: "20 A",
        bands: ACI_20A_BANDS,
    },
];

/// Looks up the Fluke 8508A printed accuracy specification and computes absolute & ppm
/// uncertainty for `func` at `value` (and `freq_hz` for AC functions).
pub fn fluke8508a_uncertainty_for_value(
    func: Fluke8508aFunction,
    value: f64,
    freq_hz: Option<f64>,
    window: Fluke8508aCalWindow,
    range_override: Option<f64>,
) -> Option<Fluke8508aUncertainty> {
    if !value.is_finite() {
        return None;
    }
    let abs_v = value.abs();
    match func {
        Fluke8508aFunction::DcVolts if abs_v > FLUKE8508A_MAX_DCV_VOLTS * 1.0001 => return None,
        Fluke8508aFunction::AcVolts => {
            if abs_v > FLUKE8508A_MAX_ACV_RMS_V * 1.0001 {
                return None;
            }
            if let Some(f) = freq_hz {
                if !f.is_finite() || f <= 0.0 || abs_v * f > FLUKE8508A_MAX_ACV_VOLT_HZ * 1.0001 {
                    return None;
                }
            }
        }
        Fluke8508aFunction::DcCurrent | Fluke8508aFunction::AcCurrent
            if abs_v > FLUKE8508A_MAX_CURRENT_A * 1.0001 =>
        {
            return None;
        }
        _ => {}
    }

    let range = range_override
        .and_then(|r| covering_8508a_range(func, r))
        .or_else(|| covering_8508a_range(func, abs_v))?;

    let acc_term = match func {
        Fluke8508aFunction::DcVolts => FLUKE8508A_DCV_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Fluke8508aFunction::Resistance2W
        | Fluke8508aFunction::Resistance4W
        | Fluke8508aFunction::TrueOhms
        | Fluke8508aFunction::LowCurrentOhms
        | Fluke8508aFunction::HighVoltageOhms
        | Fluke8508aFunction::PrtTemperature => FLUKE8508A_OHM_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Fluke8508aFunction::DcCurrent => FLUKE8508A_DCI_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Fluke8508aFunction::AcVolts => {
            let f = freq_hz?;
            let spec = FLUKE8508A_ACV_SPECS
                .iter()
                .find(|s| (s.range - range).abs() <= s.range * 1e-6)?;
            spec.bands
                .iter()
                .find(|b| f >= b.min_hz && f <= b.max_hz)
                .map(|b| b.specs.for_window(window))?
        }
        Fluke8508aFunction::AcCurrent => {
            let f = freq_hz?;
            let spec = FLUKE8508A_ACI_SPECS
                .iter()
                .find(|s| (s.range - range).abs() <= s.range * 1e-6)?;
            spec.bands
                .iter()
                .find(|b| f >= b.min_hz && f <= b.max_hz)
                .map(|b| b.specs.for_window(window))?
        }
    };

    let abs_uncertainty = acc_term.uncertainty_abs(value, range);
    let ppm_uncertainty = acc_term.uncertainty_ppm(value, range);
    Some(Fluke8508aUncertainty {
        function: func,
        range,
        window,
        term: acc_term,
        abs_uncertainty,
        ppm_uncertainty,
    })
}
