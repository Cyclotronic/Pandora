//! Printed Datron / Wavetek Model 1281 accuracy specification tables and measurement
//! uncertainty lookup helpers (at 23 °C ± 1 °C after 4-hour warm-up and Selfcal).
//!
//! All accuracy terms are expressed in `±(ppm_of_reading, ppm_of_full_scale)` across
//! `24 Hours`, `90 Days`, and `1 Year` calibration intervals.

use super::{
    covering_1281_range, Datron1281Function, DATRON1281_MAX_ACV_RMS_V, DATRON1281_MAX_ACV_VOLT_HZ,
    DATRON1281_MAX_CURRENT_A, DATRON1281_MAX_DCV_VOLTS,
};
use serde::{Deserialize, Serialize};

/// Calibration interval window for Datron / Wavetek 1281 accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron1281CalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
}

impl Datron1281CalWindow {
    pub const ALL: [Self; 3] = [Self::Hours24, Self::Days90, Self::Year1];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days90 => "90 Days",
            Self::Year1 => "1 Year",
        }
    }
}

/// Two-term linear DMM accuracy specification `±(ppm of reading + ppm of full scale)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Datron1281AccuracyTerm {
    pub ppm_reading: f64,
    pub ppm_full_scale: f64,
}

impl Datron1281AccuracyTerm {
    pub const fn new(ppm_reading: f64, ppm_full_scale: f64) -> Self {
        Self {
            ppm_reading,
            ppm_full_scale,
        }
    }

    /// Computes absolute uncertainty in base SI units:
    /// `(ppm_reading * |reading| + ppm_full_scale * range) / 1e6`.
    pub fn uncertainty_abs(self, reading: f64, range: f64) -> f64 {
        (self.ppm_reading * reading.abs() + self.ppm_full_scale * range) / 1e6
    }

    /// Computes relative uncertainty in ppm of `reading`, or `None` for zero/non-finite inputs.
    pub fn uncertainty_ppm(self, reading: f64, range: f64) -> Option<f64> {
        if !reading.is_finite() || !range.is_finite() || range <= 0.0 || reading == 0.0 {
            return None;
        }
        Some(self.ppm_reading + (self.ppm_full_scale * range) / reading.abs())
    }
}

/// Accuracy terms across `24 Hours`, `90 Days`, and `1 Year` windows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Datron1281WindowSpecs {
    pub hours_24: Datron1281AccuracyTerm,
    pub days_90: Datron1281AccuracyTerm,
    pub year_1: Datron1281AccuracyTerm,
}

impl Datron1281WindowSpecs {
    pub const fn for_window(self, window: Datron1281CalWindow) -> Datron1281AccuracyTerm {
        match window {
            Datron1281CalWindow::Hours24 => self.hours_24,
            Datron1281CalWindow::Days90 => self.days_90,
            Datron1281CalWindow::Year1 => self.year_1,
        }
    }
}

/// Range specification entry for DC and Resistance functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron1281DcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub specs: Datron1281WindowSpecs,
}

/// Frequency band specification entry for AC functions (`min_hz..=max_hz`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron1281FreqBandSpec {
    pub min_hz: f64,
    pub max_hz: f64,
    pub specs: Datron1281WindowSpecs,
}

/// Range specification entry for AC functions covering one or more frequency bands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron1281AcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub bands: &'static [Datron1281FreqBandSpec],
}

/// Resolved Datron 1281 accuracy term and computed uncertainties for a measurement point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Datron1281Uncertainty {
    pub function: Datron1281Function,
    pub range: f64,
    pub window: Datron1281CalWindow,
    pub term: Datron1281AccuracyTerm,
    pub abs_uncertainty: f64,
    pub ppm_uncertainty: Option<f64>,
}

const fn term(ppm_reading: f64, ppm_full_scale: f64) -> Datron1281AccuracyTerm {
    Datron1281AccuracyTerm::new(ppm_reading, ppm_full_scale)
}

