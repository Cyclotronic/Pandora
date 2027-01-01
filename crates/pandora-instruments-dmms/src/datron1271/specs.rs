//! Printed Datron / Wavetek Model 1271 accuracy specification tables and measurement
//! uncertainty lookup helpers (at 23 °C ± 1 °C after 4-hour warm-up and Selfcal).
//!
//! All accuracy terms are expressed in `±(ppm_of_reading, ppm_of_full_scale)` across
//! `24 Hours`, `90 Days`, and `1 Year` calibration intervals.

use super::{
    covering_1271_range, Datron1271Function, DATRON1271_MAX_ACV_RMS_V, DATRON1271_MAX_ACV_VOLT_HZ,
    DATRON1271_MAX_CURRENT_A, DATRON1271_MAX_DCV_VOLTS,
};
use serde::{Deserialize, Serialize};

/// Calibration interval window for Datron / Wavetek 1271 accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron1271CalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
}

impl Datron1271CalWindow {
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
pub struct Datron1271AccuracyTerm {
    pub ppm_reading: f64,
    pub ppm_full_scale: f64,
}

impl Datron1271AccuracyTerm {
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
pub struct Datron1271WindowSpecs {
    pub hours_24: Datron1271AccuracyTerm,
    pub days_90: Datron1271AccuracyTerm,
    pub year_1: Datron1271AccuracyTerm,
}

impl Datron1271WindowSpecs {
    pub const fn for_window(self, window: Datron1271CalWindow) -> Datron1271AccuracyTerm {
        match window {
            Datron1271CalWindow::Hours24 => self.hours_24,
            Datron1271CalWindow::Days90 => self.days_90,
            Datron1271CalWindow::Year1 => self.year_1,
        }
    }
}

/// Range specification entry for DC and Resistance functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron1271DcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub specs: Datron1271WindowSpecs,
}

/// Frequency band specification entry for AC functions (`min_hz..=max_hz`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron1271FreqBandSpec {
    pub min_hz: f64,
    pub max_hz: f64,
    pub specs: Datron1271WindowSpecs,
}

/// Range specification entry for AC functions covering one or more frequency bands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron1271AcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub bands: &'static [Datron1271FreqBandSpec],
}

/// Resolved Datron 1271 accuracy term and computed uncertainties for a measurement point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Datron1271Uncertainty {
    pub function: Datron1271Function,
    pub range: f64,
    pub window: Datron1271CalWindow,
    pub term: Datron1271AccuracyTerm,
    pub abs_uncertainty: f64,
    pub ppm_uncertainty: Option<f64>,
}

const fn term(ppm_reading: f64, ppm_full_scale: f64) -> Datron1271AccuracyTerm {
    Datron1271AccuracyTerm::new(ppm_reading, ppm_full_scale)
}

const fn win(h24: (f64, f64), d90: (f64, f64), y1: (f64, f64)) -> Datron1271WindowSpecs {
    Datron1271WindowSpecs {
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
) -> Datron1271FreqBandSpec {
    Datron1271FreqBandSpec {
        min_hz,
        max_hz,
        specs: win(h24, d90, y1),
    }
}

/// Datron 1271 DCV specifications (8½ digits, Selfcal, 23 °C ± 1 °C).
pub const DATRON1271_DCV_SPECS: &[Datron1271DcRangeSpec] = &[
    Datron1271DcRangeSpec {
        range: 0.1,
        label: "100 mV",
        specs: win((1.5, 0.5), (5.0, 0.5), (8.0, 0.5)),
    },
    Datron1271DcRangeSpec {
        range: 1.0,
        label: "1 V",
        specs: win((1.0, 0.2), (4.5, 0.2), (7.5, 0.2)),
    },
    Datron1271DcRangeSpec {
        range: 10.0,
        label: "10 V",
        specs: win((0.8, 0.1), (4.0, 0.1), (7.0, 0.1)),
    },
    Datron1271DcRangeSpec {
        range: 100.0,
        label: "100 V",
        specs: win((1.5, 0.2), (5.5, 0.2), (8.5, 0.2)),
    },
    Datron1271DcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        specs: win((1.5, 0.2), (5.5, 0.2), (8.5, 0.2)),
    },
];

