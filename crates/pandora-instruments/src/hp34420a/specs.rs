//! Published HP / Agilent / Keysight 34420A 7½-Digit NanoVolt / Micro-Ohm Meter
//! accuracy specification tables (`24 Hours`, `90 Days`, `1 Year`) for CH1 DCV,
//! CH2 DCV, 4-Wire Ohms, Low-Power Ohms, and Dry-Circuit Ohms.

use super::{covering_34420a_range, Hp34420aFunction};
use serde::{Deserialize, Serialize};

/// Calibration interval window for published HP/Agilent 34420A accuracy specifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hp34420aCalWindow {
    Hours24,
    Days90,
    #[default]
    Year1,
}

impl Hp34420aCalWindow {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "24 Hours",
            Self::Days90 => "90 Days",
            Self::Year1 => "1 Year",
        }
    }
}

/// Evaluated HP / Agilent 34420A uncertainty specification at a given measurement point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hp34420aUncertainty {
    pub range: f64,
    pub ppm_of_reading: f64,
    pub ppm_of_range: f64,
    pub total_ppm: f64,
    pub total_abs_si: f64,
    pub window: Hp34420aCalWindow,
}

/// Published `(ppm_of_reading, ppm_of_range)` spec entry for a single range.
struct SpecRow {
    range: f64,
    h24: (f64, f64),
    d90: (f64, f64),
    y1: (f64, f64),
}

// Published HP / Agilent 34420A Specifications (Tcal ± 1 °C for 24h; Tcal ± 5 °C for 90d & 1yr,
// 100 NPLC, analog filter on, after 2-hour warm-up and zero-point nulling).
const CH1_DCV_SPECS: &[SpecRow] = &[
    SpecRow {
        range: 1e-3,
        h24: (25.0, 20.0),
        d90: (40.0, 20.0),
        y1: (50.0, 20.0),
    },
    SpecRow {
        range: 10e-3,
        h24: (10.0, 4.0),
        d90: (25.0, 4.0),
        y1: (35.0, 4.0),
    },
    SpecRow {
        range: 100e-3,
        h24: (8.0, 3.0),
        d90: (25.0, 4.0),
        y1: (35.0, 4.0),
    },
    SpecRow {
        range: 1.0,
        h24: (6.0, 2.0),
        d90: (20.0, 3.0),
        y1: (30.0, 3.0),
    },
    SpecRow {
        range: 10.0,
        h24: (5.0, 1.5),
        d90: (18.0, 3.0),
        y1: (28.0, 3.0),
    },
    SpecRow {
        range: 100.0,
        h24: (10.0, 3.0),
        d90: (25.0, 5.0),
        y1: (35.0, 5.0),
    },
];

const CH2_DCV_SPECS: &[SpecRow] = &[
    SpecRow {
        range: 10e-3,
        h24: (15.0, 6.0),
        d90: (30.0, 6.0),
        y1: (40.0, 6.0),
    },
    SpecRow {
        range: 100e-3,
        h24: (10.0, 4.0),
        d90: (25.0, 5.0),
        y1: (35.0, 5.0),
    },
    SpecRow {
        range: 1.0,
        h24: (8.0, 3.0),
        d90: (20.0, 4.0),
        y1: (30.0, 4.0),
    },
    SpecRow {
        range: 10.0,
        h24: (7.0, 2.0),
        d90: (20.0, 4.0),
        y1: (30.0, 4.0),
    },
];

const OHM_4W_SPECS: &[SpecRow] = &[
    SpecRow {
        range: 1.0,
        h24: (15.0, 6.0),
        d90: (40.0, 8.0),
        y1: (60.0, 8.0),
    },
    SpecRow {
        range: 10.0,
        h24: (15.0, 4.0),
        d90: (35.0, 5.0),
        y1: (50.0, 5.0),
    },
    SpecRow {
        range: 100.0,
        h24: (15.0, 3.0),
        d90: (35.0, 4.0),
        y1: (50.0, 4.0),
    },
    SpecRow {
        range: 1e3,
        h24: (15.0, 2.0),
        d90: (35.0, 3.0),
        y1: (50.0, 3.0),
    },
    SpecRow {
        range: 10e3,
        h24: (15.0, 2.0),
        d90: (35.0, 3.0),
        y1: (50.0, 3.0),
    },
    SpecRow {
        range: 100e3,
        h24: (20.0, 3.0),
        d90: (40.0, 4.0),
        y1: (60.0, 4.0),
    },
    SpecRow {
        range: 1e6,
        h24: (40.0, 8.0),
        d90: (80.0, 10.0),
        y1: (120.0, 10.0),
    },
];

