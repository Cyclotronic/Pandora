//! Hardware capabilities, discrete ranges, NPLC steps, and input safety limits
//! for the Siglent SDM3065X 6½-Digit Digital Multimeter.

use super::SiglentSdm3065xError;
use serde::{Deserialize, Serialize};

/// Siglent SDM3065X DC Voltage hardware ranges (V).
pub const SDM3065X_DCV_RANGES_V: [f64; 5] = [0.2, 2.0, 20.0, 200.0, 1000.0];
/// Siglent SDM3065X AC Voltage hardware ranges (V rms).
pub const SDM3065X_ACV_RANGES_V: [f64; 5] = [0.2, 2.0, 20.0, 200.0, 750.0];
/// Siglent SDM3065X DC Current hardware ranges (A).
pub const SDM3065X_DCI_RANGES_A: [f64; 6] = [200e-6, 2e-3, 20e-3, 200e-3, 2.0, 10.0];
/// Siglent SDM3065X AC Current hardware ranges (A rms).
pub const SDM3065X_ACI_RANGES_A: [f64; 6] = [200e-6, 2e-3, 20e-3, 200e-3, 2.0, 10.0];
/// Siglent SDM3065X 2-wire Resistance hardware ranges (Ω).
pub const SDM3065X_OHM2W_RANGES: [f64; 7] = [200.0, 2e3, 20e3, 200e3, 2e6, 10e6, 100e6];
/// Siglent SDM3065X 4-wire Resistance hardware ranges (Ω).
pub const SDM3065X_OHM4W_RANGES: [f64; 7] = [200.0, 2e3, 20e3, 200e3, 2e6, 10e6, 100e6];

/// Documented discrete NPLC values supported by the Siglent SDM3065X.
pub const SDM3065X_VALID_NPLC: [f64; 6] = [0.005, 0.05, 0.5, 1.0, 10.0, 100.0];
pub const SDM3065X_MIN_NPLC: f64 = 0.005;
pub const SDM3065X_MAX_NPLC: f64 = 100.0;

/// Hardware input protection ceilings.
pub const SDM3065X_MAX_DCV_V: f64 = 1000.0;
pub const SDM3065X_MAX_ACV_RMS_V: f64 = 750.0;
pub const SDM3065X_MAX_CURRENT_A: f64 = 10.0;
pub const SDM3065X_MAX_OHMS: f64 = 100e6;

/// SCPI overload sentinel threshold (`+9.90000000E+37`).
pub const SDM3065X_OVERLOAD_THRESHOLD: f64 = 9.0e37;

/// Measurement functions supported by the Siglent SDM3065X.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiglentSdm3065xFunction {
    #[default]
    DcVolts,
    AcVolts,
    DcCurrent,
    AcCurrent,
    Resistance2W,
    Resistance4W,
    Capacitance,
    Frequency,
    Period,
    Continuity,
    Diode,
    Temperature,
}

