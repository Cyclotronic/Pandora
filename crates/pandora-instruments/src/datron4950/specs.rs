//! Printed Datron / Wavetek Model 4950 Multifunction Transfer Standard transfer-stability
//! and accuracy specification tables (`Tcal ± 1 °C` after warm-up).
//!
//! All accuracy terms are expressed in `±(ppm_of_reading, ppm_of_full_scale)` across
//! `24 Hours`, `30 Days` (published transfer stability), `90 Days`, and `1 Year` windows.

use super::{
    covering_4950_range, Datron4950Function, DATRON4950_MAX_ACV_RMS_V, DATRON4950_MAX_ACV_VOLT_HZ,
    DATRON4950_MAX_CURRENT_WITH_4953_A, DATRON4950_MAX_DCV_VOLTS,
};
use serde::{Deserialize, Serialize};

/// Calibration / transfer-stability interval window for Datron / Wavetek 4950 specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron4950CalWindow {
    Hours24,
    #[default]
    Days30,
    Days90,
    Year1,
}

impl Datron4950CalWindow {
    pub const ALL: [Self; 4] = [Self::Hours24, Self::Days30, Self::Days90, Self::Year1];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days30 => "30 Days (Transfer)",
            Self::Days90 => "90 Days",
            Self::Year1 => "1 Year",
        }
    }
}

/// Two-term linear transfer-standard specification `±(ppm of reading + ppm of full scale)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Datron4950AccuracyTerm {
    pub ppm_reading: f64,
    pub ppm_full_scale: f64,
}

impl Datron4950AccuracyTerm {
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

/// Accuracy terms across `24 Hours`, `30 Days` (Transfer Stability), `90 Days`, and `1 Year`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Datron4950WindowSpecs {
    pub hours_24: Datron4950AccuracyTerm,
    pub days_30: Datron4950AccuracyTerm,
    pub days_90: Datron4950AccuracyTerm,
    pub year_1: Datron4950AccuracyTerm,
}

impl Datron4950WindowSpecs {
    pub const fn for_window(self, window: Datron4950CalWindow) -> Datron4950AccuracyTerm {
        match window {
            Datron4950CalWindow::Hours24 => self.hours_24,
            Datron4950CalWindow::Days30 => self.days_30,
            Datron4950CalWindow::Days90 => self.days_90,
            Datron4950CalWindow::Year1 => self.year_1,
        }
    }
}

/// Range specification entry for DC and Resistance functions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron4950DcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub specs: Datron4950WindowSpecs,
}

/// Frequency band specification entry for AC functions (`min_hz..=max_hz`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron4950FreqBandSpec {
    pub min_hz: f64,
    pub max_hz: f64,
    pub specs: Datron4950WindowSpecs,
}

/// Range specification entry for AC functions covering one or more frequency bands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datron4950AcRangeSpec {
    pub range: f64,
    pub label: &'static str,
    pub bands: &'static [Datron4950FreqBandSpec],
}

/// Resolved Datron 4950 accuracy term and computed uncertainties for a measurement point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Datron4950Uncertainty {
    pub function: Datron4950Function,
    pub range: f64,
    pub window: Datron4950CalWindow,
    pub term: Datron4950AccuracyTerm,
    pub abs_uncertainty: f64,
    pub ppm_uncertainty: Option<f64>,
}

const fn term(ppm_reading: f64, ppm_full_scale: f64) -> Datron4950AccuracyTerm {
    Datron4950AccuracyTerm::new(ppm_reading, ppm_full_scale)
}

const fn win(
    h24: (f64, f64),
    d30: (f64, f64),
    d90: (f64, f64),
    y1: (f64, f64),
) -> Datron4950WindowSpecs {
    Datron4950WindowSpecs {
        hours_24: term(h24.0, h24.1),
        days_30: term(d30.0, d30.1),
        days_90: term(d90.0, d90.1),
        year_1: term(y1.0, y1.1),
    }
}

const fn band(
    min_hz: f64,
    max_hz: f64,
    h24: (f64, f64),
    d30: (f64, f64),
    d90: (f64, f64),
    y1: (f64, f64),
) -> Datron4950FreqBandSpec {
    Datron4950FreqBandSpec {
        min_hz,
        max_hz,
        specs: win(h24, d30, d90, y1),
    }
}

