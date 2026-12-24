//! Published Keithley Model 2182 and Model 2182A 7½-Digit Dual-Channel Nanovoltmeter
//! accuracy specification tables (`24 Hours`, `90 Days`, `1 Year`) and peak-to-peak noise floors.

use super::{covering_2182_range, Keithley2182Function, Keithley2182Variant};
use serde::{Deserialize, Serialize};

/// Calibration interval window for published Keithley 2182 / 2182A accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2182CalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
}

impl Keithley2182CalWindow {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days90 => "90 Days",
            Self::Year1 => "1 Year",
        }
    }
}

/// Evaluated Keithley 2182 / 2182A uncertainty specification at a given measurement point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keithley2182Uncertainty {
    pub variant: Keithley2182Variant,
    pub range: f64,
    pub ppm_of_reading: f64,
    pub ppm_of_range: f64,
    pub total_ppm: f64,
    pub total_abs_si: f64,
    pub noise_floor_nv_pp: f64,
    pub window: Keithley2182CalWindow,
}

struct SpecRow {
    range: f64,
    h24: (f64, f64),
    d90: (f64, f64),
    y1: (f64, f64),
}

// Published Keithley 2182 CH1 DCV Specifications (5 PLC, digital filter 10, after 2.5 h warmup & REL,
// Tcal ± 1 °C for 24h; Tcal ± 5 °C for 90d & 1yr).
const CH1_2182_SPECS: &[SpecRow] = &[
    SpecRow {
        range: 10e-3,
        h24: (20.0, 4.0),
        d90: (40.0, 4.0),
        y1: (50.0, 4.0),
    },
    SpecRow {
        range: 100e-3,
        h24: (10.0, 3.0),
        d90: (30.0, 4.0),
        y1: (40.0, 5.0),
    },
    SpecRow {
        range: 1.0,
        h24: (7.0, 1.0),
        d90: (22.0, 1.0),
        y1: (30.0, 1.0),
    },
    SpecRow {
        range: 10.0,
        h24: (4.0, 1.0),
        d90: (18.0, 1.0),
        y1: (25.0, 1.0),
    },
    SpecRow {
        range: 100.0,
        h24: (10.0, 2.0),
        d90: (28.0, 3.0),
        y1: (35.0, 4.0),
    },
];

// Published Keithley 2182A CH1 DCV Specifications (tighter 100 mV stability & lower 10 mV noise).
const CH1_2182A_SPECS: &[SpecRow] = &[
    SpecRow {
        range: 10e-3,
        h24: (20.0, 4.0),
        d90: (40.0, 4.0),
        y1: (50.0, 4.0),
    },
    SpecRow {
        range: 100e-3,
        h24: (10.0, 3.0),
        d90: (25.0, 4.0),
        y1: (35.0, 5.0),
    },
    SpecRow {
        range: 1.0,
        h24: (7.0, 1.0),
        d90: (22.0, 1.0),
        y1: (30.0, 1.0),
    },
    SpecRow {
        range: 10.0,
        h24: (4.0, 1.0),
        d90: (18.0, 1.0),
        y1: (25.0, 1.0),
    },
    SpecRow {
        range: 100.0,
        h24: (10.0, 2.0),
        d90: (28.0, 3.0),
        y1: (35.0, 4.0),
    },
];

// Published Keithley 2182 / 2182A CH2 DCV Specifications (100 mV, 1 V, 10 V).
const CH2_SPECS: &[SpecRow] = &[
    SpecRow {
        range: 100e-3,
        h24: (15.0, 4.0),
        d90: (35.0, 5.0),
        y1: (45.0, 6.0),
    },
    SpecRow {
        range: 1.0,
        h24: (10.0, 2.0),
        d90: (25.0, 2.0),
        y1: (35.0, 2.0),
    },
    SpecRow {
        range: 10.0,
        h24: (7.0, 2.0),
        d90: (22.0, 2.0),
        y1: (30.0, 2.0),
    },
];

/// Typical peak-to-peak noise floor in nanovolts (at 5 PLC, digital filter 10, shorted input).
pub fn keithley2182_noise_floor_nv_pp(variant: Keithley2182Variant, range_v: f64) -> f64 {
    let r = range_v.abs();
    match variant {
        Keithley2182Variant::Model2182 => {
            if r <= 0.015 {
                35.0
            } else if r <= 0.15 {
                100.0
            } else if r <= 1.5 {
                600.0
            } else if r <= 15.0 {
                3_000.0
            } else {
                30_000.0
            }
        }
        Keithley2182Variant::Model2182A => {
            if r <= 0.015 {
                15.0
            } else if r <= 0.15 {
                60.0
            } else if r <= 1.5 {
                400.0
            } else if r <= 15.0 {
                2_000.0
            } else {
                20_000.0
            }
        }
    }
}

/// Evaluates the published Keithley 2182 / 2182A uncertainty specification at `(variant, func, value, window)`.
pub fn keithley2182_uncertainty_for_value(
    variant: Keithley2182Variant,
    func: Keithley2182Function,
    value_si: f64,
    window: Keithley2182CalWindow,
) -> Option<Keithley2182Uncertainty> {
    let mag = value_si.abs();
    if !mag.is_finite() {
        return None;
    }
    let range = covering_2182_range(func, mag)?;
    let table = match func {
        Keithley2182Function::DcVoltsCh2 => CH2_SPECS,
        Keithley2182Function::DcVoltsCh1
        | Keithley2182Function::DcVoltsRatio
        | Keithley2182Function::DcVoltsDelta => match variant {
            Keithley2182Variant::Model2182 => CH1_2182_SPECS,
            Keithley2182Variant::Model2182A => CH1_2182A_SPECS,
        },
    };
    let row = table
        .iter()
        .find(|r| (r.range - range).abs() <= range * 1e-6)?;
    let (ppm_rdg, ppm_rng) = match window {
        Keithley2182CalWindow::Hours24 => row.h24,
        Keithley2182CalWindow::Days90 => row.d90,
        Keithley2182CalWindow::Year1 => row.y1,
    };
    let abs_si = (ppm_rdg * 1e-6) * mag + (ppm_rng * 1e-6) * range;
    let total_ppm = if mag > 0.0 {
        (abs_si / mag) * 1e6
    } else {
        ppm_rng
    };
    Some(Keithley2182Uncertainty {
        variant,
        range,
        ppm_of_reading: ppm_rdg,
        ppm_of_range: ppm_rng,
        total_ppm,
        total_abs_si: abs_si,
        noise_floor_nv_pp: keithley2182_noise_floor_nv_pp(variant, range),
        window,
    })
}