impl SiglentSdm3065xFunction {
    /// SCPI `CONF:<token>` subsystem name.
    pub const fn scpi_conf_token(self) -> &'static str {
        match self {
            Self::DcVolts => "VOLT:DC",
            Self::AcVolts => "VOLT:AC",
            Self::DcCurrent => "CURR:DC",
            Self::AcCurrent => "CURR:AC",
            Self::Resistance2W => "RES",
            Self::Resistance4W => "FRES",
            Self::Capacitance => "CAP",
            Self::Frequency => "FREQ",
            Self::Period => "PER",
            Self::Continuity => "CONT",
            Self::Diode => "DIOD",
            Self::Temperature => "TEMP",
        }
    }

    /// Returns `true` if the function supports an explicit manual range parameter.
    pub const fn supports_manual_range(self) -> bool {
        matches!(
            self,
            Self::DcVolts
                | Self::AcVolts
                | Self::DcCurrent
                | Self::AcCurrent
                | Self::Resistance2W
                | Self::Resistance4W
        )
    }

    /// Returns `true` if the function supports `[SENSe:]<func>:NPLC`.
    pub const fn supports_nplc(self) -> bool {
        matches!(
            self,
            Self::DcVolts | Self::DcCurrent | Self::Resistance2W | Self::Resistance4W
        )
    }

    /// Returns `true` if the function supports `ZERO:AUTO`.
    pub const fn supports_autozero(self) -> bool {
        self.supports_nplc()
    }

    /// Returns `true` if the function supports `[SENSe:]<func>:NULL:STATe` / `:NULL:VALue`
    /// (SDM3065X Programming Guide §§6.2–6.7).
    pub const fn supports_null(self) -> bool {
        !matches!(self, Self::Continuity | Self::Diode)
    }

    pub const fn unit_label(self) -> &'static str {
        match self {
            Self::DcVolts => "V DC",
            Self::AcVolts => "V AC",
            Self::DcCurrent => "A DC",
            Self::AcCurrent => "A AC",
            Self::Resistance2W => "Ω (2W)",
            Self::Resistance4W => "Ω (4W)",
            Self::Capacitance => "F",
            Self::Frequency => "Hz",
            Self::Period => "s",
            Self::Continuity => "Ω",
            Self::Diode => "V",
            Self::Temperature => "°C",
        }
    }

    pub fn from_scpi_func(raw: &str) -> Option<Self> {
        let up = raw
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_ascii_uppercase();
        if up.starts_with("VOLT:AC") || up == "ACV" {
            Some(Self::AcVolts)
        } else if up.starts_with("VOLT") || up == "DCV" {
            Some(Self::DcVolts)
        } else if up.starts_with("CURR:AC") || up == "ACI" {
            Some(Self::AcCurrent)
        } else if up.starts_with("CURR") || up == "DCI" {
            Some(Self::DcCurrent)
        } else if up.starts_with("FRES") || up == "OHMF" || up == "RES4W" {
            Some(Self::Resistance4W)
        } else if up.starts_with("RES") || up == "OHM" || up == "RES2W" {
            Some(Self::Resistance2W)
        } else if up.starts_with("CAP") {
            Some(Self::Capacitance)
        } else if up.starts_with("FREQ") {
            Some(Self::Frequency)
        } else if up.starts_with("PER") {
            Some(Self::Period)
        } else if up.starts_with("CONT") {
            Some(Self::Continuity)
        } else if up.starts_with("DIOD") {
            Some(Self::Diode)
        } else if up.starts_with("TEMP") {
            Some(Self::Temperature)
        } else {
            None
        }
    }
}

/// Auto-zero mode for `ZERO:AUTO`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiglentSdm3065xAutozero {
    Off,
    #[default]
    On,
    Once,
}

impl SiglentSdm3065xAutozero {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::On => "ON",
            Self::Once => "ONCE",
        }
    }
}

/// Trigger source for `TRIG:SOUR`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiglentSdm3065xTriggerSource {
    #[default]
    Immediate,
    Bus,
    External,
}

impl SiglentSdm3065xTriggerSource {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Immediate => "IMM",
            Self::Bus => "BUS",
            Self::External => "EXT",
        }
    }
}

/// Returns the discrete hardware range slice for `func`.
pub const fn ranges_for_function(func: SiglentSdm3065xFunction) -> &'static [f64] {
    match func {
        SiglentSdm3065xFunction::DcVolts => &SDM3065X_DCV_RANGES_V,
        SiglentSdm3065xFunction::AcVolts => &SDM3065X_ACV_RANGES_V,
        SiglentSdm3065xFunction::DcCurrent => &SDM3065X_DCI_RANGES_A,
        SiglentSdm3065xFunction::AcCurrent => &SDM3065X_ACI_RANGES_A,
        SiglentSdm3065xFunction::Resistance2W => &SDM3065X_OHM2W_RANGES,
        SiglentSdm3065xFunction::Resistance4W => &SDM3065X_OHM4W_RANGES,
        _ => &[],
    }
}