/// Datron / Wavetek 4950 DCV transfer-stability specifications (best 30-day transfer: 2.1 ppm on 10 V).
pub const DATRON4950_DCV_SPECS: &[Datron4950DcRangeSpec] = &[
    Datron4950DcRangeSpec {
        range: 0.1,
        label: "100 mV",
        specs: win((1.5, 0.4), (3.0, 0.5), (4.5, 0.5), (7.0, 0.5)),
    },
    Datron4950DcRangeSpec {
        range: 1.0,
        label: "1 V",
        specs: win((1.0, 0.2), (2.3, 0.2), (3.8, 0.2), (6.0, 0.2)),
    },
    Datron4950DcRangeSpec {
        range: 10.0,
        label: "10 V",
        specs: win((0.8, 0.1), (2.0, 0.1), (3.5, 0.1), (5.5, 0.1)),
    },
    Datron4950DcRangeSpec {
        range: 100.0,
        label: "100 V",
        specs: win((1.5, 0.2), (3.0, 0.2), (5.0, 0.2), (7.5, 0.2)),
    },
    Datron4950DcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        specs: win((1.8, 0.2), (3.5, 0.2), (5.5, 0.2), (8.0, 0.2)),
    },
];

/// Datron / Wavetek 4950 Resistance / True-Ohms transfer-stability specifications
/// (best 30-day transfer: 4.1 ppm on 10 kΩ).
pub const DATRON4950_OHM_SPECS: &[Datron4950DcRangeSpec] = &[
    Datron4950DcRangeSpec {
        range: 1.0,
        label: "1 Ω",
        specs: win((6.0, 2.0), (10.0, 2.0), (15.0, 2.0), (25.0, 2.0)),
    },
    Datron4950DcRangeSpec {
        range: 10.0,
        label: "10 Ω",
        specs: win((3.0, 0.8), (5.5, 1.0), (8.5, 1.0), (13.0, 1.0)),
    },
    Datron4950DcRangeSpec {
        range: 100.0,
        label: "100 Ω",
        specs: win((2.5, 0.5), (4.5, 0.6), (7.5, 0.8), (11.0, 0.8)),
    },
    Datron4950DcRangeSpec {
        range: 1e3,
        label: "1 kΩ",
        specs: win((2.0, 0.4), (3.8, 0.5), (6.5, 0.6), (10.0, 0.6)),
    },
    Datron4950DcRangeSpec {
        range: 10e3,
        label: "10 kΩ",
        specs: win((2.0, 0.4), (3.6, 0.5), (6.0, 0.6), (9.5, 0.6)),
    },
    Datron4950DcRangeSpec {
        range: 100e3,
        label: "100 kΩ",
        specs: win((3.5, 0.6), (6.0, 0.8), (10.0, 1.0), (15.0, 1.0)),
    },
    Datron4950DcRangeSpec {
        range: 1e6,
        label: "1 MΩ",
        specs: win((8.0, 1.5), (14.0, 2.0), (20.0, 2.0), (30.0, 2.0)),
    },
    Datron4950DcRangeSpec {
        range: 10e6,
        label: "10 MΩ",
        specs: win((25.0, 8.0), (45.0, 10.0), (75.0, 15.0), (120.0, 20.0)),
    },
    Datron4950DcRangeSpec {
        range: 100e6,
        label: "100 MΩ",
        specs: win((90.0, 15.0), (160.0, 20.0), (240.0, 30.0), (400.0, 40.0)),
    },
];

/// Datron / Wavetek 4950 DC Current transfer-stability specifications
/// (best 30-day transfer: 9.8 ppm; 10 A range via companion Model 4953 shunt).
pub const DATRON4950_DCI_SPECS: &[Datron4950DcRangeSpec] = &[
    Datron4950DcRangeSpec {
        range: 1e-4,
        label: "100 µA",
        specs: win((10.0, 1.5), (14.0, 2.0), (20.0, 2.0), (30.0, 2.0)),
    },
    Datron4950DcRangeSpec {
        range: 1e-3,
        label: "1 mA",
        specs: win((7.0, 1.0), (9.0, 0.8), (15.0, 1.0), (24.0, 1.0)),
    },
    Datron4950DcRangeSpec {
        range: 1e-2,
        label: "10 mA",
        specs: win((7.0, 1.0), (9.0, 0.8), (15.0, 1.0), (24.0, 1.0)),
    },
    Datron4950DcRangeSpec {
        range: 1e-1,
        label: "100 mA",
        specs: win((10.0, 2.0), (14.0, 2.0), (22.0, 3.0), (35.0, 3.0)),
    },
    Datron4950DcRangeSpec {
        range: 1.0,
        label: "1 A",
        specs: win((25.0, 4.0), (35.0, 5.0), (55.0, 6.0), (85.0, 8.0)),
    },
    Datron4950DcRangeSpec {
        range: 10.0,
        label: "10 A (4953)",
        specs: win((45.0, 8.0), (65.0, 10.0), (95.0, 12.0), (140.0, 15.0)),
    },
];

