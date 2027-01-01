//! Complete typed IEEE-488 ("R2D2") command builders and driver helpers for the
//! Datron / Wavetek 4708 and 4808 Autocal Multifunction Standards (Table 5.4).
//!
//! Covers all documented R2D2 codes including output terminators (`K0..K7`),
//! numeric notation (`L0..L3`), SRQ mask (`Q0..Q2`), safety delay (`D0..D1`),
//! guard (`G0..G1`), boost/beeper (`B0..B1`), wideband function (`F5`), spot
//! frequencies (`T0..T5` and `V4..V8`), calibration triggers (`C0..C8`), and
//! calibration store recall (`X0..X9`).

use super::{parse_datron_value_and_legend, strip_cr_lf, Datron4708Driver, DatronError};
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};

/// Datron `B0` / `B1` boost / beeper control code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatronBoostControl {
    /// `B0`: Off / Normal.
    Off = 0,
    /// `B1`: On / Active.
    On = 1,
}

impl DatronBoostControl {
    pub const fn r2d2_code(self) -> &'static str {
        match self {
            Self::Off => "B0=",
            Self::On => "B1=",
        }
    }
}

/// Datron `D0` / `D1` high-voltage 3-second safety delay control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatronHvDelayMode {
    /// `D0`: Keep 3-second HV safety delay active (default).
    DelayActive = 0,
    /// `D1`: Override 3-second HV safety delay.
    DelayOverride = 1,
}

impl DatronHvDelayMode {
    pub const fn r2d2_code(self) -> &'static str {
        match self {
            Self::DelayActive => "D0=",
            Self::DelayOverride => "D1=",
        }
    }
}

/// Datron `G0` / `G1` guard mode selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatronGuardMode {
    /// `G0`: Local Guard.
    Local = 0,
    /// `G1`: Remote Guard.
    Remote = 1,
}

impl DatronGuardMode {
    pub const fn r2d2_code(self) -> &'static str {
        match self {
            Self::Local => "G0=",
            Self::Remote => "G1=",
        }
    }
}

/// Datron `K0..K7` IEEE-488 output terminator format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatronTerminator {
    /// `K0`: CR + LF + EOI.
    CrLfEoi = 0,
    /// `K1`: CR + LF.
    CrLf = 1,
    /// `K2`: CR + EOI.
    CrEoi = 2,
    /// `K3`: CR.
    Cr = 3,
    /// `K4`: LF + EOI.
    LfEoi = 4,
    /// `K5`: LF.
    Lf = 5,
    /// `K6`: EOI only.
    EoiOnly = 6,
    /// `K7`: No terminator.
    None = 7,
}

impl DatronTerminator {
    pub const fn r2d2_code(self) -> &'static str {
        match self {
            Self::CrLfEoi => "K0=",
            Self::CrLf => "K1=",
            Self::CrEoi => "K2=",
            Self::Cr => "K3=",
            Self::LfEoi => "K4=",
            Self::Lf => "K5=",
            Self::EoiOnly => "K6=",
            Self::None => "K7=",
        }
    }
}

/// Datron `L0..L3` numeric output notation & unit legend format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatronNotation {
    /// `L0`: Scientific notation with unit legend.
    SciWithLegend = 0,
    /// `L1`: Scientific notation without legend.
    SciNoLegend = 1,
    /// `L2`: Engineering notation with unit legend.
    EngWithLegend = 2,
    /// `L3`: Engineering notation without legend.
    EngNoLegend = 3,
}

impl DatronNotation {
    pub const fn r2d2_code(self) -> &'static str {
        match self {
            Self::SciWithLegend => "L0=",
            Self::SciNoLegend => "L1=",
            Self::EngWithLegend => "L2=",
            Self::EngNoLegend => "L3=",
        }
    }
}

/// Datron `Q0..Q2` IEEE-488 SRQ mask selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatronSrqMask {
    /// `Q0`: Enable SRQ on all states.
    AllStates = 0,
    /// `Q1`: Enable SRQ on Overload / Fail only.
    OverloadOrFailOnly = 1,
    /// `Q2`: Disable all SRQs.
    Disabled = 2,
}