/// Datron 1271 Resistance / True-Ohms specifications (Option 20, 8½ digits, 23 °C ± 1 °C).
pub const DATRON1271_OHM_SPECS: &[Datron1271DcRangeSpec] = &[
    Datron1271DcRangeSpec {
        range: 10.0,
        label: "10 Ω",
        specs: win((3.5, 1.0), (9.0, 1.0), (14.0, 1.0)),
    },
    Datron1271DcRangeSpec {
        range: 100.0,
        label: "100 Ω",
        specs: win((3.5, 1.0), (9.0, 1.0), (14.0, 1.0)),
    },
    Datron1271DcRangeSpec {
        range: 1e3,
        label: "1 kΩ",
        specs: win((3.5, 1.0), (9.0, 1.0), (14.0, 1.0)),
    },
    Datron1271DcRangeSpec {
        range: 10e3,
        label: "10 kΩ",
        specs: win((3.5, 1.0), (9.0, 1.0), (14.0, 1.0)),
    },
    Datron1271DcRangeSpec {
        range: 100e3,
        label: "100 kΩ",
        specs: win((5.5, 1.0), (12.0, 1.0), (18.0, 1.0)),
    },
    Datron1271DcRangeSpec {
        range: 1e6,
        label: "1 MΩ",
        specs: win((12.0, 2.0), (22.0, 2.0), (30.0, 2.0)),
    },
    Datron1271DcRangeSpec {
        range: 10e6,
        label: "10 MΩ",
        specs: win((35.0, 10.0), (85.0, 15.0), (140.0, 20.0)),
    },
    Datron1271DcRangeSpec {
        range: 100e6,
        label: "100 MΩ",
        specs: win((120.0, 20.0), (280.0, 30.0), (450.0, 45.0)),
    },
    Datron1271DcRangeSpec {
        range: 1e9,
        label: "1 GΩ",
        specs: win((500.0, 50.0), (1100.0, 75.0), (1600.0, 100.0)),
    },
];

/// Datron 1271 DC Current specifications (Options 20 & 30, 23 °C ± 1 °C).
pub const DATRON1271_DCI_SPECS: &[Datron1271DcRangeSpec] = &[
    Datron1271DcRangeSpec {
        range: 1e-4,
        label: "100 µA",
        specs: win((25.0, 2.0), (30.0, 2.0), (35.0, 2.0)),
    },
    Datron1271DcRangeSpec {
        range: 1e-3,
        label: "1 mA",
        specs: win((25.0, 2.0), (30.0, 2.0), (35.0, 2.0)),
    },
    Datron1271DcRangeSpec {
        range: 1e-2,
        label: "10 mA",
        specs: win((25.0, 2.0), (30.0, 2.0), (35.0, 2.0)),
    },
    Datron1271DcRangeSpec {
        range: 1e-1,
        label: "100 mA",
        specs: win((35.0, 5.0), (45.0, 5.0), (60.0, 5.0)),
    },
    Datron1271DcRangeSpec {
        range: 1.0,
        label: "1 A",
        specs: win((110.0, 10.0), (140.0, 10.0), (170.0, 10.0)),
    },
];

const ACV_100MV_BANDS: &[Datron1271FreqBandSpec] = &[
    band(1.0, 10.0, (180.0, 60.0), (240.0, 80.0), (300.0, 100.0)),
    band(10.0, 40.0, (120.0, 40.0), (160.0, 50.0), (200.0, 60.0)),
    band(40.0, 10e3, (75.0, 20.0), (100.0, 20.0), (125.0, 20.0)),
    band(10e3, 30e3, (150.0, 40.0), (200.0, 50.0), (250.0, 60.0)),
    band(30e3, 100e3, (400.0, 100.0), (600.0, 150.0), (800.0, 200.0)),
    band(
        100e3,
        1e6,
        (3000.0, 500.0),
        (4000.0, 750.0),
        (5500.0, 1000.0),
    ),
];

const ACV_MID_BANDS: &[Datron1271FreqBandSpec] = &[
    band(1.0, 10.0, (120.0, 40.0), (160.0, 50.0), (210.0, 60.0)),
    band(10.0, 40.0, (75.0, 20.0), (100.0, 25.0), (130.0, 30.0)),
    band(40.0, 100.0, (50.0, 15.0), (70.0, 15.0), (95.0, 15.0)),
    band(100.0, 2e3, (40.0, 10.0), (60.0, 10.0), (80.0, 10.0)),
    band(2e3, 10e3, (55.0, 15.0), (80.0, 15.0), (105.0, 15.0)),
    band(10e3, 30e3, (110.0, 30.0), (160.0, 40.0), (210.0, 50.0)),
    band(30e3, 100e3, (300.0, 80.0), (480.0, 100.0), (650.0, 120.0)),
    band(
        100e3,
        1e6,
        (2400.0, 400.0),
        (3500.0, 600.0),
        (4500.0, 800.0),
    ),
];

const ACV_1000V_BANDS: &[Datron1271FreqBandSpec] = &[
    band(10.0, 40.0, (100.0, 20.0), (135.0, 25.0), (170.0, 30.0)),
    band(40.0, 10e3, (60.0, 10.0), (80.0, 10.0), (100.0, 10.0)),
    band(10e3, 30e3, (150.0, 30.0), (200.0, 40.0), (260.0, 50.0)),
    band(30e3, 100e3, (450.0, 100.0), (680.0, 150.0), (900.0, 200.0)),
];