const fn win(h24: (f64, f64), d90: (f64, f64), y1: (f64, f64)) -> Datron1281WindowSpecs {
    Datron1281WindowSpecs {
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
) -> Datron1281FreqBandSpec {
    Datron1281FreqBandSpec {
        min_hz,
        max_hz,
        specs: win(h24, d90, y1),
    }
}

/// Datron 1281 DCV specifications (8½ digits, Selfcal, 23 °C ± 1 °C).
pub const DATRON1281_DCV_SPECS: &[Datron1281DcRangeSpec] = &[
    Datron1281DcRangeSpec {
        range: 0.1,
        label: "100 mV",
        specs: win((1.0, 0.5), (3.5, 0.5), (6.0, 0.5)),
    },
    Datron1281DcRangeSpec {
        range: 1.0,
        label: "1 V",
        specs: win((0.5, 0.2), (1.8, 0.2), (3.0, 0.2)),
    },
    Datron1281DcRangeSpec {
        range: 10.0,
        label: "10 V",
        specs: win((0.5, 0.1), (1.8, 0.1), (3.0, 0.1)),
    },
    Datron1281DcRangeSpec {
        range: 100.0,
        label: "100 V",
        specs: win((1.0, 0.2), (3.5, 0.2), (6.0, 0.2)),
    },
    Datron1281DcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        specs: win((1.0, 0.2), (3.5, 0.2), (6.0, 0.2)),
    },
];

/// Datron 1281 Resistance / True-Ohms specifications (Option 20, 8½ digits, 23 °C ± 1 °C).
pub const DATRON1281_OHM_SPECS: &[Datron1281DcRangeSpec] = &[
    Datron1281DcRangeSpec {
        range: 10.0,
        label: "10 Ω",
        specs: win((3.0, 1.0), (8.0, 1.0), (12.0, 1.0)),
    },
    Datron1281DcRangeSpec {
        range: 100.0,
        label: "100 Ω",
        specs: win((3.0, 1.0), (8.0, 1.0), (12.0, 1.0)),
    },
    Datron1281DcRangeSpec {
        range: 1e3,
        label: "1 kΩ",
        specs: win((3.0, 1.0), (8.0, 1.0), (12.0, 1.0)),
    },
    Datron1281DcRangeSpec {
        range: 10e3,
        label: "10 kΩ",
        specs: win((3.0, 1.0), (8.0, 1.0), (12.0, 1.0)),
    },
    Datron1281DcRangeSpec {
        range: 100e3,
        label: "100 kΩ",
        specs: win((5.0, 1.0), (10.0, 1.0), (15.0, 1.0)),
    },
    Datron1281DcRangeSpec {
        range: 1e6,
        label: "1 MΩ",
        specs: win((10.0, 2.0), (18.0, 2.0), (25.0, 2.0)),
    },
    Datron1281DcRangeSpec {
        range: 10e6,
        label: "10 MΩ",
        specs: win((30.0, 10.0), (75.0, 15.0), (120.0, 20.0)),
    },
    Datron1281DcRangeSpec {
        range: 100e6,
        label: "100 MΩ",
        specs: win((100.0, 20.0), (250.0, 30.0), (400.0, 45.0)),
    },
    Datron1281DcRangeSpec {
        range: 1e9,
        label: "1 GΩ",
        specs: win((500.0, 50.0), (1000.0, 75.0), (1500.0, 100.0)),
    },
];