impl DatronSrqMask {
    pub const fn r2d2_code(self) -> &'static str {
        match self {
            Self::AllStates => "Q0=",
            Self::OverloadOrFailOnly => "Q1=",
            Self::Disabled => "Q2=",
        }
    }
}

/// Datron `T0..T5` spot frequency selection (4808 / Table 5.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatronSpotFrequency {
    /// `T0`: Cancel spot frequency (revert to 1 kHz).
    Cancel = 0,
    /// `T1`: Recall stored spot frequency 1.
    Spot1 = 1,
    /// `T2`: Recall stored spot frequency 2.
    Spot2 = 2,
    /// `T3`: Recall stored spot frequency 3.
    Spot3 = 3,
    /// `T4`: Recall stored spot frequency 4.
    Spot4 = 4,
    /// `T5`: Recall stored spot frequency 5.
    Spot5 = 5,
}

impl DatronSpotFrequency {
    pub const fn r2d2_code(self) -> &'static str {
        match self {
            Self::Cancel => "T0=",
            Self::Spot1 => "T1=",
            Self::Spot2 => "T2=",
            Self::Spot3 => "T3=",
            Self::Spot4 => "T4=",
            Self::Spot5 => "T5=",
        }
    }
}

/// Datron `C0..C8` calibration / adjustment trigger codes (all require `CalibrationUnlocked` gate
/// and rear `RUN / CALIBRATION ENABLE` switch in `ENABLE` with `W1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatronCalTrigger {
    /// `C0`: Execute CAL and store.
    CalExecute = 0,
    /// `C1`: SET non-nominal external standard preselector.
    SetNonNominal = 1,
    /// `C2`: STD master 10 V reference preselector.
    MasterStd = 2,
    /// `C3`: ±0 polarity zero / pre-cal preselector.
    ZeroPrecal = 3,
    /// `C4`: DC coarse linearity pre-adjustment.
    DcCoarseLinearity = 4,
    /// `C5`: DC fine linearity pre-adjustment.
    DcFineLinearity = 5,
    /// `C6`: Extended calibration trigger 6.
    Cal6 = 6,
    /// `C7`: Extended calibration trigger 7.
    Cal7 = 7,
    /// `C8`: Extended calibration trigger 8.
    Cal8 = 8,
}

impl DatronCalTrigger {
    pub const fn r2d2_code(self) -> &'static str {
        match self {
            Self::CalExecute => "C0=",
            Self::SetNonNominal => "C1=",
            Self::MasterStd => "C2=",
            Self::ZeroPrecal => "C3=",
            Self::DcCoarseLinearity => "C4=",
            Self::DcFineLinearity => "C5=",
            Self::Cal6 => "C6=",
            Self::Cal7 => "C7=",
            Self::Cal8 => "C8=",
        }
    }
}

/// Builds the `F5=` Wideband AC Voltage (Option 70) function selection command.
pub const fn build_wideband_function_cmd() -> &'static str {
    "F5="
}

/// Builds a `V4=`..`V8=` stored spot frequency query command for slot `1..=5`.
pub fn build_spot_frequency_query_cmd(slot: u8) -> Result<&'static str, DatronError> {
    match slot {
        1 => Ok("V4="),
        2 => Ok("V5="),
        3 => Ok("V6="),
        4 => Ok("V7="),
        5 => Ok("V8="),
        _ => Err(DatronError::InvalidParameter(format!(
            "Datron spot frequency slot {slot} out of range 1..=5"
        ))),
    }
}

/// Builds an `X0=`..`X9=` calibration store / aide-memoire / store-selection query command.
pub fn build_cal_store_query_cmd(index: u8) -> Result<&'static str, DatronError> {
    match index {
        0 => Ok("X0="),
        1 => Ok("X1="),
        2 => Ok("X2="),
        3 => Ok("X3="),
        4 => Ok("X4="),
        5 => Ok("X5="),
        6 => Ok("X6="),
        7 => Ok("X7="),
        8 => Ok("X8="),
        9 => Ok("X9="),
        _ => Err(DatronError::InvalidParameter(format!(
            "Datron X store index {index} out of range 0..=9"
        ))),
    }
}