/// Datron 1271 ACV specifications (Option 10, True-RMS, High-Res 6½-digit, 23 °C ± 1 °C).
pub const DATRON1271_ACV_SPECS: &[Datron1271AcRangeSpec] = &[
    Datron1271AcRangeSpec {
        range: 0.1,
        label: "100 mV",
        bands: ACV_100MV_BANDS,
    },
    Datron1271AcRangeSpec {
        range: 1.0,
        label: "1 V",
        bands: ACV_MID_BANDS,
    },
    Datron1271AcRangeSpec {
        range: 10.0,
        label: "10 V",
        bands: ACV_MID_BANDS,
    },
    Datron1271AcRangeSpec {
        range: 100.0,
        label: "100 V",
        bands: ACV_MID_BANDS,
    },
    Datron1271AcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        bands: ACV_1000V_BANDS,
    },
];

const ACI_LOW_BANDS: &[Datron1271FreqBandSpec] = &[
    band(10.0, 5e3, (175.0, 50.0), (210.0, 75.0), (250.0, 100.0)),
    band(5e3, 30e3, (450.0, 150.0), (575.0, 200.0), (700.0, 250.0)),
];

const ACI_1A_BANDS: &[Datron1271FreqBandSpec] = &[
    band(10.0, 1e3, (450.0, 100.0), (525.0, 150.0), (600.0, 200.0)),
    band(1e3, 10e3, (900.0, 250.0), (1100.0, 300.0), (1350.0, 400.0)),
];

/// Datron 1271 AC Current specifications (Options 10, 20 & 30, 23 °C ± 1 °C).
pub const DATRON1271_ACI_SPECS: &[Datron1271AcRangeSpec] = &[
    Datron1271AcRangeSpec {
        range: 1e-4,
        label: "100 µA",
        bands: ACI_LOW_BANDS,
    },
    Datron1271AcRangeSpec {
        range: 1e-3,
        label: "1 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron1271AcRangeSpec {
        range: 1e-2,
        label: "10 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron1271AcRangeSpec {
        range: 1e-1,
        label: "100 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron1271AcRangeSpec {
        range: 1.0,
        label: "1 A",
        bands: ACI_1A_BANDS,
    },
];

/// Looks up the Datron 1271 printed accuracy specification and computes absolute & ppm
/// uncertainty for `func` at `value` (and `freq_hz` for AC functions).
pub fn datron1271_uncertainty_for_value(
    func: Datron1271Function,
    value: f64,
    freq_hz: Option<f64>,
    window: Datron1271CalWindow,
    range_override: Option<f64>,
) -> Option<Datron1271Uncertainty> {
    if !value.is_finite() {
        return None;
    }
    let abs_v = value.abs();
    match func {
        Datron1271Function::DcVolts if abs_v > DATRON1271_MAX_DCV_VOLTS * 1.0001 => return None,
        Datron1271Function::AcVolts => {
            if abs_v > DATRON1271_MAX_ACV_RMS_V * 1.0001 {
                return None;
            }
            if let Some(f) = freq_hz {
                if !f.is_finite() || f <= 0.0 || abs_v * f > DATRON1271_MAX_ACV_VOLT_HZ * 1.0001 {
                    return None;
                }
            }
        }
        Datron1271Function::DcCurrent | Datron1271Function::AcCurrent
            if abs_v > DATRON1271_MAX_CURRENT_A * 1.0001 =>
        {
            return None;
        }
        _ => {}
    }

    let range = range_override
        .and_then(|r| covering_1271_range(func, r))
        .or_else(|| covering_1271_range(func, abs_v))?;

    let acc_term = match func {
        Datron1271Function::DcVolts => DATRON1271_DCV_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron1271Function::Resistance2W
        | Datron1271Function::Resistance4W
        | Datron1271Function::TrueOhms
        | Datron1271Function::LowCurrentOhms
        | Datron1271Function::HighVoltageOhms => DATRON1271_OHM_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron1271Function::DcCurrent => DATRON1271_DCI_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron1271Function::AcVolts => {
            let f = freq_hz?;
            let spec = DATRON1271_ACV_SPECS
                .iter()
                .find(|s| (s.range - range).abs() <= s.range * 1e-6)?;
            spec.bands
                .iter()
                .find(|b| f >= b.min_hz && f <= b.max_hz)
                .map(|b| b.specs.for_window(window))?
        }
        Datron1271Function::AcCurrent => {
            let f = freq_hz?;
            let spec = DATRON1271_ACI_SPECS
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
    Some(Datron1271Uncertainty {
        function: func,
        range,
        window,
        term: acc_term,
        abs_uncertainty,
        ppm_uncertainty,
    })
}