/// Datron 1281 DC Current specifications (Options 20 & 30, 23 °C ± 1 °C).
pub const DATRON1281_DCI_SPECS: &[Datron1281DcRangeSpec] = &[
    Datron1281DcRangeSpec {
        range: 1e-4,
        label: "100 µA",
        specs: win((20.0, 2.0), (22.0, 2.0), (25.0, 2.0)),
    },
    Datron1281DcRangeSpec {
        range: 1e-3,
        label: "1 mA",
        specs: win((20.0, 2.0), (22.0, 2.0), (25.0, 2.0)),
    },
    Datron1281DcRangeSpec {
        range: 1e-2,
        label: "10 mA",
        specs: win((20.0, 2.0), (22.0, 2.0), (25.0, 2.0)),
    },
    Datron1281DcRangeSpec {
        range: 1e-1,
        label: "100 mA",
        specs: win((30.0, 5.0), (40.0, 5.0), (50.0, 5.0)),
    },
    Datron1281DcRangeSpec {
        range: 1.0,
        label: "1 A",
        specs: win((100.0, 10.0), (125.0, 10.0), (150.0, 10.0)),
    },
];

const ACV_100MV_BANDS: &[Datron1281FreqBandSpec] = &[
    band(1.0, 10.0, (150.0, 60.0), (200.0, 80.0), (250.0, 100.0)),
    band(10.0, 40.0, (100.0, 40.0), (130.0, 50.0), (160.0, 60.0)),
    band(40.0, 10e3, (60.0, 20.0), (80.0, 20.0), (100.0, 20.0)),
    band(10e3, 30e3, (120.0, 40.0), (160.0, 50.0), (200.0, 60.0)),
    band(30e3, 100e3, (350.0, 100.0), (500.0, 150.0), (700.0, 200.0)),
    band(
        100e3,
        1e6,
        (2500.0, 500.0),
        (3500.0, 750.0),
        (5000.0, 1000.0),
    ),
];

const ACV_MID_BANDS: &[Datron1281FreqBandSpec] = &[
    band(1.0, 10.0, (100.0, 40.0), (140.0, 50.0), (180.0, 60.0)),
    band(10.0, 40.0, (60.0, 20.0), (85.0, 25.0), (110.0, 30.0)),
    band(40.0, 100.0, (40.0, 15.0), (55.0, 15.0), (75.0, 15.0)),
    band(100.0, 2e3, (30.0, 10.0), (45.0, 10.0), (60.0, 10.0)),
    band(2e3, 10e3, (45.0, 15.0), (65.0, 15.0), (85.0, 15.0)),
    band(10e3, 30e3, (90.0, 30.0), (130.0, 40.0), (170.0, 50.0)),
    band(30e3, 100e3, (250.0, 80.0), (400.0, 100.0), (550.0, 120.0)),
    band(
        100e3,
        1e6,
        (2000.0, 400.0),
        (3000.0, 600.0),
        (4000.0, 800.0),
    ),
];

const ACV_1000V_BANDS: &[Datron1281FreqBandSpec] = &[
    band(10.0, 40.0, (80.0, 20.0), (110.0, 25.0), (140.0, 30.0)),
    band(40.0, 10e3, (50.0, 10.0), (65.0, 10.0), (80.0, 10.0)),
    band(10e3, 30e3, (120.0, 30.0), (170.0, 40.0), (220.0, 50.0)),
    band(30e3, 100e3, (400.0, 100.0), (600.0, 150.0), (800.0, 200.0)),
];

/// Datron 1281 ACV specifications (Option 10, True-RMS, High-Res 6½-digit, 23 °C ± 1 °C).
pub const DATRON1281_ACV_SPECS: &[Datron1281AcRangeSpec] = &[
    Datron1281AcRangeSpec {
        range: 0.1,
        label: "100 mV",
        bands: ACV_100MV_BANDS,
    },
    Datron1281AcRangeSpec {
        range: 1.0,
        label: "1 V",
        bands: ACV_MID_BANDS,
    },
    Datron1281AcRangeSpec {
        range: 10.0,
        label: "10 V",
        bands: ACV_MID_BANDS,
    },
    Datron1281AcRangeSpec {
        range: 100.0,
        label: "100 V",
        bands: ACV_MID_BANDS,
    },
    Datron1281AcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        bands: ACV_1000V_BANDS,
    },
];