impl<'a, S: GpibSession + ?Sized> Datron4708Driver<'a, S> {
    /// Sets the `B0=` / `B1=` boost/beeper control state.
    pub fn set_boost_control(&mut self, mode: DatronBoostControl) -> Result<(), DatronError> {
        self.write_single_r2d2(mode.r2d2_code())?;
        let _ = self.verify_stb_clean(mode.r2d2_code())?;
        Ok(())
    }

    /// Sets the `D0=` / `D1=` 3-second high-voltage safety delay mode.
    pub fn set_hv_delay_mode(&mut self, mode: DatronHvDelayMode) -> Result<(), DatronError> {
        self.write_single_r2d2(mode.r2d2_code())?;
        let _ = self.verify_stb_clean(mode.r2d2_code())?;
        Ok(())
    }

    /// Sets the `G0=` (Local) / `G1=` (Remote) guard mode.
    pub fn set_guard_mode(&mut self, mode: DatronGuardMode) -> Result<(), DatronError> {
        self.write_single_r2d2(mode.r2d2_code())?;
        let _ = self.verify_stb_clean(mode.r2d2_code())?;
        Ok(())
    }

    /// Sets the `K0=`..`K7=` IEEE-488 output terminator format.
    pub fn set_terminator(&mut self, term: DatronTerminator) -> Result<(), DatronError> {
        self.write_single_r2d2(term.r2d2_code())?;
        let _ = self.verify_stb_clean(term.r2d2_code())?;
        Ok(())
    }

    /// Sets the `L0=`..`L3=` output numeric notation and legend format.
    pub fn set_notation(&mut self, notation: DatronNotation) -> Result<(), DatronError> {
        self.write_single_r2d2(notation.r2d2_code())?;
        let _ = self.verify_stb_clean(notation.r2d2_code())?;
        Ok(())
    }

    /// Sets the `Q0=`..`Q2=` SRQ mask mode.
    pub fn set_srq_mask(&mut self, mask: DatronSrqMask) -> Result<(), DatronError> {
        self.write_single_r2d2(mask.r2d2_code())?;
        let _ = self.verify_stb_clean(mask.r2d2_code())?;
        Ok(())
    }

    /// Selects `F5=` Wideband AC Voltage (Option 70, 4808) in standby.
    pub fn select_wideband_ac(&mut self) -> Result<(), DatronError> {
        let cmd = build_wideband_function_cmd();
        self.write_single_r2d2(cmd)?;
        let _ = self.verify_stb_clean(cmd)?;
        Ok(())
    }

    /// Selects or cancels a stored spot frequency (`T0=`..`T5=`).
    pub fn select_spot_frequency(&mut self, spot: DatronSpotFrequency) -> Result<(), DatronError> {
        self.write_single_r2d2(spot.r2d2_code())?;
        let _ = self.verify_stb_clean(spot.r2d2_code())?;
        Ok(())
    }

    /// Queries a stored spot frequency (`V4=`..`V8=`) for slot `1..=5`.
    pub fn query_spot_frequency(&mut self, slot: u8) -> Result<f64, DatronError> {
        let cmd = build_spot_frequency_query_cmd(slot)?;
        let raw = self.session.query(cmd, self.timeout)?;
        let (hz, _) = parse_datron_value_and_legend(&raw)?;
        if !(0.0..=3.1e7).contains(&hz) {
            return Err(DatronError::Protocol(format!(
                "Datron {cmd} spot frequency out of range: {hz} Hz ({raw:?})"
            )));
        }
        Ok(hz)
    }

    /// Queries any calibration store `X0=`..`X9=` (`X7=` store 7, `X8=` aide-memoire, `X9=` store selection).
    pub fn query_cal_store(&mut self, index: u8) -> Result<String, DatronError> {
        let cmd = build_cal_store_query_cmd(index)?;
        let raw = self.session.query(cmd, self.timeout)?;
        Ok(strip_cr_lf(&raw).trim().to_string())
    }

    /// Sends a calibration trigger `C0=`..`C8=` (requires `CalibrationUnlocked` gate & `W1` active).
    pub fn send_cal_trigger(&mut self, trigger: DatronCalTrigger) -> Result<(), DatronError> {
        self.write_single_r2d2(trigger.r2d2_code())?;
        let _ = self.verify_stb_clean(trigger.r2d2_code())?;
        Ok(())
    }
}
