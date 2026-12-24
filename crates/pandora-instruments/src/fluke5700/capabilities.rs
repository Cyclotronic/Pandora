//! Fluke 5700A / 5720A / 5730A current post selection and output validation against model limits.

use super::{Fluke5700Driver, FlukeError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrentPostSelection {
    Normal,
    #[default]
    Aux,
    Boost5725A,
}

impl CurrentPostSelection {
    pub const fn scpi_cmd(self) -> &'static str {
        match self {
            Self::Normal => "CUR_POST NORMAL",
            Self::Aux => "CUR_POST AUX",
            Self::Boost5725A => "CUR_POST IB5725",
        }
    }

    pub const fn expected_readback(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Aux => "AUX",
            Self::Boost5725A => "IB5725",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL (OUTPUT HI)",
            Self::Aux => "AUX (<= 2.2 A)",
            Self::Boost5725A => "IB5725 (5725A 11 A)",
        }
    }
}

impl Fluke5700Driver {
    /// Converts a dBm power level (into 50 Ω, the Fluke 57xx Option 03 wideband reference load)
    /// into equivalent RMS voltage (`V_rms = sqrt(50 * 10^((dBm - 30) / 10))`).
    fn dbm_to_vrms_50ohm(dbm: f64) -> Result<f64, FlukeError> {
        let power_w = 10.0_f64.powf((dbm - 30.0) / 10.0);
        let v_rms = (50.0 * power_w).sqrt();
        if !v_rms.is_finite() {
            return Err(FlukeError::Safety(format!(
                "dBm output {dbm} dBm overflows RMS voltage safety limit"
            )));
        }
        Ok(v_rms)
    }

    /// Enforces HP 3458A maximum input protection ratings (`5965-4971E` / `03458-90014`) on any
    /// output programmed or read back from the Fluke 5700A/5720A/5730A before `OPER` is permitted.
    pub fn validate_3458a_safe_output(
        unit: &str,
        value: f64,
        freq_hz: f64,
    ) -> Result<(), FlukeError> {
        if !value.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
            return Err(FlukeError::Safety(format!(
                "Non-finite or invalid output parameters: value={value}, freq_hz={freq_hz}"
            )));
        }
        if unit.eq_ignore_ascii_case("V") {
            let v_abs = value.abs();
            if v_abs > pandora_transport::HP3458A_MAX_DCV_VOLTS {
                return Err(FlukeError::Safety(format!(
                    "Voltage {value} V exceeds HP 3458A ±{} V maximum rated input",
                    pandora_transport::HP3458A_MAX_DCV_VOLTS
                )));
            }
            if freq_hz > 0.0 {
                let v_pk = v_abs * std::f64::consts::SQRT_2;
                let v_hz = v_abs * freq_hz;
                if v_abs > pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS
                    || v_pk > pandora_transport::HP3458A_MAX_PEAK_VOLTS
                {
                    return Err(FlukeError::Safety(format!(
                        "AC voltage {v_abs} V RMS ({v_pk:.1} V pk) @ {freq_hz} Hz exceeds HP 3458A {} V RMS / {} V peak rating",
                        pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS,
                        pandora_transport::HP3458A_MAX_PEAK_VOLTS
                    )));
                }
                if v_hz > pandora_transport::HP3458A_MAX_VOLT_HZ {
                    return Err(FlukeError::Safety(format!(
                        "AC output {v_abs} V @ {freq_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {:.1e} V*Hz limit",
                        pandora_transport::HP3458A_MAX_VOLT_HZ
                    )));
                }
                if v_abs > 120.0 && freq_hz > pandora_transport::HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(FlukeError::Safety(format!(
                        "AC output {v_abs} V @ {freq_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                    )));
                }
            }
        } else if unit.eq_ignore_ascii_case("DBM") {
            let v_rms = Self::dbm_to_vrms_50ohm(value)?;
            let v_pk = v_rms * std::f64::consts::SQRT_2;
            if v_rms > pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS
                || v_pk > pandora_transport::HP3458A_MAX_PEAK_VOLTS
            {
                return Err(FlukeError::Safety(format!(
                    "dBm output {value} dBm ({v_rms:.3} V RMS, {v_pk:.1} V pk into 50 Ω) exceeds HP 3458A {} V RMS / {} V peak rating",
                    pandora_transport::HP3458A_MAX_ACV_RMS_VOLTS,
                    pandora_transport::HP3458A_MAX_PEAK_VOLTS
                )));
            }
            if freq_hz > 0.0 {
                let v_hz = v_rms * freq_hz;
                if v_hz > pandora_transport::HP3458A_MAX_VOLT_HZ {
                    return Err(FlukeError::Safety(format!(
                        "dBm output {value} dBm ({v_rms:.3} V RMS) @ {freq_hz} Hz ({v_hz:.2e} V*Hz) exceeds HP 3458A {:.1e} V*Hz limit",
                        pandora_transport::HP3458A_MAX_VOLT_HZ
                    )));
                }
                if v_rms > 120.0 && freq_hz > pandora_transport::HP3458A_HV_AC_MAX_FREQ_HZ {
                    return Err(FlukeError::Safety(format!(
                        "dBm output {value} dBm ({v_rms:.3} V RMS) @ {freq_hz} Hz exceeds HP 3458A 100 kHz high-voltage bandwidth limit"
                    )));
                }
            }
        } else if unit.eq_ignore_ascii_case("A") {
            if value.abs() > pandora_transport::FLUKE_MAINFRAME_MAX_AMPS {
                return Err(FlukeError::Safety(format!(
                    "Current {value} A exceeds {} A mainframe limit",
                    pandora_transport::FLUKE_MAINFRAME_MAX_AMPS
                )));
            }
        } else if !unit.eq_ignore_ascii_case("OHM") {
            return Err(FlukeError::Safety(format!(
                "Unrecognized output unit `{unit}` cannot be validated against HP 3458A input limits"
            )));
        }
        Ok(())
    }

    pub fn validate_output_for_mode(
        &self,
        unit: &str,
        value: f64,
        freq_hz: f64,
    ) -> Result<(), FlukeError> {
        if !self.extended_standards_mode {
            return Self::validate_3458a_safe_output(unit, value, freq_hz);
        }
        if !value.is_finite() || !freq_hz.is_finite() || freq_hz < 0.0 {
            return Err(FlukeError::Safety(format!(
                "Non-finite or invalid output parameters: value={value}, freq_hz={freq_hz}"
            )));
        }
        if unit.eq_ignore_ascii_case("V") {
            if value.abs() > 1100.0 {
                return Err(FlukeError::Safety(format!(
                    "Voltage {value} V exceeds 1100 V calibrator / 5790A / 752A limit"
                )));
            }
        } else if unit.eq_ignore_ascii_case("DBM") {
            let v_rms = Self::dbm_to_vrms_50ohm(value)?;
            if v_rms > 1100.0 {
                return Err(FlukeError::Safety(format!(
                    "dBm output {value} dBm ({v_rms:.3} V RMS into 50 Ω) exceeds 1100 V calibrator / 5790A / 752A limit"
                )));
            }
        } else if unit.eq_ignore_ascii_case("A") {
            if value.abs() > 11.0 {
                return Err(FlukeError::Safety(format!(
                    "Current {value} A exceeds 11 A 5725A limit"
                )));
            }
        } else if !unit.eq_ignore_ascii_case("OHM") {
            return Err(FlukeError::Safety(format!(
                "Unrecognized output unit `{unit}` cannot be validated against calibrator output limits"
            )));
        }
        Ok(())
    }
}