const ACV_LOW_MV_BANDS: &[Datron4950FreqBandSpec] = &[
    band(
        10.0,
        40.0,
        (120.0, 40.0),
        (160.0, 50.0),
        (210.0, 60.0),
        (280.0, 80.0),
    ),
    band(
        40.0,
        10e3,
        (60.0, 20.0),
        (85.0, 25.0),
        (115.0, 30.0),
        (150.0, 40.0),
    ),
    band(
        10e3,
        100e3,
        (180.0, 60.0),
        (250.0, 80.0),
        (350.0, 100.0),
        (480.0, 130.0),
    ),
    band(
        100e3,
        1e6,
        (1200.0, 300.0),
        (1800.0, 450.0),
        (2600.0, 600.0),
        (3800.0, 800.0),
    ),
];

/// Midband 1 V / 10 V / 100 V ACV specs (best 30-day transfer: 14 ppm on 10 V @ 1 kHz).
const ACV_MID_BANDS: &[Datron4950FreqBandSpec] = &[
    band(
        10.0,
        40.0,
        (35.0, 10.0),
        (50.0, 12.0),
        (75.0, 15.0),
        (105.0, 20.0),
    ),
    band(
        40.0,
        100.0,
        (18.0, 4.0),
        (24.0, 5.0),
        (38.0, 8.0),
        (55.0, 10.0),
    ),
    band(
        100.0,
        2e3,
        (10.0, 2.0),
        (12.0, 2.0),
        (22.0, 4.0),
        (35.0, 6.0),
    ),
    band(
        2e3,
        10e3,
        (15.0, 3.0),
        (20.0, 4.0),
        (32.0, 6.0),
        (50.0, 10.0),
    ),
    band(
        10e3,
        30e3,
        (35.0, 8.0),
        (50.0, 10.0),
        (80.0, 15.0),
        (120.0, 20.0),
    ),
    band(
        30e3,
        100e3,
        (90.0, 20.0),
        (140.0, 30.0),
        (220.0, 45.0),
        (340.0, 60.0),
    ),
    band(
        100e3,
        1e6,
        (700.0, 150.0),
        (1100.0, 220.0),
        (1700.0, 320.0),
        (2600.0, 450.0),
    ),
];

const ACV_1000V_BANDS: &[Datron4950FreqBandSpec] = &[
    band(
        10.0,
        40.0,
        (55.0, 12.0),
        (75.0, 15.0),
        (110.0, 20.0),
        (150.0, 25.0),
    ),
    band(
        40.0,
        10e3,
        (25.0, 5.0),
        (35.0, 6.0),
        (55.0, 10.0),
        (80.0, 12.0),
    ),
    band(
        10e3,
        30e3,
        (60.0, 15.0),
        (85.0, 20.0),
        (130.0, 25.0),
        (190.0, 35.0),
    ),
    band(
        30e3,
        100e3,
        (180.0, 40.0),
        (260.0, 60.0),
        (400.0, 90.0),
        (600.0, 120.0),
    ),
];

/// Datron / Wavetek 4950 ACV transfer-stability specifications (1 mV–1000 V, 10 Hz–1 MHz).
pub const DATRON4950_ACV_SPECS: &[Datron4950AcRangeSpec] = &[
    Datron4950AcRangeSpec {
        range: 1e-3,
        label: "1 mV",
        bands: ACV_LOW_MV_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 1e-2,
        label: "10 mV",
        bands: ACV_LOW_MV_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 0.1,
        label: "100 mV",
        bands: ACV_LOW_MV_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 1.0,
        label: "1 V",
        bands: ACV_MID_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 10.0,
        label: "10 V",
        bands: ACV_MID_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 100.0,
        label: "100 V",
        bands: ACV_MID_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 1000.0,
        label: "1000 V",
        bands: ACV_1000V_BANDS,
    },
];

