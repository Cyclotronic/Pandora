//! Datron 4708 / 4808 options, functions, range tables and resistance range base.

use super::DatronError;
use crate::CalFunction;
use serde::{Deserialize, Serialize};

const DATRON_OHM_DECADES: [f64; 8] = [10.0, 100.0, 1.0e3, 10.0e3, 100.0e3, 1.0e6, 10.0e6, 100.0e6];

/// Hardware options available across the Datron 4708 and 4808 families.
/// Note: on 4708, physical Option 30 bundles DCI/ACI + Resistance (`Opt40Current` + `Opt50Resistance`)
/// while Option 10/20 include 1000 V (`Opt30Hv1000V`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatronOption {
    /// Option 10: DC Voltage (`100 µV..200 V` on 4808; `100 µV..1000 V` on 4708).
    Opt10Dcv,
    /// Option 20: AC Voltage (`1 mV..200 V` on 4808; `1 mV..1000 V` on 4708).
    Opt20Acv,
    /// Option 30 (4808) / Standard HV (4708 Opt 10/20): `1000 V` DCV & ACV high-voltage amplifier.
    Opt30Hv1000V,
    /// Option 40 (4808) / Option 30 (4708): DC & AC Current (`100 µA..1 A` / `2 A`).
    Opt40Current,
    /// Option 50 (4808) / Option 30 (4708): Cardinal Resistance (`10 Ω..100 MΩ`).
    Opt50Resistance,
    /// Option 60 (4808) / Slave Model 4600 (4708 fw >= 5.00 with Opt 30 + Opt 10/20):
    /// `10 A` transconductance range (`R6`, up to `±11 A` / `20 kHz`) via rear-bus Model 4600.
    Opt60Current10A,
    /// Option 70 (4808 only): `10 Hz..30 MHz` Wideband AC option.
    Opt70Wideband,
}

impl DatronOption {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Opt10Dcv => "Opt 10 DCV",
            Self::Opt20Acv => "Opt 20 ACV",
            Self::Opt30Hv1000V => "Opt 30 1kV HV",
            Self::Opt40Current => "Opt 40 DCI/ACI",
            Self::Opt50Resistance => "Opt 50 Ohms",
            Self::Opt60Current10A => "Opt 60 10A",
            Self::Opt70Wideband => "Opt 70 Wideband",
        }
    }
}

/// Datron `F0..F4` function code.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatronFunction {
    /// `F0`: DC Voltage (`V`).
    DcVolts = 0,
    /// `F1`: AC Voltage (`V~`).
    AcVolts = 1,
    /// `F2`: DC Current (`A`).
    DcCurrent = 2,
    /// `F3`: AC Current (`A~`).
    AcCurrent = 3,
    /// `F4`: Cardinal Resistance (`R`).
    Resistance = 4,
}

impl DatronFunction {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::DcVolts),
            1 => Some(Self::AcVolts),
            2 => Some(Self::DcCurrent),
            3 => Some(Self::AcCurrent),
            4 => Some(Self::Resistance),
            _ => None,
        }
    }

    pub const fn to_cal_function(self, remote_sense: bool) -> CalFunction {
        match self {
            Self::DcVolts => CalFunction::DcVolts,
            Self::AcVolts => CalFunction::AcVolts,
            Self::DcCurrent => CalFunction::DcCurrent,
            Self::AcCurrent => CalFunction::AcCurrent,
            Self::Resistance => {
                if remote_sense {
                    CalFunction::Resistance4W
                } else {
                    CalFunction::Resistance2W
                }
            }
        }
    }

    /// Formats a Datron `(function, range_code)` pair into a human-readable metrology range label
    /// such as `"10 V"`, `"100 mA"`, or `"10 kΩ"`.
    pub fn format_range_human(
        self,
        range_code: u8,
        autorange: bool,
        res_base: DatronResistanceRangeBase,
    ) -> String {
        let r_tag = if autorange {
            format!("r{range_code}")
        } else {
            format!("R{range_code}")
        };
        let nom = match self {
            Self::DcVolts => match range_code {
                1 => Some("100 µV"),
                2 => Some("1 mV"),
                3 => Some("10 mV"),
                4 => Some("100 mV"),
                5 => Some("1 V"),
                6 => Some("10 V"),
                7 => Some("100 V"),
                8 => Some("1000 V"),
                _ => None,
            },
            Self::AcVolts => match range_code {
                2 => Some("1 mV"),
                3 => Some("10 mV"),
                4 => Some("100 mV"),
                5 => Some("1 V"),
                6 => Some("10 V"),
                7 => Some("100 V"),
                8 => Some("1000 V"),
                _ => None,
            },
            Self::DcCurrent | Self::AcCurrent => match range_code {
                1 => Some("100 µA"),
                2 => Some("1 mA"),
                3 => Some("10 mA"),
                4 => Some("100 mA"),
                5 => Some("1 A"),
                6 => Some("10 A"),
                _ => None,
            },
            Self::Resistance => match res_base.nominal_ohms_for_range_code(range_code) {
                Some(v) if v < 999.0 => return format!("{v:.0} Ω"),
                Some(v) if v < 999_000.0 => return format!("{:.0} kΩ", v / 1.0e3),
                Some(v) => return format!("{:.0} MΩ", v / 1.0e6),
                None => None,
            },
        };
        match nom {
            Some(lbl) => lbl.to_string(),
            None => r_tag,
        }
    }
}