const LOW_POWER_OHM_SPECS: &[SpecRow] = &[
    SpecRow {
        range: 1.0,
        h24: (20.0, 15.0),
        d90: (45.0, 15.0),
        y1: (65.0, 15.0),
    },
    SpecRow {
        range: 10.0,
        h24: (20.0, 8.0),
        d90: (40.0, 10.0),
        y1: (55.0, 10.0),
    },
    SpecRow {
        range: 100.0,
        h24: (20.0, 6.0),
        d90: (40.0, 8.0),
        y1: (55.0, 8.0),
    },
    SpecRow {
        range: 1e3,
        h24: (20.0, 5.0),
        d90: (40.0, 6.0),
        y1: (55.0, 6.0),
    },
    SpecRow {
        range: 10e3,
        h24: (25.0, 5.0),
        d90: (45.0, 6.0),
        y1: (65.0, 6.0),
    },
    SpecRow {
        range: 100e3,
        h24: (35.0, 8.0),
        d90: (60.0, 10.0),
        y1: (85.0, 10.0),
    },
];

const DRY_CIRCUIT_OHM_SPECS: &[SpecRow] = &[
    SpecRow {
        range: 1.0,
        h24: (25.0, 20.0),
        d90: (50.0, 20.0),
        y1: (70.0, 20.0),
    },
    SpecRow {
        range: 10.0,
        h24: (25.0, 12.0),
        d90: (45.0, 15.0),
        y1: (65.0, 15.0),
    },
    SpecRow {
        range: 100.0,
        h24: (25.0, 10.0),
        d90: (45.0, 12.0),
        y1: (65.0, 12.0),
    },
    SpecRow {
        range: 1e3,
        h24: (30.0, 10.0),
        d90: (50.0, 12.0),
        y1: (75.0, 12.0),
    },
];

/// Evaluates the published HP / Agilent 34420A uncertainty specification at `(func, value, window)`.
pub fn hp34420a_uncertainty_for_value(
    func: Hp34420aFunction,
    value_si: f64,
    window: Hp34420aCalWindow,
) -> Option<Hp34420aUncertainty> {
    let mag = value_si.abs();
    if !mag.is_finite() {
        return None;
    }
    let range = covering_34420a_range(func, mag)?;
    let table = match func {
        Hp34420aFunction::DcVoltsCh1
        | Hp34420aFunction::DcVoltsRatio
        | Hp34420aFunction::DcVoltsDiff => CH1_DCV_SPECS,
        Hp34420aFunction::DcVoltsCh2 => CH2_DCV_SPECS,
        Hp34420aFunction::Ohms2W | Hp34420aFunction::Ohms4W => OHM_4W_SPECS,
        Hp34420aFunction::LowPowerOhms4W => LOW_POWER_OHM_SPECS,
        Hp34420aFunction::DryCircuitOhms4W => DRY_CIRCUIT_OHM_SPECS,
    };
    let row = table
        .iter()
        .find(|r| (r.range - range).abs() <= range * 1e-6)?;
    let (ppm_rdg, ppm_rng) = match window {
        Hp34420aCalWindow::Hours24 => row.h24,
        Hp34420aCalWindow::Days90 => row.d90,
        Hp34420aCalWindow::Year1 => row.y1,
    };
    let abs_si = (ppm_rdg * 1e-6) * mag + (ppm_rng * 1e-6) * range;
    let total_ppm = if mag > 0.0 {
        (abs_si / mag) * 1e6
    } else {
        ppm_rng
    };
    Some(Hp34420aUncertainty {
        range,
        ppm_of_reading: ppm_rdg,
        ppm_of_range: ppm_rng,
        total_ppm,
        total_abs_si: abs_si,
        window,
    })
}
