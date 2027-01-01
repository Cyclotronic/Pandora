//! High-level IEEE-488.1 operations for the Fluke 5450A Resistance Calibrator,
//! including characterized `VALUE;` readback, 2-Wire Enhancement, and SPCAL EAROM adjustment.

use super::{
    build_entry_cmd, build_output_cmd, build_personality_cmd, parse_value_reply,
    snap_to_5450a_cardinal, Fluke5450aCalSwitchState, Fluke5450aDriver, Fluke5450aError,
    Fluke5450aLiveState, Fluke5450aOutputState, Fluke5450aStatus,
};
use chrono::Utc;
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};

/// Result of a volatile 2-Wire Enhancement sequence on the Fluke 5450A.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5450aTwoWireEnhancementResult {
    pub entered_short_ohms: f64,
    pub verified_short_ohms: Option<f64>,
    pub status: Fluke5450aStatus,
}

/// Result of a single non-volatile SPCAL EAROM adjustment step on the Fluke 5450A.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5450aSpcalStepResult {
    pub nominal_ohms: f64,
    pub two_wire: bool,
    pub previous_ohms: Option<f64>,
    pub entered_actual_ohms: f64,
    pub verified_ohms: Option<f64>,
    pub change_display: String,
    pub status: Fluke5450aStatus,
}