/// Hardware range-code base for `F4` Resistance (`10 Ω..100 MΩ`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum DatronResistanceRangeBase {
    /// Standard mapping (`R2` = `10 Ω` .. `R9` = `100 MΩ`).
    #[default]
    R2ToR9,
    /// Alternate firmware mapping (`R1` = `10 Ω` .. `R8` = `100 MΩ`).
    R1ToR8,
}

impl DatronResistanceRangeBase {
    pub const fn all_range_codes(self) -> [u8; 8] {
        match self {
            Self::R2ToR9 => [2, 3, 4, 5, 6, 7, 8, 9],
            Self::R1ToR8 => [1, 2, 3, 4, 5, 6, 7, 8],
        }
    }

    pub const fn range_code_for_decade_index(self, decade_idx: usize) -> Option<u8> {
        if decade_idx >= 8 {
            return None;
        }
        match self {
            Self::R2ToR9 => Some((decade_idx as u8) + 2),
            Self::R1ToR8 => Some((decade_idx as u8) + 1),
        }
    }

    pub fn nominal_ohms_for_range_code(self, range_code: u8) -> Option<f64> {
        let idx = match self {
            Self::R2ToR9 if (2..=9).contains(&range_code) => (range_code - 2) as usize,
            Self::R1ToR8 if (1..=8).contains(&range_code) => (range_code - 1) as usize,
            _ => return None,
        };
        Some(DATRON_OHM_DECADES[idx])
    }

    pub fn range_code_for_nominal_ohms(self, nominal_ohms: f64) -> Result<u8, DatronError> {
        for (idx, &nom) in DATRON_OHM_DECADES.iter().enumerate() {
            if (nominal_ohms - nom).abs() <= nom * 0.05 {
                return Ok(self.range_code_for_decade_index(idx).unwrap());
            }
        }
        Err(DatronError::InvalidParameter(format!(
            "unsupported Datron cardinal resistance `{nominal_ohms} Ω` (expected 10 Ω..100 MΩ decade)"
        )))
    }
}

pub(super) const fn datron_range_lsb_exp10(func: DatronFunction, range_code: u8) -> Option<i32> {
    match func {
        DatronFunction::DcVolts => match range_code {
            1..=4 => Some(-8),
            5 => Some(-7),
            6 => Some(-6),
            7 => Some(-5),
            8 => Some(-4),
            _ => None,
        },
        DatronFunction::AcVolts => match range_code {
            2 => Some(-9),
            3 => Some(-8),
            4 => Some(-7),
            5 => Some(-6),
            6 => Some(-5),
            7 => Some(-4),
            8 => Some(-3),
            _ => None,
        },
        DatronFunction::DcCurrent | DatronFunction::AcCurrent => match range_code {
            1 => Some(-10),
            2 => Some(-9),
            3 => Some(-8),
            4 => Some(-7),
            5 => Some(-6),
            6 => Some(-5),
            _ => None,
        },
        DatronFunction::Resistance => None,
    }
}