/// Snaps a requested NPLC value to the nearest discrete SDM3065X integration step
/// (`0.005`, `0.05`, `0.5`, `1`, `10`, `100`).
pub fn snap_sdm3065x_nplc(requested: f64) -> f64 {
    if !requested.is_finite() || requested <= SDM3065X_MIN_NPLC {
        return SDM3065X_MIN_NPLC;
    }
    if requested >= SDM3065X_MAX_NPLC {
        return SDM3065X_MAX_NPLC;
    }
    let mut best = SDM3065X_VALID_NPLC[0];
    let mut best_dist = (requested.ln() - best.ln()).abs();
    for &cand in &SDM3065X_VALID_NPLC[1..] {
        let d = (requested.ln() - cand.ln()).abs();
        if d < best_dist {
            best = cand;
            best_dist = d;
        }
    }
    best
}

/// Validates that a requested measurement magnitude does not exceed SDM3065X hardware input limits.
pub fn validate_input_limits(
    func: SiglentSdm3065xFunction,
    magnitude: f64,
) -> Result<(), SiglentSdm3065xError> {
    if !magnitude.is_finite() {
        return Err(SiglentSdm3065xError::InvalidParameter(
            "Non-finite measurement magnitude".to_string(),
        ));
    }
    let mag = magnitude.abs();
    match func {
        SiglentSdm3065xFunction::DcVolts if mag > SDM3065X_MAX_DCV_V * 1.0001 => {
            Err(SiglentSdm3065xError::InputLimitExceeded(format!(
                "{mag} V exceeds Siglent SDM3065X 1000 V DC ceiling"
            )))
        }
        SiglentSdm3065xFunction::AcVolts if mag > SDM3065X_MAX_ACV_RMS_V * 1.0001 => {
            Err(SiglentSdm3065xError::InputLimitExceeded(format!(
                "{mag} V rms exceeds Siglent SDM3065X 750 V AC ceiling"
            )))
        }
        SiglentSdm3065xFunction::DcCurrent | SiglentSdm3065xFunction::AcCurrent
            if mag > SDM3065X_MAX_CURRENT_A * 1.0001 =>
        {
            Err(SiglentSdm3065xError::InputLimitExceeded(format!(
                "{mag} A exceeds Siglent SDM3065X 10 A fused current ceiling"
            )))
        }
        SiglentSdm3065xFunction::Resistance2W | SiglentSdm3065xFunction::Resistance4W
            if mag > SDM3065X_MAX_OHMS * 1.0001 =>
        {
            Err(SiglentSdm3065xError::InputLimitExceeded(format!(
                "{mag} Ω exceeds Siglent SDM3065X 100 MΩ resistance ceiling"
            )))
        }
        _ => Ok(()),
    }
}

/// Returns the smallest SDM3065X fixed range covering `magnitude`, or the top range if exceeded.
pub fn covering_sdm3065x_range(func: SiglentSdm3065xFunction, magnitude: f64) -> f64 {
    let ranges = ranges_for_function(func);
    if ranges.is_empty() {
        return magnitude.abs();
    }
    let mag = magnitude.abs();
    for &r in ranges {
        if mag <= r * 1.000_001 {
            return r;
        }
    }
    *ranges.last().unwrap_or(&magnitude)
}

/// Formats a Siglent SDM3065X hardware range in human-readable units.
pub fn format_sdm3065x_range_label(func: SiglentSdm3065xFunction, range: f64) -> String {
    match func {
        SiglentSdm3065xFunction::DcVolts | SiglentSdm3065xFunction::AcVolts => {
            if range < 1.0 {
                format!("{:.0} mV", range * 1e3)
            } else {
                format!("{:.0} V", range)
            }
        }
        SiglentSdm3065xFunction::DcCurrent | SiglentSdm3065xFunction::AcCurrent => {
            if range < 1e-3 {
                format!("{:.0} µA", range * 1e6)
            } else if range < 1.0 {
                format!("{:.0} mA", range * 1e3)
            } else {
                format!("{:.0} A", range)
            }
        }
        SiglentSdm3065xFunction::Resistance2W | SiglentSdm3065xFunction::Resistance4W => {
            if range >= 1e6 {
                format!("{:.0} MΩ", range / 1e6)
            } else if range >= 1e3 {
                format!("{:.0} kΩ", range / 1e3)
            } else {
                format!("{:.0} Ω", range)
            }
        }
        _ => format!("{range}"),
    }
}