/// ACI low/mid ranges (best 30-day transfer: 56 ppm).
const ACI_LOW_BANDS: &[Datron4950FreqBandSpec] = &[
    band(
        10.0,
        5e3,
        (40.0, 10.0),
        (48.0, 8.0),
        (80.0, 15.0),
        (120.0, 20.0),
    ),
    band(
        5e3,
        20e3,
        (120.0, 30.0),
        (160.0, 40.0),
        (240.0, 60.0),
        (350.0, 80.0),
    ),
];

const ACI_HIGH_BANDS: &[Datron4950FreqBandSpec] = &[
    band(
        10.0,
        1e3,
        (90.0, 20.0),
        (120.0, 25.0),
        (180.0, 40.0),
        (260.0, 60.0),
    ),
    band(
        1e3,
        20e3,
        (220.0, 50.0),
        (300.0, 75.0),
        (450.0, 100.0),
        (650.0, 150.0),
    ),
];

/// Datron / Wavetek 4950 AC Current transfer-stability specifications (100 µA–10 A, 10 Hz–20 kHz).
pub const DATRON4950_ACI_SPECS: &[Datron4950AcRangeSpec] = &[
    Datron4950AcRangeSpec {
        range: 1e-4,
        label: "100 µA",
        bands: ACI_LOW_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 1e-3,
        label: "1 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 1e-2,
        label: "10 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 1e-1,
        label: "100 mA",
        bands: ACI_LOW_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 1.0,
        label: "1 A",
        bands: ACI_HIGH_BANDS,
    },
    Datron4950AcRangeSpec {
        range: 10.0,
        label: "10 A (4953)",
        bands: ACI_HIGH_BANDS,
    },
];

/// Looks up the Datron / Wavetek 4950 printed transfer-stability specification and computes
/// absolute & ppm uncertainty for `func` at `value` (and `freq_hz` for AC functions).
pub fn datron4950_uncertainty_for_value(
    func: Datron4950Function,
    value: f64,
    freq_hz: Option<f64>,
    window: Datron4950CalWindow,
    range_override: Option<f64>,
) -> Option<Datron4950Uncertainty> {
    if !value.is_finite() {
        return None;
    }
    let abs_v = value.abs();
    match func {
        Datron4950Function::DcVolts if abs_v > DATRON4950_MAX_DCV_VOLTS * 1.0001 => return None,
        Datron4950Function::AcVolts => {
            if abs_v > DATRON4950_MAX_ACV_RMS_V * 1.0001 {
                return None;
            }
            if let Some(f) = freq_hz {
                if !f.is_finite() || f <= 0.0 || abs_v * f > DATRON4950_MAX_ACV_VOLT_HZ * 1.0001 {
                    return None;
                }
            }
        }
        Datron4950Function::DcCurrent | Datron4950Function::AcCurrent
            if abs_v > DATRON4950_MAX_CURRENT_WITH_4953_A * 1.0001 =>
        {
            return None;
        }
        _ => {}
    }

    let range = range_override
        .and_then(|r| covering_4950_range(func, r))
        .or_else(|| covering_4950_range(func, abs_v))?;

    let acc_term = match func {
        Datron4950Function::DcVolts => DATRON4950_DCV_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron4950Function::Resistance2W
        | Datron4950Function::Resistance4W
        | Datron4950Function::TrueOhms
        | Datron4950Function::LowCurrentOhms
        | Datron4950Function::HighVoltageOhms => DATRON4950_OHM_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron4950Function::DcCurrent => DATRON4950_DCI_SPECS
            .iter()
            .find(|s| (s.range - range).abs() <= s.range * 1e-6)
            .map(|s| s.specs.for_window(window))?,
        Datron4950Function::AcVolts => {
            let f = freq_hz?;
            let spec = DATRON4950_ACV_SPECS
                .iter()
                .find(|s| (s.range - range).abs() <= s.range * 1e-6)?;
            spec.bands
                .iter()
                .find(|b| f >= b.min_hz && f <= b.max_hz)
                .map(|b| b.specs.for_window(window))?
        }
        Datron4950Function::AcCurrent => {
            let f = freq_hz?;
            let spec = DATRON4950_ACI_SPECS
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
    Some(Datron4950Uncertainty {
        function: func,
        range,
        window,
        term: acc_term,
        abs_uncertainty,
        ppm_uncertainty,
    })
}