const ACI_LOW_BANDS: &[Datron1281FreqBandSpec] = &[
    band(10.0, 5e3, (150.0, 50.0), (175.0, 75.0), (200.0, 100.0)),
    band(5e3, 30e3, (400.0, 150.0), (500.0, 200.0), (600.0, 250.0)),
];

const ACI_1A_BANDS: &[Datron1281FreqBandSpec] = &[
    band(10.0, 1e3, (400.0, 100.0), (450.0, 150.0), (500.0, 200.0)),
    band(1e3, 10e3, (800.0, 250.0), (1000.0, 300.0), (1200.0, 400.0)),
];

/// Datron 1281 AC Current specifications (Options 10, 20 & 30, 23 °C ± 1 °C).
pub const DATRON1281_ACI_SPECS: &[Datron1281AcRangeSpec] = &[
    Datron1281AcRangeSpec {
        range: 1e-4,
        label: "100 µA",
        bands: ACI_LOW_BANDS,
    },
    Datron1281AcRangeSpec {
        range: 1e-3,
        label: "1 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron1281AcRangeSpec {
        range: 1e-2,
        label: "10 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron1281AcRangeSpec {
        range: 1e-1,
        label: "100 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron1281AcRangeSpec {
        range: 1.0,
        label: "1 A",
        bands: ACI_1A_BANDS,
    },
];

/// Looks up the Datron 1281 printed accuracy specification and computes absolute & ppm
/// uncertainty for `func` at `value` (and `freq_hz` for AC functions).
pub fn datron1281_uncertainty_for_value(
    func: Datron1281Function,
    value: f64,
    freq_hz: Option<f64>,
    window: Datron1281CalWindow,
    range_override: Option<f64>,
) -> Option<Datron1281Uncertainty> {
    if !value.is_finite() {
        return None;
    }
    let abs_v = value.abs();
    // Enforce instrument input ceilings
    match func {
        Datron1281Function::DcVolts if abs_v > DATRON1281_MAX_DCV_VOLTS * 1.0001 => return None,
        Datron1281Function::AcVolts => {
            if abs_v > DATRON1281_MAX_ACV_RMS_V * 1.0001 {
                return None;
            }
            if let Some(f) = freq_hz {
                if !f.is_finite() || f <= 0.0 || abs_v * f > DATRON1281_MAX_ACV_VOLT_HZ * 1.0001 {
                    return None;
                }
            }
        }
        Datron1281Function::DcCurrent | Datron1281Function::AcCurrent
            if abs_v > DATRON1281_MAX_CURRENT_A * 1.0001 =>
        {
            return None;
        }
        _ => {}
    }

    let range = range_override
        .and_then(|r| covering_1281_range(func, r))
        .or_else(|| covering_1281_range(func, abs_v))?;

    let acc_term = match func {
        Datron1281Function::DcVolts => DATRON1281_DCV_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron1281Function::Resistance2W
        | Datron1281Function::Resistance4W
        | Datron1281Function::TrueOhms
        | Datron1281Function::LowCurrentOhms
        | Datron1281Function::HighVoltageOhms => DATRON1281_OHM_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron1281Function::DcCurrent => DATRON1281_DCI_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron1281Function::AcVolts => {
            let f = freq_hz?;
            let spec = DATRON1281_ACV_SPECS
                .iter()
                .find(|s| (s.range - range).abs() <= s.range * 1e-6)?;
            spec.bands
                .iter()
                .find(|b| f >= b.min_hz && f <= b.max_hz)
                .map(|b| b.specs.for_window(window))?
        }
        Datron1281Function::AcCurrent => {
            let f = freq_hz?;
            let spec = DATRON1281_ACI_SPECS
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
    Some(Datron1281Uncertainty {
        function: func,
        range,
        window,
        term: acc_term,
        abs_uncertainty,
        ppm_uncertainty,
    })
}