impl<S: GpibSession + ?Sized> Fluke5450aDriver<'_, S> {
    /// Queries `STAT;` and returns the parsed 50-character instrument status.
    pub fn query_status(&mut self) -> Result<Fluke5450aStatus, Fluke5450aError> {
        let reply = self.session.query("STAT;", self.timeout)?;
        Fluke5450aStatus::parse(&reply)
    }

    /// Queries `VALUE;` and returns the actual EAROM-characterized resistance in ohms
    /// (`None` when the output is `OPEN`).
    pub fn query_value(&mut self) -> Result<Option<f64>, Fluke5450aError> {
        let reply = self.session.query("VALUE;", self.timeout)?;
        parse_value_reply(&reply)
    }

    /// Polls both `STAT;` and `VALUE;` into a [`Fluke5450aLiveState`] snapshot.
    pub fn poll_live_state(&mut self) -> Result<Fluke5450aLiveState, Fluke5450aError> {
        let status = self.query_status()?;
        let val = self.query_value()?;
        let output_state = match val {
            None => Fluke5450aOutputState::Open,
            Some(v) if v.abs() < 0.2 => Fluke5450aOutputState::Short,
            Some(v) => snap_to_5450a_cardinal(v)
                .map(Fluke5450aOutputState::Cardinal)
                .unwrap_or(Fluke5450aOutputState::Cardinal(v)),
        };
        self.output_engaged = !matches!(output_state, Fluke5450aOutputState::Open);
        Ok(Fluke5450aLiveState {
            updated_at: Utc::now(),
            personality: status.personality,
            mode: status.mode,
            output_state,
            characterized_ohms: val,
            display_value: status.display_value,
            multiplier: status.multiplier,
            error_units: status.error_units,
            cal_switch: status.cal_switch,
            ext_guard: status.ext_guard,
            two_wire_comp: status.two_wire_comp,
            error_flag: status.error_flag,
        })
    }

    /// Disconnects the resistor network (`OPEN;`) — safe standby state.
    pub fn select_open(&mut self) -> Result<(), Fluke5450aError> {
        self.session.write("OPEN;", self.timeout)?;
        self.output_engaged = false;
        Ok(())
    }

    /// Resets the instrument to `OUTPUT MODE`, `OPEN`, `X1`, `PPM`, `2 WIRE COMP OFF`, `EXT GUARD OFF`.
    pub fn clear(&mut self) -> Result<(), Fluke5450aError> {
        self.session.write("CLEAR;", self.timeout)?;
        self.output_engaged = false;
        Ok(())
    }

    /// Enables or disables 2-Wire Compensation (`2 WIRE COMP ON;` / `2 WIRE COMP OFF;`).
    pub fn set_two_wire_comp(&mut self, enabled: bool) -> Result<(), Fluke5450aError> {
        let cmd = if enabled {
            "2 WIRE COMP ON;"
        } else {
            "2 WIRE COMP OFF;"
        };
        self.session.write(cmd, self.timeout)?;
        Ok(())
    }

    /// Enables or disables External Guard (`EXT GUARD ON;` / `EXT GUARD OFF;`).
    pub fn set_ext_guard(&mut self, enabled: bool) -> Result<(), Fluke5450aError> {
        let cmd = if enabled {
            "EXT GUARD ON;"
        } else {
            "EXT GUARD OFF;"
        };
        self.session.write(cmd, self.timeout)?;
        Ok(())
    }

    /// Selects the near-0 Ω short (`SHORT;`) and returns the characterized `VALUE;` readback.
    pub fn select_short(&mut self) -> Result<f64, Fluke5450aError> {
        self.session.write("SHORT;", self.timeout)?;
        self.output_engaged = true;
        let status = self.query_status()?;
        if status.error_flag {
            return Err(Fluke5450aError::InstrumentErrorFlag {
                context: "SHORT;".into(),
                status,
            });
        }
        let val = self.query_value()?.unwrap_or(0.0);
        Ok(val)
    }

    /// Selects one of the 17 cardinal resistances (`OUTPUT <nominal>;`), verifies no error flag,
    /// and returns the actual EAROM-characterized resistance from `VALUE;`.
    pub fn select_resistance(&mut self, nominal_ohms: f64) -> Result<f64, Fluke5450aError> {
        let cmd = build_output_cmd(nominal_ohms)?;
        self.session.write(&cmd, self.timeout)?;
        self.output_engaged = true;
        let status = self.query_status()?;
        if status.error_flag {
            return Err(Fluke5450aError::InstrumentErrorFlag {
                context: cmd,
                status,
            });
        }
        let val = self.query_value()?.ok_or_else(|| {
            Fluke5450aError::Protocol(format!(
                "VALUE; returned OPEN after selecting {nominal_ohms} Ω"
            ))
        })?;
        Ok(val)
    }

    /// Executes the volatile 2-Wire Enhancement procedure (valid 24 hours until power-cycle).
    ///
    /// Safety: Verifies that the rear-panel CALIBRATION switch is `DISABLED` so that
    /// `ENTRY` / `ENTER` updates only the volatile 2-wire offset and never overwrites EAROM.
    ///
    /// OEM sequence (Fluke 5450A Instruction Manual §2-20 & Table 2-7):
    /// `SHORT;` -> `2 WIRE COMP ON;` -> `ENTRY <dmm_short_ohms>;` (enters reading and leaves
    /// instrument in `ERROR` mode displaying offset delta) -> `ENTRY MODE;` -> `ENTER;`
    /// (commits the entered offset as the new volatile 2-wire compensation value).
    pub fn run_two_wire_enhancement(
        &mut self,
        dmm_short_reading_ohms: f64,
    ) -> Result<Fluke5450aTwoWireEnhancementResult, Fluke5450aError> {
        if !dmm_short_reading_ohms.is_finite()
            || dmm_short_reading_ohms < 0.0
            || dmm_short_reading_ohms > 10.0
        {
            return Err(Fluke5450aError::InvalidParameter(format!(
                "2-Wire Enhancement short reading must be in 0.0..=10.0 Ω, got {dmm_short_reading_ohms}"
            )));
        }

        let pre_status = self.query_status()?;
        if pre_status.cal_switch != Fluke5450aCalSwitchState::Disabled {
            return Err(Fluke5450aError::CalSwitchStateMismatch {
                expected: "DISABLED (rear-panel CALIBRATION switch must be DISABLE for volatile 2-Wire Enhancement)",
                actual: pre_status.cal_switch,
            });
        }

        self.session.write("SHORT;", self.timeout)?;
        self.output_engaged = true;
        self.session.write("2 WIRE COMP ON;", self.timeout)?;
        // Extended IEEE-488 command `ENTRY <number>;` enters the value and transitions to ERROR mode.
        let entry_cmd = build_entry_cmd(dmm_short_reading_ohms)?;
        self.session.write(&entry_cmd, self.timeout)?;
        let mid_status = self.query_status()?;
        if mid_status.error_flag {
            return Err(Fluke5450aError::InstrumentErrorFlag {
                context: format!("2-Wire Enhancement {entry_cmd}"),
                status: mid_status,
            });
        }
        // §2-20 step 7: ENTRY MODE -> ENTER stores the entered offset as the volatile 2W offset.
        self.session.write("ENTRY MODE;", self.timeout)?;
        self.session.write("ENTER;", self.timeout)?;

        let post_status = self.query_status()?;
        if post_status.error_flag {
            return Err(Fluke5450aError::InstrumentErrorFlag {
                context: "2-Wire Enhancement commit".into(),
                status: post_status,
            });
        }
        let verified_short_ohms = self.query_value()?;
        Ok(Fluke5450aTwoWireEnhancementResult {
            entered_short_ohms: dmm_short_reading_ohms,
            verified_short_ohms,
            status: post_status,
        })
    }

    /// Programs a single non-volatile EAROM resistance constant using SPCAL mode.
    ///
    /// Safety (Fluke 5450A Instruction Manual §§2-9, 4-27, 4-37 & Table 2-7):
    /// - Verifies that `STAT;` reports `SPCAL` specifically (rear-panel `NORMAL/SP CAL` = `SP CAL`
    ///   and `CALIBRATION` = `ENABLE`). Standard `CAL` (`NORMAL`) mode reconfigures internal
    ///   resistors into ratio dividers (`CAL1`/`CAL2`) and is rejected here.
    /// - Passing `nominal_ohms == 0.0` adjusts the 2-wire `SHORT` offset and requires
    ///   `two_wire == true` (the 4-wire short is not calibrated per §4-27).
    /// - Uses the extended `ENTRY <actual_ohms>;` command, which writes the constant into EAROM
    ///   and transitions directly to `ERROR` mode displaying the shift from the prior constant.
    pub fn spcal_adjust_point(
        &mut self,
        nominal_ohms: f64,
        actual_ohms: f64,
        two_wire: bool,
    ) -> Result<Fluke5450aSpcalStepResult, Fluke5450aError> {
        if !actual_ohms.is_finite() || actual_ohms < 0.0 {
            return Err(Fluke5450aError::InvalidParameter(format!(
                "Invalid SPCAL actual resistance: {actual_ohms}"
            )));
        }

        let pre_status = self.query_status()?;
        if pre_status.cal_switch != Fluke5450aCalSwitchState::SpCal {
            return Err(Fluke5450aError::CalSwitchStateMismatch {
                expected: "SPCAL (rear-panel NORMAL/SP CAL = SP CAL and CALIBRATION = ENABLE)",
                actual: pre_status.cal_switch,
            });
        }

        let is_short = nominal_ohms.abs() < 1e-6;
        if is_short && !two_wire {
            return Err(Fluke5450aError::InvalidParameter(
                "Fluke 5450A 4-wire SHORT is not calibrated; enable 2-Wire Comp to adjust the 2-wire SHORT offset".into(),
            ));
        }
        let target_nominal = if is_short {
            0.0
        } else {
            snap_to_5450a_cardinal(nominal_ohms)
                .ok_or(Fluke5450aError::InvalidCardinalPoint(nominal_ohms))?
        };

        // Sanity guard: prevent accidental order-of-magnitude typo from corrupting EAROM.
        if !is_short {
            let rel_err = (actual_ohms - target_nominal).abs() / target_nominal;
            if rel_err > 0.02 {
                return Err(Fluke5450aError::InvalidParameter(format!(
                    "SPCAL actual value {actual_ohms} Ω differs from nominal {target_nominal} Ω by {:.2}% (> 2% safety guard)",
                    rel_err * 100.0
                )));
            }
        } else if actual_ohms > 10.0 {
            return Err(Fluke5450aError::InvalidParameter(format!(
                "SPCAL SHORT actual value {actual_ohms} Ω exceeds 10 Ω safety guard"
            )));
        }

        self.set_two_wire_comp(two_wire)?;
        if is_short {
            self.session.write("SHORT;", self.timeout)?;
        } else {
            let out_cmd = build_output_cmd(target_nominal)?;
            self.session.write(&out_cmd, self.timeout)?;
        }
        self.output_engaged = true;
        let previous_ohms = self.query_value()?;

        // Extended IEEE-488 command `ENTRY <actual_ohms>;` writes EAROM in SPCAL mode and
        // leaves the instrument in ERROR mode displaying the shift from the prior value.
        let entry_cmd = build_entry_cmd(actual_ohms)?;
        self.session.write(&entry_cmd, self.timeout)?;

        // Read back the displayed shift in ERROR mode before returning to OUTPUT mode.
        let err_status = self.query_status()?;
        if err_status.error_flag {
            return Err(Fluke5450aError::InstrumentErrorFlag {
                context: format!("SPCAL ENTRY ({target_nominal} Ω)"),
                status: err_status,
            });
        }
        let change_display = err_status.display_value.clone();

        // Return to OUTPUT mode by re-selecting the point and confirming VALUE; readback.
        if is_short {
            self.session.write("SHORT;", self.timeout)?;
        } else {
            let out_cmd = build_output_cmd(target_nominal)?;
            self.session.write(&out_cmd, self.timeout)?;
        }
        let post_status = self.query_status()?;
        let verified_ohms = self.query_value()?;

        Ok(Fluke5450aSpcalStepResult {
            nominal_ohms: target_nominal,
            two_wire,
            previous_ohms,
            entered_actual_ohms: actual_ohms,
            verified_ohms,
            change_display,
            status: post_status,
        })
    }

    /// Programs the 8-character power-up/status personality string (`PERSONALITY <text>;`).
    ///
    /// Safety (Fluke 5450A Instruction Manual Table 2-7 & §4-36):
    /// Verifies that the rear-panel CALIBRATION switch is ENABLED (`CAL` or `SPCAL`) before
    /// sending `PERSONALITY <text>;`.
    pub fn set_personality(&mut self, text: &str) -> Result<Fluke5450aStatus, Fluke5450aError> {
        let cmd = build_personality_cmd(text)?;
        let pre_status = self.query_status()?;
        if !pre_status.cal_switch.is_earom_writable() {
            return Err(Fluke5450aError::CalSwitchStateMismatch {
                expected:
                    "CAL or SPCAL (rear-panel CALIBRATION switch must be ENABLED for PERSONALITY)",
                actual: pre_status.cal_switch,
            });
        }
        self.session.write(&cmd, self.timeout)?;
        let status = self.query_status()?;
        if status.error_flag {
            return Err(Fluke5450aError::InstrumentErrorFlag {
                context: cmd,
                status,
            });
        }
        Ok(status)
    }
}
