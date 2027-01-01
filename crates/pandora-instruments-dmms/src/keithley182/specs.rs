//! Published Keithley Model 182 / 182-M Sensitive Digital Voltmeter DC Voltage
//! accuracy specification tables (`24 Hours`, `90 Days`, `1 Year`, with REL enabled).

use super::covering_182_range;
use serde::{Deserialize, Serialize};

/// Calibration interval window for published Keithley Model 182 accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley182CalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
}

impl Keithley182CalWindow {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days90 => "90 Days",
            Self::Year1 => "1 Year",
        }
    }
}

/// Evaluated Keithley Model 182 uncertainty specification at a given DC voltage point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keithley182Uncertainty {
    pub range_v: f64,
    pub ppm_of_reading: f64,
    pub ppm_of_range: f64,
    pub total_ppm: f64,
    pub total_abs_v: f64,
    pub window: Keithley182CalWindow,
}

struct SpecRow {
    range_v: f64,
    h24: (f64, f64),
    d90: (f64, f64),
    y1: (f64, f64),
}

// Published Keithley Model 182 Specifications (6½-digit mode, 100 ms integration,
// with REL zero-point nulling, after 2-hour warm-up; 24h at Tcal ± 1 °C, 90d & 1yr at Tcal ± 5 °C).
const DCV_SPECS: &[SpecRow] = &[
    SpecRow {
        range_v: 3e-3,
        h24: (20.0, 16.0),
        d90: (40.0, 16.0),
        y1: (60.0, 16.0),
    },
    SpecRow {
        range_v: 30e-3,
        h24: (20.0, 6.0),
        d90: (40.0, 6.0),
        y1: (60.0, 6.0),
    },
    SpecRow {
        range_v: 300e-3,
        h24: (15.0, 6.0),
        d90: (35.0, 6.0),
        y1: (55.0, 6.0),
    },
    SpecRow {
        range_v: 3.0,
        h24: (10.0, 4.0),
        d90: (30.0, 6.0),
        y1: (50.0, 6.0),
    },
    SpecRow {
        range_v: 30.0,
        h24: (10.0, 4.0),
        d90: (30.0, 6.0),
        y1: (50.0, 6.0),
    },
];

/// Evaluates the published Keithley Model 182 DCV uncertainty specification at `(value_v, window)`.
pub fn keithley182_uncertainty_for_value(
    value_v: f64,
    window: Keithley182CalWindow,
) -> Option<Keithley182Uncertainty> {
    let mag = value_v.abs();
    if !mag.is_finite() {
        return None;
    }
    let range_v = covering_182_range(mag)?;
    let row = DCV_SPECS
        .iter()
        .find(|r| (r.range_v - range_v).abs() <= range_v * 1e-6)?;
    let (ppm_rdg, ppm_rng) = match window {
        Keithley182CalWindow::Hours24 => row.h24,
        Keithley182CalWindow::Days90 => row.d90,
        Keithley182CalWindow::Year1 => row.y1,
    };
    let abs_v = (ppm_rdg * 1e-6) * mag + (ppm_rng * 1e-6) * range_v;
    let total_ppm = if mag > 0.0 {
        (abs_v / mag) * 1e6
    } else {
        ppm_rng
    };
    Some(Keithley182Uncertainty {
        range_v,
        ppm_of_reading: ppm_rdg,
        ppm_of_range: ppm_rng,
        total_ppm,
        total_abs_v: abs_v,
        window,
    })
}
